//! Thumbnail eligibility, keys, and decoded pixel results.
//!
//! A thumbnail is a small raster of one eligible image or video. The domain
//! never owns a slot or an `OpenTUI` image; the shell runtime owns the slot
//! owners and the grid and list adapters mount the pixels.
//!
//! ## States
//!
//! - `Absent` has no thumbnail for a slot.
//! - `Pending` owns one request token, a cancellation guard, and its target.
//! - `Ready` owns the target, the final key of the pixels now painted, and
//!   optional pixels for Off mode.
//! - `Failed` owns the target and an optional failure sentinel.
//!
//! A target carries a [`ThumbnailPlan`]. A `Listed` plan already knows the key
//! from a listed stat; a `Shape` plan only knows that the extension and kind
//! are eligible, so the worker stats and keys the source.
//!
//! ## Events
//!
//! - A plan for the same target reuses the owner.
//! - A plan for a different target replaces the owner, drops the pending
//!   cancellation guard, and starts a new token.
//! - A `Backlog` to `Window` priority change re-enqueues the same token; a
//!   downgrade does not.
//! - A settled request paints only while its token, plan, path, kind, and box
//!   still match the owner and the guard is live. The owner's generation is
//!   rewritten by the deciding pass, so a scrim or theme change reuses the
//!   owner instead of re-planning it through a placeholder.
//! - A navigation clears every owner, so every in-flight result is stale.
//! - Turning thumbnails off clears owners and queued work but keeps the cache.
//! - Shutdown stops the queue and joins every worker.
//!
//! ## Invariants
//!
//! - One owner exists per slot at most.
//! - Only a `Shape` plan reaches a request without a key. A listed cap miss
//!   still returns the icon.
//! - A `Listed` candidate never replaces a `Shape` pending owner.
//! - A `Ready` owner matches a `Shape` candidate and serves its pixels, so a
//!   stat landing mid-flight does not re-plan a mounted thumbnail.
//! - An owner is matched by path, kind, and box, never by the view generation.
//!   A reuse rewrites the stored generation.
//! - A keyed candidate replaces a `Ready` owner only when it matches neither
//!   the final key nor the planned key.
//! - A failure is keyed and is not retried until its key changes. A failure
//!   during the worker's stat has no key and only the mounted owner blocks a
//!   retry.
//! - The wide slot, or a preview, exists from the first paint of every
//!   eligible row.
//! - A cancelled request reads nothing, decodes nothing, writes no cache entry,
//!   and enqueues no persist.
//! - A cache hit settles without waiting out the cool-off.
//! - The key names the path, modification time, size, pixel box, decoder
//!   version, and thumbnail kind.
//! - The worker re-stats a file before keying it, so a changed file is not
//!   served from its old pixels.
//! - A directory, a forced-glyph or text-only terminal, a disabled toggle, and
//!   a missing `ffmpeg` never enqueue work.
//! - A recently modified file waits out a short cool-off before it rasterizes.

pub mod cache;
pub mod decode;
pub mod pool;
pub mod video;

use crate::fs::listing::{Entry, EntryKind};
use crate::icons::raster::RgbaPixels;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The decoder identity. Bump it when decode output changes.
pub const DECODER_VERSION: u32 = 1;

/// How long a just-modified file waits before it rasterizes.
pub const COOL_OFF: Duration = Duration::from_millis(750);

/// The largest source side a decoder may allocate.
pub const MAX_SIDE: u32 = 16_384;

/// The largest decoder allocation.
pub const MAX_ALLOC: u64 = 512 * 1024 * 1024;

/// The smallest thumbnail file cap in MiB.
pub const THUMBNAIL_FILE_CAP_MIN: u16 = 1;
/// The largest thumbnail file cap in MiB.
pub const THUMBNAIL_FILE_CAP_MAX: u16 = 256;
/// The default thumbnail file cap in MiB.
pub const THUMBNAIL_FILE_CAP_DEFAULT: u16 = 25;

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "tif", "tiff", "ico", "bmp"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi", "m4v", "mpg", "mpeg", "ogv", "wmv", "flv"];

/// How much of a generated thumbnail is cached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// Keep nothing. Every visit decodes again.
    Off,
    /// Keep decoded pixels for this session only.
    Memory,
    /// Keep decoded pixels in memory and on disk across restarts.
    #[default]
    Disk,
}

impl CacheMode {
    /// Parse a stable cache-mode name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownCacheMode`] when the value is not one of the names.
    pub fn parse(value: &str) -> Result<Self, UnknownCacheMode> {
        match value {
            "off" => Ok(Self::Off),
            "memory" => Ok(Self::Memory),
            "disk" => Ok(Self::Disk),
            _ => Err(UnknownCacheMode { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Memory => "memory",
            Self::Disk => "disk",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Memory => "Memory",
            Self::Disk => "Disk",
        }
    }
}

/// Explain why a cache-mode name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownCacheMode {
    value: String,
}

impl UnknownCacheMode {
    /// The invalid cache-mode value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl std::fmt::Display for UnknownCacheMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "unknown thumbnail cache mode {:?}", self.value)
    }
}

impl std::error::Error for UnknownCacheMode {}

/// The kind of work a thumbnail request performs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThumbnailKind {
    /// Decode the file with the `image` crate.
    Image,
    /// Extract one frame with the system `ffmpeg`.
    Video,
}

impl ThumbnailKind {
    /// The kind for one extension, if the extension is supported.
    #[must_use]
    pub fn for_extension(extension: &str) -> Option<Self> {
        let extension = extension.to_ascii_lowercase();
        if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
            Some(Self::Image)
        } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
            Some(Self::Video)
        } else {
            None
        }
    }
}

/// One thumbnail output box in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThumbnailBox {
    width: u32,
    height: u32,
}

impl ThumbnailBox {
    /// Build a bounded pixel box, clamping each side to `1..=MAX_SIDE`.
    #[must_use]
    pub fn clamped(width: u32, height: u32) -> Self {
        Self { width: width.clamp(1, MAX_SIDE), height: height.clamp(1, MAX_SIDE) }
    }

    /// Build a pixel box from a cell slot and one physical cell size.
    #[must_use]
    pub fn from_cells(width: u16, height: u16, cell_width: u32, cell_height: u32) -> Self {
        Self::clamped(
            u32::from(width).saturating_mul(cell_width.max(1)),
            u32::from(height).saturating_mul(cell_height.max(1)),
        )
    }

    /// The pixel width.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// The pixel height.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// The buffer length this box needs.
    #[must_use]
    pub fn byte_len(self) -> usize {
        usize::try_from(self.width)
            .unwrap_or(usize::MAX)
            .saturating_mul(usize::try_from(self.height).unwrap_or(0))
            .saturating_mul(4)
    }
}

/// The cache identity of one thumbnail.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThumbnailKey {
    path: PathBuf,
    modified: Option<Duration>,
    size: u64,
    pixels: ThumbnailBox,
    kind: ThumbnailKind,
    decoder: u32,
}

/// How a slot intends to key its thumbnail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThumbnailPlan {
    /// A listed stat already keyed the slot.
    Listed(ThumbnailKey),
    /// The shape is eligible, but no stat has keyed it yet.
    Shape,
}

impl ThumbnailPlan {
    /// The key the plan carries, if the plan is keyed.
    #[must_use]
    pub const fn key(&self) -> Option<&ThumbnailKey> {
        match self {
            Self::Listed(key) => Some(key),
            Self::Shape => None,
        }
    }

    /// The sentinel a failure settles with, if the plan is keyed.
    #[must_use]
    pub fn sentinel(&self) -> Option<ThumbnailKey> {
        self.key().cloned()
    }
}

impl ThumbnailKey {
    /// Build one key. `modified` is measured from the Unix epoch.
    #[must_use]
    pub fn new(
        path: PathBuf,
        modified: Option<Duration>,
        size: u64,
        pixels: ThumbnailBox,
        kind: ThumbnailKind,
    ) -> Self {
        Self { path, modified, size, pixels, kind, decoder: DECODER_VERSION }
    }

    /// Build one key from an entry's listed stats.
    #[must_use]
    pub fn from_entry(entry: &Entry, pixels: ThumbnailBox, kind: ThumbnailKind) -> Option<Self> {
        let size = entry.size?;
        Some(Self::new(entry.path.clone(), modified_from(entry.modified), size, pixels, kind))
    }

    /// The source path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The modification time measured from the Unix epoch.
    #[must_use]
    pub const fn modified(&self) -> Option<Duration> {
        self.modified
    }

    /// The source size in bytes.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The output pixel box.
    #[must_use]
    pub const fn pixels(&self) -> ThumbnailBox {
        self.pixels
    }

    /// The thumbnail kind.
    #[must_use]
    pub const fn kind(&self) -> ThumbnailKind {
        self.kind
    }

    /// The decoder version.
    #[must_use]
    pub const fn decoder(&self) -> u32 {
        self.decoder
    }
}

/// One decoded thumbnail's straight-alpha RGBA pixels.
pub type ThumbnailPixels = RgbaPixels;

/// One thumbnail slot identity: a file view and its mounted index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThumbnailSlot {
    /// The owning view.
    pub view: crate::browser::ViewMode,
    /// The mounted index inside that view.
    pub index: u32,
}

/// The live conditions that decide whether a thumbnail may be requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent eligibility input")]
pub struct ThumbnailPolicy {
    /// Whether thumbnails are enabled at all.
    pub enabled: bool,
    /// Whether forced terminal-glyph mode is active.
    pub forced_glyphs: bool,
    /// Whether the terminal has no raster support.
    pub text_only: bool,
    /// Whether a usable `ffmpeg` was found.
    pub ffmpeg: bool,
    /// The largest eligible source size in bytes.
    pub file_cap_bytes: u64,
}

impl ThumbnailPolicy {
    /// A policy that disables every thumbnail.
    #[must_use]
    pub const fn disabled() -> Self {
        Self { enabled: false, forced_glyphs: false, text_only: false, ffmpeg: false, file_cap_bytes: 0 }
    }
}

/// One slot's cancellation flag, shared by the owner guard and the request.
#[derive(Debug)]
pub struct SlotToken(std::sync::atomic::AtomicBool);

impl SlotToken {
    /// Build a live token.
    #[must_use]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self(std::sync::atomic::AtomicBool::new(false)))
    }

    /// Mark the token cancelled.
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the token was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A request-side guard that reads one slot token.
#[derive(Clone, Debug)]
pub struct Live(std::sync::Arc<SlotToken>);

impl Live {
    /// Build one guard.
    #[must_use]
    pub fn new(token: std::sync::Arc<SlotToken>) -> Self {
        Self(token)
    }

    /// Whether the slot was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    /// Cancel the shared slot token.
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

/// An owner-side guard that cancels its slot token on drop.
///
/// `Pending` itself has no `Drop`, so its target can move out while the guard
/// cancels on every removal path.
#[derive(Debug)]
pub struct Cancel(std::sync::Arc<SlotToken>);

impl Cancel {
    /// Build a guard around one fresh token and return both.
    #[must_use]
    pub fn new() -> (Self, std::sync::Arc<SlotToken>) {
        let token = SlotToken::new();
        (Self(std::sync::Arc::clone(&token)), token)
    }

    /// Build a fresh `Live` request guard for the same token.
    #[must_use]
    pub fn live(&self) -> Live {
        Live::new(std::sync::Arc::clone(&self.0))
    }

    /// Whether the token was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    /// Cancel the token ahead of the guard's drop.
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// The supported extension of one path, lowercased.
#[must_use]
pub fn extension_of(path: &Path) -> Option<String> {
    path.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase())
}

/// The thumbnail kind one path names by its extension.
#[must_use]
pub fn kind_for_path(path: &Path) -> Option<ThumbnailKind> {
    extension_of(path).as_deref().and_then(ThumbnailKind::for_extension)
}

/// Whether one entry has a thumbnail shape, and under which kind.
///
/// The listed size is deliberately not checked here. A names-only listing has
/// no size to check, and the worker's own stat is the authority for the key,
/// the cap, and the cool-off.
#[must_use]
pub fn shape_eligible(entry: &Entry, policy: ThumbnailPolicy) -> Option<ThumbnailKind> {
    if !policy.enabled || policy.forced_glyphs || policy.text_only {
        return None;
    }
    let file = matches!(entry.kind, EntryKind::File | EntryKind::Symlink(crate::fs::listing::SymlinkKind::File));
    if !file {
        return None;
    }
    let kind = kind_for_path(&entry.path)?;
    if kind == ThumbnailKind::Video && !policy.ffmpeg {
        return None;
    }
    Some(kind)
}

/// The remaining cool-off for one modification time, clamped at both ends.
///
/// A missing time needs no wait. A future time is already due because the
/// stamp is newer than the clock and the file has settled.
#[must_use]
pub fn cool_off_remaining(modified: Option<SystemTime>, now: SystemTime, cool: Duration) -> Duration {
    let Some(modified) = modified else {
        return Duration::ZERO;
    };
    let Ok(elapsed) = now.duration_since(modified) else {
        return Duration::ZERO;
    };
    cool.saturating_sub(elapsed)
}

/// Convert one modification time to the key form.
#[must_use]
pub fn modified_from(modified: Option<SystemTime>) -> Option<Duration> {
    modified.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
}

#[cfg(test)]
mod tests {
    use super::{
        COOL_OFF, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPlan, ThumbnailPolicy, cool_off_remaining,
        kind_for_path, shape_eligible,
    };
    use crate::fs::listing::{Entry, EntryAccess, EntryKind, SymlinkKind};
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn entry(name: &str, kind: EntryKind, size: Option<u64>) -> Entry {
        Entry { path: PathBuf::from(name), name: name.into(), kind, access: EntryAccess::Unknown, size, modified: None }
    }

    fn policy() -> ThumbnailPolicy {
        ThumbnailPolicy {
            enabled: true,
            forced_glyphs: false,
            text_only: false,
            ffmpeg: true,
            file_cap_bytes: 25 * 1024 * 1024,
        }
    }

    #[test]
    fn extension_kinds_are_case_insensitive_and_bounded() {
        assert_eq!(kind_for_path(&PathBuf::from("a.PNG")), Some(ThumbnailKind::Image));
        assert_eq!(kind_for_path(&PathBuf::from("clip.MKV")), Some(ThumbnailKind::Video));
        assert_eq!(kind_for_path(&PathBuf::from("notes.txt")), None);
        assert_eq!(kind_for_path(&PathBuf::from("noext")), None);
    }

    #[test]
    fn only_enabled_files_with_a_supported_kind_are_shape_eligible() {
        assert_eq!(shape_eligible(&entry("a.png", EntryKind::File, Some(10)), policy()), Some(ThumbnailKind::Image));
        assert_eq!(
            shape_eligible(&entry("a.png", EntryKind::Symlink(SymlinkKind::File), Some(10)), policy()),
            Some(ThumbnailKind::Image)
        );
        assert_eq!(shape_eligible(&entry("dir.png", EntryKind::Directory, Some(10)), policy()), None);
        assert_eq!(
            shape_eligible(&entry("a.png", EntryKind::File, None), policy()),
            Some(ThumbnailKind::Image),
            "a names-only listing has no size to check"
        );
        assert_eq!(
            shape_eligible(&entry("a.png", EntryKind::File, Some(0)), policy()),
            Some(ThumbnailKind::Image),
            "the listed size is not a shape input"
        );
        assert_eq!(
            shape_eligible(&entry("a.png", EntryKind::File, Some(26 * 1024 * 1024)), policy()),
            Some(ThumbnailKind::Image),
            "the cap is the worker's call"
        );
        assert_eq!(shape_eligible(&entry("a.png", EntryKind::File, Some(10)), ThumbnailPolicy::disabled()), None);

        let mut off = policy();
        off.enabled = false;
        assert_eq!(shape_eligible(&entry("a.png", EntryKind::File, Some(10)), off), None);
        off.enabled = true;
        off.forced_glyphs = true;
        assert_eq!(shape_eligible(&entry("a.png", EntryKind::File, Some(10)), off), None);
        off.forced_glyphs = false;
        off.text_only = true;
        assert_eq!(shape_eligible(&entry("a.png", EntryKind::File, Some(10)), off), None);
    }

    #[test]
    fn a_video_needs_ffmpeg_and_an_image_does_not() {
        let mut without = policy();
        without.ffmpeg = false;
        assert_eq!(shape_eligible(&entry("a.png", EntryKind::File, Some(10)), without), Some(ThumbnailKind::Image));
        assert_eq!(shape_eligible(&entry("a.mp4", EntryKind::File, Some(10)), without), None);
        assert_eq!(shape_eligible(&entry("a.mp4", EntryKind::File, Some(10)), policy()), Some(ThumbnailKind::Video));
    }

    #[test]
    fn a_plan_only_has_a_key_and_sentinel_when_it_is_listed() {
        let key =
            ThumbnailKey::new(PathBuf::from("a.png"), None, 10, ThumbnailBox::clamped(2, 2), ThumbnailKind::Image);
        let listed = ThumbnailPlan::Listed(key.clone());
        assert_eq!(listed.key(), Some(&key));
        assert_eq!(listed.sentinel(), Some(key));
        assert_eq!(ThumbnailPlan::Shape.key(), None);
        assert_eq!(ThumbnailPlan::Shape.sentinel(), None);
    }

    #[test]
    fn cool_off_shrinks_with_age_and_clamps() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        assert_eq!(cool_off_remaining(None, now, COOL_OFF), Duration::ZERO);
        assert_eq!(
            cool_off_remaining(Some(now - Duration::from_millis(250)), now, COOL_OFF),
            COOL_OFF.checked_sub(Duration::from_millis(250)).expect("the cool-off is longer than 250ms")
        );
        assert_eq!(cool_off_remaining(Some(now - Duration::from_secs(30)), now, COOL_OFF), Duration::ZERO);
        assert_eq!(
            cool_off_remaining(Some(now + Duration::from_secs(5)), now, COOL_OFF),
            Duration::ZERO,
            "a future time is due immediately"
        );
    }

    #[test]
    fn keys_name_every_changing_input() {
        let base = ThumbnailKey::new(
            PathBuf::from("a.png"),
            Some(Duration::from_secs(1)),
            10,
            ThumbnailBox::clamped(2, 2),
            ThumbnailKind::Image,
        );
        assert_eq!(base, base.clone());
        assert_ne!(
            base,
            ThumbnailKey::new(
                PathBuf::from("b.png"),
                Some(Duration::from_secs(1)),
                10,
                ThumbnailBox::clamped(2, 2),
                ThumbnailKind::Image
            )
        );
        assert_ne!(
            base,
            ThumbnailKey::new(
                PathBuf::from("a.png"),
                Some(Duration::from_secs(2)),
                10,
                ThumbnailBox::clamped(2, 2),
                ThumbnailKind::Image
            )
        );
        assert_ne!(
            base,
            ThumbnailKey::new(
                PathBuf::from("a.png"),
                Some(Duration::from_secs(1)),
                11,
                ThumbnailBox::clamped(2, 2),
                ThumbnailKind::Image
            )
        );
        assert_ne!(
            base,
            ThumbnailKey::new(
                PathBuf::from("a.png"),
                Some(Duration::from_secs(1)),
                10,
                ThumbnailBox::clamped(3, 2),
                ThumbnailKind::Image
            )
        );
        assert_ne!(
            base,
            ThumbnailKey::new(
                PathBuf::from("a.png"),
                Some(Duration::from_secs(1)),
                10,
                ThumbnailBox::clamped(2, 2),
                ThumbnailKind::Video
            )
        );
    }

    #[test]
    fn pixel_boxes_clamp_to_a_usable_side() {
        assert_eq!(ThumbnailBox::clamped(0, 0).width(), 1);
        assert_eq!(ThumbnailBox::clamped(0, 0).height(), 1);
        assert_eq!(ThumbnailBox::clamped(99_999, 2).width(), super::MAX_SIDE);
        assert_eq!(ThumbnailBox::from_cells(3, 2, 8, 16).width(), 24);
        assert_eq!(ThumbnailBox::from_cells(3, 2, 8, 16).byte_len(), 24 * 32 * 4);
    }
}
