//! Validated performance settings from the `[performance]` config section.
//!
//! ## Invariants
//!
//! - The windowed renderer is on by default.
//! - The windowed flag only decides how many rows are mounted. It never changes
//!   the layout path, so every cell keeps its absolute position either way.
//! - Streaming is on by default. It only decides when entries paint, never which entries a listing holds.
//! - Thumbnails are on by default and the cap defaults to 25 MiB.
//! - The cap is an inclusive 1 to 256 MiB range and only gates new jobs.

use super::{THUMBNAIL_FILE_CAP_DEFAULT, THUMBNAIL_FILE_CAP_MAX, THUMBNAIL_FILE_CAP_MIN};
use crate::thumbs::CacheMode;

/// The default for `windowed-rendering`.
pub const WINDOWED_RENDERING_DEFAULT: bool = true;

/// The default for `streamed-loading`.
pub const STREAMED_LOADING_DEFAULT: bool = true;

/// The default for `thumbnails`.
pub const THUMBNAILS_DEFAULT: bool = true;

/// The default thumbnail cache mode.
pub const THUMBNAIL_CACHE_DEFAULT: CacheMode = CacheMode::Disk;

/// The default icon cache mode.
pub const ICON_CACHE_DEFAULT: CacheMode = CacheMode::Disk;

/// The default archive index cache mode.
pub const ARCHIVE_INDEX_CACHE_DEFAULT: CacheMode = CacheMode::Memory;

/// The default item ceiling shared by every animation adapter.
///
/// `0` means never animate; the adapters check that explicitly.
pub const ANIMATION_MAX_ITEMS_DEFAULT: u32 = 500;

/// The default for `thumbnail-file-cap` in MiB.
pub const THUMBNAIL_FILE_CAP_DEFAULT_MIB: u16 = THUMBNAIL_FILE_CAP_DEFAULT;

/// The inclusive `thumbnail-file-cap` range in MiB.
pub const THUMBNAIL_FILE_CAP_RANGE: (u16, u16) = (THUMBNAIL_FILE_CAP_MIN, THUMBNAIL_FILE_CAP_MAX);

/// The validated performance settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent performance toggle")]
pub struct PerformanceSettings {
    windowed_rendering: bool,
    streamed_loading: bool,
    thumbnails: bool,
    thumbnail_file_cap: u16,
    thumbnail_cache: CacheMode,
    icon_cache: CacheMode,
    archive_index_cache: CacheMode,
    animation_max_items: u32,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self::new(
            WINDOWED_RENDERING_DEFAULT,
            STREAMED_LOADING_DEFAULT,
            THUMBNAILS_DEFAULT,
            THUMBNAIL_FILE_CAP_DEFAULT_MIB,
            THUMBNAIL_CACHE_DEFAULT,
            ICON_CACHE_DEFAULT,
            ARCHIVE_INDEX_CACHE_DEFAULT,
            ANIMATION_MAX_ITEMS_DEFAULT,
        )
    }
}

impl PerformanceSettings {
    /// Build one validated snapshot, clamping the cap into range.
    #[must_use]
    #[allow(
        clippy::fn_params_excessive_bools,
        clippy::too_many_arguments,
        reason = "one flat constructor mirrors the config section; the bools are independent toggles"
    )]
    pub fn new(
        windowed_rendering: bool,
        streamed_loading: bool,
        thumbnails: bool,
        thumbnail_file_cap: u16,
        thumbnail_cache: CacheMode,
        icon_cache: CacheMode,
        archive_index_cache: CacheMode,
        animation_max_items: u32,
    ) -> Self {
        Self {
            windowed_rendering,
            streamed_loading,
            thumbnails,
            thumbnail_file_cap: Self::clamp_cap(thumbnail_file_cap),
            thumbnail_cache,
            icon_cache,
            archive_index_cache,
            animation_max_items,
        }
    }

    /// Whether only the visible rows plus overscan are mounted.
    #[must_use]
    pub const fn windowed_rendering(self) -> bool {
        self.windowed_rendering
    }

    /// Whether directory pages and search hits paint as they arrive.
    #[must_use]
    pub const fn streamed_loading(self) -> bool {
        self.streamed_loading
    }

    /// Whether thumbnails are generated.
    #[must_use]
    pub const fn thumbnails(self) -> bool {
        self.thumbnails
    }

    /// The largest eligible thumbnail source in MiB.
    #[must_use]
    pub const fn thumbnail_file_cap(self) -> u16 {
        self.thumbnail_file_cap
    }

    /// How much of a generated thumbnail is cached.
    #[must_use]
    pub const fn thumbnail_cache(self) -> CacheMode {
        self.thumbnail_cache
    }

    /// How much rasterized icon coverage is cached.
    #[must_use]
    pub const fn icon_cache(self) -> CacheMode {
        self.icon_cache
    }

    /// How the archive member index is cached. Only `off` and `memory` apply.
    #[must_use]
    pub const fn archive_index_cache(self) -> CacheMode {
        self.archive_index_cache
    }

    /// The item ceiling shared by every animation adapter. `0` never animates.
    #[must_use]
    pub const fn animation_max_items(self) -> u32 {
        self.animation_max_items
    }

    /// Clamp one cap value into the accepted range.
    #[must_use]
    pub fn clamp_cap(value: u16) -> u16 {
        if value < THUMBNAIL_FILE_CAP_RANGE.0 {
            THUMBNAIL_FILE_CAP_RANGE.0
        } else if value > THUMBNAIL_FILE_CAP_RANGE.1 {
            THUMBNAIL_FILE_CAP_RANGE.1
        } else {
            value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PerformanceSettings, THUMBNAIL_FILE_CAP_DEFAULT_MIB, THUMBNAIL_FILE_CAP_RANGE};
    use crate::thumbs::CacheMode;

    #[test]
    fn thumbnails_and_the_cap_default_on() {
        let settings = PerformanceSettings::default();
        assert!(settings.thumbnails());
        assert_eq!(settings.thumbnail_file_cap(), THUMBNAIL_FILE_CAP_DEFAULT_MIB);
        assert_eq!(settings.thumbnail_cache(), CacheMode::Disk);
        assert_eq!(settings.icon_cache(), CacheMode::Disk);
    }

    #[test]
    fn the_cap_clamps_at_both_ends() {
        assert_eq!(PerformanceSettings::clamp_cap(0), THUMBNAIL_FILE_CAP_RANGE.0);
        assert_eq!(PerformanceSettings::clamp_cap(999), THUMBNAIL_FILE_CAP_RANGE.1);
        assert_eq!(PerformanceSettings::clamp_cap(64), 64);
    }

    #[test]
    fn new_clamps_the_cap_like_every_other_constructor() {
        let under =
            PerformanceSettings::new(true, true, true, 0, CacheMode::Disk, CacheMode::Disk, CacheMode::Memory, 500);
        assert_eq!(under.thumbnail_file_cap(), THUMBNAIL_FILE_CAP_RANGE.0);
        let over =
            PerformanceSettings::new(true, true, true, 999, CacheMode::Disk, CacheMode::Disk, CacheMode::Memory, 500);
        assert_eq!(over.thumbnail_file_cap(), THUMBNAIL_FILE_CAP_RANGE.1);
    }
}
