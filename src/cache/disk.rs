//! The shared atomic, bounded, content-keyed disk store.
//!
//! ## Invariants
//!
//! - Every write lands through a temporary file and a rename.
//! - A read distinguishes an absent entry from a failed one.
//! - A read is capped, and a truncated read is a corrupt entry.
//! - The budget prune deletes oldest files first and always removes stale
//!   `.tmp` files, even when the budget is already satisfied.
//! - The key hash folds every key field, a version, and the entry extension,
//!   so the same bytes under a new version never read as the old entry.

use crate::sys;
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Distinguishes concurrent temporary names for the same key.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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

/// A bounded directory of content-keyed entry files.
#[derive(Debug, Clone)]
pub struct DiskStore {
    root: PathBuf,
    extension: &'static str,
}

impl DiskStore {
    /// Open or create the directory and prune it to `budget` bytes.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open(root: PathBuf, budget: u64, extension: &'static str) -> io::Result<Self> {
        let store = Self { root, extension };
        drop(store.open_root()?);
        store.prune(budget);
        Ok(store)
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
    fn open_root(&self) -> io::Result<OwnedFd> {
        let anchor = if self.root.is_absolute() { Path::new("/") } else { Path::new(".") };
        let anchor_fd = sys::dir::open_dir(anchor).map_err(io::Error::from)?;
        sys::dir::create_dir_all_at(&anchor_fd, &self.root).map_err(io::Error::from)?;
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
        let path = self.path_for(hash);
        let fd = match sys::file::open_read(&path) {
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
        let directory = self.open_root()?;
        let file_name = Self::file_name(hash, self.extension);
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!("{file_name}.{}.{sequence}.tmp", std::process::id());
        sys::file::write_atomic(&directory, Path::new(&temp_name), Path::new(&file_name), bytes)
            .map_err(io::Error::from)
    }

    /// Delete the oldest entries until the directory is under `budget`.
    pub fn prune(&self, budget: u64) {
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
            // A temp file is a write that died before its rename. It has no
            // reader, so it can go even when the budget is already satisfied.
            if extension.is_some_and(|extension| extension == "tmp") {
                let _ = sys::dir::remove_file_at(&directory, name);
                continue;
            }
            if extension.is_none_or(|extension| extension != self.extension) {
                continue;
            }
            let Ok(metadata) = sys::stat::stat_at(&directory, name) else {
                continue;
            };
            let Ok(len) = u64::try_from(metadata.st_size) else {
                continue;
            };
            files.push((sys::stat::modified_time(&metadata).unwrap_or(SystemTime::UNIX_EPOCH), len, name.to_owned()));
        }
        let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
        if total <= budget {
            return;
        }
        files.sort_by_key(|(modified, _, _)| *modified);
        for (_, len, name) in files {
            if total <= budget {
                break;
            }
            if sys::dir::remove_file_at(&directory, &name).is_ok() {
                total = total.saturating_sub(len);
            }
        }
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
    fn an_abandoned_temp_file_is_pruned_under_budget() {
        let root = TempRoot::new("temp");
        let store = store(&root);
        let stale = store.root().join("dead.1.2.tmp");
        std::fs::write(&stale, b"half").expect("the temp writes");
        store.prune(1 << 20);
        assert!(!stale.exists());
    }

    #[test]
    fn pruning_deletes_the_oldest_entries_first() {
        let root = TempRoot::new("oldest");
        let store = store(&root);
        for hash in 0..3_u64 {
            store.write(hash, &[0_u8; 8]).expect("the entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }
        store.prune(8);
        let remaining = std::fs::read_dir(store.root()).expect("the directory reads").flatten().count();
        assert_eq!(remaining, 1, "only the newest entry stays");
        assert!(store.read(2, 1024).expect("the newest reads").is_some());
    }
}
