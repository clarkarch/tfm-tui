//! One-directory filesystem listing with typed errors.
//!
//! The listing reads a single directory and never recurses. It keeps raw byte
//! names so non-UTF-8 paths survive a round trip through the browser.
//!
//! ## Two passes
//!
//! [`scan_names`] reads names and dirent kinds only. A regular file needs no
//! stat; only a symlink's target kind is resolved, because sorting and opening
//! need it. [`scan_streamed`] reads the same names page by page and leaves every
//! symlink unresolved, because the entry stat pass classifies it. Size and
//! modification time stay `None`. [`read_directory`] composes the names pass
//! with a stat loop for callers that need the full metadata.
//!
//! ## Events
//!
//! - `scan_names` reads one batch of names and appends entries.
//! - `scan_streamed` reads one directory page by page, calling its callback per
//!   page and exactly once at the end.
//! - A cancel check runs between entries, between pages, and before the symlink
//!   phase.
//! - `stat_entries` stats a caller-chosen name list over one open directory.
//!
//! ## Invariants
//!
//! - A names scan never stats a regular file.
//! - A names scan leaves `size`, `modified`, and `access` unset or `Unknown`.
//! - A symlink is emitted unresolved and is classified only by the stat pass.
//! - The final emit runs exactly once, also on cancel and on a read error.
//! - A superseded scan skips its symlink phase and returns the names it has.
//! - A failed stat on one entry leaves that entry's size and time unset, and
//!   its access `Unknown` unless the probe reads as an access denial.
//! - Access comes from an effective `accessat` probe, never a mode bit.
//! - A symlink's access comes from its target, never its own `0777` lstat mode.

use rustix::fd::OwnedFd;
use rustix::fs::{FileType, Stat};
use rustix::io::Errno;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::sys::{dir, stat};

/// One entry in a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The full path of the entry.
    pub path: PathBuf,
    /// The raw name of the entry.
    pub name: OsString,
    /// The classified kind of the entry.
    pub kind: EntryKind,
    /// The access the entry's target grants, once known.
    pub access: EntryAccess,
    /// Whether the entry's target has any execute bit, from the stat pass.
    pub executable: bool,
    /// The size in bytes, when the stat succeeded.
    pub size: Option<u64>,
    /// The modification time, when the stat succeeded.
    pub modified: Option<SystemTime>,
}

/// The kind of a listed entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A directory.
    Directory,
    /// A regular file.
    File,
    /// A symbolic link and its classified target.
    Symlink(SymlinkKind),
    /// Any other filesystem object.
    Other,
}

impl EntryKind {
    /// The folder-first sort rank shared by every ordering.
    ///
    /// A directory and a link to one rank together, as do a file and any
    /// other link, so one definition feeds the listing sort, the filter rank,
    /// and the recursive hit rank.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Directory | Self::Symlink(SymlinkKind::Directory) => 0,
            Self::File | Self::Symlink(_) => 1,
            Self::Other => 2,
        }
    }
}

/// The write access observed for an entry's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryAccess {
    /// Not observed yet: before the stat pass or after a failed stat.
    Unknown,
    /// The effective user may write and enter the target.
    Writable,
    /// The effective user may not write or enter the target.
    ReadOnly,
}

impl EntryAccess {
    /// Classify one effective writability probe.
    ///
    /// A probe error is `Unknown`, except an access denial, which the probe
    /// already turns into `Ok(false)`.
    #[must_use]
    pub fn from_probe(result: Result<bool, Errno>) -> Self {
        match result {
            Ok(true) => Self::Writable,
            Ok(false) => Self::ReadOnly,
            Err(_) => Self::Unknown,
        }
    }
}

/// The target of a symbolic link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymlinkKind {
    /// The link points at a directory.
    Directory,
    /// The link points at a regular file.
    File,
    /// The link target does not exist.
    Missing,
    /// The link points at another kind of object.
    Other,
}

impl Entry {
    /// Whether the final name component starts with a dot.
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.name.as_bytes().split(|byte| *byte == b'/').next_back().and_then(<[u8]>::first) == Some(&b'.')
    }

    /// Whether the entry is a directory or a link to one.
    #[must_use]
    pub const fn is_directory(&self) -> bool {
        matches!(self.kind, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory))
    }

    /// Whether this is a dot-prefixed directory, the muted folder case.
    #[must_use]
    pub fn is_hidden_folder(&self) -> bool {
        self.is_hidden() && self.is_directory()
    }
}

/// A failure to open or iterate a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListingError {
    /// The directory could not be opened.
    Open {
        /// The directory that failed to open.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// The directory iterator failed.
    Read {
        /// The directory being read.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// The archive could not be listed.
    Archive {
        /// The archive file.
        path: PathBuf,
        /// The typed archive failure.
        kind: crate::fs::archive::ArchiveErrorKind,
    },
}

impl fmt::Display for ListingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => write!(formatter, "cannot open {}: {source}", path.display()),
            Self::Read { path, source } => write!(formatter, "cannot read {}: {source}", path.display()),
            Self::Archive { path, kind } => write!(formatter, "{}: {}", path.display(), kind.message()),
        }
    }
}

impl Error for ListingError {}

/// The buffer size used by production listings.
const BUFFER_SIZE: usize = 32 * 1024;

/// Entries in the first streamed page and the starting cap for later pages.
///
/// The first page stays this small so first paint never waits on a large read.
const PAGE: usize = 64;

/// Largest page cap the adaptive stream may grow to.
///
/// The cap bounds one emitted page's memory, the stats pass that runs before a
/// stats page emits, and the sorted slice the browser rebuilds per merge.
/// `4096` is large enough that a fast scan of tens of thousands of names uses
/// only a handful of pages instead of one browser merge per 64 entries, while
/// staying small enough that one page's stat work cannot hold a cancellation
/// check for long.
const MAX_PAGE: usize = 4096;

/// Longest a streamed page waits before it is emitted.
const PAGE_INTERVAL: Duration = Duration::from_millis(16);

/// Drain entries already parsed into the stream before a failed `getdents`.
///
/// `DirectoryStream` keeps the entries it parsed before the error in its own
/// pending queue. Calling `next_page` again drains that queue without reading
/// past it; a second call covers the case where the first error also filled
/// the queue before returning. `usize::MAX` is safe because the stream reserves
/// only the pending length.
fn recover_pending_entries(stream: &mut dir::DirectoryStream) -> Vec<dir::DirEntryName> {
    let mut recovered = Vec::new();
    let mut probe = Vec::new();
    if stream.next_page(usize::MAX, &mut probe).is_ok() {
        recovered.extend(probe);
        return recovered;
    }
    let _ = stream.next_page(usize::MAX, &mut recovered);
    recovered
}

/// Compute the cap for the page emitted after a page of `emitted_len` entries.
///
/// The cap doubles after a page that reached the current cap and saturates at
/// `MAX_PAGE`. A page emitted early by the `PAGE_INTERVAL` timer is not evidence
/// of a fast scan, so a short page leaves the cap unchanged. A slow or stalled
/// directory therefore keeps requesting small pages, which keeps the popped
/// batch, the pre-emit stat pass, and the gap between cancellation checks
/// small. A fast local scan fills every page, so its caps run
/// `64, 128, 256, ...` up to `MAX_PAGE`, replacing hundreds of fixed-size
/// browser merges with a few large ones.
fn next_page_cap(cap: usize, emitted_len: usize) -> usize {
    if emitted_len >= cap { cap.saturating_mul(2).min(MAX_PAGE) } else { cap }
}

/// One metadata patch for a listed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatUpdate {
    /// The entry path.
    pub path: PathBuf,
    /// The access observed for the entry's target.
    pub access: EntryAccess,
    /// Whether the entry's target has any execute bit.
    pub executable: bool,
    /// The size in bytes, when the stat succeeded.
    pub size: Option<u64>,
    /// The modification time, when the stat succeeded.
    pub modified: Option<SystemTime>,
    /// The target kind of a symbolic link, once resolved. `None` for every
    /// other entry kind.
    pub kind: Option<EntryKind>,
}

/// Read the names of one directory without stat'ing regular files.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened or its iterator
/// fails.
pub fn scan_names(path: &Path) -> Result<Vec<Entry>, ListingError> {
    scan_names_with_cancel(path, &AtomicBool::new(false))
}

/// Read the names of one directory and stop between batches when `cancel` is
/// set. A superseded scan skips its symlink phase.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened or its iterator
/// fails before the cancel check.
pub fn scan_names_with_cancel(path: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>, ListingError> {
    let directory = dir::open_dir(path).map_err(|source| ListingError::Open { path: path.to_owned(), source })?;
    let (mut entries, symlinks) = read_name_entries(&directory, path, BUFFER_SIZE, Some(cancel))?;
    if !cancel.load(Ordering::Relaxed) {
        resolve_symlinks(&directory, &mut entries, &symlinks, cancel);
    }
    Ok(entries)
}

/// Read one directory page by page, calling `emit` per page and exactly once at
/// the end, then stop.
///
/// A page is `(entries, done)`. The first page holds at most `PAGE` entries.
/// Afterwards the cap grows geometrically through `next_page_cap` up to
/// `MAX_PAGE` whenever a page fills its cap; a timer-driven early page keeps
/// the current cap. A page is emitted when it reaches the current cap or when
/// `PAGE_INTERVAL` elapsed since the previous emit, whichever comes first;
/// every call but the last has `done == false`. A cancelled scan emits what it
/// has with `done == true` and returns `Ok(())`.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened, or when its
/// iterator fails before the cancel check. Entries read before a failure are
/// emitted with `done == true` before the error is returned.
pub fn scan_streamed(
    path: &Path,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Vec<Entry>, bool),
) -> Result<(), ListingError> {
    let directory = dir::open_dir(path).map_err(|source| ListingError::Open { path: path.to_owned(), source })?;
    let stream_fd = directory.try_clone().map_err(|error| ListingError::Open {
        path: path.to_owned(),
        source: Errno::from_io_error(&error).unwrap_or(Errno::IO),
    })?;
    let mut stream = dir::DirectoryStream::from_fd(stream_fd);
    let mut batch = Vec::<dir::DirEntryName>::new();
    let mut page = Vec::<Entry>::new();
    let mut last_emit = Instant::now();
    let mut cap = PAGE;

    loop {
        if cancel.load(Ordering::Relaxed) {
            emit(std::mem::take(&mut page), true);
            return Ok(());
        }
        batch.clear();
        let exhausted = match stream.next_page(cap, &mut batch) {
            Ok(exhausted) => exhausted,
            Err(source) => {
                let pending = recover_pending_entries(&mut stream);
                page.extend(pending.into_iter().map(|entry| build_name_entry(&directory, path, entry)));
                emit(std::mem::take(&mut page), true);
                return Err(ListingError::Read { path: path.to_owned(), source });
            }
        };
        for entry in batch.drain(..) {
            if cancel.load(Ordering::Relaxed) {
                emit(std::mem::take(&mut page), true);
                return Ok(());
            }
            page.push(build_name_entry(&directory, path, entry));
            if page.len() >= cap || last_emit.elapsed() >= PAGE_INTERVAL {
                last_emit = Instant::now();
                let emitted_len = page.len();
                emit(std::mem::take(&mut page), false);
                cap = next_page_cap(cap, emitted_len);
            }
        }
        if exhausted {
            break;
        }
    }
    emit(page, true);
    Ok(())
}

/// Read one directory page by page and stat each page before emitting it.
///
/// This is the size and modified sort path: every page is complete when it
/// arrives, so the caller paints ordered rows without a second pass. A symlink
/// is classified by the same page's stat, never by a separate phase.
///
/// # Errors
///
/// The same contract as [`scan_streamed`].
pub fn scan_streamed_with_stats(
    path: &Path,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Vec<Entry>, bool),
) -> Result<(), ListingError> {
    let directory = dir::open_dir(path).map_err(|source| ListingError::Open { path: path.to_owned(), source })?;
    let mut stream = dir::DirectoryStream::from_fd(directory.try_clone().map_err(|error| ListingError::Open {
        path: path.to_owned(),
        source: Errno::from_io_error(&error).unwrap_or(Errno::IO),
    })?);
    let mut batch = Vec::<dir::DirEntryName>::new();
    let mut page = Vec::<Entry>::new();
    let mut last_emit = Instant::now();
    let mut cap = PAGE;
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        batch.clear();
        let exhausted = match stream.next_page(cap, &mut batch) {
            Ok(exhausted) => exhausted,
            Err(source) => {
                let pending = recover_pending_entries(&mut stream);
                page.extend(pending.into_iter().map(|entry| build_name_entry(&directory, path, entry)));
                stat_names(&directory, &mut page);
                emit(std::mem::take(&mut page), true);
                return Err(ListingError::Read { path: path.to_owned(), source });
            }
        };
        for entry in batch.drain(..) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            page.push(build_name_entry(&directory, path, entry));
            if page.len() >= cap || last_emit.elapsed() >= PAGE_INTERVAL {
                last_emit = Instant::now();
                stat_names(&directory, &mut page);
                let emitted_len = page.len();
                emit(std::mem::take(&mut page), false);
                cap = next_page_cap(cap, emitted_len);
            }
        }
        if exhausted {
            break;
        }
    }
    stat_names(&directory, &mut page);
    emit(page, true);
    Ok(())
}

/// Read the entries of one directory with size and modification time.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened or its iterator
/// fails. A failed stat on one entry leaves that entry's size and time unset.
pub fn read_directory(path: &Path) -> Result<Vec<Entry>, ListingError> {
    read_directory_with_buffer(path, BUFFER_SIZE)
}

/// Read one directory with metadata for every entry, for a size or modified
/// sort, over the same opened handle.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened or its iterator
/// fails before the cancel check.
pub fn scan_names_with_stats_cancel(path: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>, ListingError> {
    let directory = dir::open_dir(path).map_err(|source| ListingError::Open { path: path.to_owned(), source })?;
    let (mut entries, _symlinks) = read_name_entries(&directory, path, BUFFER_SIZE, Some(cancel))?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(entries);
    }
    stat_names(&directory, &mut entries);
    Ok(entries)
}

fn read_directory_with_buffer(path: &Path, initial_capacity: usize) -> Result<Vec<Entry>, ListingError> {
    let directory = dir::open_dir(path).map_err(|source| ListingError::Open { path: path.to_owned(), source })?;
    let (mut entries, _symlinks) = read_name_entries(&directory, path, initial_capacity, None)?;
    stat_names(&directory, &mut entries);
    Ok(entries)
}

/// Patch size, time, access, and any symlink target kind into `entries`.
///
/// Every entry is patched in place, in listing order, so the pass allocates no
/// name list, no path-keyed index, and no `PathBuf` per entry.
fn stat_names(directory: &OwnedFd, entries: &mut [Entry]) {
    for entry in entries {
        let patch = stat_one(directory, Path::new(&entry.name));
        apply_patch(entry, patch);
    }
}

/// Read every name batch, collecting names-only entries and symlink indices.
fn read_name_entries(
    directory: &OwnedFd,
    path: &Path,
    initial_capacity: usize,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<Entry>, Vec<usize>), ListingError> {
    let mut buffer = Vec::<u8>::with_capacity(initial_capacity);
    let mut batch = Vec::<dir::DirEntryName>::new();
    let mut entries = Vec::new();
    let mut symlinks = Vec::new();

    loop {
        match dir::read_names(directory, &mut buffer, &mut batch) {
            Ok(()) => {
                collect_names(directory, path, &mut batch, &mut entries, &mut symlinks);
                break;
            }
            Err(Errno::INVAL) => {
                collect_names(directory, path, &mut batch, &mut entries, &mut symlinks);
                batch.clear();
                if canceled(cancel) {
                    break;
                }
                let next = buffer.capacity().saturating_mul(2).max(initial_capacity.saturating_mul(2));
                buffer.reserve(next);
            }
            Err(source) => return Err(ListingError::Read { path: path.to_owned(), source }),
        }
        if canceled(cancel) {
            break;
        }
    }

    Ok((entries, symlinks))
}

fn canceled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed))
}

/// Turn one names batch into entries. A symlink starts unresolved.
fn collect_names(
    directory: &OwnedFd,
    path: &Path,
    batch: &mut Vec<dir::DirEntryName>,
    entries: &mut Vec<Entry>,
    symlinks: &mut Vec<usize>,
) {
    for entry in batch.drain(..) {
        let index = entries.len();
        let entry = build_name_entry(directory, path, entry);
        if matches!(entry.kind, EntryKind::Symlink(_)) {
            symlinks.push(index);
        }
        entries.push(entry);
    }
}

/// Build one names-only entry. Only an unknown dirent type needs a stat, and
/// that stat is the sole classification source for it.
fn build_name_entry(directory: &OwnedFd, path: &Path, entry: dir::DirEntryName) -> Entry {
    let reported = entry.file_type();
    let name = entry.into_os_string();
    let name_path = Path::new(&name);
    let file_type = if reported == FileType::Unknown {
        stat::stat_at(directory, name_path)
            .map_or(FileType::Unknown, |metadata| FileType::from_raw_mode(metadata.st_mode))
    } else {
        reported
    };
    let kind = match file_type {
        FileType::Directory => EntryKind::Directory,
        FileType::RegularFile => EntryKind::File,
        FileType::Symlink => EntryKind::Symlink(SymlinkKind::Other),
        FileType::Fifo | FileType::Socket | FileType::CharacterDevice | FileType::BlockDevice | FileType::Unknown => {
            EntryKind::Other
        }
    };
    Entry {
        path: path.join(name_path),
        name,
        kind,
        access: EntryAccess::Unknown,
        executable: false,
        size: None,
        modified: None,
    }
}

/// Resolve each collected symlink against the open directory.
fn resolve_symlinks(directory: &OwnedFd, entries: &mut [Entry], symlinks: &[usize], cancel: &AtomicBool) {
    for index in symlinks {
        let Some(entry) = entries.get_mut(*index) else { continue };
        let name_path = Path::new(entry.name.as_os_str());
        let (kind, access) = symlink_kind(directory, name_path);
        entry.kind = EntryKind::Symlink(kind);
        entry.access = access;
        if cancel.load(Ordering::Relaxed) {
            return;
        }
    }
}

/// The metadata one stat observed for an entry.
#[derive(Debug, Clone, Copy)]
struct StatPatch {
    access: EntryAccess,
    executable: bool,
    size: Option<u64>,
    modified: Option<SystemTime>,
    kind: Option<EntryKind>,
}

/// Whether one stat's mode has any execute bit.
fn has_execute_bit(metadata: &Stat) -> bool {
    metadata.st_mode & 0o111 != 0
}

/// Stat one bare name over an open directory.
fn stat_one(directory: &OwnedFd, name: &Path) -> StatPatch {
    match stat::stat_at(directory, name) {
        Ok(metadata) => {
            let file_type = FileType::from_raw_mode(metadata.st_mode);
            // A link's own lstat mode is 0777, so both the target kind and the
            // execute bit must come from following it.
            let (kind, executable) = if file_type == FileType::Symlink {
                match stat::stat_at_following(directory, name) {
                    Ok(target) => (
                        Some(EntryKind::Symlink(symlink_kind_of(FileType::from_raw_mode(target.st_mode)))),
                        has_execute_bit(&target),
                    ),
                    Err(_) => (Some(EntryKind::Symlink(SymlinkKind::Missing)), false),
                }
            } else {
                (None, has_execute_bit(&metadata))
            };
            let access = match file_type {
                FileType::Directory | FileType::Symlink => EntryAccess::from_probe(stat::writable_at(directory, name)),
                _ => EntryAccess::Unknown,
            };
            StatPatch { access, executable, size: size_of(&metadata), modified: stat::modified_time(&metadata), kind }
        }
        Err(_) => StatPatch {
            access: EntryAccess::from_probe(stat::writable_at(directory, name)),
            executable: false,
            size: None,
            modified: None,
            kind: None,
        },
    }
}

/// Write one observed patch into an entry.
fn apply_patch(entry: &mut Entry, patch: StatPatch) {
    entry.size = patch.size;
    entry.modified = patch.modified;
    entry.executable = patch.executable;
    // The probe follows a link, so this pass and the symlink phase write the
    // same target answer.
    entry.access = patch.access;
    if let Some(kind) = patch.kind {
        entry.kind = kind;
    }
}

/// Stat `names` over one open directory and return one patch per bare name.
///
/// A failed stat yields a patch with both fields unset, so the caller can mark
/// that path failed instead of retrying it.
#[must_use]
pub fn stat_entries(directory: &OwnedFd, names: &[OsString]) -> Vec<StatUpdate> {
    names
        .iter()
        .map(|name| {
            let patch = stat_one(directory, Path::new(name));
            StatUpdate {
                path: PathBuf::from(name),
                access: patch.access,
                executable: patch.executable,
                size: patch.size,
                modified: patch.modified,
                kind: patch.kind,
            }
        })
        .collect()
}

/// Open `dir` once and stat `names` over that handle, returning full paths.
#[must_use]
pub fn stat_paths(dir: &Path, names: &[OsString]) -> Vec<StatUpdate> {
    let updates = match dir::open_dir(dir) {
        Ok(directory) => stat_entries(&directory, names),
        Err(_) => names
            .iter()
            .map(|name| StatUpdate {
                path: PathBuf::from(name),
                access: EntryAccess::Unknown,
                executable: false,
                size: None,
                modified: None,
                kind: None,
            })
            .collect(),
    };
    updates.into_iter().map(|update| StatUpdate { path: dir.join(update.path), ..update }).collect()
}

/// Classify the target of a link from the type a following stat reported.
#[must_use]
pub(crate) fn symlink_kind_of(file_type: FileType) -> SymlinkKind {
    match file_type {
        FileType::Directory => SymlinkKind::Directory,
        FileType::RegularFile => SymlinkKind::File,
        _ => SymlinkKind::Other,
    }
}

/// The target kind of a symbolic link, resolved over the open directory.
fn symlink_target(directory: &OwnedFd, name: &Path) -> SymlinkKind {
    match stat::stat_at_following(directory, name) {
        Ok(metadata) => symlink_kind_of(FileType::from_raw_mode(metadata.st_mode)),
        Err(_) => SymlinkKind::Missing,
    }
}

fn symlink_kind(directory: &OwnedFd, name: &Path) -> (SymlinkKind, EntryAccess) {
    let kind = symlink_target(directory, name);
    if kind == SymlinkKind::Missing {
        return (kind, EntryAccess::Unknown);
    }
    (kind, EntryAccess::from_probe(stat::writable_at(directory, name)))
}

fn symlink_kind_at_path(path: &Path) -> (SymlinkKind, EntryAccess, bool) {
    match stat::stat(path) {
        Ok(metadata) => {
            let access = EntryAccess::from_probe(stat::writable(path));
            (symlink_kind_of(FileType::from_raw_mode(metadata.st_mode)), access, has_execute_bit(&metadata))
        }
        Err(_) => (SymlinkKind::Missing, EntryAccess::Unknown, false),
    }
}

fn size_of(metadata: &Stat) -> Option<u64> {
    u64::try_from(metadata.st_size).ok()
}

/// Build one entry for a virtual place (Recent, Starred) from its path.
///
/// Vanished files yield `None` so the listing drops them. An explicit
/// modification time (the XBEL `modified` attribute) wins over the
/// filesystem mtime; size and link semantics stay the link's own.
#[must_use]
pub fn virtual_entry(path: &Path, modified: Option<SystemTime>) -> Option<Entry> {
    let metadata = stat::lstat(path).ok()?;
    let file_type = FileType::from_raw_mode(metadata.st_mode);
    let (kind, access, executable) = match file_type {
        FileType::Directory => {
            (EntryKind::Directory, EntryAccess::from_probe(stat::writable(path)), has_execute_bit(&metadata))
        }
        FileType::RegularFile => (EntryKind::File, EntryAccess::Unknown, has_execute_bit(&metadata)),
        FileType::Symlink => {
            let (kind, access, executable) = symlink_kind_at_path(path);
            (EntryKind::Symlink(kind), access, executable)
        }
        FileType::Fifo | FileType::Socket | FileType::CharacterDevice | FileType::BlockDevice | FileType::Unknown => {
            (EntryKind::Other, EntryAccess::Unknown, has_execute_bit(&metadata))
        }
    };
    let name = path.file_name().map_or_else(|| path.as_os_str().to_owned(), OsStr::to_owned);
    Some(Entry {
        path: path.to_owned(),
        name,
        kind,
        access,
        size: size_of(&metadata),
        modified: modified.or_else(|| stat::modified_time(&metadata)),
        executable,
    })
}

#[cfg(test)]
mod tests {
    use super::{Entry, EntryAccess, EntryKind, ListingError, SymlinkKind, read_directory, read_directory_with_buffer};
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "tfm-listing-{}-{id}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_nanos())
            ));
            fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn names(entries: &[Entry]) -> Vec<OsString> {
        entries.iter().map(|entry| entry.name.clone()).collect()
    }

    fn listed<'a>(entries: &'a [Entry], name: &str) -> &'a Entry {
        entries.iter().find(|entry| entry.name.to_str() == Some(name)).expect("the entry should be listed")
    }

    #[test]
    fn a_virtual_entry_reports_the_executable_bit() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let path = tree.path("script");
        fs::write(&path, b"x").expect("the file should be written");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("the mode should be set");

        let entry = super::virtual_entry(&path, None).expect("the entry builds");

        assert!(entry.executable, "the mode bit is reported");
    }

    #[test]
    fn lists_files_and_directories() {
        let tree = TempTree::new();
        fs::write(tree.path("note.txt"), b"hello").expect("the file should be written");
        fs::create_dir(tree.path("folder")).expect("the directory should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert_eq!(names(&entries).len(), 2);
        for entry in &entries {
            match entry.name.to_str() {
                Some("note.txt") => assert_eq!(entry.kind, EntryKind::File),
                Some("folder") => assert_eq!(entry.kind, EntryKind::Directory),
                other => panic!("unexpected entry {other:?}"),
            }
        }
    }

    #[test]
    fn keeps_hidden_entries() {
        let tree = TempTree::new();
        fs::write(tree.path(".hidden"), b"x").expect("the hidden file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert!(names(&entries).contains(&OsString::from(".hidden")));
    }

    #[test]
    fn hidden_folders_need_a_dot_name_and_a_directory_kind() {
        let tree = TempTree::new();
        fs::create_dir(tree.path(".config")).expect("the hidden directory should be created");
        fs::write(tree.path(".bashrc"), b"x").expect("the hidden file should be written");
        fs::create_dir(tree.path("src")).expect("the directory should be created");
        fs::create_dir(tree.path("target")).expect("the directory should be created");
        std::os::unix::fs::symlink("target", tree.path(".linked")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");

        for entry in &entries {
            match entry.name.to_str() {
                Some(".config" | ".linked") => assert!(entry.is_hidden_folder()),
                Some(".bashrc" | "src" | "target") => assert!(!entry.is_hidden_folder()),
                other => panic!("unexpected entry {other:?}"),
            }
        }
    }

    #[test]
    fn classifies_symlink_targets() {
        let tree = TempTree::new();
        fs::write(tree.path("file"), b"x").expect("the file should be written");
        fs::create_dir(tree.path("dir")).expect("the directory should be created");
        std::os::unix::fs::symlink("file", tree.path("to-file")).expect("the symlink should be created");
        std::os::unix::fs::symlink("dir", tree.path("to-dir")).expect("the symlink should be created");
        std::os::unix::fs::symlink("missing", tree.path("broken")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let kinds: Vec<_> = entries.iter().map(|entry| (entry.name.clone(), entry.kind)).collect();

        assert!(kinds.contains(&(OsString::from("to-file"), EntryKind::Symlink(SymlinkKind::File))));
        assert!(kinds.contains(&(OsString::from("to-dir"), EntryKind::Symlink(SymlinkKind::Directory))));
        assert!(kinds.contains(&(OsString::from("broken"), EntryKind::Symlink(SymlinkKind::Missing))));
    }

    #[test]
    fn keeps_non_utf8_names() {
        let tree = TempTree::new();
        let name = OsString::from_vec(vec![b'b', 0xff, b'y', b't', b'e']);
        fs::write(tree.root.join(&name), b"x").expect("the file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert!(entries.iter().any(|entry| entry.name == name));
    }

    #[test]
    fn a_non_utf8_name_is_stat_ed_by_its_raw_bytes() {
        let tree = TempTree::new();
        let name = OsString::from_vec(vec![b'b', 0xff, b'y', b't', b'e']);
        fs::write(tree.root.join(&name), b"hello").expect("the file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let entry = entries.iter().find(|entry| entry.name == name).expect("the raw name is kept");

        assert_eq!(entry.size, Some(5), "the stat resolves the raw name, not a lossy one");
    }

    #[test]
    fn a_dangling_symlink_keeps_its_entry() {
        let tree = TempTree::new();
        std::os::unix::fs::symlink("nope", tree.path("broken")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::Symlink(SymlinkKind::Missing));
    }

    #[test]
    fn a_file_link_and_a_dangling_link_keep_their_target_kind() {
        let tree = TempTree::new();
        fs::write(tree.path("target"), b"x").expect("the target should be written");
        std::os::unix::fs::symlink("target", tree.path("to-file")).expect("the symlink should be created");
        std::os::unix::fs::symlink("vanished", tree.path("dangling")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let kind = |name: &str| entries.iter().find(|entry| entry.name.to_str() == Some(name)).map(|entry| entry.kind);

        assert_eq!(kind("to-file"), Some(EntryKind::Symlink(SymlinkKind::File)));
        assert_eq!(kind("dangling"), Some(EntryKind::Symlink(SymlinkKind::Missing)));
    }

    #[test]
    fn an_entry_gone_before_the_stat_keeps_no_size_or_time() {
        let tree = TempTree::new();
        fs::write(tree.path("gone"), b"x").expect("the file should be written");
        let mut entries = super::scan_names(&tree.root).expect("the directory should list");
        fs::remove_file(tree.path("gone")).expect("the entry should be removed before the stat");
        let directory = crate::sys::dir::open_dir(&tree.root).expect("the directory should open");

        super::stat_names(&directory, &mut entries);
        let entry =
            entries.iter().find(|entry| entry.name.to_str() == Some("gone")).expect("the removed entry is kept");

        assert_eq!(entry.size, None);
        assert_eq!(entry.modified, None);
    }

    #[test]
    fn a_names_scan_starts_every_entry_unknown() {
        let tree = TempTree::new();
        fs::create_dir(tree.path("folder")).expect("the directory should be created");

        let entries = super::scan_names(&tree.root).expect("the directory should list");

        assert!(entries.iter().all(|entry| entry.access == EntryAccess::Unknown));
    }

    #[test]
    fn a_stat_pass_carries_the_execute_bit() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let program = tree.path("program");
        let plain = tree.path("plain");
        fs::write(&program, b"x").expect("the program should be written");
        fs::write(&plain, b"x").expect("the plain file should be written");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("the mode should be set");
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).expect("the mode should be set");
        let mut entries = super::scan_names(&tree.root).expect("the directory should list");
        let directory = crate::sys::dir::open_dir(&tree.root).expect("the directory should open");

        super::stat_names(&directory, &mut entries);
        let executable = |name: &str| {
            entries.iter().find(|entry| entry.name.to_str() == Some(name)).expect("the entry is kept").executable
        };

        assert!(executable("program"));
        assert!(!executable("plain"));
    }

    #[test]
    fn a_symlink_executable_bit_comes_from_its_target() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let program = tree.path("program");
        let plain = tree.path("plain");
        fs::write(&program, b"x").expect("the program should be written");
        fs::write(&plain, b"x").expect("the plain file should be written");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("the program mode");
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).expect("the plain mode");
        std::os::unix::fs::symlink("program", tree.path("link-program")).expect("the executable link");
        std::os::unix::fs::symlink("plain", tree.path("link-plain")).expect("the plain link");
        std::os::unix::fs::symlink("missing", tree.path("link-broken")).expect("the broken link");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let executable = |name: &str| {
            entries.iter().find(|entry| entry.name.to_str() == Some(name)).expect("the entry is kept").executable
        };

        assert!(executable("link-program"), "the target mode marks the link executable");
        assert!(!executable("link-plain"), "the link's own 0777 mode must not win");
        assert!(!executable("link-broken"), "a broken link has no executable target");
    }

    #[test]
    fn a_virtual_symlink_entry_reads_the_target_executable_bit() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let program = tree.path("program");
        fs::write(&program, b"x").expect("the program should be written");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("the mode should be set");
        let link = tree.path("link");
        std::os::unix::fs::symlink("program", &link).expect("the symlink should be created");

        let entry = super::virtual_entry(&link, None).expect("the entry builds");

        assert!(entry.executable, "the link reports its target's mode, not its own");
    }

    #[test]
    fn a_stat_pass_marks_a_writable_directory_writable() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let path = tree.path("folder");
        fs::create_dir(&path).expect("the directory should be created");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("the mode should be set");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let entry = entries.iter().find(|entry| entry.name.to_str() == Some("folder")).expect("the folder is listed");

        assert_eq!(entry.access, EntryAccess::Writable);
    }

    #[test]
    fn a_read_only_directory_becomes_read_only() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let path = tree.path("locked");
        fs::create_dir(&path).expect("the directory should be created");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).expect("the mode should be set");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let entry = entries.iter().find(|entry| entry.name.to_str() == Some("locked")).expect("the folder is listed");

        let expected =
            if rustix::process::getuid().as_raw() == 0 { EntryAccess::Writable } else { EntryAccess::ReadOnly };
        assert_eq!(entry.access, expected, "root passes the effective access probe despite 0555");
    }

    #[test]
    fn a_read_only_directory_symlink_keeps_the_target_access() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let target = tree.path("target");
        fs::create_dir(&target).expect("the target should be created");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o555)).expect("the mode should be set");
        std::os::unix::fs::symlink("target", tree.path("link")).expect("the symlink should be created");
        std::os::unix::fs::symlink("missing", tree.path("broken")).expect("the broken symlink should be created");

        let mut entries = read_directory(&tree.root).expect("the directory should list");
        let index = entries.iter().position(|entry| entry.name.to_str() == Some("link")).expect("the link is listed");
        let expected =
            if rustix::process::getuid().as_raw() == 0 { EntryAccess::Writable } else { EntryAccess::ReadOnly };
        assert_eq!(entries[index].access, expected, "the link reports its target's effective access");
        let broken =
            entries.iter().find(|entry| entry.name.to_str() == Some("broken")).expect("the broken link is listed");
        assert_eq!(broken.access, EntryAccess::Unknown, "a broken link has no target access");

        let directory = crate::sys::dir::open_dir(&tree.root).expect("the directory should open");
        super::stat_names(&directory, &mut entries);

        assert_eq!(entries[index].access, expected, "the later pass writes the same target answer");
    }

    #[test]
    fn an_access_denied_stat_reads_locked() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let folder = tree.path("locked");
        fs::create_dir(&folder).expect("the directory should be created");
        fs::write(folder.join("inner"), b"x").expect("the inner file should be written");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o444)).expect("the mode should be set");
        let directory = crate::sys::dir::open_dir(&folder).expect("a read-only directory still opens");
        let names = [OsString::from("inner")];

        let updates = super::stat_entries(&directory, &names);

        if rustix::process::getuid().as_raw() != 0 {
            assert_eq!(updates[0].access, EntryAccess::ReadOnly, "EACCES reads locked, not unknown");
            assert_eq!(updates[0].size, None, "the stat still failed");
        } else {
            assert_eq!(
                updates[0].access,
                EntryAccess::Unknown,
                "root stats the regular file despite the locked folder"
            );
            assert_eq!(updates[0].size, Some(1), "root needs no search bit to stat the inner file");
        }
    }

    #[test]
    fn a_failed_stat_stays_unknown() {
        let tree = TempTree::new();
        fs::write(tree.path("gone"), b"x").expect("the file should be written");
        let mut entries = super::scan_names(&tree.root).expect("the directory should list");
        fs::remove_file(tree.path("gone")).expect("the entry should be removed before the stat");
        let directory = crate::sys::dir::open_dir(&tree.root).expect("the directory should open");

        super::stat_names(&directory, &mut entries);
        let entry =
            entries.iter().find(|entry| entry.name.to_str() == Some("gone")).expect("the removed entry is kept");

        assert_eq!(entry.access, EntryAccess::Unknown);
    }

    #[test]
    fn a_names_scan_leaves_metadata_unset_and_resolves_symlinks() {
        let tree = TempTree::new();
        fs::write(tree.path("file"), b"hello").expect("the file should be written");
        fs::create_dir(tree.path("dir")).expect("the directory should be created");
        std::os::unix::fs::symlink("file", tree.path("to-file")).expect("the symlink should be created");
        std::os::unix::fs::symlink("dir", tree.path("to-dir")).expect("the symlink should be created");

        let entries = super::scan_names(&tree.root).expect("the directory should list");
        let by_name = |name: &str| entries.iter().find(|entry| entry.name.to_str() == Some(name));

        for name in ["file", "dir"] {
            let entry = by_name(name).expect("the entry should be listed");
            assert_eq!(entry.size, None, "{name} has no size");
            assert_eq!(entry.modified, None, "{name} has no time");
        }
        assert_eq!(by_name("to-file").map(|entry| entry.kind), Some(EntryKind::Symlink(SymlinkKind::File)));
        assert_eq!(by_name("to-dir").map(|entry| entry.kind), Some(EntryKind::Symlink(SymlinkKind::Directory)));
    }

    #[test]
    fn a_stats_page_carries_size_time_and_the_link_kind() {
        let tree = TempTree::new();
        fs::write(tree.path("plain.txt"), b"hello").expect("the file should be written");
        fs::create_dir(tree.path("target-dir")).expect("the directory should be created");
        std::os::unix::fs::symlink("target-dir", tree.path("link")).expect("the symlink should be created");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut entries = Vec::new();

        super::scan_streamed_with_stats(&tree.root, &cancel, &mut |page, _| entries.extend(page))
            .expect("the directory should stream with stats");

        let plain = listed(&entries, "plain.txt");
        assert_eq!(plain.size, Some(5), "the page is stat'ed before it paints");
        assert!(plain.modified.is_some());
        assert_eq!(
            listed(&entries, "link").kind,
            EntryKind::Symlink(SymlinkKind::Directory),
            "the same page classifies its links, with no separate phase"
        );
        assert_eq!(listed(&entries, "link").access, EntryAccess::Writable);
    }

    #[test]
    fn a_full_read_fills_size_and_time() {
        let tree = TempTree::new();
        fs::write(tree.path("file"), b"hello").expect("the file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let entry = entries.iter().find(|entry| entry.name.to_str() == Some("file")).expect("the file is listed");

        assert_eq!(entry.size, Some(5));
        assert!(entry.modified.is_some());
    }

    #[test]
    fn a_superseded_scan_skips_the_symlink_phase() {
        let tree = TempTree::new();
        std::os::unix::fs::symlink("target", tree.path("link")).expect("the symlink should be created");
        let cancel = std::sync::atomic::AtomicBool::new(true);

        let entries = super::scan_names_with_cancel(&tree.root, &cancel).expect("the names still list");
        let entry = entries.iter().find(|entry| entry.name.to_str() == Some("link")).expect("the link is listed");

        assert_eq!(entry.kind, EntryKind::Symlink(SymlinkKind::Other), "the unresolved placeholder stays");
    }

    #[test]
    fn keeps_a_modification_time_before_the_epoch() {
        let tree = TempTree::new();
        let path = tree.path("old");
        let file = fs::File::create(&path).expect("the file should be created");
        let old = std::time::SystemTime::UNIX_EPOCH - std::time::Duration::from_millis(1_500);
        file.set_modified(old).expect("the time should be set");
        drop(file);

        let entries = read_directory(&tree.root).expect("the directory should list");
        let entry = entries.iter().find(|entry| entry.name.to_str() == Some("old")).expect("the file should be listed");

        assert_eq!(entry.modified, Some(old));
    }

    #[test]
    fn an_unreadable_directory_fails_cleanly() {
        let missing = Path::new("/definitely/not/a/real/tfm/directory");

        assert!(read_directory(missing).is_err());
    }

    #[test]
    fn does_not_scan_nested_directories() {
        let tree = TempTree::new();
        fs::create_dir(tree.path("outer")).expect("the directory should be created");
        fs::write(tree.path("outer/inner"), b"x").expect("the nested file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, OsString::from("outer"));
    }

    #[test]
    fn never_returns_dot_entries() {
        let tree = TempTree::new();
        fs::write(tree.path("file"), b"x").expect("the file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert!(entries.iter().all(|entry| entry.name.as_os_str() != "."));
        assert!(entries.iter().all(|entry| entry.name.as_os_str() != ".."));
    }

    #[test]
    fn grows_the_buffer_when_an_entry_does_not_fit() {
        let tree = TempTree::new();
        let long_name = "n".repeat(200);
        fs::write(tree.path(&long_name), b"x").expect("the file should be written");

        let entries = read_directory_with_buffer(&tree.root, 64).expect("the directory should list");

        assert!(names(&entries).contains(&OsString::from(long_name)));
    }

    #[test]
    fn streams_a_directory_in_several_pages() {
        let tree = TempTree::new();
        for index in 0..150 {
            fs::write(tree.path(&format!("file-{index:03}")), b"x").expect("the file should be written");
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut pages = Vec::new();

        super::scan_streamed(&tree.root, &cancel, &mut |entries, done| pages.push((entries, done)))
            .expect("the directory should stream");

        // The first cap is 64 and the next full page may hold up to 128, so
        // 150 entries now span two pages rather than the fixed-cap three.
        assert!(pages.len() >= 2, "150 entries span the first page and a remainder");
        let (last, earlier) = pages.split_last().expect("at least one page is emitted");
        assert!(last.1, "the final page is done");
        assert!(earlier.iter().all(|(_, done)| !done), "only the final page is done");
        let first_len = pages[0].0.len();
        assert!((1..=super::PAGE).contains(&first_len), "the first page is non-empty and small: {first_len}");
        assert!(
            pages.iter().all(|(entries, _)| entries.len() <= super::MAX_PAGE),
            "a page never exceeds the maximum cap"
        );
        let mut seen: Vec<OsString> =
            pages.iter().flat_map(|(entries, _)| entries.iter().map(|entry| entry.name.clone())).collect();
        seen.sort();
        let mut expected: Vec<OsString> = (0..150).map(|index| OsString::from(format!("file-{index:03}"))).collect();
        expected.sort();
        assert_eq!(seen, expected, "every entry is emitted exactly once");
    }

    #[test]
    fn the_first_page_arrives_before_the_directory_is_exhausted() {
        let tree = TempTree::new();
        for index in 0..200 {
            fs::write(tree.path(&format!("file-{index:03}")), b"x").expect("the file should be written");
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut first = None;

        super::scan_streamed(&tree.root, &cancel, &mut |entries, done| {
            if first.is_none() {
                first = Some((entries, done));
            }
        })
        .expect("the directory should stream");

        let (entries, done) = first.expect("a page arrives");
        assert!(!done, "the first page is not the end of a 200-entry directory");
        let first_entry = entries.first().expect("the first page holds entries");
        assert_eq!(first_entry.kind, EntryKind::File);
        assert!(entries.len() <= super::PAGE);
    }

    #[test]
    fn the_page_cap_doubles_only_after_a_full_page() {
        let mut cap = super::PAGE;
        assert_eq!(cap, 64);

        // A timer-driven short page does not grow the cap, so a slow scan
        // keeps its small request and stat batch.
        cap = super::next_page_cap(cap, 7);
        assert_eq!(cap, super::PAGE);

        // A full page earns the next geometric cap.
        for expected in [128_usize, 256, 512, 1024, 2048, 4096] {
            cap = super::next_page_cap(cap, cap);
            assert_eq!(cap, expected);
        }

        // Growth saturates at MAX_PAGE, and a short page never moves it.
        cap = super::next_page_cap(cap, cap);
        assert_eq!(cap, super::MAX_PAGE);
        assert_eq!(super::next_page_cap(super::MAX_PAGE, 1), super::MAX_PAGE);
        assert_eq!(super::next_page_cap(super::MAX_PAGE, super::MAX_PAGE), super::MAX_PAGE);
    }

    #[test]
    fn a_large_fast_directory_uses_few_growing_pages() {
        const TOTAL: usize = 20_000;
        let tree = TempTree::new();
        for index in 0..TOTAL {
            fs::write(tree.path(&format!("file-{index:05}")), b"x").expect("the file should be written");
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut pages: Vec<(Vec<Entry>, bool)> = Vec::new();

        super::scan_streamed(&tree.root, &cancel, &mut |entries, done| pages.push((entries, done)))
            .expect("the directory should stream");

        // Fixed 64-entry pages would need about 313 emits; the growing cap
        // collapses that to a small handful.
        assert!(pages.len() < 200, "the adaptive cap keeps the page count low, got {}", pages.len());
        assert_eq!(pages.iter().filter(|(_, done)| *done).count(), 1, "exactly one page is done");
        assert!(pages.last().is_some_and(|(_, done)| *done), "the last page is the done page");
        let first_len = pages[0].0.len();
        assert!((1..=super::PAGE).contains(&first_len), "the first page stays small: {first_len}");
        assert!(
            pages.iter().all(|(entries, _)| entries.len() <= super::MAX_PAGE),
            "every page stays within the maximum cap"
        );
        let largest = pages.iter().map(|(entries, _)| entries.len()).max().unwrap_or(0);
        assert!(largest > super::PAGE, "later pages grow past the first cap, largest was {largest}");

        let mut seen: Vec<OsString> =
            pages.iter().flat_map(|(entries, _)| entries.iter().map(|entry| entry.name.clone())).collect();
        seen.sort();
        let mut expected: Vec<OsString> = (0..TOTAL).map(|index| OsString::from(format!("file-{index:05}"))).collect();
        expected.sort();
        assert_eq!(seen, expected, "every entry is emitted exactly once");
    }

    #[test]
    fn a_stats_stream_grows_its_pages_and_stats_before_emit() {
        const TOTAL: usize = 1_000;
        let tree = TempTree::new();
        for index in 0..TOTAL {
            fs::write(tree.path(&format!("file-{index:04}")), b"x").expect("the file should be written");
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut pages: Vec<(Vec<Entry>, bool)> = Vec::new();

        super::scan_streamed_with_stats(&tree.root, &cancel, &mut |entries, done| pages.push((entries, done)))
            .expect("the directory should stream with stats");

        assert_eq!(pages.iter().filter(|(_, done)| *done).count(), 1, "exactly one page is done");
        assert!(pages.last().is_some_and(|(_, done)| *done), "the last page is the done page");
        assert!(
            pages.iter().all(|(entries, _)| entries.len() <= super::MAX_PAGE),
            "every page stays within the maximum cap"
        );
        let largest = pages.iter().map(|(entries, _)| entries.len()).max().unwrap_or(0);
        assert!(largest > super::PAGE, "the stats path grows its cap too, largest was {largest}");
        assert!(
            pages
                .iter()
                .flat_map(|(entries, _)| entries)
                .all(|entry| entry.size == Some(1) && entry.modified.is_some()),
            "each page is stat'ed before it is emitted"
        );
        let emitted: usize = pages.iter().map(|(entries, _)| entries.len()).sum();
        assert_eq!(emitted, TOTAL, "every entry is emitted exactly once");
    }

    #[test]
    fn a_streamed_symlink_is_classified_only_by_the_stat_pass() {
        let tree = TempTree::new();
        fs::create_dir(tree.path("target")).expect("the target should be created");
        std::os::unix::fs::symlink("target", tree.path("to-dir")).expect("the symlink should be created");
        std::os::unix::fs::symlink("missing", tree.path("broken")).expect("the broken symlink should be created");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut entries = Vec::new();

        super::scan_streamed(&tree.root, &cancel, &mut |page, _| entries.extend(page))
            .expect("the directory should stream");

        for name in ["to-dir", "broken"] {
            let entry = listed(&entries, name);
            assert_eq!(entry.kind, EntryKind::Symlink(SymlinkKind::Other), "{name} starts unresolved");
            assert_eq!(entry.access, EntryAccess::Unknown, "{name} starts unknown");
        }
        let directory = crate::sys::dir::open_dir(&tree.root).expect("the directory should open");
        super::stat_names(&directory, &mut entries);

        assert_eq!(listed(&entries, "to-dir").kind, EntryKind::Symlink(SymlinkKind::Directory));
        assert_eq!(listed(&entries, "to-dir").access, EntryAccess::Writable);
        assert_eq!(listed(&entries, "broken").kind, EntryKind::Symlink(SymlinkKind::Missing));
        assert_eq!(listed(&entries, "broken").access, EntryAccess::Unknown);
    }

    #[test]
    fn a_preset_cancel_emits_once_and_stops() {
        let tree = TempTree::new();
        for index in 0..200 {
            fs::write(tree.path(&format!("file-{index:03}")), b"x").expect("the file should be written");
        }
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let mut pages = Vec::new();

        super::scan_streamed(&tree.root, &cancel, &mut |entries, done| pages.push((entries, done)))
            .expect("a cancelled scan is not an error");

        assert_eq!(pages.len(), 1, "one page is emitted");
        assert!(pages[0].1, "the page is done");
        assert!(pages[0].0.len() < 200, "the scan stopped before the directory was read");
    }

    #[test]
    fn an_empty_directory_streams_one_empty_final_page() {
        let tree = TempTree::new();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut pages = Vec::new();

        super::scan_streamed(&tree.root, &cancel, &mut |entries, done| pages.push((entries, done)))
            .expect("the directory should stream");

        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].0, Vec::new());
        assert!(pages[0].1);
    }

    #[test]
    fn pending_entries_left_after_a_partial_page_are_recovered() {
        let tree = TempTree::new();
        for name in ["one", "two", "three"] {
            fs::write(tree.path(name), b"x").expect("the file should be written");
        }
        let directory = crate::sys::dir::open_dir(&tree.root).expect("the directory should open");
        let mut stream = crate::sys::dir::DirectoryStream::from_fd(directory);
        let mut first = Vec::new();
        let _ = stream.next_page(1, &mut first).expect("the first page reads");
        assert_eq!(first.len(), 1);

        let recovered = super::recover_pending_entries(&mut stream);

        assert_eq!(first.len() + recovered.len(), 3, "the rest of the parsed entries are not dropped");
    }

    #[test]
    fn a_streamed_long_name_survives_buffer_growth() {
        let tree = TempTree::new();
        let prefix = "n".repeat(200);
        for index in 0..100 {
            fs::write(tree.path(&format!("{prefix}-{index:03}")), b"x").expect("the file should be written");
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut names = Vec::new();

        super::scan_streamed(&tree.root, &cancel, &mut |entries, _| {
            names.extend(entries.into_iter().map(|entry| entry.name));
        })
        .expect("the directory should stream");

        assert_eq!(names.len(), 100);
        assert!(names.contains(&OsString::from(format!("{prefix}-000"))), "the 200-byte name survives");
    }

    #[test]
    fn a_missing_directory_streams_nothing() {
        let missing = Path::new("/definitely/not/a/real/tfm/directory");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut pages = Vec::new();

        let error = super::scan_streamed(missing, &cancel, &mut |entries, done| pages.push((entries, done)))
            .expect_err("the directory cannot open");

        assert!(matches!(error, ListingError::Open { .. }));
        assert_eq!(pages, Vec::new());
    }
}
