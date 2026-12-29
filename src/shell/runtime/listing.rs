//! The background listing jobs: one names scan and one window stat pass.
//!
//! ## States
//!
//! - `Idle`: no scan is queued or in flight.
//! - `Scanning { generation }`: the worker reads one location for a generation.
//! - `Stats { generation, paths }`: the worker stats one mounted or selected
//!   window for a settled generation.
//!
//! ## Events
//!
//! - `ListingRequested { location, generation }` enqueues one scan and marks any
//!   older scan superseded.
//! - `ListingBatch { generation, entries, done }` applies one page.
//! - `ListingFailed { generation, error }` ends a read.
//! - `StatsRequested { generation, paths }` enqueues one stat pass over an open
//!   directory.
//! - `StatsSettled { generation, updates }` patches the ready listing by path.
//!
//! ## Invariants
//!
//! - The UI thread only clones a location, enqueues a job, and applies a result.
//! - At most one scan is queued per generation; a newer navigate clears queued
//!   stale jobs and sets the old cancel flag.
//! - A page or failure applies only when its generation equals the browser
//!   generation. There is no abort: the token settles late work.
//! - A scan emits one page per policy decision and exactly one final page with
//!   `done`, or one failure; a read never ends silently.
//! - With streamed loading off, the worker collects every page and sends one
//!   final batch, so only the paint timing changes, never the result.
//! - A names scan never stats a regular file and leaves `size` and `modified`
//!   unset. Only a symlink's target kind is resolved.
//! - Stats are requested only while `Streaming` or `Ready`, for mounted or
//!   selected paths that are neither fetched nor failed.
//! - Stats patch by path, not index, so a sort or scroll cannot misapply one.
//! - The listing pool has two workers: a new visible scan must not wait behind
//!   one that cannot be aborted.
//! - The pool lives for the runtime and is built on the first scan.

use super::RuntimeEvent;
use crate::fs::archive::{
    ArchiveError, ArchiveErrorKind, ArchiveIndexCache, ArchiveMember, MemberKind, index_for, scheme,
};
use crate::fs::listing::{
    Entry, EntryAccess, EntryKind, ListingError, StatUpdate, scan_streamed, scan_streamed_with_stats, stat_paths,
};
use crate::fs::location::Location;
use crate::fs::virtual_places::{read_recent, read_starred};
use crate::panes::layout::PaneSide;
use crate::places::PlacesEnvironment;
use crate::work::{Priority, WorkPool, spawn_detached};
use opentui::prelude::AppProxy;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A read one worker can perform without the UI thread.
pub trait ListingBackend: Send + Sync + 'static {
    /// Read one location, handing each page to `emit`.
    ///
    /// `emit(entries, done)` is called once per page worth a frame and exactly
    /// once with `done` at the end, even when the last page is empty. The
    /// cancel flag is checked between pages.
    ///
    /// `stats` asks for size, modification time, and a symlink's target kind on
    /// every page, which the size and modified sorts need before they paint.
    ///
    /// # Errors
    ///
    /// Return the typed listing error when the location cannot be read.
    fn scan_stream(
        &self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
        stats: bool,
        emit: &mut dyn FnMut(Vec<Entry>, bool),
    ) -> Result<(), ListingError>;

    /// Stat one window of names over one opened directory.
    fn stats(&self, dir: &Path, names: &[OsString]) -> Vec<StatUpdate>;

    /// Change the archive index cache mode live.
    ///
    /// A backend without an archive cache keeps the no-op default.
    fn set_archive_cache_mode(&self, _mode: crate::cache::CacheMode) {}

    /// The archive index cache shared with preview reads, when this backend
    /// has one.
    fn archive_cache(&self) -> Option<Arc<ArchiveIndexCache>> {
        None
    }
}

/// The production backend over `rustix`.
#[derive(Debug, Default)]
pub struct SystemListingBackend {
    archive_cache: Arc<ArchiveIndexCache>,
}

impl SystemListingBackend {
    /// Build one backend with the configured archive index cache mode.
    #[must_use]
    pub fn new(archive_index_cache: crate::cache::CacheMode) -> Self {
        Self { archive_cache: Arc::new(ArchiveIndexCache::new(archive_index_cache)) }
    }
}

/// Map one archive member to a read-only synthetic entry.
///
/// The path is the member's `archive://` URI, never a real filesystem path, so
/// an unguarded I/O call fails with ENOENT instead of touching the wrong file.
fn archive_entry(file: &Path, member: &ArchiveMember) -> Entry {
    Entry {
        path: PathBuf::from(scheme::format(file, &member.path)),
        name: member.name.clone(),
        kind: if member.meta.kind == MemberKind::Directory { EntryKind::Directory } else { EntryKind::File },
        access: EntryAccess::ReadOnly,
        executable: member.meta.mode.is_some_and(|mode| mode & 0o111 != 0),
        size: member.meta.size,
        modified: member.meta.modified,
    }
}

impl ListingBackend for SystemListingBackend {
    fn scan_stream(
        &self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
        stats: bool,
        emit: &mut dyn FnMut(Vec<Entry>, bool),
    ) -> Result<(), ListingError> {
        match location {
            Location::Directory(path) if stats => scan_streamed_with_stats(path, cancel, emit),
            Location::Directory(path) => scan_streamed(path, cancel, emit),
            Location::Recent => {
                emit(places.map(|places| read_recent(places.data_home())).unwrap_or_default(), true);
                Ok(())
            }
            Location::Starred => {
                emit(places.map(|places| read_starred(places.state_home())).unwrap_or_default(), true);
                Ok(())
            }
            // An archive is never streamed: one index build answers one
            // directory, and a name that arrives first as a file and later as
            // a directory would double-insert in the browser.
            Location::Archive { file, inner } => {
                let index = match index_for(file, cancel, &self.archive_cache) {
                    Ok(index) => index,
                    Err(ArchiveError::Cancelled) => {
                        emit(Vec::new(), true);
                        return Ok(());
                    }
                    Err(error) => {
                        return Err(ListingError::Archive { path: file.clone(), kind: error.kind() });
                    }
                };
                if !index.has_dir(inner) {
                    return Err(ListingError::Archive { path: file.clone(), kind: ArchiveErrorKind::NoSuchFolder });
                }
                let entries = index.children(inner).iter().map(|member| archive_entry(file, member)).collect();
                emit(entries, true);
                Ok(())
            }
        }
    }

    fn stats(&self, dir: &Path, names: &[OsString]) -> Vec<StatUpdate> {
        stat_paths(dir, names)
    }

    fn set_archive_cache_mode(&self, mode: crate::cache::CacheMode) {
        self.archive_cache.set_mode(mode);
    }

    fn archive_cache(&self) -> Option<Arc<ArchiveIndexCache>> {
        Some(Arc::clone(&self.archive_cache))
    }
}

/// The inputs one listing job can reach without the runtime.
pub(super) struct ListingContext {
    pub(super) proxy: AppProxy,
    pub(super) backend: Arc<dyn ListingBackend>,
}

/// One job handed to a listing worker.
pub(crate) enum ListingJob {
    /// Read a whole location.
    Scan {
        /// The shared sink and backend.
        context: Arc<ListingContext>,
        /// The location to read.
        location: Location,
        /// The stamped listing generation.
        generation: u64,
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The per-generation cancel flag.
        cancel: Arc<AtomicBool>,
        /// The injected place environment for Recent and Starred.
        places: Option<PlacesEnvironment>,
        /// Whether every name needs metadata for a size or modified sort.
        full_stats: bool,
        /// Whether pages are sent as they arrive; off collects one page.
        streamed: bool,
    },
    /// Read one root-only directory through the sudo listing helper.
    PrivilegedScan {
        /// The shared sink.
        context: Arc<ListingContext>,
        /// The directory to list.
        location: PathBuf,
        /// The stamped listing generation.
        generation: u64,
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The per-generation cancel flag.
        cancel: Arc<AtomicBool>,
        /// Whether pages are sent as they are decoded; off sends one page.
        streamed: bool,
    },
    /// Stat one window of names over one directory.
    Stats {
        /// The shared sink and backend.
        context: Arc<ListingContext>,
        /// The directory to open once.
        dir: PathBuf,
        /// The listing generation the stats belong to.
        generation: u64,
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The names in the window.
        names: Vec<OsString>,
        /// Whether this pass covers every name and re-sorts on settle.
        full: bool,
    },
}

/// The generation and pane identity stamped on one job's result.
#[derive(Clone, Copy)]
struct JobStamp {
    generation: u64,
    side: PaneSide,
    pane_generation: u64,
    epoch: u64,
}

/// Run one job on a listing worker.
#[allow(clippy::needless_pass_by_value, reason = "the pool processor contract takes each job by value")]
pub(super) fn process_job(job: ListingJob) {
    match job {
        ListingJob::Scan {
            context,
            location,
            generation,
            side,
            pane_generation,
            epoch,
            cancel,
            places,
            full_stats,
            streamed,
        } => run_scan(
            &context,
            &location,
            JobStamp { generation, side, pane_generation, epoch },
            &cancel,
            places.as_ref(),
            full_stats,
            streamed,
        ),
        ListingJob::PrivilegedScan {
            context,
            location,
            generation,
            side,
            pane_generation,
            epoch,
            cancel,
            streamed,
        } => run_privileged_scan(
            &context,
            &location,
            JobStamp { generation, side, pane_generation, epoch },
            &cancel,
            streamed,
        ),
        ListingJob::Stats { context, dir, generation, side, pane_generation, epoch, names, full } => {
            run_stats(&context, &dir, JobStamp { generation, side, pane_generation, epoch }, &names, full);
        }
    }
}

/// Run one names or archive scan job.
#[allow(clippy::fn_params_excessive_bools, reason = "full_stats and streamed are independent scan options")]
fn run_scan(
    context: &ListingContext,
    location: &Location,
    stamp: JobStamp,
    cancel: &AtomicBool,
    places: Option<&PlacesEnvironment>,
    full_stats: bool,
    streamed: bool,
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let JobStamp { generation, side, pane_generation, epoch } = stamp;
    let proxy = &context.proxy;
    let mut collected: Vec<Entry> = Vec::new();
    // The final page is held until the read's outcome is known: a page marked
    // done would close the browser stream, and a failure after it must still
    // keep the partial listing instead of clearing it.
    let mut tail: Option<Vec<Entry>> = None;
    let mut emit = |entries: Vec<Entry>, done: bool| {
        if done {
            tail = Some(entries);
        } else if streamed {
            send_must_deliver(
                proxy,
                RuntimeEvent::ListingBatch { side, pane_generation, epoch, generation, entries, done: false },
            );
        } else {
            collected.extend(entries);
        }
    };
    let result = context.backend.scan_stream(location, places, cancel, full_stats, &mut emit);
    match result {
        Ok(()) => {
            let tail = tail.unwrap_or_default();
            if streamed {
                send_must_deliver(
                    proxy,
                    RuntimeEvent::ListingBatch { side, pane_generation, epoch, generation, entries: tail, done: true },
                );
            } else {
                collected.extend(tail);
                send_must_deliver(
                    proxy,
                    RuntimeEvent::ListingBatch {
                        side,
                        pane_generation,
                        epoch,
                        generation,
                        entries: collected,
                        done: true,
                    },
                );
            }
        }
        Err(error) => {
            // The scan may have handed its last partial page with `done`
            // before failing. Deliver that held tail as one non-final page so
            // the browser keeps every entry read before the failure, in both
            // modes.
            if streamed {
                if let Some(tail) = tail.filter(|tail| !tail.is_empty()) {
                    send_must_deliver(
                        proxy,
                        RuntimeEvent::ListingBatch {
                            side,
                            pane_generation,
                            epoch,
                            generation,
                            entries: tail,
                            done: false,
                        },
                    );
                }
            } else {
                collected.extend(tail.take().unwrap_or_default());
                if !collected.is_empty() {
                    send_must_deliver(
                        proxy,
                        RuntimeEvent::ListingBatch {
                            side,
                            pane_generation,
                            epoch,
                            generation,
                            entries: collected,
                            done: false,
                        },
                    );
                }
            }
            send_must_deliver(proxy, RuntimeEvent::ListingFailed { side, pane_generation, epoch, generation, error });
        }
    }
}

/// Run one privileged scan through the sudo listing helper.
fn run_privileged_scan(
    context: &ListingContext,
    location: &Path,
    stamp: JobStamp,
    cancel: &AtomicBool,
    streamed: bool,
) {
    let JobStamp { generation, side, pane_generation, epoch } = stamp;
    let entries = match crate::sudo::helper::list_elevated(location, Some(cancel)) {
        Ok(entries) => entries,
        Err(error) => {
            send_must_deliver(
                &context.proxy,
                RuntimeEvent::ListingFailed { side, pane_generation, epoch, generation, error },
            );
            return;
        }
    };
    if !streamed {
        send_must_deliver(
            &context.proxy,
            RuntimeEvent::ListingBatch { side, pane_generation, epoch, generation, entries, done: true },
        );
        return;
    }
    let mut entries = entries.into_iter().peekable();
    if entries.peek().is_none() {
        send_must_deliver(
            &context.proxy,
            RuntimeEvent::ListingBatch { side, pane_generation, epoch, generation, entries: Vec::new(), done: true },
        );
        return;
    }
    while entries.peek().is_some() {
        let page: Vec<Entry> = entries.by_ref().take(256).collect();
        let done = entries.peek().is_none();
        send_must_deliver(
            &context.proxy,
            RuntimeEvent::ListingBatch { side, pane_generation, epoch, generation, entries: page, done },
        );
    }
}

/// Run one window stats job.
fn run_stats(context: &ListingContext, dir: &Path, stamp: JobStamp, names: &[OsString], full: bool) {
    let JobStamp { generation, side, pane_generation, epoch } = stamp;
    let updates = context.backend.stats(dir, names);
    send_must_deliver(
        &context.proxy,
        RuntimeEvent::StatsSettled { side, pane_generation, epoch, generation, updates, full },
    );
}

/// Build one worker pool for listings, or `None` when no worker starts.
#[must_use]
pub(super) fn new_pool() -> Option<WorkPool<ListingJob>> {
    WorkPool::try_new(2, Arc::new(process_job)).ok()
}

/// The queue priority for one job. A visible window outranks the backlog.
pub(super) const fn priority(visible: bool) -> Priority {
    if visible { Priority::Visible(0) } else { Priority::Backlog }
}

/// How long one must-deliver send waits before retrying a full queue.
const DELIVER_BACKOFF: Duration = Duration::from_millis(2);

/// Deliver one event that must not be dropped.
///
/// The proxy queue is bounded, so a settle, a final page, or a failure can be
/// rejected with [`ProxyError::Full`](opentui::app::ProxyError::Full). Those
/// events are the only thing that unwedges a subsystem, so retry with a short
/// backoff until the event is delivered or the app closes. Progress traffic
/// keeps using a plain send: a coalesced update is safe to drop, a settle is
/// not.
pub(super) fn send_must_deliver(proxy: &AppProxy, event: RuntimeEvent) {
    let mut pending = event;
    loop {
        let retry = pending.clone();
        match proxy.send(pending) {
            Ok(()) | Err(opentui::app::ProxyError::Closed) => return,
            Err(opentui::app::ProxyError::Full) => {
                let _ = crate::sys::time::sleep(DELIVER_BACKOFF);
                pending = retry;
            }
        }
    }
}

/// Deliver one settle from the UI thread without ever sleeping it.
///
/// The event loop is what drains the bounded proxy queue, so a retry loop
/// sleeping on this thread could wait out its own backoff. A full queue hands
/// the retry to a one-shot delivery worker instead; the event still settles
/// once. When the worker cannot start, try one direct send so the queue sees
/// the event before the caller returns.
pub(super) fn send_must_deliver_ui(proxy: &AppProxy, event: RuntimeEvent) {
    match proxy.send(event.clone()) {
        Ok(()) | Err(opentui::app::ProxyError::Closed) => {}
        Err(opentui::app::ProxyError::Full) => {
            let retry_proxy = proxy.clone();
            let fallback = event.clone();
            if let Err(error) = spawn_detached("tfm-deliver", move || send_must_deliver(&retry_proxy, event)) {
                crate::log::error(
                    "listing",
                    &format!("couldn't start the delivery worker: {error}; trying a direct send"),
                );
                let _ = proxy.send(fallback);
            }
        }
    }
}

/// Scans run immediately; the runtime owns every delay.
pub(super) const NO_DELAY: Duration = Duration::ZERO;

#[cfg(test)]
mod tests {
    use super::{
        ListingBackend, ListingContext, ListingJob, new_pool, process_job, send_must_deliver, send_must_deliver_ui,
    };
    use crate::fs::listing::{Entry, EntryAccess, EntryKind, ListingError, StatUpdate};
    use crate::fs::location::Location;
    use crate::panes::layout::PaneSide;
    use crate::places::PlacesEnvironment;
    use crate::shell::runtime::RuntimeEvent;
    use crate::work::Priority;
    use opentui::app::PROXY_CAPACITY;
    use opentui::testing::TestApp;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct ThreadBackend {
        name: Mutex<Option<String>>,
        done: Mutex<Sender<()>>,
    }

    impl ListingBackend for ThreadBackend {
        fn scan_stream(
            &self,
            _location: &Location,
            _places: Option<&PlacesEnvironment>,
            _cancel: &AtomicBool,
            _stats: bool,
            emit: &mut dyn FnMut(Vec<Entry>, bool),
        ) -> Result<(), ListingError> {
            if let Ok(mut name) = self.name.lock() {
                *name = std::thread::current().name().map(str::to_owned);
            }
            if let Ok(done) = self.done.lock() {
                let _ = done.send(());
            }
            emit(Vec::new(), true);
            Ok(())
        }

        fn stats(&self, _dir: &Path, _names: &[OsString]) -> Vec<StatUpdate> {
            Vec::new()
        }
    }

    #[test]
    fn a_scan_runs_on_a_work_thread() {
        let app = TestApp::new(20, 5);
        let (sender, receiver) = channel();
        let backend = Arc::new(ThreadBackend { name: Mutex::new(None), done: Mutex::new(sender) });
        let pool = new_pool().expect("a worker starts");
        pool.enqueue(
            ListingJob::Scan {
                side: PaneSide::First,
                pane_generation: 1,
                epoch: 0,
                context: Arc::new(ListingContext { proxy: app.proxy(), backend: backend.clone() }),
                location: Location::Directory(Path::new("/tmp").to_path_buf()),
                generation: 1,
                cancel: Arc::new(AtomicBool::new(false)),
                places: None,
                full_stats: false,
                streamed: true,
            },
            Priority::Visible(0),
            super::NO_DELAY,
        );

        receiver.recv_timeout(Duration::from_secs(5)).expect("the job runs");
        let name = backend.name.lock().expect("the name locks").clone().expect("a thread name");
        assert!(name.starts_with("tfm-work-"), "the scan ran on {name}");
    }

    #[test]
    fn a_must_deliver_settle_survives_a_full_proxy_queue() {
        let app = TestApp::new(20, 5);
        let seen = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if matches!(event, RuntimeEvent::ConfigWatch) {
                flag.store(true, Ordering::SeqCst);
            }
        });
        let proxy = app.proxy();
        for _ in 0..PROXY_CAPACITY {
            proxy.post(|_| {}).expect("the queue takes every task up to its capacity");
        }
        assert!(proxy.post(|_| {}).is_err(), "the queue is now full");

        let sender = std::thread::spawn(move || send_must_deliver(&proxy, RuntimeEvent::ConfigWatch));
        // Drain the filler so the retrying send can land.
        app.advance(Duration::ZERO);
        sender.join().expect("the sender finishes");
        app.advance(Duration::ZERO);

        assert!(seen.load(Ordering::SeqCst), "the settle was delivered instead of dropped");
    }

    /// Emits one page, then fails, to prove the partial listing is kept.
    struct PartialThenFail;

    impl ListingBackend for PartialThenFail {
        fn scan_stream(
            &self,
            _location: &Location,
            _places: Option<&PlacesEnvironment>,
            _cancel: &AtomicBool,
            _stats: bool,
            emit: &mut dyn FnMut(Vec<Entry>, bool),
        ) -> Result<(), ListingError> {
            emit(
                vec![Entry {
                    path: PathBuf::from("/tmp/a"),
                    name: "a".into(),
                    kind: EntryKind::File,
                    access: EntryAccess::Unknown,
                    size: Some(1),
                    modified: None,
                    executable: false,
                }],
                false,
            );
            Err(ListingError::Read { path: PathBuf::from("/tmp"), source: rustix::io::Errno::IO })
        }

        fn stats(&self, _dir: &Path, _names: &[OsString]) -> Vec<StatUpdate> {
            Vec::new()
        }
    }

    fn partial_failure_events(streamed: bool) -> Vec<String> {
        let app = TestApp::new(20, 5);
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let Ok(mut log) = sink.lock() {
                match event {
                    RuntimeEvent::ListingBatch { done, entries, .. } => {
                        log.push(format!("batch:{done}:{}", entries.len()));
                    }
                    RuntimeEvent::ListingFailed { .. } => log.push("failed".to_owned()),
                    _ => {}
                }
            }
        });
        process_job(ListingJob::Scan {
            context: Arc::new(ListingContext { proxy: app.proxy(), backend: Arc::new(PartialThenFail) }),
            location: Location::Directory(PathBuf::from("/tmp")),
            generation: 1,
            side: PaneSide::First,
            pane_generation: 1,
            epoch: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            places: None,
            full_stats: false,
            streamed,
        });
        app.advance(Duration::ZERO);
        log.lock().expect("the log locks").clone()
    }

    #[test]
    fn a_held_read_delivers_its_partial_page_before_the_failure() {
        assert_eq!(partial_failure_events(false), vec!["batch:false:1".to_owned(), "failed".to_owned()]);
    }

    #[test]
    fn a_streamed_read_delivers_its_partial_page_before_the_failure() {
        assert_eq!(partial_failure_events(true), vec!["batch:false:1".to_owned(), "failed".to_owned()]);
    }

    /// Emits one non-final page, then a final page, and still fails.
    struct FinalThenFail;

    impl ListingBackend for FinalThenFail {
        fn scan_stream(
            &self,
            _location: &Location,
            _places: Option<&PlacesEnvironment>,
            _cancel: &AtomicBool,
            _stats: bool,
            emit: &mut dyn FnMut(Vec<Entry>, bool),
        ) -> Result<(), ListingError> {
            let page = |name: &str| Entry {
                path: PathBuf::from("/tmp").join(name),
                name: name.into(),
                kind: EntryKind::File,
                access: EntryAccess::Unknown,
                size: Some(1),
                modified: None,
                executable: false,
            };
            emit(vec![page("a")], false);
            emit(vec![page("b")], true);
            Err(ListingError::Read { path: PathBuf::from("/tmp"), source: rustix::io::Errno::IO })
        }

        fn stats(&self, _dir: &Path, _names: &[OsString]) -> Vec<StatUpdate> {
            Vec::new()
        }
    }

    fn final_then_failure_events(streamed: bool) -> Vec<String> {
        let app = TestApp::new(20, 5);
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let Ok(mut log) = sink.lock() {
                match event {
                    RuntimeEvent::ListingBatch { done, entries, .. } => {
                        log.push(format!("batch:{done}:{}", entries.len()));
                    }
                    RuntimeEvent::ListingFailed { .. } => log.push("failed".to_owned()),
                    _ => {}
                }
            }
        });
        process_job(ListingJob::Scan {
            context: Arc::new(ListingContext { proxy: app.proxy(), backend: Arc::new(FinalThenFail) }),
            location: Location::Directory(PathBuf::from("/tmp")),
            generation: 1,
            side: PaneSide::First,
            pane_generation: 1,
            epoch: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            places: None,
            full_stats: false,
            streamed,
        });
        app.advance(Duration::ZERO);
        log.lock().expect("the log locks").clone()
    }

    #[test]
    fn a_streamed_read_keeps_a_tail_page_delivered_before_the_failure() {
        assert_eq!(
            final_then_failure_events(true),
            vec!["batch:false:1".to_owned(), "batch:false:1".to_owned(), "failed".to_owned()]
        );
    }

    #[test]
    fn a_held_read_keeps_a_tail_page_delivered_before_the_failure() {
        assert_eq!(final_then_failure_events(false), vec!["batch:false:2".to_owned(), "failed".to_owned()]);
    }

    #[test]
    fn a_must_deliver_waits_past_the_old_two_second_retry_bound() {
        let app = TestApp::new(20, 5);
        let seen = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if matches!(event, RuntimeEvent::ConfigWatch) {
                flag.store(true, Ordering::SeqCst);
            }
        });
        let proxy = app.proxy();
        for _ in 0..PROXY_CAPACITY {
            proxy.post(|_| {}).expect("the queue fills");
        }
        let sender = std::thread::spawn(move || send_must_deliver(&proxy, RuntimeEvent::ConfigWatch));
        std::thread::sleep(Duration::from_millis(2100));
        assert!(!sender.is_finished(), "the retry has no fixed attempt bound while the queue stays full");
        app.advance(Duration::ZERO);
        sender.join().expect("the sender finishes after delivery");
        // The sender may land after the first advance drained the fillers, so
        // drain the delivered event once more before asserting.
        app.advance(Duration::ZERO);
        assert!(seen.load(Ordering::SeqCst), "the settle is delivered once the queue drains");
    }

    #[test]
    fn a_ui_thread_must_deliver_does_not_sleep_on_a_full_queue() {
        let app = TestApp::new(20, 5);
        let seen = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if matches!(event, RuntimeEvent::ConfigWatch) {
                flag.store(true, Ordering::SeqCst);
            }
        });
        let proxy = app.proxy();
        for _ in 0..PROXY_CAPACITY {
            proxy.post(|_| {}).expect("the queue fills");
        }
        let started = std::time::Instant::now();
        send_must_deliver_ui(&proxy, RuntimeEvent::ConfigWatch);
        assert!(started.elapsed() < Duration::from_millis(100), "the UI thread never slept");
        app.advance(Duration::ZERO);
        assert!(app.wait_until(Duration::from_secs(2), || seen.load(Ordering::SeqCst)), "retry delivered");
    }
}
