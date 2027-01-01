//! The bounded pixel cache, failure sentinels, and versioned disk tier.
//!
//! ## Invariants
//!
//! - The decoded-pixel store is a least-recently-used map bounded by both a
//!   byte cap and an entry cap.
//! - A failure sentinel is keyed exactly like the pixels it replaces and is
//!   bounded too.
//! - Every disk write lands through a temporary file and a rename.
//! - A disk removal is gated and updates the shared byte total, so it never
//!   races a persist into a wrong budget.
//! - A disk read distinguishes an absent entry from a failed one.
//! - A disk read is capped, and a truncated read is a corrupt entry.
//! - A disk entry also stores the reduced output ratio, validated exactly
//!   against its pixel dimensions, so mismatched pixels are corrupt even when
//!   the byte count divides evenly.
//! - A disk key hashes every key field, the decoder version, and a format
//!   version, so an old file never decodes as a new key.
//! - The hot path index only names a key whose pixel entry is still cached, and
//!   it drops that record on eviction or on a turn-off.

use super::{CacheMode, Live, SlotToken, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels};
use crate::cache::disk::{ClearReport, DiskError, DiskStore, HashFold};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The disk format version folded into every file name.
const DISK_VERSION: u32 = 3;
/// The on-disk magic.
const MAGIC: &[u8; 4] = b"TFMT";
/// The fixed header: magic, pixel width and height, the reduced ratio, then a
/// short key fingerprint.
const HEADER: usize = 28;
/// The default failure-sentinel bound.
const FAILURE_CAP: usize = 1024;
/// The largest accepted entry file.
const CACHE_ENTRY_MAX: usize = 8 * 1024 * 1024;
/// The startup disk budget in bytes.
pub const DISK_BUDGET: u64 = 256 * 1024 * 1024;

/// The read cap for one key: never below the shared floor, and always enough
/// for the largest raster its own pixel box can hold.
#[must_use]
pub fn entry_cap(key: &ThumbnailKey) -> usize {
    CACHE_ENTRY_MAX.max(HEADER.saturating_add(key.pixels().byte_len()))
}

/// The versioned thumbnail directory.
#[derive(Debug, Clone)]
pub struct DiskTier {
    store: DiskStore,
}

impl DiskTier {
    /// Open or create the directory and prune it to `budget` bytes.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open(root: PathBuf, budget: u64) -> io::Result<Self> {
        Ok(Self { store: DiskStore::open(root, budget, "tfn")? })
    }

    /// Open or create the directory without pruning it.
    ///
    /// The first write runs the budget prune under the store gate, on the
    /// writing worker, so opening the tier on the event thread before the
    /// first frame never scans a directory of up to the entry cap. The root is
    /// still created here, so an unavailable root is still reported.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open_lazy(root: PathBuf, budget: u64) -> io::Result<Self> {
        Ok(Self { store: DiskStore::open_lazy(root, budget, "tfn")? })
    }

    /// The directory root.
    #[must_use]
    pub fn root(&self) -> &Path {
        self.store.root()
    }

    /// The file name one key hashes to.
    #[must_use]
    pub fn file_name(key: &ThumbnailKey) -> String {
        DiskStore::file_name(hash_key(key), "tfn")
    }

    /// The full path one key hashes to.
    #[must_use]
    pub fn path_for(&self, key: &ThumbnailKey) -> PathBuf {
        self.store.path_for(hash_key(key))
    }

    /// Read one key.
    ///
    /// `Ok(None)` means the entry is absent. An I/O or format failure is an
    /// error, so a corrupt file never reads as a miss and is retried as a
    /// decode instead of being trusted.
    ///
    /// The read cap is the largest entry this key can legitimately produce, so
    /// a raster the write path accepted is always readable back.
    ///
    /// # Errors
    ///
    /// Return [`DiskError`] when the file exists but cannot be read, is over
    /// the entry cap, or cannot be parsed.
    pub fn read(&self, key: &ThumbnailKey) -> Result<Option<ThumbnailPixels>, DiskError> {
        let Some(bytes) = self.store.read(hash_key(key), entry_cap(key))? else {
            return Ok(None);
        };
        parse(&bytes, key).map(Some).ok_or_else(|| DiskError::new("corrupt thumbnail entry"))
    }

    /// Write one key atomically.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write(&self, key: &ThumbnailKey, pixels: &ThumbnailPixels) -> io::Result<()> {
        self.write_guarded(key, pixels, || true)
    }

    /// Remove one entry whose read failed, so a corrupt file is not re-read and
    /// re-decoded on every later visit.
    ///
    /// The removal goes through the store's gate and subtracts the entry from
    /// its tracked total, so it cannot race a concurrent persist into a wrong
    /// budget.
    pub fn remove(&self, key: &ThumbnailKey) {
        let _ = self.store.remove(hash_key(key));
    }

    /// Write one key atomically unless `keep` says the write is stale.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write_guarded(
        &self,
        key: &ThumbnailKey,
        pixels: &ThumbnailPixels,
        keep: impl FnOnce() -> bool,
    ) -> io::Result<()> {
        let header = header(key, pixels)?;
        // A raster this key could never read back is not persisted, so the
        // write path can never create an entry the read path rejects.
        if pixels.width() > key.pixels().width()
            || pixels.height() > key.pixels().height()
            || header.len().saturating_add(pixels.bytes().len()) > entry_cap(key)
        {
            return Ok(());
        }
        self.store.write_guarded_parts(hash_key(key), &[&header, pixels.bytes()], keep)
    }

    /// Remove every thumbnail entry and abandoned temp file.
    ///
    /// # Errors
    ///
    /// Return the I/O failure of an unreadable directory or a failed unlink.
    pub fn clear(&self) -> io::Result<ClearReport> {
        self.store.clear()
    }

    /// Delete the oldest entries until the directory is under `budget`.
    pub fn prune(&self, budget: u64) {
        self.store.prune(budget);
    }
}

/// Fold every key field into one stable hash.
fn hash_key(key: &ThumbnailKey) -> u64 {
    let mut hash = HashFold::new();
    hash.feed(DISK_VERSION.to_le_bytes().as_slice());
    hash.feed(key.decoder().to_le_bytes().as_slice());
    hash.feed(match key.kind() {
        ThumbnailKind::Image => b"image",
        ThumbnailKind::Video => b"video",
        ThumbnailKind::Svg => b"svg",
    });
    hash.feed(key.size().to_le_bytes().as_slice());
    hash.feed(key.pixels().width().to_le_bytes().as_slice());
    hash.feed(key.pixels().height().to_le_bytes().as_slice());
    match key.modified() {
        Some(modified) => hash.feed(modified.as_nanos().to_le_bytes().as_slice()),
        None => hash.feed(b"none"),
    }
    hash.feed(key.path().as_os_str().as_encoded_bytes());
    hash.finish()
}

/// A short second identity stored inside the entry body.
///
/// The file name is one 64-bit fold, so a name collision would otherwise serve
/// another key's pixels. This folds the same fields in a different order with a
/// domain prefix, so both would have to collide at once.
fn fingerprint(key: &ThumbnailKey) -> u64 {
    let mut hash = HashFold::new();
    hash.feed(b"tfm-thumb-fingerprint");
    hash.feed(key.path().as_os_str().as_encoded_bytes());
    hash.feed(match key.kind() {
        ThumbnailKind::Image => b"image",
        ThumbnailKind::Video => b"video",
        ThumbnailKind::Svg => b"svg",
    });
    hash.feed(key.pixels().height().to_le_bytes().as_slice());
    hash.feed(key.pixels().width().to_le_bytes().as_slice());
    hash.feed(key.size().to_le_bytes().as_slice());
    match key.modified() {
        Some(modified) => hash.feed(modified.as_nanos().to_le_bytes().as_slice()),
        None => hash.feed(b"none"),
    }
    hash.feed(key.decoder().to_le_bytes().as_slice());
    hash.finish()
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

/// The fixed entry header: magic, pixel size, the reduced source ratio, and the
/// short key fingerprint.
///
/// It is built in one stack array and written beside the borrowed pixels, so a
/// persist never copies the raster into a second buffer. The cursor writes are
/// bounds checked; the array is exactly the sum of the fields.
fn header(key: &ThumbnailKey, pixels: &ThumbnailPixels) -> io::Result<[u8; HEADER]> {
    use std::io::Write as _;
    let (ratio_width, ratio_height) = reduced_ratio(pixels.width(), pixels.height());
    let mut header = [0_u8; HEADER];
    let mut rest = header.as_mut_slice();
    rest.write_all(MAGIC)?;
    rest.write_all(&pixels.width().to_le_bytes())?;
    rest.write_all(&pixels.height().to_le_bytes())?;
    rest.write_all(&ratio_width.to_le_bytes())?;
    rest.write_all(&ratio_height.to_le_bytes())?;
    rest.write_all(&fingerprint(key).to_le_bytes())?;
    Ok(header)
}

fn parse(bytes: &[u8], key: &ThumbnailKey) -> Option<ThumbnailPixels> {
    if bytes.get(..4)? != MAGIC {
        return None;
    }
    let width = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?);
    let height = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?);
    let ratio_width = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let ratio_height = u32::from_le_bytes(bytes.get(16..20)?.try_into().ok()?);
    let stored = u64::from_le_bytes(bytes.get(20..28)?.try_into().ok()?);
    if stored != fingerprint(key) {
        return None;
    }
    // The producer keeps the source aspect, so the stored pixels are at most
    // the requested box, often smaller. Only the box is in the key.
    if width == 0 || height == 0 || width > key.pixels().width() || height > key.pixels().height() {
        return None;
    }
    if reduced_ratio(width, height) != (ratio_width, ratio_height) {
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
    /// The last key cached per path, most recently inserted last.
    hot: BTreeMap<PathBuf, ThumbnailKey>,
    /// Insertion order of `hot`, so eviction drops the oldest record, not the
    /// lexicographically first path.
    hot_order: VecDeque<PathBuf>,
    disk: Option<DiskTier>,
    /// Cancelled by every clear and replaced with a fresh token, so a queued
    /// persist can tell whether a clear happened after it was enqueued.
    clear: Arc<SlotToken>,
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
            .field("hot_order", &self.hot_order.len())
            .field("disk", &self.disk.is_some())
            .field("clear_cancelled", &self.clear.is_cancelled())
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
            hot_order: VecDeque::new(),
            disk,
            clear: SlotToken::new(),
        }
    }

    /// The cache mode.
    #[must_use]
    pub const fn mode(&self) -> CacheMode {
        self.mode
    }

    /// Replace the cache mode. Turning it off frees the decoded pixels and the
    /// failure sentinels, so a later session never inherits them.
    pub fn set_mode(&mut self, mode: CacheMode) {
        if mode == CacheMode::Off {
            self.entries.clear();
            self.bytes = 0;
            self.hot.clear();
            self.hot_order.clear();
            self.failures.clear();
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
        // One entry larger than the whole byte cap would overshoot it forever;
        // refuse it before evicting anything, so it cannot flush the cache.
        if size > self.byte_cap {
            return;
        }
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
        let path = key.path().to_owned();
        if self.hot.insert(path.clone(), key.clone()).is_some() {
            self.hot_order.retain(|existing| existing != &path);
        }
        self.hot_order.push_back(path);
        self.entries.push_back((key, pixels));
        while self.hot.len() > self.entry_cap {
            let Some(oldest) = self.hot_order.pop_front() else {
                break;
            };
            self.hot.remove(&oldest);
        }
    }

    /// Forget one hot record when its pixel entry leaves the cache.
    fn drop_hot(&mut self, key: &ThumbnailKey) {
        if self.hot.get(key.path()).is_some_and(|hot| hot == key) {
            self.hot.remove(key.path());
            self.hot_order.retain(|existing| existing != key.path());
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
    ///
    /// `Off` keeps no cache state at all, so it stores no sentinel a later
    /// `Memory` or `Disk` session would wrongly trust.
    pub fn mark_failed(&mut self, key: ThumbnailKey) {
        if self.mode == CacheMode::Off || self.is_failed(&key) {
            return;
        }
        while self.failures.len() >= self.failure_cap {
            self.failures.pop_front();
        }
        self.failures.push_back(key);
    }

    /// Forget every failure sentinel, so a changed policy retries them.
    pub fn clear_failures(&mut self) {
        self.failures.clear();
    }

    /// The optional disk tier.
    #[must_use]
    pub fn disk(&self) -> Option<&DiskTier> {
        self.disk.as_ref()
    }

    /// A guard that a queued persist re-checks under the disk gate.
    ///
    /// It is tied to the cache's clear cycle, not to the slot that produced the
    /// pixels: the slot token is cancelled when the owner becomes ready, while
    /// the persist still has valid work to write.
    #[must_use]
    pub fn persist_guard(&self) -> Live {
        Live::new(Arc::clone(&self.clear))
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

    /// Drop every in-memory raster, hot record, and failure sentinel, then
    /// clear the disk tier. The mode and the disk handle are kept.
    ///
    /// Memory is gone even when the disk reports an error, so the caller can
    /// show the failure without leaving stale pixels behind.
    ///
    /// # Errors
    ///
    /// Return the disk clear failure; the in-memory state is already empty.
    pub fn clear(&mut self) -> io::Result<ClearReport> {
        match self.clear_memory() {
            Some(disk) => disk.clear(),
            None => Ok(ClearReport::default()),
        }
    }

    /// Drop every in-memory raster, hot record, and failure sentinel, and
    /// cancel the current clear token.
    ///
    /// Returns the disk tier to clear once the caller has released the cache
    /// lock, so the directory scan never blocks workers that only need the
    /// in-memory cache. The token is cancelled here, before the disk clear, so
    /// a persist enqueued earlier observes the stale guard under the disk gate.
    /// The mode and the disk handle stay.
    pub fn clear_memory(&mut self) -> Option<DiskTier> {
        self.entries.clear();
        self.bytes = 0;
        self.hot.clear();
        self.hot_order.clear();
        self.failures.clear();
        // A persist enqueued before this point re-checks the old token under
        // the gate; a persist enqueued later gets the fresh one, and no stale
        // CPU insert can enqueue after the clear.
        self.clear.cancel();
        self.clear = SlotToken::new();
        self.disk.clone()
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
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let key = key("a.png");
        let pixels = ThumbnailPixels::from_rgba(2, 2, [9, 8, 7, 255].repeat(4)).expect("valid pixels");
        tier.write(&key, &pixels).expect("the entry writes");

        let loaded = tier.read(&key).expect("the entry reads").expect("the entry exists");
        assert_eq!(loaded, pixels);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_lazy_tier_open_defers_the_prune_to_the_first_write() {
        let root = temp_root("lazy-tier");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the root is created");
        let older = key("older-a.png");
        let newer_seed = key("older-b.png");
        // Two seeded entries of eight bytes each: together they exceed the
        // budget, but either one alone fits it.
        for seeded in [&older, &newer_seed] {
            std::fs::write(root.join(DiskTier::file_name(seeded)), [0_u8; 8]).expect("the seeded entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }

        // A real 2x2 entry is the 28-byte header plus 16 pixel bytes, so this
        // budget holds one real entry but not the seeded pair.
        let budget = crate::cache::disk::ENTRY_OVERHEAD + 44;
        let tier = DiskTier::open_lazy(root.clone(), budget).expect("the tier opens lazily");
        assert_eq!(
            std::fs::read_dir(&root).expect("the directory reads").flatten().count(),
            2,
            "a lazy open scans and prunes nothing"
        );

        let fresh_key = key("fresh.png");
        let fresh_pixels = ThumbnailPixels::from_rgba(2, 2, [7, 0, 0, 255].repeat(4)).expect("valid pixels");
        tier.write_guarded(&fresh_key, &fresh_pixels, || true).expect("the first write runs");

        assert!(!tier.path_for(&older).exists(), "the oldest seeded entry was evicted by the deferred prune");
        assert!(!tier.path_for(&newer_seed).exists(), "the remaining seed was evicted by the write-time prune");
        assert_eq!(
            std::fs::read_dir(&root).expect("the directory reads").flatten().count(),
            1,
            "only the freshly written entry remains"
        );
        let loaded = tier.read(&fresh_key).expect("the entry reads").expect("the fresh entry exists");
        assert_eq!(loaded, fresh_pixels);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_large_raster_round_trips() {
        let root = temp_root("large-round-trip");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 64 * 1024 * 1024).expect("the tier opens");
        let key = ThumbnailKey::new(
            PathBuf::from("big.png"),
            Some(Duration::from_secs(1)),
            10,
            ThumbnailBox::clamped(1500, 1500),
            ThumbnailKind::Image,
        );
        let side = 1500_usize;
        let pixels = ThumbnailPixels::from_rgba(1500, 1500, vec![7_u8; side * side * 4]).expect("valid pixels");
        assert!(pixels.bytes().len() > CACHE_ENTRY_MAX, "the fixture is larger than the shared floor");

        tier.write(&key, &pixels).expect("the entry writes");

        let loaded = tier.read(&key).expect("the entry reads").expect("the entry exists");
        assert_eq!(loaded, pixels, "a raster the write path accepted is readable back");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_tampered_fingerprint_is_a_corrupt_entry() {
        let root = temp_root("fingerprint");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let key = key("a.png");
        tier.write(&key, &pixels(1)).expect("the entry writes");

        let path = tier.path_for(&key);
        let mut bytes = std::fs::read(&path).expect("the entry reads");
        let stored = u64::from_le_bytes(bytes[20..28].try_into().expect("the fingerprint field"));
        bytes[20..28].copy_from_slice(&stored.wrapping_add(1).to_le_bytes());
        std::fs::write(&path, &bytes).expect("the tampered entry writes");

        let error = tier.read(&key).expect_err("the fingerprint no longer matches the key");
        assert_eq!(error.reason, "corrupt thumbnail entry");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clearing_failures_retries_the_same_key() {
        let mut cache = ThumbnailCache::new(16, 2, None);
        let key = key("a.png");
        cache.mark_failed(key.clone());
        assert!(cache.is_failed(&key));
        cache.clear_failures();
        assert!(!cache.is_failed(&key), "a changed policy retries a sentinel failure");
    }

    #[test]
    fn a_tampered_ratio_is_a_corrupt_entry() {
        let root = temp_root("ratio");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
    fn a_non_reduced_ratio_is_a_corrupt_entry() {
        let root = temp_root("ratio-reduced");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
        bytes[12..16].copy_from_slice(&4_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&2_u32.to_le_bytes());
        std::fs::write(&path, &bytes).expect("the tampered entry writes");

        assert!(tier.read(&key).is_err(), "the stored ratio must be the exact reduced ratio");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fitted_output_smaller_than_the_box_round_trips() {
        let root = temp_root("fitted");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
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
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let stale = root.join("stale.png.1.2.tmp");
        std::fs::write(&stale, b"half").expect("the temp writes");
        let file = std::fs::OpenOptions::new().write(true).open(&stale).expect("the temp opens");
        let old = SystemTime::now().checked_sub(Duration::from_secs(3600)).expect("an old time");
        file.set_times(std::fs::FileTimes::new().set_modified(old)).expect("the old time writes");
        tier.prune(1024);
        assert!(!stale.exists(), "the abandoned temp entry is gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_deletes_the_oldest_entries_to_the_budget() {
        let root = temp_root("prune");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        for name in ["a.png", "b.png", "c.png"] {
            let key = key(name);
            let pixels = ThumbnailPixels::from_rgba(2, 2, [0, 0, 0, 255].repeat(4)).expect("valid pixels");
            tier.write(&key, &pixels).expect("the entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = SystemTime::now();
        tier.prune(crate::cache::disk::ENTRY_OVERHEAD + 44);
        let remaining = std::fs::read_dir(&root).expect("the directory reads").flatten().count();
        assert_eq!(remaining, 1, "older entries were pruned, {remaining} remain");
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

    #[test]
    fn clear_empties_memory_and_disk_but_keeps_the_mode_and_tier() {
        let root = temp_root("clear");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        let key = key("a.png");
        cache.insert(key.clone(), pixels(1));
        cache.mark_failed(key.clone());
        cache.write_disk(&key, &pixels(1));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.failures_len(), 1);
        assert_eq!(cache.hot_len(), 1);
        let stale = cache.persist_guard();

        let report = cache.clear().expect("the clear runs");

        assert_eq!(report.entries, 1, "one disk entry was removed");
        assert!(stale.is_cancelled(), "a persist enqueued before the clear is stale");
        assert!(!cache.persist_guard().is_cancelled(), "the next persist gets a fresh guard");
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
        assert_eq!(cache.failures_len(), 0);
        assert_eq!(cache.hot_len(), 0);
        assert_eq!(cache.mode(), CacheMode::Disk, "the mode is untouched");
        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 0);

        cache
            .disk()
            .expect("the tier stays")
            .write_guarded(&key, &pixels(2), || !stale.is_cancelled())
            .expect("the stale write returns");
        assert_eq!(
            std::fs::read_dir(&root).expect("the dir reads").flatten().count(),
            0,
            "the stale persist is dropped"
        );

        cache.write_disk(&key, &pixels(2));
        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 1, "the tier still writes");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clear_memory_defers_the_disk_scan_to_the_returned_tier() {
        let root = temp_root("clear-memory");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        let key = key("a.png");
        cache.insert(key.clone(), pixels(1));
        cache.mark_failed(key.clone());
        cache.write_disk(&key, &pixels(1));
        let stale = cache.persist_guard();

        let disk = cache.clear_memory().expect("the tier is kept");

        assert!(stale.is_cancelled(), "the token is cancelled before the disk clear");
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.failures_len(), 0);
        assert_eq!(cache.hot_len(), 0);
        assert_eq!(
            std::fs::read_dir(&root).expect("the dir reads").flatten().count(),
            1,
            "the disk entry survives until the caller clears it"
        );

        let report = disk.clear().expect("the disk clear runs");

        assert_eq!(report.entries, 1);
        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stale_persist_writes_no_file() {
        let root = temp_root("stale-persist");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");

        tier.write_guarded(&key("a.png"), &pixels(1), || false).expect("the guarded write returns");

        assert_eq!(std::fs::read_dir(&root).expect("the dir reads").flatten().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hot_index_evicts_the_oldest_insert_not_the_first_path() {
        let mut cache = ThumbnailCache::new(1 << 20, 2, None);
        let older = key("b.png");
        let newer = key("a.png");
        cache.insert(older.clone(), pixels(1));
        cache.insert(newer.clone(), pixels(2));
        cache.insert(key("c.png"), pixels(3));

        assert_eq!(
            cache.hot(older.path(), ThumbnailKind::Image, older.pixels()),
            None,
            "the first inserted record is evicted even though its path sorts last"
        );
        assert!(cache.hot(newer.path(), ThumbnailKind::Image, newer.pixels()).is_some(), "the newer record stays");
    }

    #[test]
    fn one_entry_over_the_byte_cap_is_not_kept() {
        let mut cache = ThumbnailCache::new(8, 8, None);
        cache.insert(key("a.png"), pixels(1));

        assert_eq!(cache.len(), 0, "a single over-cap raster is refused instead of overshooting forever");
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn an_oversized_raster_does_not_flush_the_cache() {
        let mut cache = ThumbnailCache::new(32, 8, None);
        cache.insert(key("a.png"), pixels(1));
        cache.insert(key("b.png"), pixels(2));
        assert_eq!((cache.len(), cache.bytes()), (2, 32));

        // 3 x 3 x 4 = 36 bytes, over the 32-byte cap.
        let oversized = Arc::new(ThumbnailPixels::from_rgba(3, 3, [7_u8; 36].to_vec()).expect("valid pixels"));
        cache.insert(key("c.png"), oversized);

        assert_eq!(cache.len(), 2, "the oversized raster is refused without evicting anything");
        assert_eq!(cache.bytes(), 32);
        assert!(cache.get(&key("a.png")).is_some(), "the oldest entry survives");
    }

    #[test]
    fn removing_a_corrupt_entry_leaves_a_miss() {
        let root = temp_root("remove-corrupt");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let key = key("a.png");
        std::fs::write(tier.path_for(&key), b"not a thumbnail").expect("the corrupt file writes");
        assert!(tier.read(&key).is_err(), "the corrupt entry is an error");

        tier.remove(&key);

        assert!(tier.read(&key).expect("the entry reads").is_none(), "the corrupt entry is gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_an_entry_subtracts_it_from_the_tracked_total() {
        let root = temp_root("remove-total");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let key = key("a.png");
        tier.write(&key, &pixels(1)).expect("the entry writes");
        assert!(tier.store.tracked_total() > 0);

        tier.remove(&key);

        assert_eq!(tier.store.tracked_total(), 0, "the removed entry leaves the budget");
        assert!(tier.read(&key).expect("the entry reads").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_removal_after_a_clear_keeps_the_total_at_zero() {
        let root = temp_root("remove-after-clear");
        let _ = std::fs::remove_dir_all(&root);
        let tier = DiskTier::open(root.clone(), 1 << 20).expect("the tier opens");
        let key = key("a.png");
        tier.write(&key, &pixels(1)).expect("the entry writes");
        tier.clear().expect("the clear runs");

        tier.remove(&key);

        assert_eq!(tier.store.tracked_total(), 0, "a removal after the clear never underflows");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn off_mode_stores_no_failure_sentinel() {
        let mut cache = ThumbnailCache::new(1 << 20, 8, None);
        let key = key("a.png");
        cache.set_mode(CacheMode::Off);
        cache.mark_failed(key.clone());
        cache.set_mode(CacheMode::Memory);

        assert!(!cache.is_failed(&key), "an off session leaves no sentinel for the next one");
        assert_eq!(cache.failures_len(), 0);
    }

    #[test]
    fn entering_off_drops_the_failure_sentinels() {
        let mut cache = ThumbnailCache::new(1 << 20, 8, None);
        let key = key("a.png");
        cache.mark_failed(key.clone());
        assert_eq!(cache.failures_len(), 1);

        cache.set_mode(CacheMode::Off);
        cache.set_mode(CacheMode::Disk);

        assert!(!cache.is_failed(&key), "a later session does not inherit the old failure");
    }
}
