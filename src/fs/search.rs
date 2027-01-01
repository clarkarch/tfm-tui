//! Case-insensitive name matching and the bounded recursive search walk.
//!
//! The matcher and the walker share one rule: fixed text, never a glob or a
//! regex, compared byte-wise ASCII case-insensitively. One matcher feeds the
//! filter, the ranker, and the highlighter, so a label can never tint a range
//! the filter did not match.
//!
//! ## States
//!
//! One walk is a [`SearchSession`] shared by its per-directory jobs. A session
//! either completes with its best ranked hits, stops on the cancel flag, or
//! records the first read failure. The runtime owns the completion count and
//! settles it once; the session itself holds only inputs and partial results.
//!
//! A [`SearchSink`] is either coalescing, which emits at 32 pending hits or
//! after 16 ms, or held, which emits only on [`SearchSink::flush`]. The runtime
//! uses a held sink when streamed loading is off.
//!
//! ## Events
//!
//! - [`open_root`] opens the first directory or reports why it cannot.
//! - [`SearchSession::run`] reads one directory, pushes its matches, and
//!   returns its queued child directories.
//! - [`SearchSink`] calls its emit callback with the pending hits and the
//!   visited count, while the walk still runs.
//! - [`SearchSession::finish`] flushes the sink, sorts, and truncates the hits.
//!
//! ## Invariants
//!
//! - A prefix outranks a word-start match, which outranks a contiguous
//!   substring, which outranks a scattered subsequence.
//! - A lower start offset wins inside one class, and fewer gaps wins inside the
//!   subsequence class.
//! - The cap keeps the best [`SEARCH_RESULT_LIMIT`] ranks, never the first seen.
//! - Hidden entries follow the caller's toggle, and symlinked directories are
//!   never descended.
//! - One directory is read by one job. A worker reuses one scratch set across
//!   the directories it walks inline, while separate jobs never share a read
//!   buffer.
//! - Every job stops between entries as soon as the cancel flag is set.
//! - The first read failure wins and the runtime settles once.
//! - Every hit reaches the sink exactly once, and the visited count never
//!   decreases.
//! - A held sink emits exactly one batch, from [`SearchSession::finish`].

use crate::fs::listing::{Entry, EntryAccess, EntryKind, SymlinkKind};
use crate::fs::path_display;
use crate::sys;
use rustix::fd::OwnedFd;
use rustix::fs::{FileType, Stat};
use rustix::io::Errno;
use std::cmp::Ordering;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// The largest number of recursive hits kept.
pub const SEARCH_RESULT_LIMIT: usize = 200;

/// The walk buffer size, measured as noise by the listing benchmark.
const BUFFER_SIZE: usize = 32 * 1024;

/// The pending hits that force a coalescing sink to emit.
const BATCH_MIN: usize = 32;

/// The longest a hit waits in a coalescing sink before its batch.
const BATCH_INTERVAL: Duration = Duration::from_millis(16);

/// The callback one [`SearchSink`] invokes with a batch and the visited count.
type EmitBatch = Box<dyn FnMut(Vec<SearchHit>, usize) + Send + Sync>;

/// The match class, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RankClass {
    /// The name starts with the query.
    Prefix,
    /// The match starts at the name start or after a word separator.
    WordStart,
    /// A contiguous match anywhere else.
    Substring,
    /// Every query byte appears in order.
    Subsequence,
}

/// One ranked match and its exact tint ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rank {
    /// The match class.
    pub class: RankClass,
    /// The byte offset of the first matched byte.
    pub start: usize,
    /// The count of skipped bytes inside a scattered match.
    pub gaps: usize,
    /// The exact byte ranges to tint.
    pub ranges: Vec<std::ops::Range<usize>>,
}

/// One recursive hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// The absolute path.
    pub entry: Entry,
    /// The rank the matcher produced.
    pub rank: Rank,
}

/// The pending hits and emit state of one [`SearchSink`].
struct SinkState {
    pending: Vec<SearchHit>,
    /// When the first hit of the current pending batch arrived, so an isolated
    /// hit waits the full coalescing interval instead of the age of the sink.
    batch_since: Option<Instant>,
    /// A callback is running; nothing else may emit until it returns, so a
    /// re-entrant push never deadlocks on the callback lock.
    emitting: Option<ThreadId>,
    /// A flush was requested; the delivery loop must drain every pending hit,
    /// including one pushed while a callback was running.
    flush_requested: bool,
}

/// When a [`SearchSink`] emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SinkPolicy {
    /// At 32 pending hits or after 16 ms.
    Coalescing,
    /// Only on [`SearchSink::flush`].
    Held,
}

/// A bounded hit sink shared by every job of one walk.
///
/// A coalescing sink emits at 32 pending hits or after 16 ms, so a worker never
/// sends one event per hit. A held sink keeps every hit until [`Self::flush`],
/// which is what streamed loading off wants: one batch before the settle. The
/// callback receives the pending hits and the entries visited so far.
///
/// The callback runs without the pending-hits lock held, so it may call back
/// into this sink. A callback lock serializes two threads that both want to
/// emit, and `emitting` keeps a re-entrant call from waiting on itself.
pub struct SearchSink {
    state: Mutex<SinkState>,
    changed: Condvar,
    emit: Mutex<EmitBatch>,
    visited: AtomicUsize,
    policy: SinkPolicy,
}

impl fmt::Debug for SearchSink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SearchSink")
            .field("visited", &self.visited())
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl SearchSink {
    /// A coalescing sink: a batch leaves at 32 pending hits or after 16 ms.
    #[must_use]
    pub fn new(emit: EmitBatch) -> Self {
        Self {
            state: Mutex::new(SinkState {
                pending: Vec::new(),
                batch_since: None,
                emitting: None,
                flush_requested: false,
            }),
            changed: Condvar::new(),
            emit: Mutex::new(emit),
            visited: AtomicUsize::new(0),
            policy: SinkPolicy::Coalescing,
        }
    }

    /// A held sink: nothing leaves until [`Self::flush`].
    #[must_use]
    pub fn held(emit: EmitBatch) -> Self {
        Self {
            state: Mutex::new(SinkState {
                pending: Vec::new(),
                batch_since: None,
                emitting: None,
                flush_requested: false,
            }),
            changed: Condvar::new(),
            emit: Mutex::new(emit),
            visited: AtomicUsize::new(0),
            policy: SinkPolicy::Held,
        }
    }

    /// Count entries read by the walk.
    pub fn visit(&self, count: usize) {
        self.visited.fetch_add(count, AtomicOrdering::Relaxed);
    }

    /// The entries visited so far.
    #[must_use]
    pub fn visited(&self) -> usize {
        self.visited.load(AtomicOrdering::Relaxed)
    }

    /// Offer one hit to the sink, emitting when the batch policy says so.
    pub fn push(&self, hit: SearchHit) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.pending.is_empty() {
            state.batch_since = Some(Instant::now());
        }
        state.pending.push(hit);
        let due = batch_due(&state);
        let drained = if self.policy == SinkPolicy::Coalescing { claim(&mut state, due) } else { None };
        drop(state);
        if let Some(hits) = drained {
            self.deliver(hits);
        }
    }

    /// Emit every pending hit now; a no-op when none is pending.
    ///
    /// A re-entrant call from the callback itself returns immediately: the
    /// active delivery loop sees the request and drains what queued. A call
    /// from another thread waits until the in-flight callback finishes and all
    /// pending hits have been delivered.
    pub fn flush(&self) {
        let current = std::thread::current().id();
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.flush_requested = true;
        loop {
            match state.emitting {
                Some(thread) if thread == current => return,
                Some(_) => {
                    state = self.changed.wait(state).unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                None => {
                    if state.pending.is_empty() {
                        state.flush_requested = false;
                        return;
                    }
                    let Some(hits) = claim(&mut state, true) else {
                        state.flush_requested = false;
                        return;
                    };
                    drop(state);
                    self.deliver(hits);
                    state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
    }

    /// Run the callback for one batch, then drain anything that queued while it
    /// ran, including a pending flush request. A poisoned callback lock drops
    /// the batch (the session's own hit list is still the authoritative result)
    /// but always clears `emitting`: the claim's drop guard releases it even
    /// when the callback unwinds.
    fn deliver(&self, mut hits: Vec<SearchHit>) {
        loop {
            let visited = self.visited();
            {
                let _claim = EmitClaim { sink: self };
                if let Ok(mut emit) = self.emit.lock() {
                    emit(hits, visited);
                }
            }
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.pending.is_empty() {
                state.flush_requested = false;
                return;
            }
            let due = state.flush_requested || (self.policy == SinkPolicy::Coalescing && batch_due(&state));
            let Some(next) = claim(&mut state, due) else {
                return;
            };
            hits = next;
        }
    }
}

/// Whether a coalescing batch is due: 32 pending hits or 16 ms since the first
/// hit entered the batch.
fn batch_due(state: &SinkState) -> bool {
    state.pending.len() >= BATCH_MIN || state.batch_since.is_some_and(|since| since.elapsed() >= BATCH_INTERVAL)
}

/// Releases the sink's emit claim when the callback returns or unwinds.
struct EmitClaim<'a> {
    sink: &'a SearchSink,
}

impl Drop for EmitClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.sink.state.lock() {
            state.emitting = None;
            self.sink.changed.notify_all();
        }
    }
}

/// Take the pending hits when a callback is not already running and the batch
/// is due, marking the sink as emitting.
fn claim(state: &mut SinkState, due: bool) -> Option<Vec<SearchHit>> {
    if !due || state.emitting.is_some() || state.pending.is_empty() {
        return None;
    }
    state.emitting = Some(std::thread::current().id());
    state.batch_since = None;
    Some(std::mem::take(&mut state.pending))
}

/// The outcome of one walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchOutcome {
    /// The walk finished with its best ranked hits.
    Found(Vec<SearchHit>),
    /// The cancel flag stopped the walk.
    Canceled,
    /// The walk could not start or read.
    Failed(SearchError),
}

/// A failure to read the searched subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// The root could not be opened.
    Open {
        /// The root that failed to open.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// A directory iterator failed.
    Read {
        /// The directory being read.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// The root is not a directory.
    NotDirectory {
        /// The root that is not a directory.
        path: PathBuf,
    },
}

impl fmt::Display for SearchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => write!(formatter, "Couldn't search {}: {source}", path.display()),
            Self::Read { path, source } => write!(formatter, "Couldn't read {}: {source}", path.display()),
            Self::NotDirectory { path } => write!(formatter, "Can't search {}: it is not a folder.", path.display()),
        }
    }
}

impl Error for SearchError {}

/// The caller's live inputs for one walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    /// Whether dotfiles are searched.
    pub show_hidden: bool,
}

/// Match one name against a query.
///
/// Returns `None` when the query is empty or a byte does not appear in order.
#[must_use]
pub fn match_name(name: &str, query: &str) -> Option<Rank> {
    if query.is_empty() {
        return None;
    }
    let name = name.as_bytes();
    let query = query.as_bytes();
    if query.len() > name.len() {
        return None;
    }

    if eq_ignore_case(name.get(..query.len())?, query) {
        return Some(Rank {
            class: RankClass::Prefix,
            start: 0,
            gaps: 0,
            ranges: std::iter::once(0..query.len()).collect(),
        });
    }

    let last = name.len().saturating_sub(query.len());
    for start in 1..=last {
        let boundary = name.get(start.saturating_sub(1)).is_some_and(|byte| is_separator(*byte));
        if boundary && eq_ignore_case(name.get(start..start + query.len())?, query) {
            return Some(Rank {
                class: RankClass::WordStart,
                start,
                gaps: 0,
                ranges: std::iter::once(start..start + query.len()).collect(),
            });
        }
    }

    for start in 0..=last {
        if eq_ignore_case(name.get(start..start + query.len())?, query) {
            return Some(Rank {
                class: RankClass::Substring,
                start,
                gaps: 0,
                ranges: std::iter::once(start..start + query.len()).collect(),
            });
        }
    }

    subsequence(name, query)
}

/// Match every query byte in order and merge adjacent single-byte ranges.
fn subsequence(name: &[u8], query: &[u8]) -> Option<Rank> {
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::with_capacity(query.len());
    let mut position = 0usize;
    for wanted in query {
        let found = name.iter().skip(position).position(|byte| eq_ignore_case(&[*byte], &[*wanted]))? + position;
        match ranges.last_mut() {
            Some(last) if last.end == found => last.end = found + 1,
            _ => ranges.push(found..found + 1),
        }
        position = found.saturating_add(1);
    }
    let start = ranges.first()?.start;
    let end = ranges.last()?.end;
    Some(Rank {
        class: RankClass::Subsequence,
        start,
        gaps: end.saturating_sub(start).saturating_sub(query.len()),
        ranges,
    })
}

fn eq_ignore_case(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

const fn is_separator(byte: u8) -> bool {
    matches!(byte, b'.' | b'-' | b'_' | b' ' | b'/')
}

/// Compare two ranks without the active sort comparator.
#[must_use]
pub fn compare_ranks(left: &Rank, right: &Rank) -> Ordering {
    left.class
        .cmp(&right.class)
        .then(left.start.cmp(&right.start))
        .then(left.gaps.cmp(&right.gaps))
        .then(left.ranges.len().cmp(&right.ranges.len()))
}

/// Compare two hits with directories first, then their ranks, then raw name
/// bytes. The browser adds its sort comparator after this.
#[must_use]
pub fn compare_hits(left: &SearchHit, right: &SearchHit) -> Ordering {
    left.entry
        .kind
        .rank()
        .cmp(&right.entry.kind.rank())
        .then_with(|| compare_ranks(&left.rank, &right.rank))
        .then_with(|| left.entry.name.as_bytes().cmp(right.entry.name.as_bytes()))
}

/// One queued directory job: its absolute path and relative name.
///
/// No descriptor is carried between jobs: a job opens its directory when it
/// starts and closes it when it ends, so the walk holds at most one descriptor
/// per running worker instead of one per pending directory.
#[derive(Debug)]
pub struct SearchDir {
    absolute: PathBuf,
    relative: OsString,
}

/// Reusable per-directory scratch buffers for [`SearchSession::run`].
///
/// One scratch serves every directory a single worker walks inline, so the
/// `getdents` buffer, the parsed entry list, and the relative/display name
/// buffers allocate once per worker instead of once per directory. A child
/// enqueued to another worker is a separate job with its own scratch. All
/// buffers are cleared and refilled for each directory, so reuse never leaks
/// one directory's names into the next.
#[derive(Debug)]
pub struct SearchScratch {
    /// Caller-owned `getdents` buffer.
    buffer: Vec<u8>,
    /// Parsed names of the directory currently being read.
    entries: Vec<sys::dir::DirEntryName>,
    /// Relative path bytes of the entry being matched.
    relative_bytes: Vec<u8>,
    /// Display form of [`Self::relative_bytes`] fed to the matcher.
    display: String,
}

impl SearchScratch {
    /// Create empty scratch with the `getdents` buffer pre-sized to the walk size.
    #[must_use]
    pub fn new() -> Self {
        Self {
            buffer: Vec::with_capacity(BUFFER_SIZE),
            entries: Vec::new(),
            relative_bytes: Vec::new(),
            display: String::new(),
        }
    }
}

impl Default for SearchScratch {
    fn default() -> Self {
        Self::new()
    }
}

/// The shared inputs and partial results of one walk.
///
/// Jobs clone the session behind an `Arc` and call [`Self::run`] on separate
/// threads. The hit vector sits behind a mutex and is ordered on every insert,
/// so wall order never reaches the caller. An optional [`SearchSink`] mirrors
/// each hit to the runtime while the walk runs.
#[derive(Debug)]
pub struct SearchSession {
    query: String,
    show_hidden: bool,
    cancel: std::sync::Arc<AtomicBool>,
    hits: Mutex<Vec<SearchHit>>,
    failure: Mutex<Option<SearchError>>,
    sink: Option<std::sync::Arc<SearchSink>>,
}

impl SearchSession {
    /// Start one session for `query` and the caller's live options.
    #[must_use]
    pub fn new(query: &str, options: SearchOptions, cancel: std::sync::Arc<AtomicBool>) -> Self {
        Self {
            query: query.to_owned(),
            show_hidden: options.show_hidden,
            cancel,
            hits: Mutex::new(Vec::new()),
            failure: Mutex::new(None),
            sink: None,
        }
    }

    /// Start one session that also streams each hit to `sink`.
    #[must_use]
    pub fn with_sink(
        query: &str,
        options: SearchOptions,
        cancel: std::sync::Arc<AtomicBool>,
        sink: std::sync::Arc<SearchSink>,
    ) -> Self {
        Self { sink: Some(sink), ..Self::new(query, options, cancel) }
    }

    /// Whether the cancel flag is set.
    #[must_use]
    pub fn is_canceled(&self) -> bool {
        self.cancel.load(AtomicOrdering::Relaxed)
    }

    /// The first read failure, if any job recorded one.
    #[must_use]
    pub fn failure(&self) -> Option<SearchError> {
        self.failure.lock().ok().and_then(|slot| slot.clone())
    }

    /// Read one directory, push matching hits, and queue child directories.
    ///
    /// The directory is opened when the job starts, so a pending child costs no
    /// descriptor. An open failure is recorded in the session and ends this job
    /// without children; a read failure is recorded the same way. The caller
    /// owns `scratch` and reuses it across the directories this worker walks,
    /// so the read and name buffers allocate once.
    #[must_use]
    pub fn run(&self, dir: &SearchDir, scratch: &mut SearchScratch) -> Vec<SearchDir> {
        let mut children = Vec::new();
        let fd = match sys::dir::open_dir(&dir.absolute) {
            Ok(fd) => fd,
            Err(source) => {
                self.record_failure(SearchError::Open { path: dir.absolute.clone(), source });
                return children;
            }
        };
        // Reset the reused buffers for this directory: `read_names` appends to
        // the entry list and writes into the byte buffer's spare capacity.
        // Clearing keeps the allocations; `read_names` grows the buffer on INVAL.
        scratch.buffer.clear();
        scratch.entries.clear();
        if let Err(source) = sys::dir::read_names(&fd, &mut scratch.buffer, &mut scratch.entries) {
            self.record_failure(SearchError::Read { path: dir.absolute.clone(), source });
            return children;
        }
        for entry in &scratch.entries {
            if self.is_canceled() {
                break;
            }
            if let Some(sink) = &self.sink {
                sink.visit(1);
            }
            let name = entry.name().as_bytes();
            if name.first() == Some(&b'.') && !self.show_hidden {
                continue;
            }
            scratch.relative_bytes.clear();
            scratch.relative_bytes.extend_from_slice(dir.relative.as_bytes());
            if !dir.relative.is_empty() {
                scratch.relative_bytes.push(b'/');
            }
            scratch.relative_bytes.extend_from_slice(name);
            scratch.display.clear();
            path_display::encode_bytes_into(&scratch.relative_bytes, &mut scratch.display);
            let matched = match_name(&scratch.display, &self.query);
            let is_dir = entry_is_dir(&fd, name, entry.file_type());
            if matched.is_none() && !is_dir {
                continue;
            }
            let absolute = dir.absolute.join(OsStr::from_bytes(name));
            let relative = OsString::from_vec(scratch.relative_bytes.clone());
            if let Some(rank) = matched
                && let Some(entry) = stat_entry(&fd, name, absolute.clone(), relative.clone())
            {
                let hit = SearchHit { entry, rank };
                push_hit_locked(&self.hits, &hit);
                if let Some(sink) = &self.sink {
                    sink.push(hit);
                }
            }
            if is_dir {
                children.push(SearchDir { absolute, relative });
            }
        }
        children
    }

    /// Flush the sink, then sort, truncate, and return the best ranked hits.
    ///
    /// A poisoned hit list is recovered rather than reported as no results: the
    /// vector is still a valid best-effort set, and an empty answer would hide
    /// every hit the walk found.
    #[must_use]
    pub fn finish(&self) -> SearchOutcome {
        if let Some(sink) = &self.sink {
            sink.flush();
        }
        let mut hits = self.hits.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        hits.sort_by(compare_hits);
        hits.truncate(SEARCH_RESULT_LIMIT);
        SearchOutcome::Found(std::mem::take(&mut *hits))
    }

    fn record_failure(&self, error: SearchError) {
        if let Ok(mut slot) = self.failure.lock()
            && slot.is_none()
        {
            *slot = Some(error);
        }
    }
}

/// Opens the walk root after the directory check.
///
/// # Errors
///
/// [`SearchError::NotDirectory`] when `root` is not a directory, or
/// [`SearchError::Open`] when the stat or open fails.
pub fn open_root(root: &Path) -> Result<SearchDir, SearchError> {
    let metadata = sys::stat::stat(root).map_err(|source| match source {
        Errno::NOTDIR => SearchError::NotDirectory { path: root.to_owned() },
        source => SearchError::Open { path: root.to_owned(), source },
    })?;
    if !sys::stat::is_dir(&metadata) {
        return Err(SearchError::NotDirectory { path: root.to_owned() });
    }
    let fd = sys::dir::open_dir(root).map_err(|source| SearchError::Open { path: root.to_owned(), source })?;
    drop(fd);
    Ok(SearchDir { absolute: root.to_owned(), relative: OsString::new() })
}

/// Search one real subtree for a non-empty query on one thread.
///
/// The runtime uses the job path instead; this serial wrapper keeps the
/// single-directory contract and the tests independent of the work pool.
///
/// # Errors
///
/// Return [`SearchError`] when the root cannot be opened. A read or child open
/// failure settles as [`SearchOutcome::Failed`].
pub fn search_tree(
    root: &Path,
    query: &str,
    options: SearchOptions,
    cancel: std::sync::Arc<AtomicBool>,
) -> Result<SearchOutcome, SearchError> {
    let session = SearchSession::new(query, options, cancel);
    let mut stack = vec![open_root(root)?];
    let mut scratch = SearchScratch::new();
    while let Some(dir) = stack.pop() {
        if session.is_canceled() {
            return Ok(SearchOutcome::Canceled);
        }
        stack.extend(session.run(&dir, &mut scratch));
        if let Some(error) = session.failure() {
            return Ok(SearchOutcome::Failed(error));
        }
    }
    Ok(session.finish())
}

/// Whether one dirent is a directory, statting only when the kernel left the
/// type unknown (FUSE, NFS, and some overlay filesystems report `DT_UNKNOWN`).
///
/// The stat is no-follow, like the listing's fallback, so a symlink to a
/// directory is never descended.
fn entry_is_dir(dir: &OwnedFd, name: &[u8], reported: FileType) -> bool {
    match reported {
        FileType::Directory => true,
        FileType::Unknown => sys::stat::stat_at(dir, Path::new(OsStr::from_bytes(name)))
            .is_ok_and(|metadata| FileType::from_raw_mode(metadata.st_mode) == FileType::Directory),
        _ => false,
    }
}

fn stat_entry(dir: &OwnedFd, name: &[u8], absolute: PathBuf, relative: OsString) -> Option<Entry> {
    let name_path = Path::new(OsStr::from_bytes(name));
    let stat = sys::stat::stat_at(dir, name_path).ok()?;
    let (kind, access, executable) = match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => (
            EntryKind::Directory,
            EntryAccess::from_probe(sys::stat::writable_at(dir, name_path)),
            stat.st_mode & 0o111 != 0,
        ),
        FileType::RegularFile => (EntryKind::File, EntryAccess::Unknown, stat.st_mode & 0o111 != 0),
        // A link's own lstat mode is 0777, so both the target access and the
        // execute bit must come from the target.
        FileType::Symlink => {
            let (kind, access, executable) = link_kind(dir, name);
            (EntryKind::Symlink(kind), access, executable)
        }
        FileType::Fifo | FileType::Socket | FileType::CharacterDevice | FileType::BlockDevice | FileType::Unknown => {
            (EntryKind::Other, EntryAccess::Unknown, stat.st_mode & 0o111 != 0)
        }
    };
    Some(Entry {
        path: absolute,
        name: relative,
        kind,
        access,
        size: stat_size(&stat),
        modified: sys::stat::modified_time(&stat),
        executable,
    })
}

/// Classify a symlink by its target, as a directory listing does.
fn link_kind(dir: &OwnedFd, name: &[u8]) -> (SymlinkKind, EntryAccess, bool) {
    let name_path = Path::new(OsStr::from_bytes(name));
    match sys::stat::stat_at_following(dir, name_path) {
        Ok(target) => {
            let access = EntryAccess::from_probe(sys::stat::writable_at(dir, name_path));
            (
                crate::fs::listing::symlink_kind_of(FileType::from_raw_mode(target.st_mode)),
                access,
                target.st_mode & 0o111 != 0,
            )
        }
        Err(_) => (SymlinkKind::Missing, EntryAccess::Unknown, false),
    }
}

fn stat_size(stat: &Stat) -> Option<u64> {
    u64::try_from(stat.st_size).ok()
}

/// Keep the best bounded set of hits by inserting in rank order.
fn push_hit(hits: &mut Vec<SearchHit>, hit: SearchHit) {
    let index = hits.partition_point(|candidate| compare_hits(candidate, &hit) == Ordering::Less);
    hits.insert(index, hit);
    if hits.len() > SEARCH_RESULT_LIMIT {
        hits.pop();
    }
}

/// Push one hit into the session's shared vector.
///
/// The hit is cloned only when it can still be part of the best
/// [`SEARCH_RESULT_LIMIT`] set, so a later worse hit costs no clone.
fn push_hit_locked(hits: &Mutex<Vec<SearchHit>>, hit: &SearchHit) {
    let Ok(mut hits) = hits.lock() else {
        return;
    };
    if hits.len() >= SEARCH_RESULT_LIMIT && hits.last().is_some_and(|worst| compare_hits(hit, worst) != Ordering::Less)
    {
        return;
    }
    push_hit(&mut hits, hit.clone());
}

#[cfg(test)]
mod tests {
    use super::{
        BATCH_MIN, EntryKind, Rank, RankClass, SEARCH_RESULT_LIMIT, SearchError, SearchHit, SearchOptions,
        SearchOutcome, SearchScratch, SearchSession, SearchSink, match_name, open_root, search_tree,
    };
    use crate::fs::listing::{Entry, EntryAccess, SymlinkKind};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-search-{}-{id}", std::process::id()));
            fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("the parent directory should be created");
            }
            fs::write(&path, b"x").expect("the file should be written");
            path
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::create_dir_all(&path).expect("the directory should be created");
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn search(root: &Path, query: &str, show_hidden: bool) -> SearchOutcome {
        search_tree(root, query, SearchOptions { show_hidden }, Arc::new(AtomicBool::new(false)))
            .expect("the walk should run")
    }

    fn names(outcome: SearchOutcome) -> Vec<String> {
        match outcome {
            SearchOutcome::Found(hits) => {
                hits.iter().map(|hit| hit.entry.name.to_string_lossy().into_owned()).collect()
            }
            other => panic!("expected hits, got {other:?}"),
        }
    }

    fn hit(name: &str) -> SearchHit {
        SearchHit {
            entry: Entry {
                path: PathBuf::from(name),
                name: std::ffi::OsString::from(name),
                kind: EntryKind::File,
                access: EntryAccess::Unknown,
                size: None,
                modified: None,
                executable: false,
            },
            rank: Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: Vec::new() },
        }
    }

    #[test]
    fn a_prefix_outranks_a_word_start_which_outranks_substring_and_subsequence() {
        let query = "cat";
        let prefix = match_name("cat.txt", query).expect("prefix");
        let word = match_name("a-cat.txt", query).expect("word start");
        let substring = match_name("scatter", query).expect("substring");
        let scattered = match_name("c_a_t.txt", query).expect("subsequence");

        assert_eq!(prefix.class, RankClass::Prefix);
        assert_eq!(word.class, RankClass::WordStart);
        assert_eq!(substring.class, RankClass::Substring);
        assert_eq!(scattered.class, RankClass::Subsequence);
        assert!(prefix.class < word.class);
        assert!(word.class < substring.class);
        assert!(substring.class < scattered.class);
    }

    #[test]
    fn matching_is_ascii_case_insensitive_and_fixed_text() {
        assert_eq!(match_name("Cat.TXT", "cat").map(|rank| rank.class), Some(RankClass::Prefix));
        assert_eq!(
            match_name("a*b", "a*"),
            Some(Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: std::iter::once(0..2).collect() })
        );
        assert!(match_name("dog", "cat").is_none());
        assert!(match_name("cat", "").is_none());
    }

    #[test]
    fn contiguous_ranges_are_one_and_scattered_ranges_merge_adjacent_bytes() {
        let prefix = match_name("catalog", "cat").expect("prefix");
        assert_eq!(prefix.ranges, std::iter::once(0..3).collect::<Vec<_>>());

        let scattered = match_name("ca_t_x", "cat").expect("subsequence");
        assert_eq!(scattered.ranges, vec![0..2, 3..4]);
        assert_eq!(scattered.start, 0);
        assert_eq!(scattered.gaps, 1);
    }

    #[test]
    fn a_word_start_is_checked_after_every_separator() {
        for name in ["a.cat", "a-cat", "a_cat", "a cat"] {
            let rank = match_name(name, "cat").expect("the separator should qualify");
            assert_eq!(rank.class, RankClass::WordStart, "{name}");
            assert_eq!(rank.start, 2);
        }
    }

    #[test]
    fn the_walk_finds_nested_relative_names_and_absolute_paths() {
        let tree = TempTree::new();
        let nested = tree.file("one/two/needle.txt");
        tree.file("other.txt");

        let outcome = search(&tree.root, "needle", false);

        let names = names(outcome.clone());
        assert_eq!(names, vec!["one/two/needle.txt"]);
        let SearchOutcome::Found(hits) = outcome else {
            panic!("expected hits");
        };
        assert_eq!(hits[0].entry.path, nested);
        assert!(hits[0].entry.path.is_absolute());
    }

    #[test]
    fn the_walk_filters_hidden_entries_and_their_directories() {
        let tree = TempTree::new();
        tree.file("needle.txt");
        tree.file(".hidden-needle.txt");
        tree.file(".git/needle.txt");

        assert_eq!(names(search(&tree.root, "needle", false)), vec!["needle.txt"]);
        let mut with_hidden = names(search(&tree.root, "needle", true));
        with_hidden.sort();
        assert_eq!(with_hidden, vec![".git/needle.txt", ".hidden-needle.txt", "needle.txt"]);
    }

    #[test]
    fn the_cap_keeps_the_best_ranks_not_the_first_seen() {
        let tree = TempTree::new();
        for index in 0..SEARCH_RESULT_LIMIT + 20 {
            tree.file(&format!("x{index:03}_needle.txt"));
        }
        tree.file("needle-first.txt");

        let outcome = search(&tree.root, "needle", false);

        let names = names(outcome);
        assert_eq!(names.len(), SEARCH_RESULT_LIMIT);
        assert_eq!(names[0], "needle-first.txt", "the prefix survives the cap");
    }

    #[test]
    fn the_walk_does_not_descend_through_symlinked_directories() {
        let tree = TempTree::new();
        let outside = TempTree::new();
        outside.file("needle.txt");
        std::os::unix::fs::symlink(&outside.root, tree.root.join("linked")).expect("the symlink should be created");

        let names = names(search(&tree.root, "needle", false));

        assert_eq!(names, Vec::<String>::new(), "the outside file needs an explicit descent");
    }

    #[test]
    fn an_unknown_dirent_type_falls_back_to_a_no_follow_stat() {
        use super::entry_is_dir;
        use rustix::fs::FileType;

        let tree = TempTree::new();
        tree.dir("folder");
        tree.file("plain.txt");
        let fd = crate::sys::dir::open_dir(&tree.root).expect("the root opens");

        assert!(entry_is_dir(&fd, b"folder", FileType::Unknown), "a stat recovers a real directory");
        assert!(!entry_is_dir(&fd, b"plain.txt", FileType::Unknown), "a file is not descended");
        assert!(!entry_is_dir(&fd, b"missing", FileType::Unknown), "a vanished name is not descended");
        assert!(entry_is_dir(&fd, b"folder", FileType::Directory));
        assert!(!entry_is_dir(&fd, b"folder", FileType::RegularFile), "a known type is never re-statted");
    }

    #[test]
    fn a_callback_that_reenters_the_sink_does_not_deadlock() {
        use std::sync::{Mutex as StdMutex, Weak};

        let slot: Arc<StdMutex<Option<Weak<SearchSink>>>> = Arc::new(StdMutex::new(None));
        let unlocked = Arc::new(AtomicBool::new(false));
        let once = Arc::new(AtomicBool::new(false));
        let sink = Arc::new(SearchSink::new(Box::new({
            let slot = Arc::clone(&slot);
            let unlocked = Arc::clone(&unlocked);
            let once = Arc::clone(&once);
            move |_hits, _visited| {
                let reentered = slot.lock().ok().and_then(|slot| slot.as_ref().and_then(Weak::upgrade));
                if let Some(sink) = reentered
                    && !once.swap(true, Ordering::Relaxed)
                {
                    unlocked.store(sink.state.try_lock().is_ok(), Ordering::Relaxed);
                    sink.push(hit("from-callback"));
                    sink.flush();
                }
            }
        })));
        *slot.lock().expect("the slot") = Some(Arc::downgrade(&sink));

        for index in 0..BATCH_MIN {
            sink.push(hit(&format!("needle-{index}")));
        }
        sink.flush();

        assert!(unlocked.load(Ordering::Relaxed), "the callback runs without the pending-hits lock");
    }

    #[test]
    fn a_coalescing_batch_waits_the_interval_from_its_first_hit() {
        let batches = Arc::new(std::sync::Mutex::new(0_usize));
        let sink = SearchSink::new(Box::new({
            let batches = Arc::clone(&batches);
            move |_hits, _visited| {
                if let Ok(mut batches) = batches.lock() {
                    *batches += 1;
                }
            }
        }));
        std::thread::sleep(std::time::Duration::from_millis(20));

        sink.push(hit("only"));

        assert_eq!(*batches.lock().expect("the batch count"), 0, "the sink's age does not age a fresh hit");
        sink.flush();
        assert_eq!(*batches.lock().expect("the batch count"), 1);
    }

    #[test]
    fn a_coalescing_batch_emits_when_the_interval_elapses_on_a_later_push() {
        let batches: Arc<std::sync::Mutex<Vec<usize>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = SearchSink::new(Box::new({
            let batches = Arc::clone(&batches);
            move |hits: Vec<SearchHit>, _visited: usize| {
                if let Ok(mut batches) = batches.lock() {
                    batches.push(hits.len());
                }
            }
        }));
        sink.push(hit("first"));
        assert!(batches.lock().expect("the batches").is_empty());
        std::thread::sleep(std::time::Duration::from_millis(20));

        sink.push(hit("second"));

        assert_eq!(*batches.lock().expect("the batches"), vec![2], "the elapsed interval flushes both hits");
    }

    #[test]
    fn a_flush_drains_hits_queued_during_a_callback() {
        let (started, started_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let wait = Arc::new(AtomicBool::new(true));
        let batches: Arc<std::sync::Mutex<Vec<Vec<String>>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::new(SearchSink::held(Box::new({
            let batches = Arc::clone(&batches);
            let wait = Arc::clone(&wait);
            let started = std::sync::Mutex::new(started);
            let release = std::sync::Mutex::new(release_rx);
            move |hits, _visited| {
                let names: Vec<String> = hits.iter().map(|hit| hit.entry.name.to_string_lossy().into_owned()).collect();
                if let Ok(mut batches) = batches.lock() {
                    batches.push(names);
                }
                if wait.swap(false, Ordering::Relaxed) {
                    if let Ok(started) = started.lock() {
                        let _ = started.send(());
                    }
                    if let Ok(release) = release.lock() {
                        let _ = release.recv();
                    }
                }
            }
        })));
        sink.push(hit("first"));
        let flusher = {
            let sink = Arc::clone(&sink);
            std::thread::spawn(move || sink.flush())
        };
        started_rx.recv().expect("the first callback starts");
        sink.push(hit("second"));
        release.send(()).expect("the callback releases");
        flusher.join().expect("the flush finishes");

        let batches = batches.lock().expect("the batches lock");
        assert_eq!(batches.len(), 2, "the hit queued during the callback is flushed too");
        assert_eq!(batches[0], vec!["first".to_owned()]);
        assert_eq!(batches[1], vec!["second".to_owned()]);
    }

    #[test]
    fn a_reentrant_flush_queues_its_hit_for_the_same_delivery() {
        use std::sync::{Mutex as StdMutex, Weak};

        let slot: Arc<StdMutex<Option<Weak<SearchSink>>>> = Arc::new(StdMutex::new(None));
        let once = Arc::new(AtomicBool::new(false));
        let batches: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::new(SearchSink::new(Box::new({
            let slot = Arc::clone(&slot);
            let once = Arc::clone(&once);
            let batches = Arc::clone(&batches);
            move |hits, _visited| {
                if let Ok(mut batches) = batches.lock() {
                    batches.extend(hits.iter().map(|hit| hit.entry.name.to_string_lossy().into_owned()));
                }
                if !once.swap(true, Ordering::Relaxed) {
                    let reentered = slot.lock().ok().and_then(|slot| slot.as_ref().and_then(Weak::upgrade));
                    if let Some(sink) = reentered {
                        sink.push(hit("queued"));
                        sink.flush();
                    }
                }
            }
        })));
        *slot.lock().expect("the slot") = Some(Arc::downgrade(&sink));

        sink.push(hit("first"));
        sink.flush();

        assert_eq!(
            *batches.lock().expect("the batches"),
            vec!["first".to_owned(), "queued".to_owned()],
            "a reentrant flush drains its hit on the same call"
        );
    }

    #[test]
    fn a_poisoned_hit_list_still_settles_its_hits() {
        let session =
            SearchSession::new("needle", SearchOptions { show_hidden: false }, Arc::new(AtomicBool::new(false)));
        super::push_hit_locked(&session.hits, &hit("needle.txt"));
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = session.hits.lock().expect("the hits lock");
            panic!("poison the hit list");
        }));
        assert!(poisoned.is_err());

        match session.finish() {
            SearchOutcome::Found(hits) => assert_eq!(hits.len(), 1, "the hit is recovered, not reported as empty"),
            other => panic!("expected hits, got {other:?}"),
        }
    }

    #[test]
    fn a_symlinked_read_only_directory_keeps_the_target_access() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let target = tree.dir("target");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o555)).expect("the mode should be set");
        std::os::unix::fs::symlink("target", tree.root.join("needle-link")).expect("the symlink should be created");

        let SearchOutcome::Found(hits) = search(&tree.root, "needle", false) else {
            panic!("the link should match");
        };
        let entry = &hits[0].entry;
        let expected =
            if rustix::process::getuid().as_raw() == 0 { EntryAccess::Writable } else { EntryAccess::ReadOnly };

        assert_eq!(entry.kind, EntryKind::Symlink(SymlinkKind::Directory));
        assert_eq!(entry.access, expected, "the link's own 0777 mode must not win");
    }

    #[test]
    fn a_cancel_flag_stops_the_walk() {
        let tree = TempTree::new();
        for index in 0..100 {
            tree.file(&format!("needle-{index}.txt"));
        }
        let cancel = Arc::new(AtomicBool::new(true));

        let outcome = search_tree(&tree.root, "needle", SearchOptions { show_hidden: false }, cancel)
            .expect("the walk should run");

        assert_eq!(outcome, SearchOutcome::Canceled);
    }

    #[test]
    fn an_empty_query_finds_nothing_and_a_missing_root_is_typed() {
        let tree = TempTree::new();
        tree.file("note.txt");
        assert_eq!(names(search(&tree.root, "", false)).len(), 0);

        let missing = tree.root.join("missing");
        let error = search_tree(&missing, "x", SearchOptions { show_hidden: false }, Arc::new(AtomicBool::new(false)))
            .expect_err("the root should fail");
        assert!(matches!(error, SearchError::Open { .. } | SearchError::NotDirectory { .. }));
    }

    #[test]
    fn the_bounded_push_keeps_a_better_late_rank() {
        use super::push_hit;
        let mut hits = Vec::new();
        for index in 0..SEARCH_RESULT_LIMIT {
            push_hit(
                &mut hits,
                SearchHit {
                    entry: Entry {
                        path: PathBuf::from(format!("z{index}")),
                        name: std::ffi::OsString::from(format!("z{index}-needle")),
                        kind: EntryKind::File,
                        access: EntryAccess::Unknown,
                        size: None,
                        modified: None,
                        executable: false,
                    },
                    rank: Rank { class: RankClass::Substring, start: 4, gaps: 0, ranges: Vec::new() },
                },
            );
        }

        push_hit(
            &mut hits,
            SearchHit {
                entry: Entry {
                    path: PathBuf::from("prefix"),
                    name: std::ffi::OsString::from("needle-first"),
                    kind: EntryKind::File,
                    access: EntryAccess::Unknown,
                    size: None,
                    modified: None,
                    executable: false,
                },
                rank: Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: Vec::new() },
            },
        );

        assert_eq!(hits.len(), SEARCH_RESULT_LIMIT);
        let p = SearchHit {
            entry: Entry {
                path: PathBuf::from("p"),
                name: std::ffi::OsString::from("needle-first"),
                kind: EntryKind::File,
                access: EntryAccess::Unknown,
                size: None,
                modified: None,
                executable: false,
            },
            rank: Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: Vec::new() },
        };
        let z = SearchHit {
            entry: Entry {
                path: PathBuf::from("z"),
                name: std::ffi::OsString::from("z0-needle"),
                kind: EntryKind::File,
                access: EntryAccess::Unknown,
                size: None,
                modified: None,
                executable: false,
            },
            rank: Rank { class: RankClass::Substring, start: 4, gaps: 0, ranges: Vec::new() },
        };
        assert_eq!(super::compare_hits(&p, &z), std::cmp::Ordering::Less);
        assert_eq!(hits.first().map(|hit| hit.entry.name.clone()), Some(std::ffi::OsString::from("needle-first")));
        assert_eq!(hits.len(), SEARCH_RESULT_LIMIT, "the bounded push drops the worst hit");
    }

    #[test]
    fn a_walk_emits_every_hit_once_across_several_batches() {
        type BatchLog = Arc<std::sync::Mutex<Vec<(Vec<SearchHit>, usize)>>>;

        let tree = TempTree::new();
        let expected = BATCH_MIN * 2 + 5;
        for index in 0..expected {
            tree.file(&format!("needle-{index:03}.txt"));
        }
        let batches: BatchLog = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::new(SearchSink::new(Box::new({
            let batches = Arc::clone(&batches);
            move |hits, visited| {
                if let Ok(mut batches) = batches.lock() {
                    batches.push((hits, visited));
                }
            }
        })));
        let session = SearchSession::with_sink(
            "needle",
            SearchOptions { show_hidden: false },
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&sink),
        );
        let root = open_root(&tree.root).expect("the root should open");
        let _ = session.run(&root, &mut SearchScratch::new());
        let SearchOutcome::Found(final_hits) = session.finish() else {
            panic!("expected hits");
        };

        let batches = batches.lock().expect("the batches lock");
        assert!(batches.len() > 1, "a full directory arrives in more than one batch");
        let collected: Vec<String> = batches
            .iter()
            .flat_map(|(hits, _)| hits.iter())
            .map(|hit| hit.entry.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(collected.len(), expected, "every hit is batched");
        let mut unique = collected;
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), expected, "no hit is batched twice");
        assert_eq!(final_hits.len(), expected, "the settle keeps every hit");
        assert_eq!(
            batches.last().map(|(_, visited)| *visited),
            Some(sink.visited()),
            "the batch carries the visited count"
        );
    }

    #[test]
    fn a_held_sink_emits_one_batch_at_finish() {
        let tree = TempTree::new();
        let expected = BATCH_MIN + 3;
        for index in 0..expected {
            tree.file(&format!("needle-{index:03}.txt"));
        }
        let batches: Arc<std::sync::Mutex<Vec<Vec<SearchHit>>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::new(SearchSink::held(Box::new({
            let batches = Arc::clone(&batches);
            move |hits, _visited| {
                if let Ok(mut batches) = batches.lock() {
                    batches.push(hits);
                }
            }
        })));
        let session = SearchSession::with_sink(
            "needle",
            SearchOptions { show_hidden: false },
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&sink),
        );
        let root = open_root(&tree.root).expect("the root should open");
        let _ = session.run(&root, &mut SearchScratch::new());
        assert!(batches.lock().expect("the batches lock").is_empty(), "a held sink emits nothing mid-walk");

        let _ = session.finish();

        let batches = batches.lock().expect("the batches lock");
        assert_eq!(batches.len(), 1, "exactly one batch arrives before the settle");
        assert_eq!(batches[0].len(), expected);
    }

    #[test]
    fn hits_put_directories_before_files_at_the_same_rank() {
        let tree = TempTree::new();
        tree.file("needle.txt");
        tree.dir("needle-folder");

        let names = names(search(&tree.root, "needle", false));

        assert_eq!(names, vec!["needle-folder", "needle.txt"]);
    }

    #[test]
    fn one_job_reads_one_directory_and_returns_its_children() {
        let tree = TempTree::new();
        tree.file("needle.txt");
        tree.dir("needle-folder");
        let session =
            SearchSession::new("needle", SearchOptions { show_hidden: false }, Arc::new(AtomicBool::new(false)));

        let root = open_root(&tree.root).expect("the root should open");
        let children = session.run(&root, &mut SearchScratch::new());

        assert_eq!(children.len(), 1, "only the directory is a child job");
        assert_eq!(names(session.finish()), vec!["needle-folder", "needle.txt"]);
    }

    #[test]
    fn a_canceled_job_returns_no_children_and_no_hits() {
        let tree = TempTree::new();
        tree.file("needle.txt");
        tree.dir("needle-folder");
        let cancel = Arc::new(AtomicBool::new(false));
        let session = SearchSession::new("needle", SearchOptions { show_hidden: false }, Arc::clone(&cancel));
        let root = open_root(&tree.root).expect("the root should open");
        cancel.store(true, Ordering::Relaxed);

        assert!(session.is_canceled());
        assert!(session.run(&root, &mut SearchScratch::new()).is_empty());
        assert_eq!(names(session.finish()), Vec::<String>::new());
    }

    #[test]
    fn opening_a_root_types_a_regular_file_and_a_missing_path() {
        let tree = TempTree::new();
        let file = tree.file("plain.txt");

        assert!(matches!(open_root(&file), Err(SearchError::NotDirectory { .. })));
        assert!(matches!(open_root(&tree.root.join("missing")), Err(SearchError::Open { .. })));
    }

    #[test]
    fn a_child_is_opened_when_its_job_runs_and_a_failure_is_recorded() {
        let tree = TempTree::new();
        let child = tree.dir("child");
        let session =
            SearchSession::new("needle", SearchOptions { show_hidden: false }, Arc::new(AtomicBool::new(false)));
        let root = open_root(&tree.root).expect("the root should open");

        let mut scratch = SearchScratch::new();
        let mut children = session.run(&root, &mut scratch);
        assert_eq!(children.len(), 1, "a directory is queued without holding its descriptor");
        fs::remove_dir(&child).expect("the child is removed before its job runs");
        let child = children.pop().expect("one child");
        assert!(session.run(&child, &mut scratch).is_empty());
        assert!(
            matches!(session.failure(), Some(SearchError::Open { .. })),
            "an open failure is surfaced, not silently dropped"
        );
    }

    #[test]
    fn a_panicking_emit_callback_releases_the_emit_claim() {
        let sink = SearchSink::held(Box::new(|_hits, _visited| panic!("the callback explodes")));
        sink.push(hit("a"));

        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink.flush()));

        assert!(caught.is_err());
        let state = sink.state.lock().expect("the state lock is not poisoned");
        assert!(state.emitting.is_none(), "the claim is released on unwind");
    }

    #[test]
    fn a_hit_reports_the_executable_bit_from_its_mode() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let script = tree.file("needle.sh");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("the mode should be set");
        tree.file("needle.txt");

        let SearchOutcome::Found(hits) = search(&tree.root, "needle", false) else {
            panic!("expected hits");
        };
        let executable = |name: &str| {
            hits.iter().find(|hit| hit.entry.name.to_string_lossy() == name).map(|hit| hit.entry.executable)
        };
        assert_eq!(executable("needle.sh"), Some(true));
        assert_eq!(executable("needle.txt"), Some(false));
    }

    #[test]
    fn a_link_hit_reports_the_targets_executable_bit() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let script = tree.file("needle-target.sh");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("the mode should be set");
        let plain = tree.file("needle-plain.txt");
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).expect("the mode should be set");
        std::os::unix::fs::symlink("needle-target.sh", tree.root.join("needle-link.sh")).expect("the link creates");
        std::os::unix::fs::symlink("needle-plain.txt", tree.root.join("needle-link.txt")).expect("the link creates");

        let SearchOutcome::Found(hits) = search(&tree.root, "needle-link", false) else {
            panic!("expected link hits");
        };
        let executable = |name: &str| {
            hits.iter().find(|hit| hit.entry.name.to_string_lossy() == name).map(|hit| hit.entry.executable)
        };
        assert_eq!(executable("needle-link.sh"), Some(true));
        assert_eq!(executable("needle-link.txt"), Some(false), "the link's own 0777 mode must not win");
    }
}
