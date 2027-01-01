//! The shared atomic, bounded, content-keyed disk store.
//!
//! ## Invariants
//!
//! - Every write lands through a temporary file and a rename.
//! - A cache write is atomic by rename but not crash-durable: it skips the
//!   file and directory fsyncs because every entry is regenerable, and a torn
//!   or lost rename is detected by the header and fingerprint on read and
//!   evicted as a miss.
//! - A read distinguishes an absent entry from a failed one.
//! - A read is capped, and a truncated read is a corrupt entry.
//! - The budget prune deletes oldest files first and always removes abandoned
//!   `.tmp` files, even when the budget is already satisfied. A temp another
//!   process may still be writing is left alone.
//! - A store owns only content-keyed entry names and temps; a foreign file
//!   with the same extension is never counted, pruned, or cleared.
//! - The byte total is tracked and pruned amortized on the write that crosses
//!   the budget, not only when the store opens. Each entry also carries a
//!   fixed block overhead and the store enforces an entry-count cap. A lazily
//!   opened store defers its first prune to the first write.
//! - A temporary name collision retries with the next sequence instead of
//!   failing the write.
//! - A write, a prune, a removal, and a clear never interleave: one gate
//!   serializes them.
//! - A removal subtracts the removed entry from the tracked total under the
//!   gate, so a concurrent persist never leaves the budget wrong.
//! - The root directory is owner-only, and every entry file is owner-only, so
//!   cached pixels are never readable by another local user.
//! - A clear removes this store's entries and abandoned temp files, leaves
//!   every foreign file, and reports only what is no longer on disk.
//! - The key hash folds every key field, a version, and the entry extension,
//!   so the same bytes under a new version never read as the old entry.

use crate::sys;
use rustix::fd::OwnedFd;
use rustix::fs::Mode;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

/// The mode of the store root and its parents: owner-only.
const ROOT_DIR_MODE: Mode = Mode::from_raw_mode(0o700);

/// The mode of one entry file and its temporary file: owner-only.
///
/// The umask can only clear bits, so a decoded thumbnail of a private image is
/// never readable by another local user, not even for the instant between
/// creation and a later chmod.
const ENTRY_FILE_MODE: Mode = Mode::from_raw_mode(0o600);

/// Distinguishes concurrent temporary names for the same key.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// How many fresh temporary names one write tries before giving up.
const TEMP_RETRIES: usize = 8;

/// How long a temp file from another process must sit before a prune or clear
/// treats it as abandoned. A live write renames within milliseconds, so an
/// older foreign temp has no writer left.
const FOREIGN_TEMP_GRACE: Duration = Duration::from_secs(600);

/// The filesystem block overhead charged per cached entry, so a directory of
/// tiny entries cannot hold far more than its byte budget.
pub(crate) const ENTRY_OVERHEAD: u64 = 4096;

/// The default entry bound, independent of payload size.
pub(crate) const ENTRY_CAP: usize = 4096;

/// Distinguishes temporary names left by an earlier process that reused this
/// pid. A fresh process starts a new nonce, so a stale `.tmp` never collides.
fn temp_nonce() -> u64 {
    static NONCE: OnceLock<u64> = OnceLock::new();
    *NONCE.get_or_init(|| {
        let started = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos());
        u64::try_from(started).unwrap_or(u64::MAX) ^ (u64::from(sys::proc::pid()) << 32)
    })
}

/// One temporary file name for `file_name`, unique within and across processes.
fn temp_name(file_name: &str, nonce: u64, sequence: u64) -> String {
    format!("{file_name}.{}.{sequence}.{nonce:016x}.tmp", sys::proc::pid())
}

/// Whether one directory name is this store's entry name pattern.
fn is_entry_name(name: &OsStr, extension: &str) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let Some(rest) = name.strip_suffix(extension).and_then(|rest| rest.strip_suffix('.')) else {
        return false;
    };
    rest.len() == 16 && rest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether one directory name is a temp file this process owns.
///
/// The gate serializes writers within this process only, so a prune or clear
/// must never unlink a `.tmp` another tfm process is still writing. The name
/// carries the writer's pid and process nonce.
fn is_own_temp(name: &OsStr) -> bool {
    let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".tmp")) else {
        return false;
    };
    let mut parts = stem.rsplit('.');
    let (Some(nonce), Some(_sequence), Some(pid)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    u64::from_str_radix(nonce, 16).is_ok_and(|nonce| nonce == temp_nonce())
        && pid.parse::<u32>().is_ok_and(|pid| pid == sys::proc::pid())
}

/// Whether one temp entry may be unlinked: ours at once, a foreign one only
/// once it has clearly outlived any live writer.
fn temp_is_abandoned(directory: &OwnedFd, name: &OsStr) -> bool {
    if is_own_temp(name) {
        return true;
    }
    let Ok(metadata) = sys::stat::stat_at(directory, Path::new(name)) else {
        return false;
    };
    sys::stat::modified_time(&metadata)
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > FOREIGN_TEMP_GRACE)
}

/// Why a disk entry could not be read.
#[derive(Debug)]
pub struct DiskError {
    /// The underlying I/O or format failure.
    pub reason: String,
}

impl DiskError {
    /// Build one disk error from a readable reason.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self { reason: reason.into() }
    }
}

impl std::fmt::Display for DiskError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.reason)
    }
}

impl std::error::Error for DiskError {}

/// Fold bytes into a stable 64-bit hash.
#[derive(Debug)]
pub struct HashFold(u64);

impl HashFold {
    /// Start one hash fold.
    #[must_use]
    pub const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    /// Fold one byte run into the hash.
    pub fn feed(&mut self, bytes: &[u8]) {
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(PRIME);
        }
    }

    /// The folded hash.
    #[must_use]
    pub const fn finish(self) -> u64 {
        self.0
    }
}

impl Default for HashFold {
    fn default() -> Self {
        Self::new()
    }
}

/// What one clear removed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ClearReport {
    /// How many files were unlinked.
    pub entries: u64,
    /// Their total length in bytes.
    pub bytes: u64,
}

/// Count one unlink into the report, returning whether a file was removed.
///
/// A name that is already gone is not an error and is not counted: another
/// clear or a prune may have removed it between the scan and the unlink.
fn record_removed(report: &mut ClearReport, len: u64, result: Result<(), Errno>) -> Result<bool, Errno> {
    match result {
        Ok(()) => {
            report.entries = report.entries.saturating_add(1);
            report.bytes = report.bytes.saturating_add(len);
            Ok(true)
        }
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Sum entry lengths without overflowing on a corrupt or huge entry set.
fn sum_lengths(lengths: impl Iterator<Item = u64>) -> u64 {
    lengths.fold(0, u64::saturating_add)
}

/// A bounded directory of content-keyed entry files.
#[derive(Debug, Clone)]
pub struct DiskStore {
    root: PathBuf,
    extension: &'static str,
    /// The byte budget the write path prunes back to.
    budget: u64,
    /// The tracked total of this store's entries, shared by every clone.
    total: Arc<AtomicU64>,
    /// The tracked entry count, shared by every clone.
    entries: Arc<AtomicU64>,
    /// The entry bound the write path prunes back to.
    entry_cap: usize,
    /// Whether the first prune is still owed, for a store opened lazily.
    pending_prune: Arc<AtomicBool>,
    /// Serializes writes, prunes, removals, and clears. Every clone shares it.
    gate: Arc<Mutex<()>>,
}

impl DiskStore {
    /// Open or create the directory and prune it to `budget` bytes.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open(root: PathBuf, budget: u64, extension: &'static str) -> io::Result<Self> {
        Self::open_limited(root, budget, extension, ENTRY_CAP)
    }

    /// Open or create the directory with an entry bound and prune it.
    fn open_limited(root: PathBuf, budget: u64, extension: &'static str, entry_cap: usize) -> io::Result<Self> {
        let store = Self::lazy_store(root, budget, extension, entry_cap, false);
        drop(store.open_root()?);
        {
            let _guard = store.lock_gate();
            store.prune_entries(budget);
        }
        Ok(store)
    }

    fn lazy_store(root: PathBuf, budget: u64, extension: &'static str, entry_cap: usize, pending_prune: bool) -> Self {
        Self {
            root,
            extension,
            budget,
            total: Arc::new(AtomicU64::new(0)),
            entries: Arc::new(AtomicU64::new(0)),
            entry_cap: entry_cap.max(1),
            pending_prune: Arc::new(AtomicBool::new(pending_prune)),
            gate: Arc::new(Mutex::new(())),
        }
    }

    /// Open or create the directory without pruning it.
    ///
    /// The first write does the prune under the store gate, on whichever
    /// thread runs that write. A caller that changes a cache mode on the event
    /// thread uses this so the directory scan and the evictions never stall it.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open_lazy(root: PathBuf, budget: u64, extension: &'static str) -> io::Result<Self> {
        let store = Self::lazy_store(root, budget, extension, ENTRY_CAP, true);
        drop(store.open_root()?);
        Ok(store)
    }

    /// The gate, recovering from a poison left by a panicking holder.
    fn lock_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The directory root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file name one hash and extension produce.
    #[must_use]
    pub fn file_name(hash: u64, extension: &str) -> String {
        format!("{hash:016x}.{extension}")
    }

    /// The full path one hash maps to.
    #[must_use]
    pub fn path_for(&self, hash: u64) -> PathBuf {
        self.root.join(Self::file_name(hash, self.extension))
    }

    /// Create the root directory through an anchor fd and open it.
    ///
    /// The cache holds decoded private images, so the root is created
    /// owner-only instead of the usual world-readable directory mode.
    fn open_root(&self) -> io::Result<OwnedFd> {
        let anchor = if self.root.is_absolute() { Path::new("/") } else { Path::new(".") };
        let anchor_fd = sys::dir::open_dir(anchor).map_err(io::Error::from)?;
        sys::dir::create_dir_all_at_with(&anchor_fd, &self.root, ROOT_DIR_MODE, sys::dir::DirCreatePolicy::Follow)
            .map_err(io::Error::from)?;
        sys::dir::open_dir(&self.root).map_err(io::Error::from)
    }

    /// Read one entry, capped at `cap` bytes.
    ///
    /// `Ok(None)` means the entry is absent. A read past the cap is an error,
    /// so a torn entry never reads as a trusted hit.
    ///
    /// # Errors
    ///
    /// Return [`DiskError`] when the file exists but cannot be read or is over
    /// the cap.
    pub fn read(&self, hash: u64, cap: usize) -> Result<Option<Vec<u8>>, DiskError> {
        // One directory open per read, then the entry by name, so the full
        // path is never re-resolved for the file itself.
        let directory = match sys::dir::open_dir(&self.root) {
            Ok(directory) => directory,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(DiskError::new(io::Error::from(error).to_string())),
        };
        let name = Self::file_name(hash, self.extension);
        // No-follow and regular-only: a symlink or a planted FIFO at an entry
        // name must never make this read another file's bytes or block.
        let fd = match sys::file::open_regular_at_nofollow(&directory, Path::new(&name)) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(DiskError::new(io::Error::from(error).to_string())),
        };
        let read =
            sys::file::read_capped(&fd, cap).map_err(|error| DiskError::new(io::Error::from(error).to_string()))?;
        if read.truncated {
            return Err(DiskError::new(format!("corrupt {} entry", self.extension)));
        }
        Ok(Some(read.bytes))
    }

    /// Write one entry atomically.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write(&self, hash: u64, bytes: &[u8]) -> io::Result<()> {
        self.write_guarded(hash, bytes, || true)
    }

    /// Write one entry atomically unless `keep` says the write is stale.
    ///
    /// The gate is held while `keep` runs and until the write finishes, so a
    /// concurrent clear either removes this entry or makes `keep` observe its
    /// cancellation, never both interleaved.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write_guarded(&self, hash: u64, bytes: &[u8], keep: impl FnOnce() -> bool) -> io::Result<()> {
        self.write_guarded_parts(hash, &[bytes], keep)
    }

    /// Write one entry atomically from several slices unless `keep` says the
    /// write is stale.
    ///
    /// The parts are written with one vectored write, so a header and a body
    /// held apart are never concatenated first. The guard and gate contract is
    /// [`Self::write_guarded`]'s.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write_guarded_parts(&self, hash: u64, parts: &[&[u8]], keep: impl FnOnce() -> bool) -> io::Result<()> {
        let _guard = self.lock_gate();
        if !keep() {
            return Ok(());
        }
        // A lazily opened store owes its initial prune; running it here keeps
        // the scan on this write's thread instead of the opener's.
        if self.pending_prune.swap(false, Ordering::Relaxed) {
            self.prune_entries(self.budget);
        }
        let directory = self.open_root()?;
        let file_name = Self::file_name(hash, self.extension);
        // The rename replaces whatever was there, so the tracked total must
        // drop the replaced entry's bytes instead of counting both forever.
        let replaced = sys::stat::stat_at(&directory, Path::new(&file_name))
            .ok()
            .and_then(|metadata| u64::try_from(metadata.st_size).ok());
        let mut written_ok = false;
        let mut failure = Errno::IO;
        for _ in 0..TEMP_RETRIES {
            let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let temp = temp_name(&file_name, temp_nonce(), sequence);
            // The entry is regenerable and every read validates its header and
            // fingerprint, so the write skips the file and directory fsyncs; a
            // crash-torn or lost rename is evicted as a corrupt or absent miss.
            match sys::file::write_atomic_vectored_cached(
                &directory,
                Path::new(&temp),
                Path::new(&file_name),
                parts,
                ENTRY_FILE_MODE,
            ) {
                Ok(()) => {
                    written_ok = true;
                    break;
                }
                // Another writer already claimed this temporary name, so try
                // the next sequence instead of failing the cache write.
                Err(Errno::EXIST) => failure = Errno::EXIST,
                Err(error) => return Err(io::Error::from(error)),
            }
        }
        if !written_ok {
            return Err(io::Error::from(failure));
        }
        let written =
            parts.iter().fold(0_u64, |sum, part| sum.saturating_add(u64::try_from(part.len()).unwrap_or(u64::MAX)));
        let replaced_weight = replaced.map_or(0, |len| len.saturating_add(ENTRY_OVERHEAD));
        let written_weight = written.saturating_add(ENTRY_OVERHEAD);
        let total = match self.total.try_update(Ordering::Relaxed, Ordering::Relaxed, |tracked| {
            Some(tracked.saturating_add(written_weight).saturating_sub(replaced_weight))
        }) {
            Ok(tracked) | Err(tracked) => tracked.saturating_add(written_weight).saturating_sub(replaced_weight),
        };
        if replaced.is_none() {
            self.entries.fetch_add(1, Ordering::Relaxed);
        }
        let count = self.entries.load(Ordering::Relaxed);
        // The budget is enforced on every write, amortized under the gate that
        // already serializes this store, instead of only at open.
        if total > self.budget || count > u64::try_from(self.entry_cap).unwrap_or(u64::MAX) {
            self.prune_entries(self.budget);
        }
        Ok(())
    }

    /// Remove every entry of this store and every abandoned temp file.
    ///
    /// A missing root is a successful no-op: a clear never creates a directory.
    /// The first failed unlink stops the clear and is returned; the next clear
    /// removes what is left. The report counts only files this call unlinked.
    ///
    /// # Errors
    ///
    /// Return the I/O failure of an unreadable directory or a failed unlink.
    pub fn clear(&self) -> io::Result<ClearReport> {
        let _guard = self.lock_gate();
        let directory = match sys::dir::open_dir(&self.root) {
            Ok(directory) => directory,
            Err(Errno::NOENT) => return Ok(ClearReport::default()),
            Err(error) => return Err(io::Error::from(error)),
        };
        let mut buffer = Vec::new();
        let mut names = Vec::new();
        sys::dir::read_names(&directory, &mut buffer, &mut names).map_err(io::Error::from)?;
        let mut report = ClearReport::default();
        for entry in &names {
            if entry.file_type().is_dir() {
                continue;
            }
            let raw_name = OsStr::from_bytes(entry.name().to_bytes());
            let name = Path::new(raw_name);
            let extension = name.extension();
            let ours = is_entry_name(raw_name, self.extension);
            let temp = extension == Some(OsStr::new("tmp")) && temp_is_abandoned(&directory, raw_name);
            if !ours && !temp {
                continue;
            }
            let len =
                sys::stat::stat_at(&directory, name).map_or(0, |metadata| u64::try_from(metadata.st_size).unwrap_or(0));
            // A name that vanished between the scan and the unlink is already
            // removed, so it is not an error. The tracked total drops with each
            // removal, so a later failure never leaves it stale.
            if record_removed(&mut report, len, sys::dir::remove_file_at(&directory, name)).map_err(io::Error::from)? {
                let weight = if ours { len.saturating_add(ENTRY_OVERHEAD) } else { len };
                let _ = self
                    .total
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |tracked| Some(tracked.saturating_sub(weight)));
                if ours {
                    let _ = self
                        .entries
                        .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| Some(count.saturating_sub(1)));
                }
            }
        }
        self.total.store(0, Ordering::Relaxed);
        self.entries.store(0, Ordering::Relaxed);
        Ok(report)
    }

    /// Clear one directory that has no open store, without pruning it.
    ///
    /// A tier that was never opened still has entries on disk, and a throwaway
    /// store is enough to remove them: there are no writers to serialize with
    /// when no tier exists. A missing root is a successful no-op.
    ///
    /// # Errors
    ///
    /// Return the I/O failure of an unreadable directory or a failed unlink.
    pub fn clear_at(root: PathBuf, extension: &'static str) -> io::Result<ClearReport> {
        Self::lazy_store(root, u64::MAX, extension, ENTRY_CAP, false).clear()
    }

    /// Remove one entry under the gate and keep the tracked total in step.
    ///
    /// Returns whether a file was removed. A concurrent write, prune, or
    /// clear cannot interleave: the gate serializes them, so the total drops
    /// by exactly the removed length and never goes negative after a clear
    /// already reset it.
    #[must_use]
    pub fn remove(&self, hash: u64) -> bool {
        let _guard = self.lock_gate();
        let Ok(directory) = sys::dir::open_dir(&self.root) else {
            return false;
        };
        let name = Self::file_name(hash, self.extension);
        let len = sys::stat::stat_at(&directory, Path::new(&name))
            .map_or(0, |metadata| u64::try_from(metadata.st_size).unwrap_or(0));
        let removed = sys::dir::remove_file_at(&directory, Path::new(&name)).is_ok();
        if removed {
            let weight = len.saturating_add(ENTRY_OVERHEAD);
            let _ = self
                .total
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |tracked| Some(tracked.saturating_sub(weight)));
            let _ =
                self.entries.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| Some(count.saturating_sub(1)));
        }
        removed
    }

    /// The tracked byte total, for tests.
    #[cfg(test)]
    pub(crate) fn tracked_total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    /// The tracked entry count, for tests.
    #[cfg(test)]
    pub(crate) fn tracked_entries(&self) -> u64 {
        self.entries.load(Ordering::Relaxed)
    }

    /// Delete the oldest entries until the directory is under `budget`.
    ///
    /// The prune runs under the same gate as a write, so it never scans a
    /// directory a writer is changing.
    pub fn prune(&self, budget: u64) {
        let _guard = self.lock_gate();
        self.prune_entries(budget);
    }

    /// The gated prune body: scan, drop abandoned temps, and evict oldest
    /// entries past `budget`, updating the tracked total.
    fn prune_entries(&self, budget: u64) {
        let Ok(directory) = self.open_root() else {
            return;
        };
        let mut buffer = Vec::new();
        let mut names = Vec::new();
        if sys::dir::read_names(&directory, &mut buffer, &mut names).is_err() {
            return;
        }
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::with_capacity(names.len());
        for entry in &names {
            let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            let extension = name.extension();
            // A temp file is a write that died before its rename. Another
            // process's live temp is not ours to remove, even under the gate.
            if extension.is_some_and(|extension| extension == "tmp") {
                if temp_is_abandoned(&directory, OsStr::from_bytes(entry.name().to_bytes())) {
                    let _ = sys::dir::remove_file_at(&directory, name);
                }
                continue;
            }
            if !is_entry_name(OsStr::from_bytes(entry.name().to_bytes()), self.extension) {
                continue;
            }
            let Ok(metadata) = sys::stat::stat_at(&directory, name) else {
                continue;
            };
            let Ok(len) = u64::try_from(metadata.st_size) else {
                continue;
            };
            files.push((
                sys::stat::modified_time(&metadata).unwrap_or(SystemTime::UNIX_EPOCH),
                len.saturating_add(ENTRY_OVERHEAD),
                name.to_owned(),
            ));
        }
        let mut total: u64 = sum_lengths(files.iter().map(|(_, weight, _)| *weight));
        let mut count = files.len();
        if total > budget || count > self.entry_cap {
            files.sort_by_key(|(modified, _, _)| *modified);
            for (_, weight, name) in files {
                if total <= budget && count <= self.entry_cap {
                    break;
                }
                if sys::dir::remove_file_at(&directory, &name).is_ok() {
                    total = total.saturating_sub(weight);
                    count = count.saturating_sub(1);
                }
            }
        }
        self.total.store(total, Ordering::Relaxed);
        self.entries.store(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::DiskStore;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(label: &str) -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-disk-store-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn store(root: &TempRoot) -> DiskStore {
        DiskStore::open(root.path.clone(), 1 << 20, "tst").expect("the store opens")
    }

    #[test]
    fn a_missing_entry_is_a_miss_and_a_round_trip_survives() {
        let root = TempRoot::new("round-trip");
        let store = store(&root);
        assert!(store.read(7, 1024).expect("the miss reads").is_none());
        store.write(7, b"payload").expect("the entry writes");
        assert_eq!(store.read(7, 1024).expect("the entry reads"), Some(b"payload".to_vec()));
    }

    #[test]
    fn an_over_cap_entry_is_corrupt_not_truncated() {
        let root = TempRoot::new("cap");
        let store = store(&root);
        store.write(7, &[1_u8; 32]).expect("the entry writes");
        assert!(store.read(7, 8).is_err());
    }

    #[test]
    fn a_file_name_carries_the_extension() {
        assert_eq!(DiskStore::file_name(0xabc, "tst"), "0000000000000abc.tst");
    }

    #[test]
    fn a_vanished_entry_is_already_removed_but_a_real_error_propagates() {
        use super::ClearReport;
        use rustix::io::Errno;

        let mut report = ClearReport::default();
        assert!(super::record_removed(&mut report, 5, Ok(())).expect("a removal counts"));
        assert_eq!((report.entries, report.bytes), (1, 5));

        assert!(!super::record_removed(&mut report, 5, Err(Errno::NOENT)).expect("a vanished name is not an error"));
        assert_eq!((report.entries, report.bytes), (1, 5), "a vanished name is not counted twice");

        assert_eq!(super::record_removed(&mut report, 5, Err(Errno::IO)), Err(Errno::IO));
        assert_eq!((report.entries, report.bytes), (1, 5), "a failed unlink is not counted");
    }

    #[test]
    fn a_length_sum_saturates_instead_of_overflowing() {
        assert_eq!(super::sum_lengths([u64::MAX, 2].into_iter()), u64::MAX);
        assert_eq!(super::sum_lengths([1, 2, 3].into_iter()), 6);
    }

    #[test]
    fn the_store_root_may_lie_under_a_symlinked_prefix() {
        let root = TempRoot::new("symlinked-prefix");
        let real = root.path.join("real");
        std::fs::create_dir_all(&real).expect("the real directory");
        std::os::unix::fs::symlink(&real, root.path.join("link")).expect("the symlink");

        let store =
            DiskStore::open(root.path.join("link/store"), 1 << 20, "tst").expect("the store opens through the link");
        store.write(1, b"x").expect("the entry writes");

        assert!(real.join("store").is_dir(), "the tree lands under the link target");
    }

    #[test]
    fn an_abandoned_temp_file_is_pruned_under_budget() {
        let root = TempRoot::new("temp");
        let store = store(&root);
        let stale = store.root().join(super::temp_name("dead.tst", super::temp_nonce(), 2));
        std::fs::write(&stale, b"half").expect("the temp writes");
        store.prune(1 << 20);
        assert!(!stale.exists());
    }

    #[test]
    fn a_fresh_foreign_temp_survives_but_an_old_one_is_pruned() {
        let root = TempRoot::new("foreign-temp");
        let store = store(&root);
        let foreign = super::temp_name("dead.tst", super::temp_nonce().wrapping_add(1), 2);
        let fresh = store.root().join(&foreign);
        std::fs::write(&fresh, b"half").expect("the fresh temp writes");
        store.prune(1 << 20);
        assert!(fresh.exists(), "another process may still be writing its temp");

        let file = std::fs::OpenOptions::new().write(true).open(&fresh).expect("the temp opens");
        let old = std::time::SystemTime::now().checked_sub(Duration::from_secs(3600)).expect("an old time");
        file.set_times(std::fs::FileTimes::new().set_modified(old)).expect("the old time writes");
        store.prune(1 << 20);
        assert!(!fresh.exists(), "an abandoned foreign temp is still cleaned up");
    }

    #[test]
    fn a_clear_leaves_a_live_foreign_temp() {
        let root = TempRoot::new("foreign-clear");
        let store = store(&root);
        let foreign = store.root().join(super::temp_name("dead.tst", super::temp_nonce().wrapping_add(1), 3));
        std::fs::write(&foreign, b"half").expect("the foreign temp writes");

        let report = store.clear().expect("the clear runs");

        assert_eq!(report.entries, 0, "a foreign temp is neither removed nor counted");
        assert!(foreign.exists());
    }

    #[test]
    fn a_read_does_not_follow_a_symlinked_entry() {
        let root = TempRoot::new("symlink");
        let store = store(&root);
        let target = root.path.join("outside");
        std::fs::write(&target, b"payload").expect("the target writes");
        std::os::unix::fs::symlink(&target, store.path_for(7)).expect("the link is planted");

        assert!(store.read(7, 1024).is_err(), "a symlinked entry is an error, never the target's bytes");
    }

    #[test]
    fn an_overwriting_write_does_not_inflate_the_tracked_total() {
        let root = TempRoot::new("overwrite");
        let store = store(&root);
        store.write(7, b"payload").expect("the first write");
        store.write(7, b"payload").expect("the overwrite");
        assert_eq!(
            store.total.load(Ordering::Relaxed),
            7 + super::ENTRY_OVERHEAD,
            "the replaced entry's bytes are subtracted"
        );
    }

    #[test]
    fn pruning_deletes_the_oldest_entries_first() {
        let root = TempRoot::new("oldest");
        let store = store(&root);
        for hash in 0..3_u64 {
            store.write(hash, &[0_u8; 8]).expect("the entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }
        store.prune(super::ENTRY_OVERHEAD + 8);
        let remaining = std::fs::read_dir(store.root()).expect("the directory reads").flatten().count();
        assert_eq!(remaining, 1, "only the newest entry stays");
        assert!(store.read(2, 1024).expect("the newest reads").is_some());
    }

    #[test]
    fn clear_removes_entries_and_temps_but_keeps_foreign_files() {
        let root = TempRoot::new("clear");
        let store = store(&root);
        store.write(1, b"payload").expect("the entry writes");
        let stale = store.root().join(super::temp_name("dead.tst", super::temp_nonce(), 1));
        std::fs::write(&stale, b"half").expect("the temp writes");
        let foreign = store.root().join("notes.txt");
        std::fs::write(&foreign, b"keep me").expect("the foreign file writes");

        let report = store.clear().expect("the clear runs");

        assert_eq!(report.entries, 2, "the entry and the temp were ours");
        assert_eq!(report.bytes, 11);
        assert!(!stale.exists(), "the abandoned temp is gone");
        assert!(foreign.exists(), "a foreign file survives");
        assert!(store.read(1, 1024).expect("the miss reads").is_none());
    }

    #[test]
    fn clear_on_a_missing_root_is_a_no_op() {
        let root = TempRoot::new("clear-missing");
        let report = DiskStore::clear_at(root.path.clone(), "tst").expect("the clear runs");
        assert_eq!((report.entries, report.bytes), (0, 0));
        assert!(!root.path.exists(), "a clear never creates the root");
    }

    #[test]
    fn a_guarded_write_with_a_false_guard_writes_nothing() {
        let root = TempRoot::new("guard");
        let store = store(&root);
        store.write_guarded(7, b"payload", || false).expect("the guarded write returns");
        assert!(store.read(7, 1024).expect("the miss reads").is_none());
        assert_eq!(std::fs::read_dir(store.root()).expect("the directory reads").flatten().count(), 0);
    }

    #[test]
    fn a_parts_write_concatenates_in_order() {
        let root = TempRoot::new("parts");
        let store = store(&root);
        store.write_guarded_parts(7, &[b"head", b"", b"-body"], || true).expect("the parts write");
        assert_eq!(store.read(7, 1024).expect("the entry reads"), Some(b"head-body".to_vec()));
    }

    #[test]
    fn a_stale_parts_write_writes_nothing() {
        let root = TempRoot::new("parts-guard");
        let store = store(&root);
        store.write_guarded_parts(7, &[b"head", b"body"], || false).expect("the guarded write returns");
        assert!(store.read(7, 1024).expect("the miss reads").is_none());
        assert_eq!(std::fs::read_dir(store.root()).expect("the directory reads").flatten().count(), 0);
    }

    #[test]
    fn a_clear_report_names_only_removed_entries_and_is_idempotent() {
        let root = TempRoot::new("report");
        let store = store(&root);
        store.write(1, b"one").expect("the first entry writes");
        store.write(2, b"two!").expect("the second entry writes");

        let report = store.clear().expect("the first clear runs");
        assert_eq!(report.entries, 2);
        assert_eq!(report.bytes, 7);
        let again = store.clear().expect("the second clear runs");
        assert_eq!((again.entries, again.bytes), (0, 0), "nothing is left to remove");

        store.write(3, b"three").expect("a write after the clear");
        let after = store.clear().expect("the third clear runs");
        assert_eq!(after.entries, 1, "the tier is usable after a clear");
    }

    #[test]
    fn a_write_past_the_budget_prunes_amortized() {
        let root = TempRoot::new("amortized");
        let store = DiskStore::open(root.path.clone(), super::ENTRY_OVERHEAD + 8, "tst").expect("the store opens");
        store.write(1, &[0_u8; 8]).expect("the first entry writes");
        store.write(2, &[0_u8; 8]).expect("the second entry writes");

        let entries: Vec<_> = std::fs::read_dir(store.root()).expect("the directory reads").flatten().collect();
        assert_eq!(entries.len(), 1, "the second write pruned the store back to its budget");
        let kept: u64 = entries.iter().filter_map(|entry| entry.metadata().ok()).map(|metadata| metadata.len()).sum();
        assert!(kept <= 8, "the tracked total never stays over budget");
    }

    #[test]
    fn the_root_and_every_entry_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempRoot::new("modes");
        let store = store(&root);
        store.write(7, b"payload").expect("the entry writes");

        let dir_mode = std::fs::metadata(store.root()).expect("the root stats").permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "the cache root is owner-only: {dir_mode:o}");
        let entry_mode = std::fs::metadata(store.path_for(7)).expect("the entry stats").permissions().mode() & 0o777;
        assert_eq!(entry_mode, 0o600, "a cached entry is owner-only: {entry_mode:o}");
    }

    #[test]
    fn a_lazy_open_defers_the_prune_to_the_first_write() {
        let root = TempRoot::new("lazy");
        std::fs::create_dir_all(&root.path).expect("the root is created");
        for hash in 0..2_u64 {
            std::fs::write(root.path.join(DiskStore::file_name(hash, "tst")), [0_u8; 8]).expect("the entry writes");
        }

        let budget = super::ENTRY_OVERHEAD + 8;
        let store = DiskStore::open_lazy(root.path.clone(), budget, "tst").expect("the store opens lazily");
        assert_eq!(
            std::fs::read_dir(store.root()).expect("the directory reads").flatten().count(),
            2,
            "a lazy open scans nothing"
        );

        store.write(2, &[0_u8; 8]).expect("the first write runs");

        assert!(
            std::fs::read_dir(store.root()).expect("the directory reads").flatten().count() <= 1,
            "the first write pruned the tier back to the budget"
        );
        assert!(store.tracked_total() <= budget);
    }

    #[test]
    fn a_removal_subtracts_the_entry_from_the_tracked_total() {
        let root = TempRoot::new("remove");
        let store = store(&root);
        store.write(7, b"payload").expect("the entry writes");
        assert_eq!(store.tracked_total(), 7 + super::ENTRY_OVERHEAD);

        assert!(store.remove(7), "the entry is removed");

        assert_eq!(store.tracked_total(), 0, "the removal is subtracted");
        assert!(!store.remove(7), "a missing entry removes nothing");
        assert_eq!(store.tracked_total(), 0);
    }

    #[test]
    fn a_removal_after_a_clear_never_underflows_the_total() {
        let root = TempRoot::new("remove-after-clear");
        let store = store(&root);
        store.write(7, b"payload").expect("the entry writes");
        store.clear().expect("the clear runs");

        assert!(!store.remove(7), "the cleared entry is already gone");

        assert_eq!(store.tracked_total(), 0, "a late removal never wraps the reset total");
    }

    #[test]
    fn a_temp_name_differs_across_process_nonces() {
        assert_eq!(super::temp_name("a.tst", 7, 1), super::temp_name("a.tst", 7, 1));
        assert_ne!(
            super::temp_name("a.tst", 7, 1),
            super::temp_name("a.tst", 8, 1),
            "a reused pid with a fresh nonce never collides with a stale temp"
        );
        assert_ne!(super::temp_name("a.tst", 7, 1), super::temp_name("a.tst", 7, 2));
    }

    #[test]
    fn a_foreign_file_with_the_store_extension_survives_clear_and_prune() {
        let root = TempRoot::new("pattern");
        let store = store(&root);
        store.write(1, b"payload").expect("the entry writes");
        let foreign = store.root().join("notes.tst");
        std::fs::write(&foreign, b"foreign").expect("the foreign file writes");

        let report = store.clear().expect("the clear runs");
        assert_eq!(report.entries, 1, "only the content-keyed entry is ours");
        assert!(foreign.exists(), "a foreign file with our extension survives clear");

        store.write(2, b"payload").expect("the entry writes again");
        store.prune(super::ENTRY_OVERHEAD + 7);
        assert!(foreign.exists(), "a foreign file is not counted or evicted by prune");
    }

    #[test]
    fn a_temp_name_collision_retries_with_a_fresh_name() {
        let root = TempRoot::new("temp-collision");
        let store = store(&root);
        let file_name = DiskStore::file_name(7, "tst");
        let start = super::TEMP_SEQUENCE.load(Ordering::Relaxed);
        for offset in 0..4 {
            let collided = store.root().join(super::temp_name(&file_name, super::temp_nonce(), start + offset));
            std::fs::write(collided, b"taken").expect("the collided temp writes");
        }

        store.write(7, b"payload").expect("the write retries past the collision");

        assert_eq!(store.read(7, 1024).expect("the entry reads"), Some(b"payload".to_vec()));
    }

    #[test]
    fn the_entry_cap_prunes_oldest_entries_under_budget() {
        let root = TempRoot::new("entry-cap");
        let store = DiskStore::open_limited(root.path.clone(), 1 << 20, "tst", 2).expect("the store opens");
        for hash in 0..3_u64 {
            store.write(hash, b"x").expect("the entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }

        assert_eq!(store.tracked_entries(), 2, "the entry cap bounds the directory");
        assert!(store.read(0, 1024).expect("the miss reads").is_none(), "the oldest entry was evicted");
        assert_eq!(store.read(2, 1024).expect("the newest reads"), Some(b"x".to_vec()));
    }

    #[test]
    fn the_budget_counts_per_entry_overhead() {
        let root = TempRoot::new("overhead");
        let store = DiskStore::open(root.path.clone(), 2 * super::ENTRY_OVERHEAD, "tst").expect("the store opens");
        store.write(1, b"a").expect("the first entry writes");
        store.write(2, b"b").expect("the second entry writes");

        assert_eq!(
            std::fs::read_dir(store.root()).expect("the directory reads").flatten().count(),
            1,
            "two tiny entries exceed a budget that counts block overhead per entry"
        );
    }
}
