//! The OSC 72 data-transfer adapter: remote-fetch staging and payload serving.
//!
//! The gesture and session machines decide; this adapter performs the byte
//! work a terminal request asks for, in both directions.
//!
//! ## States
//!
//! [`crate::dnd::Fetch`] owns `Idle`, `Entries`, and `Children`. This adapter
//! owns the staging directory, the staged top-level paths, and one timeout
//! handle per armed request; the fetch machine owns every decision.
//!
//! ## Events
//!
//! [`apply`] consumes one [`FetchEffect`]; [`timeout`] delivers one request
//! timer; [`shutdown`] tears everything down for a quit. [`serve_path`] answers
//! one outgoing serve request for a payload entry.
//!
//! ## Invariants
//!
//! - The staging directory is created once, on the first request, and its name
//!   is unique per process and token.
//! - Every staged name is validated by the fetch machine; this adapter only
//!   dedupes an occupied name with [`crate::fs::name::copy_name`], remembering
//!   the next free suffix so a folder of equal names stays linear.
//! - The actual staged path of every requested path is remembered, not just the
//!   top-level roots, so a child always lands under the directory that was
//!   really created. A staged symlink is therefore never followed as an
//!   intermediate component, even when a later entry dedupes to a new name.
//! - A child whose requested parent was never staged is refused.
//! - Only top-level entries are recorded in the staged list that the landing
//!   copies out.
//! - The staging directory is owner-only, and a staged file is owner-only.
//! - A staging failure ends the fetch instead of leaving a truncated drop to
//!   land as success; a partially written file is unlinked.
//! - A request timeout replaces the previous one, because one request is
//!   pending at a time.
//! - The staging directory is removed on abort, on shutdown, and by the batch
//!   that takes it over.

use super::{RuntimeEvent, ShellRuntime};
use crate::dnd::{FetchEffect, protocol, remote};
use crate::sys;
use crate::work::{Priority, WorkPool};
use opentui::app::{App, AppProxy, TimerId};
use rustix::io::Errno;
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// The staging directory name token.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The remote fetch staging owned by one shell.
#[derive(Debug, Default)]
pub(super) struct Remote {
    staging: Option<PathBuf>,
    staged: Vec<PathBuf>,
    /// Every requested relative path mapped to the relative path it really
    /// landed at, so a deduped ancestor is used for its children.
    actual: HashMap<PathBuf, PathBuf>,
    /// The next suffix to try for one occupied staging path.
    next_attempt: HashMap<PathBuf, u32>,
    /// Armed request timers keyed by a globally unique timer token, holding
    /// the fetch request token the timeout delivers.
    timeouts: HashMap<u64, (u64, TimerId)>,
    /// The next timer token, monotonic across fetches so a stale callback
    /// cannot match a new fetch's request token.
    next_timer: u64,
    /// The one bounded pool that walks outgoing serve requests.
    serve: Option<Arc<WorkPool<ServeJob>>>,
    /// The queued serve generations still live, mapped to their cancel flags.
    /// A frame from a generation that ended or was canceled is dropped.
    serve_live: HashMap<u64, Arc<AtomicBool>>,
    /// The next serve generation, monotonic.
    serve_next: u64,
    /// The frames written for the live serves, for their log labels.
    serve_frames: usize,
}

/// Apply one fetch effect.
pub(super) fn apply(runtime: &mut ShellRuntime, app: &App, effect: FetchEffect) {
    let failed = {
        let ShellRuntime { dnd, remote, proxy, .. } = runtime;
        remote.apply(dnd, proxy, app, effect)
    };
    if failed {
        // A staging failure is not a successful drop: settle the fetch as
        // aborted, which cancels the handshake and toasts the reason.
        super::dnd::fetch(runtime, app, remote::Event::Abort);
    }
}

/// Deliver one request timer.
pub(super) fn timeout(runtime: &mut ShellRuntime, app: &App, timer: u64) {
    let Some((token, _)) = runtime.remote.timeouts.remove(&timer) else {
        return;
    };
    super::dnd::fetch(runtime, app, remote::Event::Timeout(token));
}

/// Cancel every request timer, stop the serve worker, and remove the staging
/// directory.
pub(super) fn shutdown(runtime: &mut ShellRuntime, app: &App) {
    runtime.remote.clear_timeouts(app);
    cancel_serve(runtime);
    release_serve_pool(&mut runtime.remote.serve);
    runtime.remote.clear();
}

/// Detach the serve worker after its cancel flag is set, so a blocked file
/// walk cannot hold quit on the UI thread.
fn release_serve_pool(pool: &mut Option<Arc<WorkPool<ServeJob>>>) {
    if let Some(mut pool) = pool.take()
        && let Some(pool) = Arc::get_mut(&mut pool)
    {
        pool.detach();
    }
}

impl Remote {
    /// Apply one fetch effect; `true` when staging failed and the fetch must
    /// abort.
    pub(super) fn apply(
        &mut self,
        dnd: &mut crate::dnd::Dnd,
        proxy: &AppProxy,
        app: &App,
        effect: FetchEffect,
    ) -> bool {
        match effect {
            FetchEffect::Request(request) => {
                if self.staging.is_none() {
                    self.staging = Self::create_staging(dnd);
                }
                match request {
                    remote::Request::File { index, sub } => {
                        dnd.log(&format!("fetch file {index}/{sub}"));
                        super::dnd::emit(dnd, app, &protocol::request_remote(index, sub), "fetch file");
                    }
                    remote::Request::Child { handle, number } => {
                        dnd.log(&format!("fetch child {handle}/{number}"));
                        super::dnd::emit(dnd, app, &protocol::request_remote_child(handle, number), "fetch child");
                    }
                }
            }
            FetchEffect::ArmTimeout { token, ms } => {
                dnd.log(&format!("fetch timeout {token} {ms} ms"));
                self.clear_timeouts(app);
                self.next_timer = self.next_timer.saturating_add(1);
                let timer_token = self.next_timer;
                let proxy = proxy.clone();
                let timer = app.set_timeout(Duration::from_millis(ms), move |_| {
                    let _ = proxy.send(RuntimeEvent::RemoteTimer { token: timer_token });
                });
                self.timeouts.insert(timer_token, (token, timer));
            }
            FetchEffect::ReleaseHandle(handle) => {
                dnd.log(&format!("fetch release {handle}"));
                super::dnd::emit(dnd, app, &protocol::release_remote_dir(handle), "fetch release");
            }
            FetchEffect::Entry { name, directory, kind, bytes } => {
                let entry = remote::Effect::Entry { name, directory, kind, bytes };
                if let Err(message) = self.staged_entry(dnd, &entry) {
                    dnd.log(&format!("fetch stage failed: {message}"));
                    self.clear_timeouts(app);
                    self.clear();
                    return true;
                }
            }
            FetchEffect::Finish => dnd.log("fetch finished"),
            FetchEffect::Abort(message) => {
                dnd.log(&format!("fetch aborted: {message}"));
                self.clear_timeouts(app);
                self.clear();
            }
        }
        false
    }

    /// Stage one entry and remember where every requested path landed.
    ///
    /// A failure is returned instead of logged, so the fetch aborts rather
    /// than finishing with an entry missing.
    fn staged_entry(&mut self, dnd: &crate::dnd::Dnd, effect: &remote::Effect) -> Result<(), String> {
        let remote::Effect::Entry { name, .. } = effect else {
            return Ok(());
        };
        if self.staging.is_none() {
            self.staging = Self::create_staging(dnd);
        }
        let Some(staging) = self.staging.as_ref() else {
            return Err("no staging directory".to_owned());
        };
        let Some(base) = name.file_name() else {
            return Ok(());
        };
        let parent = name.parent().unwrap_or(Path::new(""));
        let top = parent.as_os_str().is_empty();
        // A repeated ancestor is stored under a free name, so its children must
        // land under the freed name too. Resolving the parent through the map
        // also keeps a staged symlink from being followed: the map only holds
        // paths this adapter created itself.
        let resolved_parent = if top {
            PathBuf::new()
        } else {
            match self.actual.get(parent) {
                Some(actual) => actual.clone(),
                None => return Err(format!("{} has no staged parent", parent.display())),
            }
        };
        let joined = resolved_parent.join(base);
        let mut attempt = self.next_attempt.get(&joined).copied().unwrap_or(0);
        loop {
            let relative = if attempt == 0 {
                joined.clone()
            } else {
                let Some(base) = joined.file_name() else {
                    return Err(format!("{} has no file name", joined.display()));
                };
                joined.with_file_name(crate::fs::name::copy_name(base, attempt))
            };
            let candidate = staging.join(&relative);
            match create(&candidate, effect) {
                Ok(()) => {
                    // The next equal name starts after this one instead of
                    // retrying every taken suffix from zero.
                    self.next_attempt.insert(joined, attempt.saturating_add(1));
                    self.actual.insert(name.clone(), relative);
                    if top {
                        self.staged.push(candidate);
                    }
                    return Ok(());
                }
                Err(Errno::EXIST) => attempt = attempt.saturating_add(1),
                Err(error) => return Err(format!("{}: {error}", candidate.display())),
            }
        }
    }

    /// Create the unique staging directory, retried on a taken name.
    ///
    /// The directory is owner-only: it sits in the shared temporary directory,
    /// so another user must never traverse it. The exclusive create cannot
    /// take a mode, so the mode is tightened on the open handle at once.
    fn create_staging(dnd: &crate::dnd::Dnd) -> Option<PathBuf> {
        for _ in 0..16 {
            let token = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-remote-{}-{token}", sys::proc::pid()));
            match sys::dir::mkdir_exclusive_at(&rustix::fs::CWD, &path) {
                Ok(()) => {
                    let private = sys::dir::open_dir_nofollow(&path)
                        .and_then(|fd| sys::file::fchmod(&fd, rustix::fs::Mode::RWXU));
                    if let Err(error) = private {
                        dnd.log(&format!("staging mode failed: {error}"));
                        let _ = sys::dir::unlink_dir_at(&rustix::fs::CWD, &path);
                        return None;
                    }
                    dnd.log(&format!("staging {}", path.display()));
                    return Some(path);
                }
                Err(Errno::EXIST) => {}
                Err(error) => {
                    dnd.log(&format!("staging failed: {error}"));
                    return None;
                }
            }
        }
        None
    }

    /// The one bounded serve pool, spawned on the first request.
    fn serve_pool(&mut self) -> Option<Arc<WorkPool<ServeJob>>> {
        if let Some(pool) = &self.serve {
            return Some(Arc::clone(pool));
        }
        let pool = match WorkPool::try_new(1, Arc::new(process_serve)) {
            Ok(pool) => Arc::new(pool),
            Err(_) => return None,
        };
        self.serve = Some(Arc::clone(&pool));
        Some(pool)
    }

    /// The staging directory, taken so only the batch removes it.
    pub(super) fn take_staging(&mut self) -> Option<PathBuf> {
        self.actual.clear();
        self.staging.take()
    }

    /// Every staged top-level path, taken for the landing.
    pub(super) fn take_staged(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.staged)
    }

    /// Remove the staging directory and forget the staged paths.
    pub(super) fn clear(&mut self) {
        if let Some(staging) = self.staging.take() {
            super::notify_ops::remove_staging(&staging);
        }
        self.staged.clear();
        self.actual.clear();
        self.next_attempt.clear();
    }

    /// Cancel every armed request timer.
    pub(super) fn clear_timeouts(&mut self, app: &App) {
        for (_, (_, timer)) in self.timeouts.drain() {
            app.cancel_timer(timer);
        }
    }

    /// The staging directory, for a direct invariant check.
    #[cfg(test)]
    pub(super) fn staging(&self) -> Option<&Path> {
        self.staging.as_deref()
    }
}

/// Create one staged entry.
///
/// A file whose write fails is unlinked, so a truncated entry never stays in
/// staging as if it were whole.
fn create(path: &Path, effect: &remote::Effect) -> Result<(), Errno> {
    let remote::Effect::Entry { directory, kind, bytes, .. } = effect else {
        return Ok(());
    };
    if *directory {
        // A staged directory is owner-only too: the exclusive create cannot
        // take a mode, so the mode is set on the open handle.
        sys::dir::mkdir_exclusive_at(&rustix::fs::CWD, path)?;
        let private = sys::dir::open_dir_nofollow(path).and_then(|fd| sys::file::fchmod(&fd, rustix::fs::Mode::RWXU));
        if let Err(error) = private {
            let _ = sys::dir::unlink_dir_at(&rustix::fs::CWD, path);
            return Err(error);
        }
        return Ok(());
    }
    match kind {
        // A symlink has no mode of its own; the owner-only staging directory
        // is what keeps it private.
        remote::EntryKind::Symlink => sys::dir::symlinkat(Path::new(OsStr::from_bytes(bytes)), &rustix::fs::CWD, path),
        remote::EntryKind::File | remote::EntryKind::Directory => {
            let fd = sys::file::create_exclusive_at(&rustix::fs::CWD, path)?;
            if let Err(error) = sys::file::fchmod(&fd, NEW_FILE_MODE) {
                drop(fd);
                let _ = sys::dir::remove_file_at(&rustix::fs::CWD, path);
                return Err(error);
            }
            if let Err(error) = sys::file::write_all(&fd, bytes) {
                drop(fd);
                let _ = sys::dir::remove_file_at(&rustix::fs::CWD, path);
                return Err(error);
            }
            Ok(())
        }
    }
}

/// A staged file is readable by its owner only.
const NEW_FILE_MODE: rustix::fs::Mode = rustix::fs::Mode::from_raw_mode(0o600);

/// The largest payload one serve request streams; a longer walk answers `EFBIG`.
pub(super) const SERVE_MAX: usize = 256 * 1024 * 1024;

/// The most directory entries one serve request walks; a larger tree answers `EFBIG`.
pub(super) const SERVE_MAX_ENTRIES: usize = 100_000;

/// The frame count one worker batch holds before it yields to the UI thread.
const SERVE_BATCH_FRAMES: usize = 64;

/// The byte size one worker batch reaches before it yields to the UI thread.
const SERVE_BATCH_BYTES: usize = 64 * 1024;

/// One outgoing serve request handed to the bounded worker.
struct ServeJob {
    generation: u64,
    cancel: Arc<AtomicBool>,
    proxy: AppProxy,
    root: PathBuf,
    meta: String,
    label: String,
}

/// The remaining budget of one serve walk.
struct Budget {
    bytes: usize,
    entries: usize,
}

impl Budget {
    const fn full() -> Self {
        Self { bytes: SERVE_MAX, entries: SERVE_MAX_ENTRIES }
    }

    /// Charge `bytes`, or fail when the request would pass its cap.
    fn charge_bytes(&mut self, bytes: usize) -> bool {
        match self.bytes.checked_sub(bytes) {
            Some(left) => {
                self.bytes = left;
                true
            }
            None => false,
        }
    }

    /// Charge one walked entry, or fail when the request would pass its cap.
    fn charge_entry(&mut self) -> bool {
        match self.entries.checked_sub(1) {
            Some(left) => {
                self.entries = left;
                true
            }
            None => false,
        }
    }
}

/// Where one serve walk sends its frames.
trait Sink {
    fn frame(&mut self, frame: &[u8]);
    fn finish(&mut self);
}

/// Collects frames in small batches and ships them to the UI thread.
struct BatchSink<'a> {
    proxy: &'a AppProxy,
    generation: u64,
    label: &'a str,
    frames: Vec<Vec<u8>>,
    bytes: usize,
}

impl BatchSink<'_> {
    fn flush(&mut self, done: bool) {
        if self.frames.is_empty() && !done {
            return;
        }
        let frames = std::mem::take(&mut self.frames);
        self.bytes = 0;
        super::listing::send_must_deliver(
            self.proxy,
            RuntimeEvent::DndServeChunk { generation: self.generation, frames, label: self.label.to_owned(), done },
        );
    }
}

impl Sink for BatchSink<'_> {
    fn frame(&mut self, frame: &[u8]) {
        self.bytes = self.bytes.saturating_add(frame.len());
        self.frames.push(frame.to_vec());
        if self.frames.len() >= SERVE_BATCH_FRAMES || self.bytes >= SERVE_BATCH_BYTES {
            self.flush(false);
        }
    }

    fn finish(&mut self) {
        self.flush(true);
    }
}

/// Writes frames straight to the terminal, the fallback when no worker starts.
struct DirectSink<'a> {
    dnd: &'a mut crate::dnd::Dnd,
    app: &'a App,
    label: &'a str,
    index: usize,
}

impl Sink for DirectSink<'_> {
    fn frame(&mut self, frame: &[u8]) {
        self.index = self.index.saturating_add(1);
        super::dnd::emit(self.dnd, self.app, frame, &format!("{} frame {}", self.label, self.index));
    }

    fn finish(&mut self) {}
}

/// Run one serve request on its worker.
#[allow(clippy::needless_pass_by_value, reason = "the pool's processor takes its job by value")]
fn process_serve(job: ServeJob) {
    let mut sink =
        BatchSink { proxy: &job.proxy, generation: job.generation, label: &job.label, frames: Vec::new(), bytes: 0 };
    walk(&job.root, &job.meta, &mut Budget::full(), &job.cancel, &mut sink);
    sink.finish();
}

/// Cancel every live serve walk and reject its late frames.
///
/// The queue drains in FIFO order, so a newer request never cancels an older
/// one still in flight; only the end of the drag or shutdown clears them all.
pub(super) fn cancel_serve(runtime: &mut ShellRuntime) {
    for (_, cancel) in runtime.remote.serve_live.drain() {
        cancel.store(true, Ordering::Release);
    }
}

/// Write one batch of frames the serve worker produced.
pub(super) fn serve_chunk(
    runtime: &mut ShellRuntime,
    app: &App,
    generation: u64,
    frames: &[Vec<u8>],
    label: &str,
    done: bool,
) {
    if !runtime.remote.serve_live.contains_key(&generation) {
        return;
    }
    for frame in frames {
        runtime.remote.serve_frames = runtime.remote.serve_frames.saturating_add(1);
        super::dnd::write_frame(runtime, app, frame, &format!("{label} frame {}", runtime.remote.serve_frames));
    }
    if done {
        runtime.remote.serve_live.remove(&generation);
    }
}

/// Classify one path and serve it, or answer its errno name.
///
/// Requests queue in FIFO order on the one serve worker, so a terminal asking
/// for several payload entries receives each answer in request order.
pub(super) fn serve_path(runtime: &mut ShellRuntime, app: &App, path: &Path, meta: &str, label: &str) {
    runtime.remote.serve_next = runtime.remote.serve_next.saturating_add(1);
    let generation = runtime.remote.serve_next;
    let cancel = Arc::new(AtomicBool::new(false));
    let root = path.to_path_buf();
    let meta = meta.to_owned();
    let label = label.to_owned();
    if let Some(pool) = runtime.remote.serve_pool() {
        runtime.remote.serve_live.insert(generation, Arc::clone(&cancel));
        pool.enqueue(
            ServeJob { generation, cancel, proxy: runtime.proxy.clone(), root, meta, label },
            Priority::Visible(0),
            Duration::ZERO,
        );
        return;
    }
    runtime.dnd.log(&format!("serve worker unavailable; serving {label} inline"));
    let mut sink = DirectSink { dnd: &mut runtime.dnd, app, label: &label, index: 0 };
    walk(&root, &meta, &mut Budget::full(), &cancel, &mut sink);
    sink.finish();
}

/// Serve one path into the walk, capping the work by budget.
fn walk(root: &Path, meta: &str, budget: &mut Budget, cancel: &AtomicBool, sink: &mut dyn Sink) {
    if cancel.load(Ordering::Acquire) {
        return;
    }
    match sys::stat::lstat(root) {
        Ok(stat) if sys::stat::is_symlink(&stat) => match sys::dir::readlinkat(&rustix::fs::CWD, root) {
            Ok(target) => {
                if !budget.charge_bytes(target.as_bytes().len()) {
                    return cap(sink);
                }
                serve_bytes(&format!("{meta}:X=1"), &target.into_bytes(), sink);
            }
            Err(error) => serve_failure(error, sink),
        },
        Ok(stat) if sys::stat::is_dir(&stat) => walk_dir(root.to_path_buf(), meta.to_owned(), budget, cancel, sink),
        Ok(stat) if sys::stat::is_file(&stat) => {
            if usize::try_from(stat.st_size).is_ok_and(|size| size > budget.bytes) {
                return cap(sink);
            }
            match sys::file::open_read(root) {
                Ok(fd) => serve_file(&fd, meta, budget, cancel, sink),
                Err(error) => serve_failure(error, sink),
            }
        }
        Ok(_) => sink.frame(&protocol::serve_error("EIO")),
        Err(error) => serve_failure(error, sink),
    }
}

/// One queued directory in the breadth-first serve walk.
struct WalkDir {
    path: PathBuf,
    /// The root request metadata every child address starts from.
    base: String,
    /// The metadata addressing this directory itself.
    address: String,
    handle: u32,
}

/// Serve one directory breadth-first, with fresh handles from two upward.
fn walk_dir(root: PathBuf, meta: String, budget: &mut Budget, cancel: &AtomicBool, sink: &mut dyn Sink) {
    let mut queue = VecDeque::new();
    queue.push_back(WalkDir { path: root, base: meta.clone(), address: meta, handle: 2 });
    let mut next = 3_u32;
    let mut buffer = Vec::new();
    while let Some(directory) = queue.pop_front() {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let fd = match sys::dir::open_dir(&directory.path) {
            Ok(fd) => fd,
            Err(error) => return serve_failure(error, sink),
        };
        let mut names = Vec::new();
        if let Err(error) = sys::dir::read_names(&fd, &mut buffer, &mut names) {
            return serve_failure(error, sink);
        }
        let mut children: Vec<(OsString, PathBuf, Kind)> = Vec::with_capacity(names.len());
        for entry in &names {
            if !budget.charge_entry() {
                return cap(sink);
            }
            let name = OsStr::from_bytes(entry.name().as_bytes()).to_os_string();
            let child = directory.path.join(&name);
            let kind = match sys::stat::lstat(&child) {
                Ok(stat) if sys::stat::is_symlink(&stat) => Kind::Path,
                Ok(stat) if sys::stat::is_dir(&stat) => Kind::Directory,
                Ok(stat) if sys::stat::is_file(&stat) => Kind::Path,
                Ok(_) | Err(_) => continue,
            };
            children.push((name, child, kind));
        }
        let mut joined = Vec::new();
        for (index, (name, _, _)) in children.iter().enumerate() {
            if index > 0 {
                joined.push(b'\0');
            }
            joined.extend_from_slice(name.as_bytes());
        }
        if !budget.charge_bytes(joined.len()) {
            return cap(sink);
        }
        serve_bytes(&format!("{}:X={}", directory.address, directory.handle), &joined, sink);
        for (index, (_, child, kind)) in children.into_iter().enumerate() {
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let child_meta = format!("{}:Y={}:y={}", directory.base, directory.handle, index.saturating_add(1));
            match kind {
                Kind::Directory => {
                    queue.push_back(WalkDir {
                        path: child,
                        base: directory.base.clone(),
                        address: child_meta,
                        handle: next,
                    });
                    next = next.saturating_add(1);
                }
                Kind::Path => walk(&child, &child_meta, budget, cancel, sink),
            }
        }
    }
}

/// What one served child is: a queued directory or a directly served path.
#[derive(Clone, Copy)]
enum Kind {
    Directory,
    Path,
}

/// The read size: a multiple of three, so every full piece is a whole number
/// of base64 groups and each frame decodes on its own. 3072 bytes encode to
/// exactly one 4096-character frame.
const SERVE_CHUNK: usize = 3072;

/// Stream one regular file in bounded pieces, capped by the walk budget.
fn serve_file(fd: &rustix::fd::OwnedFd, meta: &str, budget: &mut Budget, cancel: &AtomicBool, sink: &mut dyn Sink) {
    let mut buffer = vec![0_u8; SERVE_CHUNK];
    let mut streamed = false;
    loop {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let read = match read_filled(fd, &mut buffer) {
            Ok(read) => read,
            Err(error) => return serve_failure(error, sink),
        };
        if read == 0 {
            break;
        }
        streamed = true;
        if !budget.charge_bytes(read) {
            return cap(sink);
        }
        let bytes = buffer.get(..read).unwrap_or(&buffer);
        for frame in protocol::serve_stream(meta, bytes) {
            sink.frame(&frame);
        }
    }
    if streamed {
        sink.frame(&protocol::serve_end(meta));
    } else {
        // An empty file never named its kind, so one typed empty frame goes
        // out before the terminator.
        for frame in protocol::serve_data(&format!("{meta}:X=0"), &[]) {
            sink.frame(&frame);
        }
    }
}

/// Read until `buffer` is full or the file ends, and return the byte count.
///
/// Filling the buffer keeps every piece but the last a multiple of three, so
/// no base64 group is split across frames.
fn read_filled(fd: &rustix::fd::OwnedFd, buffer: &mut [u8]) -> Result<usize, Errno> {
    let mut filled = 0_usize;
    while let Some(target) = buffer.get_mut(filled..) {
        if target.is_empty() {
            break;
        }
        match rustix::io::read(fd, target) {
            Ok(0) => break,
            Ok(read) => filled = filled.saturating_add(read),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// Write every frame one payload produces into the sink.
fn serve_bytes(meta: &str, bytes: &[u8], sink: &mut dyn Sink) {
    for frame in protocol::serve_data(meta, bytes) {
        sink.frame(&frame);
    }
}

/// Answer one failed serve with its errno name.
fn serve_failure(error: Errno, sink: &mut dyn Sink) {
    sink.frame(&protocol::serve_error(errno_name(error)));
}

/// Answer a request that passed its byte or entry cap.
fn cap(sink: &mut dyn Sink) {
    sink.frame(&protocol::serve_error("EFBIG"));
}

/// The POSIX name of one errno.
fn errno_name(error: Errno) -> &'static str {
    use Errno;
    if error == Errno::NOENT {
        "ENOENT"
    } else if error == Errno::ACCESS {
        "EACCES"
    } else if error == Errno::PERM {
        "EPERM"
    } else if error == Errno::NOTDIR {
        "ENOTDIR"
    } else if error == Errno::ISDIR {
        "EISDIR"
    } else if error == Errno::LOOP {
        "ELOOP"
    } else if error == Errno::NAMETOOLONG {
        "ENAMETOOLONG"
    } else if error == Errno::MFILE {
        "EMFILE"
    } else if error == Errno::NFILE {
        "ENFILE"
    } else if error == Errno::NOMEM {
        "ENOMEM"
    } else if error == Errno::FBIG {
        "EFBIG"
    } else {
        "EIO"
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, Remote, SERVE_CHUNK, Sink, read_filled, remote, walk};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    /// Collects frames in memory so a walk can be checked without a terminal.
    #[derive(Default)]
    struct Collected(Vec<Vec<u8>>);

    impl Sink for Collected {
        fn frame(&mut self, frame: &[u8]) {
            self.0.push(frame.to_vec());
        }

        fn finish(&mut self) {}
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tfm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the root");
        root
    }

    fn names(frames: &[Vec<u8>]) -> String {
        String::from_utf8_lossy(&frames.concat()).into_owned()
    }

    #[test]
    fn read_filled_fills_every_piece_but_the_last() {
        let path = std::env::temp_dir().join(format!("tfm-read-filled-{}.bin", std::process::id()));
        std::fs::write(&path, b"0123456789").expect("the fixture should be written");
        let fd = crate::sys::file::open_read(&path).expect("the fixture should open");
        let mut buffer = [0_u8; 6];
        assert_eq!(read_filled(&fd, &mut buffer), Ok(6), "a short read is topped up");
        assert_eq!(read_filled(&fd, &mut buffer), Ok(4));
        assert_eq!(read_filled(&fd, &mut buffer), Ok(0), "the end reads zero");
        let _ = std::fs::remove_file(path);
    }

    /// A machine whose diagnostics go to the shared log, which is off in
    /// tests, so nothing touches the user's real file.
    fn logging() -> crate::dnd::Dnd {
        crate::dnd::Dnd::new()
    }

    fn file(name: &str) -> remote::Effect {
        remote::Effect::Entry {
            name: PathBuf::from(name),
            directory: false,
            kind: remote::EntryKind::File,
            bytes: b"x".to_vec(),
        }
    }

    fn dir(name: &str) -> remote::Effect {
        remote::Effect::Entry {
            name: PathBuf::from(name),
            directory: true,
            kind: remote::EntryKind::Directory,
            bytes: Vec::new(),
        }
    }

    fn symlink(name: &str, target: &[u8]) -> remote::Effect {
        remote::Effect::Entry {
            name: PathBuf::from(name),
            directory: false,
            kind: remote::EntryKind::Symlink,
            bytes: target.to_vec(),
        }
    }

    #[test]
    fn repeated_names_get_rising_suffixes_from_one_counter() {
        let dnd = logging();
        let mut remote = Remote::default();
        for _ in 0..3 {
            remote.staged_entry(&dnd, &file("a")).expect("the entry should stage");
        }
        let staging = remote.staging().expect("staging exists").to_path_buf();
        assert_eq!(remote.take_staged(), [staging.join("a"), staging.join("a (copy)"), staging.join("a (copy 2)"),]);
        assert_eq!(
            remote.next_attempt.get(&PathBuf::from("a")),
            Some(&3),
            "the next equal name starts after the last taken suffix"
        );
        remote.clear();
    }

    #[test]
    fn a_deduped_directory_never_sends_children_through_a_staged_symlink() {
        let dnd = logging();
        let mut remote = Remote::default();
        remote.staged_entry(&dnd, &dir("dir")).expect("the directory should stage");
        remote.staged_entry(&dnd, &dir("outside")).expect("the target directory should stage");
        remote.staged_entry(&dnd, &symlink("dir/link", b"../outside")).expect("the link should stage");
        remote.staged_entry(&dnd, &dir("dir/link")).expect("the equal directory name stages as a copy");
        remote.staged_entry(&dnd, &file("dir/link/child")).expect("the child follows the deduped directory");
        let staging = remote.staging().expect("staging exists").to_path_buf();
        assert_eq!(
            std::fs::read(staging.join("dir/link (copy)/child")).expect("the child landed under the real directory"),
            b"x"
        );
        assert!(
            !staging.join("outside/child").exists(),
            "the child never follows the far-machine link out of the staging tree"
        );
        remote.clear();
    }

    #[test]
    fn a_child_of_an_unstaged_parent_is_refused() {
        let dnd = logging();
        let mut remote = Remote::default();
        remote.staged_entry(&dnd, &dir("dir")).expect("the directory should stage");
        let error =
            remote.staged_entry(&dnd, &file("dir/ghost/child")).expect_err("a skipped ancestor cannot be trusted");
        assert!(error.contains("ghost"), "{error}");
        remote.clear();
    }

    #[test]
    fn staging_and_staged_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let dnd = logging();
        let mut remote = Remote::default();
        remote.staged_entry(&dnd, &dir("dir")).expect("the directory should stage");
        remote.staged_entry(&dnd, &file("dir/file")).expect("the file should stage");
        let staging = remote.staging().expect("staging exists").to_path_buf();
        for path in [staging.clone(), staging.join("dir")] {
            let mode = std::fs::metadata(&path).expect("the directory stats").permissions().mode() & 0o777;
            assert_eq!(mode & 0o077, 0, "{} is not world accessible: {mode:o}", path.display());
        }
        let mode = std::fs::metadata(staging.join("dir/file")).expect("the file stats").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the staged file is owner read-write only");
        remote.clear();
    }

    #[test]
    fn an_empty_file_serves_one_typed_frame_before_the_terminator() {
        let root = temp_root("serve-empty");
        let path = root.join("empty");
        std::fs::write(&path, b"").expect("the file");
        let fd = crate::sys::file::open_read(&path).expect("the file opens");
        let mut sink = Collected::default();
        super::serve_file(&fd, "t=k:x=1", &mut Budget::full(), &AtomicBool::new(false), &mut sink);
        assert_eq!(sink.0.len(), 2, "one typed empty frame and the terminator");
        assert!(names(std::slice::from_ref(&sink.0[0])).contains("X=0:m=1"), "the kind is named");
        assert!(names(std::slice::from_ref(&sink.0[1])).contains("m=0"), "the stream ends");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_children_entry_lands_under_the_deduped_root() {
        let dnd = logging();
        let mut remote = Remote::default();
        remote.staged_entry(&dnd, &dir("dir")).expect("the directory should stage");
        remote.staged_entry(&dnd, &dir("dir")).expect("the equal directory name stages as a copy");
        remote.staged_entry(&dnd, &file("dir/child")).expect("the child follows the deduped root");
        let staging = remote.staging().expect("staging exists").to_path_buf();
        assert_eq!(remote.take_staged(), [staging.join("dir"), staging.join("dir (copy)")]);
        assert_eq!(
            std::fs::read(staging.join("dir (copy)/child")).expect("the child landed under the deduped root"),
            b"x"
        );
        remote.clear();
    }

    #[test]
    fn a_serve_walk_stops_at_its_entry_cap() {
        let root = temp_root("serve-cap");
        std::fs::write(root.join("a"), b"a").expect("a");
        std::fs::write(root.join("b"), b"b").expect("b");
        let mut budget = Budget { bytes: super::SERVE_MAX, entries: 1 };
        let mut sink = Collected::default();
        walk(&root, "t=k:x=1", &mut budget, &AtomicBool::new(false), &mut sink);
        assert_eq!(budget.entries, 0, "the cap is spent");
        assert!(names(&sink.0).contains("EFBIG"), "the cap answers EFBIG");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_cancelled_serve_walk_writes_nothing() {
        let root = temp_root("serve-cancel");
        std::fs::write(root.join("a"), b"a").expect("a");
        let cancel = AtomicBool::new(true);
        let mut sink = Collected::default();
        walk(&root, "t=k:x=1", &mut Budget::full(), &cancel, &mut sink);
        assert!(sink.0.is_empty(), "a cancelled walk writes no frame");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_served_file_streams_in_bounded_frames() {
        let root = temp_root("serve-stream");
        let path = root.join("big.bin");
        std::fs::write(&path, vec![7_u8; SERVE_CHUNK * 2 + 1]).expect("the file");
        let fd = crate::sys::file::open_read(&path).expect("the file opens");
        let mut sink = Collected::default();
        super::serve_file(&fd, "t=k:x=1", &mut Budget::full(), &AtomicBool::new(false), &mut sink);
        assert!(sink.0.len() >= 3, "two data frames and the end frame");
        assert!(
            sink.0.last().is_some_and(|frame| names(std::slice::from_ref(frame)).contains("m=0")),
            "the stream ends"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_staging_failure_is_returned_not_swallowed() {
        let dnd = logging();
        let mut remote = Remote::default();
        let error = remote.staged_entry(&dnd, &file("missing/child")).expect_err("a missing parent cannot stage");
        assert!(error.contains("missing"), "{error}");
        remote.clear();
    }
    #[test]
    fn a_nested_directory_listing_never_repeats_metadata_keys() {
        let root = temp_root("serve-nested");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).expect("the sub folder");
        std::fs::write(sub.join("deep"), b"x").expect("the deep file");
        let mut sink = Collected::default();
        walk(&root, "t=k:x=1", &mut Budget::full(), &AtomicBool::new(false), &mut sink);
        let mut metas = Vec::new();
        for frame in &sink.0 {
            let (meta, _) = crate::dnd::protocol::split_sequence(frame).expect("every served frame parses");
            let keys: Vec<&str> =
                meta.split(':').map(|field| field.split_once('=').map_or(field, |(key, _)| key)).collect();
            let unique: std::collections::HashSet<&str> = keys.iter().copied().collect();
            assert_eq!(keys.len(), unique.len(), "nested metadata has duplicate keys: {meta}");
            metas.push(meta.to_owned());
        }
        assert!(
            metas.iter().any(|meta| meta.starts_with("t=k:x=1:Y=2:y=1:X=3")),
            "the child folder listing names its own handle: {metas:?}"
        );
        assert!(
            metas.iter().any(|meta| meta.starts_with("t=k:x=1:Y=3:y=1")),
            "a grandchild address starts from the root and its parent only: {metas:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_empty_served_directory_names_its_handle_and_kind() {
        let root = temp_root("serve-empty-dir");
        let mut sink = Collected::default();
        walk(&root, "t=k:x=1", &mut Budget::full(), &AtomicBool::new(false), &mut sink);
        assert_eq!(sink.0.len(), 2, "one typed empty listing and the terminator");
        assert!(
            names(std::slice::from_ref(&sink.0[0])).contains("X=2:m=1"),
            "the folder names its handle: {:?}",
            names(&sink.0)
        );
        assert!(names(std::slice::from_ref(&sink.0[1])).contains("X=2:m=0"), "the listing ends: {:?}", names(&sink.0));
        let _ = std::fs::remove_dir_all(root);
    }
}
