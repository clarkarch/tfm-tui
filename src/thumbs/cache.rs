//! The bounded pixel cache, failure sentinels, and versioned disk tier.
//!
//! ## Invariants
//!
//! - The decoded-pixel store is a least-recently-used map bounded by both a
//!   byte cap and an entry cap.
//! - A failure sentinel is keyed exactly like the pixels it replaces and is
//!   bounded too.
//! - Every disk write lands through a temporary file and a rename.
//! - A disk read distinguishes an absent entry from a failed one.
//! - A disk read is capped, and a truncated read is a corrupt entry.
//! - A disk entry also stores the reduced source ratio, so mismatched pixels
//!   are corrupt even when the byte count divides evenly.
//! - A disk key hashes every key field, the decoder version, and a format
//!   version, so an old file never decodes as a new key.
//! - The hot path index only names a key whose pixel entry is still cached, and
//!   it drops that record on eviction or on a turn-off.

use super::{CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels};
use crate::sys;
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The disk format version folded into every file name.
const DISK_VERSION: u32 = 2;
/// The on-disk magic.
const MAGIC: &[u8; 4] = b"TFMT";
/// The fixed header: magic, pixel width and height, then the reduced ratio.
const HEADER: usize = 20;
/// The default failure-sentinel bound.
const FAILURE_CAP: usize = 1024;
/// The largest accepted entry file.
const CACHE_ENTRY_MAX: usize = 8 * 1024 * 1024;
/// The startup disk budget in bytes.
pub const DISK_BUDGET: u64 = 256 * 1024 * 1024;

/// Distinguishes concurrent temporary names for the same key.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Why a disk entry could not be read.
#[derive(Debug)]
pub struct DiskError {
    /// The underlying I/O or format failure.
    pub reason: String,
}

impl DiskError {
    fn new(reason: impl Into<String>) -> Self {
        Self { reason: reason.into() }
    }
}

/// The versioned thumbnail directory.
#[derive(Debug, Clone)]
pub struct DiskTier {
    root: PathBuf,
}

impl DiskTier {
    /// Open or create the directory and prune it to `budget` bytes.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open(root: PathBuf, budget: u64) -> io::Result<Self> {
        let tier = Self { root };
        drop(tier.open_root()?);
        tier.prune(budget);
        Ok(tier)
    }

    /// The directory root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file name one key hashes to.
    #[must_use]
    pub fn file_name(key: &ThumbnailKey) -> String {
        format!("{:016x}.tfn", hash_key(key))
    }

    /// The full path one key hashes to.
    #[must_use]
    pub fn path_for(&self, key: &ThumbnailKey) -> PathBuf {
        self.root.join(Self::file_name(key))
    }

    /// Create the root directory through an anchor fd and open it.
    fn open_root(&self) -> io::Result<OwnedFd> {
        let anchor = if self.root.is_absolute() { Path::new("/") } else { Path::new(".") };
        let anchor_fd = sys::dir::open_dir(anchor).map_err(io::Error::from)?;
        sys::dir::create_dir_all_at(&anchor_fd, &self.root).map_err(io::Error::from)?;
        sys::dir::open_dir(&self.root).map_err(io::Error::from)
    }

    /// Read one key.
    ///
    /// `Ok(None)` means the entry is absent. An I/O or format failure is an
    /// error, so a corrupt file never reads as a miss and is retried as a
    /// decode instead of being trusted.
    ///
    /// # Errors
    ///
    /// Return [`DiskError`] when the file exists but cannot be read, is over
    /// the 8 MiB entry cap, or cannot be parsed.
    pub fn read(&self, key: &ThumbnailKey) -> Result<Option<ThumbnailPixels>, DiskError> {
        let path = self.path_for(key);
        let fd = match sys::file::open_read(&path) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(DiskError::new(io::Error::from(error).to_string())),
        };
        let read = sys::file::read_capped(&fd, CACHE_ENTRY_MAX)
            .map_err(|error| DiskError::new(io::Error::from(error).to_string()))?;
        if read.truncated {
            return Err(DiskError::new("corrupt thumbnail entry"));
        }
        parse(&read.bytes, key).map(Some).ok_or_else(|| DiskError::new("corrupt thumbnail entry"))
    }

    /// Write one key atomically.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write(&self, key: &ThumbnailKey, pixels: &ThumbnailPixels) -> io::Result<()> {
        let directory = self.open_root()?;
        let file_name = Self::file_name(key);
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!("{file_name}.{}.{sequence}.tmp", std::process::id());
        let mut bytes = Vec::with_capacity(HEADER.saturating_add(pixels.bytes().len()));
        let (ratio_width, ratio_height) = reduced_ratio(pixels.width(), pixels.height());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&pixels.width().to_le_bytes());
        bytes.extend_from_slice(&pixels.height().to_le_bytes());
        bytes.extend_from_slice(&ratio_width.to_le_bytes());
        bytes.extend_from_slice(&ratio_height.to_le_bytes());
        bytes.extend_from_slice(pixels.bytes());
        sys::file::write_atomic(&directory, Path::new(&temp_name), Path::new(&file_name), &bytes)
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
            if extension.is_none_or(|extension| extension != "tfn") {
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

/// Fold every key field into one stable hash.
fn hash_key(key: &ThumbnailKey) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
    };
    feed(DISK_VERSION.to_le_bytes().as_slice());
    feed(key.decoder().to_le_bytes().as_slice());
    feed(match key.kind() {
        ThumbnailKind::Image => b"image",
        ThumbnailKind::Video => b"video",
    });
    feed(key.size().to_le_bytes().as_slice());
    feed(key.pixels().width().to_le_bytes().as_slice());
    feed(key.pixels().height().to_le_bytes().as_slice());
    match key.modified() {
        Some(modified) => feed(modified.as_nanos().to_le_bytes().as_slice()),
        None => feed(b"none"),
    }
    feed(key.path().as_os_str().as_encoded_bytes());
    hash
}

/// Reduce a ratio by its greatest common divisor.
fn reduced_ratio(width: u32, height: u32) -> (u32, u32) {
    let mut left = width;
    let mut right = height;
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    let divisor = left.max(1);
    (width / divisor, height / divisor)
}

fn parse(bytes: &[u8], key: &ThumbnailKey) -> Option<ThumbnailPixels> {
    if bytes.get(..4)? != MAGIC {
        return None;
    }
    let width = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?);
    let height = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?);
    let ratio_width = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let ratio_height = u32::from_le_bytes(bytes.get(16..20)?.try_into().ok()?);
    // The producer keeps the source aspect, so the stored pixels are at most
    // the requested box, often smaller. Only the box is in the key.
    if width == 0
        || height == 0
        || ratio_width == 0
        || ratio_height == 0
        || width > key.pixels().width()
        || height > key.pixels().height()
    {
        return None;
    }
    // Rounding in the fit can move the output ratio a cell away from the
    // source ratio, so allow a small proportional mismatch.
    let left = u64::from(width).saturating_mul(u64::from(ratio_height));
    let right = u64::from(height).saturating_mul(u64::from(ratio_width));
    let scale = left.max(right).max(1);
    if left.abs_diff(right).saturating_mul(64) > scale {
        return None;
    }
    let expected = usize::try_from(width).ok()?.saturating_mul(usize::try_from(height).ok()?).saturating_mul(4);
    let end = HEADER.saturating_add(expected);
    let pixels = bytes.get(HEADER..end)?;
    if bytes.len() != end {
        return None;
    }
    ThumbnailPixels::from_rgba(width, height, pixels.to_vec()).ok()
}

/// The bounded decoded-pixel cache and failure sentinels.
pub struct ThumbnailCache {
    mode: CacheMode,
    byte_cap: u64,
    entry_cap: usize,
    bytes: u64,
    entries: VecDeque<(ThumbnailKey, Arc<ThumbnailPixels>)>,
    failures: VecDeque<ThumbnailKey>,
    failure_cap: usize,
    hot: BTreeMap<PathBuf, ThumbnailKey>,
    disk: Option<DiskTier>,
}

impl std::fmt::Debug for ThumbnailCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ThumbnailCache")
            .field("mode", &self.mode)
            .field("entries", &self.entries.len())
            .field("bytes", &self.bytes)
            .field("byte_cap", &self.byte_cap)
            .field("entry_cap", &self.entry_cap)
            .field("failures", &self.failures.len())
            .field("failure_cap", &self.failure_cap)
            .field("hot", &self.hot.len())
            .field("disk", &self.disk.is_some())
            .finish()
    }
}

impl ThumbnailCache {
    /// Build an empty cache with both pixel bounds and an optional disk tier.
    #[must_use]
    pub fn new(byte_cap: u64, entry_cap: usize, disk: Option<DiskTier>) -> Self {
        Self {
            mode: CacheMode::Disk,
            byte_cap,
            entry_cap: entry_cap.max(1),
            bytes: 0,
            entries: VecDeque::new(),
            failures: VecDeque::new(),
            failure_cap: FAILURE_CAP,
            hot: BTreeMap::new(),
            disk,
        }
    }

    /// The cache mode.
    #[must_use]
    pub const fn mode(&self) -> CacheMode {
        self.mode
    }

    /// Replace the cache mode. Turning it off frees the decoded pixels.
    pub fn set_mode(&mut self, mode: CacheMode) {
        if mode == CacheMode::Off {
            self.entries.clear();
            self.bytes = 0;
            self.hot.clear();
        }
        self.mode = mode;
    }

    /// The number of cached rasters.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no rasters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The total cached bytes.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The number of failure sentinels.
    #[must_use]
    pub fn failures_len(&self) -> usize {
        self.failures.len()
    }

    /// Look up one key and mark it most recently used.
    #[must_use]
    pub fn get(&mut self, key: &ThumbnailKey) -> Option<Arc<ThumbnailPixels>> {
        if self.mode == CacheMode::Off {
            return None;
        }
        let at = self.entries.iter().position(|(cached, _)| cached == key)?;
        let entry = self.entries.remove(at)?;
        let pixels = Arc::clone(&entry.1);
        self.entries.push_back(entry);
        Some(pixels)
    }

    /// Store one raster, evicting until both caps hold.
    pub fn insert(&mut self, key: ThumbnailKey, pixels: Arc<ThumbnailPixels>) {
        if self.mode == CacheMode::Off {
            return;
        }
        let size = u64::try_from(pixels.bytes().len()).unwrap_or(u64::MAX);
        if let Some(at) = self.entries.iter().position(|(cached, _)| *cached == key)
            && let Some((_, old)) = self.entries.remove(at)
        {
            self.bytes = self.bytes.saturating_sub(u64::try_from(old.bytes().len()).unwrap_or(u64::MAX));
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.entry_cap || self.bytes.saturating_add(size) > self.byte_cap)
        {
            if let Some((evicted, old)) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(u64::try_from(old.bytes().len()).unwrap_or(u64::MAX));
                self.drop_hot(&evicted);
            }
        }
        self.bytes = self.bytes.saturating_add(size);
        self.hot.insert(key.path().to_owned(), key.clone());
        self.entries.push_back((key, pixels));
        while self.hot.len() > self.entry_cap {
            self.hot.pop_first();
        }
    }

    /// Forget one hot record when its pixel entry leaves the cache.
    fn drop_hot(&mut self, key: &ThumbnailKey) {
        if self.hot.get(key.path()).is_some_and(|hot| hot == key) {
            self.hot.remove(key.path());
        }
    }

    /// The last key cached for one path, when its kind and box still match.
    #[must_use]
    pub fn hot(&self, path: &Path, kind: ThumbnailKind, box_pixels: ThumbnailBox) -> Option<ThumbnailKey> {
        if self.mode == CacheMode::Off {
            return None;
        }
        let key = self.hot.get(path)?;
        (key.kind() == kind && key.pixels() == box_pixels).then(|| key.clone())
    }

    /// The number of hot path records, for tests.
    #[cfg(test)]
    #[must_use]
    pub fn hot_len(&self) -> usize {
        self.hot.len()
    }

    /// Whether one key already failed.
    #[must_use]
    pub fn is_failed(&self, key: &ThumbnailKey) -> bool {
        self.failures.contains(key)
    }

    /// Record one failure, bounding the sentinel list.
    pub fn mark_failed(&mut self, key: ThumbnailKey) {
        if self.is_failed(&key) {
            return;
        }
        while self.failures.len() >= self.failure_cap {
            self.failures.pop_front();
        }
        self.failures.push_back(key);
    }

    /// The optional disk tier.
    #[must_use]
    pub fn disk(&self) -> Option<&DiskTier> {
        self.disk.as_ref()
    }

    /// Read one key from the disk tier. `Ok(None)` means absent.
    ///
    /// # Errors
    ///
    /// Return [`DiskError`] for a failed or corrupt entry.
    pub fn read_disk(&mut self, key: &ThumbnailKey) -> Result<Option<ThumbnailPixels>, DiskError> {
        if self.mode != CacheMode::Disk {
            return Ok(None);
        }
        match self.disk.as_ref() {
            Some(disk) => disk.read(key),
            None => Ok(None),
        }
    }

    /// Store one raster on disk after caching it in memory.
    pub fn write_disk(&self, key: &ThumbnailKey, pixels: &ThumbnailPixels) {
        if self.mode != CacheMode::Disk {
            return;
        }
        if let Some(disk) = self.disk.as_ref() {
            let _ = disk.write(key, pixels);
        }
    }
}
#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{CACHE_ENTRY_MAX, DiskTier, ThumbnailCache};
    use crate::thumbs::{CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::SystemTime;

    fn key(name: &str) -> ThumbnailKey {
        ThumbnailKey::new(
            PathBuf::from(name),
            Some(Duration::from_secs(1)),
            10,
            ThumbnailBox::clamped(2, 2),
            ThumbnailKind::Image,
        )
    }

    fn pixels(tint: u8) -> Arc<ThumbnailPixels> {
        Arc::new(ThumbnailPixels::from_rgba(2, 2, [tint, 0, 0, 255].repeat(4)).expect("valid pixels"))
    }

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("tfm-thumb-cache-{}-{name}", std::process::id()))
    }

    #[test]
    fn the_byte_cap_evicts_the_least_recently_used_entry() {
        let mut cache = ThumbnailCache::new(32, 8, None);
        let first = key("a.png");
        let second = key("b.png");
        cache.insert(first.clone(), pixels(1));
        cache.insert(second.clone(), pixels(2));
        assert_eq!(cache.len(), 2);

        // 3 x 16 = 48 bytes, so the oldest entry must go.
        cache.insert(key("c.png"), pixels(3));
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&first).is_none());
    }

    #[test]
    fn the_entry_cap_holds_even_when_bytes_allow_more() {
        let mut cache = ThumbnailCache::new(1 << 20, 2, None);
        cache.insert(key("a.png"), pixels(1));
        cache.insert(key("b.png"), pixels(2));
        cache.insert(key("c.png"), pixels(3));
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&key("a.png")).is_none());
    }

    #[test]
    fn a_lookup_refreshes_recency() {
        let mut cache = ThumbnailCache::new(32, 2, None);
        let first = key("a.png");
        cache.insert(first.clone(), pixels(1));
        cache.insert(key("b.png"), pixels(2));
        assert!(cache.get(&first).is_some());

        cache.insert(key("c.png"), pixels(3));
        assert!(cache.get(&first).is_some(), "the touched entry survives");
        assert!(cache.get(&key("b.png")).is_none());
    }

    #[test]
    fn off_mode_keeps_nothing_and_memory_mode_skips_the_disk() {
        let root = temp_root("modes");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let mut cache = ThumbnailCache::new(1024, 4, Some(tier));
        let key = key("a.png");

        cache.set_mode(CacheMode::Off);
        cache.insert(key.clone(), pixels(1));
        assert_eq!(cache.len(), 0);
        assert!(!cache.is_failed(&key));
        cache.write_disk(&key, &pixels(1));
        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 0);

        cache.set_mode(CacheMode::Memory);
        cache.insert(key.clone(), pixels(2));
        assert_eq!(cache.len(), 1);
        cache.write_disk(&key, &pixels(2));
        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 0);

        cache.set_mode(CacheMode::Disk);
        cache.write_disk(&key, &pixels(3));
        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 1);
        assert!(cache.read_disk(&key).expect("the entry reads").is_some());

        cache.set_mode(CacheMode::Memory);
        assert!(cache.read_disk(&key).expect("memory mode skips the disk").is_none());
        cache.set_mode(CacheMode::Off);
        assert!(cache.read_disk(&key).expect("off mode skips the disk").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failures_are_keyed_sentinels() {
        let mut cache = ThumbnailCache::new(16, 2, None);
        cache.mark_failed(key("a.png"));
        assert!(cache.is_failed(&key("a.png")));
        assert!(!cache.is_failed(&key("b.png")));
        cache.mark_failed(key("a.png"));
        assert_eq!(cache.failures_len(), 1, "a repeated failure is not stored twice");
    }

    #[test]
    fn a_corrupt_disk_entry_reads_as_an_error_not_a_miss() {
        let root = temp_root("corrupt");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let key = key("a.png");
        assert!(tier.read(&key).expect("a missing entry is a miss").is_none());

        std::fs::write(tier.path_for(&key), b"not a thumbnail").expect("the corrupt file writes");
        assert!(tier.read(&key).is_err(), "a corrupt entry is not a miss");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_truncated_entry_read_is_a_corrupt_entry() {
        let root = temp_root("truncated-read");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let key = key("a.png");

        std::fs::write(tier.path_for(&key), vec![0_u8; CACHE_ENTRY_MAX + 1]).expect("the oversized file writes");
        let error = tier.read(&key).expect_err("an over-cap read is corrupt, not trusted");
        assert!(error.reason.contains("corrupt"), "{}", error.reason);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_oversized_header_is_a_miss_without_a_panic() {
        let root = temp_root("oversized-header");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let key = ThumbnailKey::new(
            PathBuf::from("a.png"),
            Some(Duration::from_secs(1)),
            10,
            ThumbnailBox::clamped(super::super::MAX_SIDE, super::super::MAX_SIDE),
            ThumbnailKind::Image,
        );
        let mut bytes = b"TFMT".to_vec();
        bytes.extend_from_slice(&super::super::MAX_SIDE.to_le_bytes());
        bytes.extend_from_slice(&super::super::MAX_SIDE.to_le_bytes());
        std::fs::write(tier.path_for(&key), bytes).expect("the header writes");
        assert!(tier.read(&key).is_err(), "the truncated payload is corrupt, not a panic");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_disk_round_trip_preserves_pixels() {
        let root = temp_root("round-trip");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let key = key("a.png");
        let pixels = ThumbnailPixels::from_rgba(2, 2, [9, 8, 7, 255].repeat(4)).expect("valid pixels");
        tier.write(&key, &pixels).expect("the entry writes");

        let loaded = tier.read(&key).expect("the entry reads").expect("the entry exists");
        assert_eq!(loaded, pixels);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_tampered_ratio_is_a_corrupt_entry() {
        let root = temp_root("ratio");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let key = ThumbnailKey::new(
            PathBuf::from("a.png"),
            Some(Duration::from_secs(1)),
            10,
            ThumbnailBox::clamped(4, 4),
            ThumbnailKind::Image,
        );
        let pixels = ThumbnailPixels::from_rgba(4, 2, [1, 2, 3, 255].repeat(8)).expect("valid pixels");
        tier.write(&key, &pixels).expect("the entry writes");

        let path = tier.path_for(&key);
        let mut bytes = std::fs::read(&path).expect("the entry reads");
        bytes[12..16].copy_from_slice(&1_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&2_u32.to_le_bytes());
        std::fs::write(&path, &bytes).expect("the tampered entry writes");

        let error = tier.read(&key).expect_err("the ratio no longer fits the pixels");
        assert_eq!(error.reason, "corrupt thumbnail entry");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fitted_output_smaller_than_the_box_round_trips() {
        let root = temp_root("fitted");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let key = ThumbnailKey::new(
            PathBuf::from("a.png"),
            Some(Duration::from_secs(1)),
            10,
            ThumbnailBox::clamped(4, 4),
            ThumbnailKind::Image,
        );
        let pixels = ThumbnailPixels::from_rgba(4, 2, [1, 2, 3, 255].repeat(8)).expect("valid pixels");
        tier.write(&key, &pixels).expect("the entry writes");
        assert_eq!(tier.read(&key).expect("the entry reads"), Some(pixels));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_removes_a_stale_temp_file_even_under_budget() {
        let root = temp_root("prune-temp");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        let stale = root.join("stale.png.1.2.tmp");
        std::fs::write(&stale, b"half").expect("the temp writes");
        tier.prune(1024);
        assert!(!stale.exists(), "the abandoned temp entry is gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_deletes_the_oldest_entries_to_the_budget() {
        let root = temp_root("prune");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1024).expect("the tier opens");
        for name in ["a.png", "b.png", "c.png"] {
            let key = key(name);
            let pixels = ThumbnailPixels::from_rgba(2, 2, [0, 0, 0, 255].repeat(4)).expect("valid pixels");
            tier.write(&key, &pixels).expect("the entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = SystemTime::now();
        tier.prune(24);
        let remaining = std::fs::read_dir(&root).expect("the directory reads").flatten().count();
        assert!(remaining <= 1, "older entries were pruned, {remaining} remain");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hot_index_answers_only_for_the_same_kind_and_box() {
        let mut cache = ThumbnailCache::new(1 << 20, 8, None);
        let key = key("a.png");
        cache.insert(key.clone(), pixels(1));
        assert_eq!(cache.hot(key.path(), ThumbnailKind::Image, key.pixels()), Some(key.clone()));
        assert_eq!(cache.hot(key.path(), ThumbnailKind::Video, key.pixels()), None);
        assert_eq!(cache.hot(key.path(), ThumbnailKind::Image, ThumbnailBox::clamped(3, 3)), None);
    }

    #[test]
    fn a_hot_record_drops_when_its_pixel_entry_is_evicted() {
        let mut cache = ThumbnailCache::new(32, 8, None);
        let first = key("a.png");
        cache.insert(first.clone(), pixels(1));
        cache.insert(key("b.png"), pixels(2));
        cache.insert(key("c.png"), pixels(3));
        assert_eq!(cache.hot(first.path(), ThumbnailKind::Image, first.pixels()), None);
        assert_eq!(cache.hot_len(), 2);
    }

    #[test]
    fn off_mode_clears_the_hot_index() {
        let mut cache = ThumbnailCache::new(1 << 20, 8, None);
        let key = key("a.png");
        cache.insert(key.clone(), pixels(1));
        assert_eq!(cache.hot_len(), 1);
        cache.set_mode(CacheMode::Off);
        assert_eq!(cache.hot_len(), 0);
        assert_eq!(cache.hot(key.path(), ThumbnailKind::Image, key.pixels()), None);
    }
}
