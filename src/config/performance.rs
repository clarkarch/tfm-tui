//! Validated performance settings from the `[performance]` config section.
//!
//! ## Invariants
//!
//! - The windowed renderer is on by default.
//! - The windowed flag only decides how many rows are mounted. It never changes
//!   the layout path, so every cell keeps its absolute position either way.
//! - Thumbnails are on by default and the cap defaults to 25 MiB.
//! - The cap is an inclusive 1 to 256 MiB range and only gates new jobs.
//! - The listing cache TTL defaults to 2000 ms and accepts 0 to 60000; zero
//!   always misses, so every navigation scans.

use super::{THUMBNAIL_FILE_CAP_DEFAULT, THUMBNAIL_FILE_CAP_MAX, THUMBNAIL_FILE_CAP_MIN};
use crate::thumbs::CacheMode;

/// The default for `windowed-rendering`.
pub const WINDOWED_RENDERING_DEFAULT: bool = true;

/// The default for `thumbnails`.
pub const THUMBNAILS_DEFAULT: bool = true;

/// The default thumbnail cache mode.
pub const THUMBNAIL_CACHE_DEFAULT: CacheMode = CacheMode::Disk;

/// The default for `thumbnail-file-cap` in MiB.
pub const THUMBNAIL_FILE_CAP_DEFAULT_MIB: u16 = THUMBNAIL_FILE_CAP_DEFAULT;

/// The inclusive `thumbnail-file-cap` range in MiB.
pub const THUMBNAIL_FILE_CAP_RANGE: (u16, u16) = (THUMBNAIL_FILE_CAP_MIN, THUMBNAIL_FILE_CAP_MAX);

/// The default listing-cache TTL in milliseconds.
pub const LISTING_CACHE_TTL_MS_DEFAULT: u16 = 2000;

/// The inclusive listing-cache TTL range; 0 disables hits.
pub const LISTING_CACHE_TTL_MS_RANGE: (u16, u16) = (0, 60_000);

/// The validated performance settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent performance toggle")]
pub struct PerformanceSettings {
    windowed_rendering: bool,
    thumbnails: bool,
    thumbnail_file_cap: u16,
    thumbnail_cache: CacheMode,
    listing_cache_ttl_ms: u16,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self::new(
            WINDOWED_RENDERING_DEFAULT,
            THUMBNAILS_DEFAULT,
            THUMBNAIL_FILE_CAP_DEFAULT_MIB,
            THUMBNAIL_CACHE_DEFAULT,
            LISTING_CACHE_TTL_MS_DEFAULT,
        )
    }
}

impl PerformanceSettings {
    /// Build one validated snapshot.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent toggles")]
    pub const fn new(
        windowed_rendering: bool,
        thumbnails: bool,
        thumbnail_file_cap: u16,
        thumbnail_cache: CacheMode,
        listing_cache_ttl_ms: u16,
    ) -> Self {
        let listing_cache_ttl_ms = if listing_cache_ttl_ms < LISTING_CACHE_TTL_MS_RANGE.0 {
            LISTING_CACHE_TTL_MS_RANGE.0
        } else if listing_cache_ttl_ms > LISTING_CACHE_TTL_MS_RANGE.1 {
            LISTING_CACHE_TTL_MS_RANGE.1
        } else {
            listing_cache_ttl_ms
        };
        Self { windowed_rendering, thumbnails, thumbnail_file_cap, thumbnail_cache, listing_cache_ttl_ms }
    }

    /// Whether only the visible rows plus overscan are mounted.
    #[must_use]
    pub const fn windowed_rendering(self) -> bool {
        self.windowed_rendering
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

    /// How long a settled listing stays eligible for a cache hit.
    #[must_use]
    pub const fn listing_cache_ttl_ms(self) -> u16 {
        self.listing_cache_ttl_ms
    }

    /// The largest eligible thumbnail source in bytes.
    #[must_use]
    pub fn thumbnail_file_cap_bytes(self) -> u64 {
        u64::from(self.thumbnail_file_cap).saturating_mul(1024 * 1024)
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
        assert_eq!(settings.listing_cache_ttl_ms(), super::LISTING_CACHE_TTL_MS_DEFAULT);
    }

    #[test]
    fn the_listing_cache_ttl_clamps_at_both_ends() {
        let low = PerformanceSettings::new(true, true, 25, CacheMode::Disk, 0);
        let high = PerformanceSettings::new(true, true, 25, CacheMode::Disk, u16::MAX);
        assert_eq!(low.listing_cache_ttl_ms(), 0);
        assert_eq!(high.listing_cache_ttl_ms(), super::LISTING_CACHE_TTL_MS_RANGE.1);
    }

    #[test]
    fn the_cap_clamps_at_both_ends() {
        assert_eq!(PerformanceSettings::clamp_cap(0), THUMBNAIL_FILE_CAP_RANGE.0);
        assert_eq!(PerformanceSettings::clamp_cap(999), THUMBNAIL_FILE_CAP_RANGE.1);
        assert_eq!(PerformanceSettings::clamp_cap(64), 64);
    }
}
