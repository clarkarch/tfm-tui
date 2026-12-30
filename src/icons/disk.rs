//! The bounded, versioned disk tier for normalized icon coverage.
//!
//! ## Invariants
//!
//! - An entry name is the [`RasterKey::disk_hash`] in hex with a `.tfi`
//!   suffix.
//! - An entry body is the `TFMI` magic, its layout version, the stored box, a
//!   short key fingerprint, then exactly the alpha run the key's pixel box
//!   implies.
//! - A short read, a wrong magic or version, an over-box dimension, a
//!   fingerprint that does not match the key, or a length that does not match
//!   the key is corrupt and reads as a miss.
//! - Every write lands through a temporary file and a rename.
//! - The budget prune deletes oldest files first and always removes stale
//!   temporary files.
//! - A lazy open defers the budget prune to the first write, so opening a tier
//!   on the event thread never scans it.
//! - The budget is fixed; the tier does not grow with a settings row.

use super::raster::Coverage;
use super::state::RasterKey;
use crate::cache::disk::{ClearReport, DiskError, DiskStore};
use std::io;
use std::path::{Path, PathBuf};

/// The fixed icon disk budget.
pub const ICON_DISK_BUDGET: u64 = 8 * 1024 * 1024;

/// The largest accepted entry file.
pub const ICON_ENTRY_MAX: usize = 1 << 20;

/// The disk layout version, folded into the name and stored in the body.
const DISK_VERSION: u32 = 4;

/// The layout marker the key hash starts with.
pub(super) const ICON_DISK_LAYOUT: &[u8] = &[3, 0, 0, 0];

/// The on-disk magic.
const MAGIC: &[u8; 4] = b"TFMI";

/// The fixed header: magic, version, width, height, then a short fingerprint.
const HEADER: usize = 24;

/// The versioned icon coverage directory.
#[derive(Debug, Clone)]
pub struct IconDiskTier {
    store: DiskStore,
}

impl IconDiskTier {
    /// Open or create the directory and prune it to the icon budget.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open(root: PathBuf) -> io::Result<Self> {
        Ok(Self { store: DiskStore::open(root, ICON_DISK_BUDGET, "tfi")? })
    }

    /// Open or create the directory without pruning it.
    ///
    /// The first write runs the budget prune under the store gate, so a cache
    /// mode change on the event thread never scans the tier. The root is still
    /// created and opened here, so an unavailable root is still reported.
    ///
    /// # Errors
    ///
    /// Return the directory failure when it cannot be created.
    pub fn open_lazy(root: PathBuf) -> io::Result<Self> {
        Ok(Self { store: DiskStore::open_lazy(root, ICON_DISK_BUDGET, "tfi")? })
    }

    /// The directory root.
    #[must_use]
    pub fn root(&self) -> &Path {
        self.store.root()
    }

    /// The file name one key hashes to.
    #[must_use]
    pub fn file_name(key: &RasterKey) -> String {
        DiskStore::file_name(key.disk_hash(), "tfi")
    }

    /// The full path one key hashes to.
    #[must_use]
    pub fn path_for(&self, key: &RasterKey) -> PathBuf {
        self.store.path_for(key.disk_hash())
    }

    /// Read one key.
    ///
    /// `Ok(None)` means the entry is absent. A failed read, a corrupt body, or
    /// an over-box length is an error, and the caller treats it as a miss.
    ///
    /// # Errors
    ///
    /// Return [`DiskError`] when the file exists but cannot be read, is over
    /// the entry cap, or cannot be parsed.
    pub fn read_coverage(&self, key: &RasterKey) -> Result<Option<Coverage>, DiskError> {
        let Some(bytes) = self.store.read(key.disk_hash(), ICON_ENTRY_MAX)? else {
            return Ok(None);
        };
        parse(&bytes, key).map(Some).ok_or_else(|| DiskError::new("corrupt icon entry"))
    }

    /// Write one coverage entry atomically.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write_coverage(&self, key: &RasterKey, coverage: &Coverage) -> io::Result<()> {
        self.write_coverage_guarded(key, coverage, || true)
    }

    /// Write one coverage entry atomically unless `keep` says it is stale.
    ///
    /// # Errors
    ///
    /// Return the I/O failure when the directory, the temporary file, or the
    /// rename fails.
    pub fn write_coverage_guarded(
        &self,
        key: &RasterKey,
        coverage: &Coverage,
        keep: impl FnOnce() -> bool,
    ) -> io::Result<()> {
        use std::io::Write as _;
        // The header is built in one stack array and written beside the borrowed
        // alpha run, so a persist never copies the coverage into a second buffer.
        let mut header = [0_u8; HEADER];
        let mut rest = header.as_mut_slice();
        rest.write_all(MAGIC)?;
        rest.write_all(&DISK_VERSION.to_le_bytes())?;
        rest.write_all(&coverage.width().to_le_bytes())?;
        rest.write_all(&coverage.height().to_le_bytes())?;
        rest.write_all(&fingerprint(key).to_le_bytes())?;
        self.store.write_guarded_parts(key.disk_hash(), &[&header, coverage.alpha()], keep)
    }

    /// Remove every icon entry and abandoned temp file from the open tier.
    ///
    /// # Errors
    ///
    /// Return the I/O failure of an unreadable directory or a failed unlink.
    pub fn clear(&self) -> io::Result<ClearReport> {
        self.store.clear()
    }

    /// Clear one icon root that has no open tier, without pruning it.
    ///
    /// # Errors
    ///
    /// Return the I/O failure of an unreadable directory or a failed unlink.
    pub fn clear_root(root: PathBuf) -> io::Result<ClearReport> {
        DiskStore::clear_at(root, "tfi")
    }

    /// Delete the oldest entries until the directory is under the budget.
    pub fn prune(&self) {
        self.store.prune(ICON_DISK_BUDGET);
    }
}

/// A short second identity stored inside the entry body.
///
/// The file name is one 64-bit fold, so a name collision would otherwise serve
/// another key's coverage. This folds the same fields in a different order with
/// a domain prefix, so both would have to collide at once.
fn fingerprint(key: &RasterKey) -> u64 {
    use crate::cache::disk::HashFold;
    let mut hash = HashFold::new();
    hash.feed(b"tfm-icon-fingerprint");
    hash.feed(key.font_version().as_bytes());
    hash.feed(key.pixel_box().height().to_le_bytes().as_slice());
    hash.feed(key.pixel_box().width().to_le_bytes().as_slice());
    hash.feed(key.frame().as_str().as_bytes());
    hash.feed(key.renderer_version().to_le_bytes().as_slice());
    key.recipe().feed_hash(&mut hash);
    hash.finish()
}

fn parse(bytes: &[u8], key: &RasterKey) -> Option<Coverage> {
    if bytes.get(..4)? != MAGIC {
        return None;
    }
    if u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) != DISK_VERSION {
        return None;
    }
    let width = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?);
    let height = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let stored = u64::from_le_bytes(bytes.get(16..24)?.try_into().ok()?);
    if stored != fingerprint(key) {
        return None;
    }
    let box_pixels = key.pixel_box();
    if width != box_pixels.width() || height != box_pixels.height() {
        return None;
    }
    let expected = usize::try_from(width).ok()?.saturating_mul(usize::try_from(height).ok()?);
    let end = HEADER.saturating_add(expected);
    if bytes.len() != end {
        return None;
    }
    Coverage::from_alpha(width, height, bytes.get(HEADER..)?.to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::IconDiskTier;
    use crate::cache::disk::DiskStore;
    use crate::icons::effect::ArtFrame;
    use crate::icons::raster::{Coverage, PixelBox};
    use crate::icons::state::RasterKey;
    use crate::icons::{FileCategory, IconRecipe};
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
            let path = std::env::temp_dir().join(format!("tfm-icon-disk-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn key(extension: &str, width: u32, height: u32) -> RasterKey {
        let recipe = IconRecipe::ProceduralFile { extension: extension.to_owned(), category: FileCategory::Code };
        RasterKey::new(&recipe, PixelBox::new(width, height).expect("the box is valid"), ArtFrame::Full, "font-1", 2)
    }

    fn coverage(width: u32, height: u32) -> Coverage {
        let len = usize::try_from(width).unwrap_or_default() * usize::try_from(height).unwrap_or_default();
        Coverage::from_alpha(width, height, vec![9_u8; len]).expect("the coverage is valid")
    }

    fn tier(root: &TempRoot) -> IconDiskTier {
        IconDiskTier::open(root.path.clone()).expect("the tier opens")
    }

    #[test]
    fn a_fixed_key_hashes_to_a_fixed_name() {
        let key = key("rs", 8, 16);
        assert_eq!(IconDiskTier::file_name(&key), "084ef6dc3974514c.tfi");
    }

    #[test]
    fn distinct_recipe_identities_hash_to_distinct_names() {
        let first = key("rs", 8, 16);
        let other_category = RasterKey::new(
            &IconRecipe::ProceduralFile { extension: "rs".to_owned(), category: FileCategory::Generic },
            PixelBox::new(8, 16).expect("the box is valid"),
            ArtFrame::Full,
            "font-1",
            2,
        );
        assert_ne!(IconDiskTier::file_name(&first), IconDiskTier::file_name(&other_category));
    }

    #[test]
    fn frame_changes_the_coverage_key_and_disk_hash() {
        let recipe = IconRecipe::ProceduralFile { extension: "rs".to_owned(), category: FileCategory::Code };
        let box_ = PixelBox::new(8, 16).expect("the box is valid");
        let full = RasterKey::new(&recipe, box_, ArtFrame::Full, "font-1", 2);
        let inset = RasterKey::new(&recipe, box_, ArtFrame::EffectInset, "font-1", 2);
        assert_ne!(full, inset);
        assert_ne!(full.disk_hash(), inset.disk_hash());
        assert_ne!(IconDiskTier::file_name(&full), IconDiskTier::file_name(&inset));
    }

    #[test]
    fn effect_frame_coverage_round_trips_through_disk() {
        let root = TempRoot::new("effect-frame");
        let tier = tier(&root);
        let recipe = IconRecipe::ProceduralFile { extension: "rs".to_owned(), category: FileCategory::Code };
        let key = RasterKey::new(
            &recipe,
            PixelBox::new(8, 16).expect("the box is valid"),
            ArtFrame::EffectInset,
            "font-3",
            3,
        );
        tier.write_coverage(&key, &coverage(8, 16)).expect("the entry writes");
        let loaded = tier.read_coverage(&key).expect("the entry reads").expect("the entry exists");
        assert_eq!(loaded, coverage(8, 16));
    }

    #[test]
    fn a_round_trip_preserves_the_alpha_run() {
        let root = TempRoot::new("round-trip");
        let tier = tier(&root);
        let key = key("rs", 8, 16);
        assert!(tier.read_coverage(&key).expect("the miss reads").is_none());
        tier.write_coverage(&key, &coverage(8, 16)).expect("the entry writes");
        let loaded = tier.read_coverage(&key).expect("the entry reads").expect("the entry exists");
        assert_eq!(loaded, coverage(8, 16));
    }

    #[test]
    fn a_wrong_magic_is_corrupt() {
        let root = TempRoot::new("magic");
        let tier = tier(&root);
        let key = key("rs", 2, 2);
        tier.write_coverage(&key, &coverage(2, 2)).expect("the entry writes");
        let path = tier.path_for(&key);
        let mut bytes = std::fs::read(&path).expect("the entry reads");
        bytes[0..4].copy_from_slice(b"XXXX");
        std::fs::write(&path, &bytes).expect("the corrupt entry writes");
        assert!(tier.read_coverage(&key).is_err());
    }

    #[test]
    fn wrong_dimensions_and_a_short_body_are_corrupt() {
        let root = TempRoot::new("dimensions");
        let tier = tier(&root);
        let key = key("rs", 4, 4);
        tier.write_coverage(&key, &coverage(4, 4)).expect("the entry writes");
        let path = tier.path_for(&key);

        let mut bytes = std::fs::read(&path).expect("the entry reads");
        bytes[8..12].copy_from_slice(&9_u32.to_le_bytes());
        std::fs::write(&path, &bytes).expect("the corrupt entry writes");
        assert!(tier.read_coverage(&key).is_err());

        tier.write_coverage(&key, &coverage(4, 4)).expect("the entry rewrites");
        let mut bytes = std::fs::read(&path).expect("the entry reads");
        bytes.truncate(bytes.len() - 1);
        std::fs::write(&path, &bytes).expect("the short entry writes");
        assert!(tier.read_coverage(&key).is_err());
    }

    #[test]
    fn a_tampered_fingerprint_is_corrupt() {
        let root = TempRoot::new("fingerprint");
        let tier = tier(&root);
        let key = key("rs", 4, 4);
        tier.write_coverage(&key, &coverage(4, 4)).expect("the entry writes");
        let path = tier.path_for(&key);
        let mut bytes = std::fs::read(&path).expect("the entry reads");
        let stored = u64::from_le_bytes(bytes[16..24].try_into().expect("the fingerprint field"));
        bytes[16..24].copy_from_slice(&stored.wrapping_add(1).to_le_bytes());
        std::fs::write(&path, &bytes).expect("the tampered entry writes");
        assert!(tier.read_coverage(&key).is_err(), "a fingerprint mismatch is not a hit");
    }

    #[test]
    fn an_abandoned_temp_file_is_pruned() {
        let root = TempRoot::new("temp");
        let tier = tier(&root);
        let stale = tier.root().join("stale.1.2.tmp");
        std::fs::write(&stale, b"half").expect("the temp writes");
        let file = std::fs::OpenOptions::new().write(true).open(&stale).expect("the temp opens");
        let old = std::time::SystemTime::now().checked_sub(Duration::from_secs(3600)).expect("an old time");
        file.set_times(std::fs::FileTimes::new().set_modified(old)).expect("the old time writes");
        tier.prune();
        assert!(!stale.exists());
    }

    #[test]
    fn an_over_budget_prune_keeps_the_newest_entry() {
        let root = TempRoot::new("prune");
        let tier = tier(&root);
        let entries: Vec<_> = (0..3).map(|index| (key(&format!("e{index}"), 8, 8), coverage(8, 8))).collect();
        for (key, coverage) in &entries {
            tier.write_coverage(key, coverage).expect("the entry writes");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Each body is 24 + 64 bytes; keep only the newest under a tiny budget.
        let _store = DiskStore::open(root.path.clone(), crate::cache::disk::ENTRY_OVERHEAD + 88, "tfi")
            .expect("the store opens");
        let remaining = std::fs::read_dir(tier.root()).expect("the directory reads").flatten().count();
        assert_eq!(remaining, 1, "only the newest entry stays");
        let (newest, _) = entries.get(2).expect("the newest entry exists");
        assert!(tier.read_coverage(newest).expect("the newest reads").is_some());
    }

    #[test]
    fn clear_removes_every_entry_and_reports_them() {
        let root = TempRoot::new("clear");
        let tier = tier(&root);
        tier.write_coverage(&key("rs", 8, 8), &coverage(8, 8)).expect("the first entry writes");
        tier.write_coverage(&key("go", 8, 8), &coverage(8, 8)).expect("the second entry writes");

        let report = tier.clear().expect("the clear runs");

        assert_eq!(report.entries, 2);
        assert!(report.bytes > 0);
        assert_eq!(std::fs::read_dir(tier.root()).expect("the directory reads").flatten().count(), 0);
        assert_eq!(tier.clear().expect("the second clear runs").entries, 0);
    }

    #[test]
    fn clear_root_removes_entries_without_an_open_tier() {
        let root = TempRoot::new("clear-root");
        {
            let tier = tier(&root);
            tier.write_coverage(&key("rs", 8, 8), &coverage(8, 8)).expect("the entry writes");
        }

        let report = IconDiskTier::clear_root(root.path.clone()).expect("the clear runs");

        assert_eq!(report.entries, 1);
        assert_eq!(std::fs::read_dir(&root.path).expect("the directory reads").flatten().count(), 0);
    }

    #[test]
    fn a_lazy_open_keeps_entries_and_still_writes() {
        let root = TempRoot::new("lazy");
        let first = key("rs", 8, 8);
        {
            let tier = tier(&root);
            tier.write_coverage(&first, &coverage(8, 8)).expect("the entry writes");
        }

        let tier = IconDiskTier::open_lazy(root.path.clone()).expect("the tier opens lazily");

        assert!(tier.read_coverage(&first).expect("the entry reads").is_some(), "a lazy open prunes nothing");
        let other = key("go", 8, 8);
        tier.write_coverage(&other, &coverage(8, 8)).expect("the first write runs the deferred prune");
        assert!(tier.read_coverage(&other).expect("the new entry reads").is_some());
    }

    #[test]
    fn a_stale_persist_writes_no_file() {
        let root = TempRoot::new("stale");
        let tier = tier(&root);

        tier.write_coverage_guarded(&key("rs", 8, 8), &coverage(8, 8), || false).expect("the guarded write returns");

        assert_eq!(std::fs::read_dir(tier.root()).expect("the directory reads").flatten().count(), 0);
    }
}
