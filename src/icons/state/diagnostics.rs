//! Icon cache and raster counters.

use super::super::glyph::BUNDLED_FONT_VERSION;
use super::RENDERER_VERSION;

/// Counters for icon cache and raster activity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IconDiagnostics {
    pub(super) requests: u64,
    pub(super) cache_hits: u64,
    pub(super) cache_misses: u64,
    pub(super) evictions: u64,
    pub(super) failures: u64,
    pub(super) missing_glyphs: u64,
    pub(super) procedural_fallbacks: u64,
    pub(super) fallback_selections: u64,
    pub(super) raster_microseconds: u64,
    pub(super) disk_hits: u64,
    pub(super) disk_writes: u64,
    pub(super) disk_failures: u64,
}

impl IconDiagnostics {
    /// The number of render requests.
    #[must_use]
    pub fn requests(self) -> u64 {
        self.requests
    }

    /// The number of final-pixel cache hits.
    #[must_use]
    pub fn cache_hits(self) -> u64 {
        self.cache_hits
    }

    /// The number of final-pixel cache misses.
    #[must_use]
    pub fn cache_misses(self) -> u64 {
        self.cache_misses
    }

    /// The number of cache evictions.
    #[must_use]
    pub fn evictions(self) -> u64 {
        self.evictions
    }

    /// The number of failed rasters.
    #[must_use]
    pub fn failures(self) -> u64 {
        self.failures
    }

    /// The number of missing font glyphs.
    #[must_use]
    pub fn missing_glyphs(self) -> u64 {
        self.missing_glyphs
    }

    /// The number of procedural fallback selections.
    #[must_use]
    pub fn procedural_fallbacks(self) -> u64 {
        self.procedural_fallbacks
    }

    /// The number of terminal-glyph fallback selections.
    #[must_use]
    pub fn fallback_selections(self) -> u64 {
        self.fallback_selections
    }

    /// The pinned bundled-font version used by the rasterizer.
    #[must_use]
    pub const fn font_version(self) -> &'static str {
        BUNDLED_FONT_VERSION
    }

    /// The current rasterizer version used by cache keys.
    #[must_use]
    pub const fn renderer_version(self) -> u32 {
        RENDERER_VERSION
    }

    /// The total measured raster time in microseconds.
    #[must_use]
    pub fn raster_microseconds(self) -> u64 {
        self.raster_microseconds
    }

    /// The number of disk probe hits.
    #[must_use]
    pub fn disk_hits(self) -> u64 {
        self.disk_hits
    }

    /// The number of successful disk writes.
    #[must_use]
    pub fn disk_writes(self) -> u64 {
        self.disk_writes
    }

    /// The number of failed disk reads or writes.
    #[must_use]
    pub fn disk_failures(self) -> u64 {
        self.disk_failures
    }
}

impl super::IconEngine {
    /// Record one disk probe hit.
    pub fn record_disk_hit(&mut self) {
        let counters = &mut self.cache.diagnostics;
        counters.disk_hits = counters.disk_hits.saturating_add(1);
    }

    /// Record one successful disk write.
    pub fn record_disk_write(&mut self) {
        let counters = &mut self.cache.diagnostics;
        counters.disk_writes = counters.disk_writes.saturating_add(1);
    }

    /// Record one failed disk read or write.
    pub fn record_disk_failure(&mut self) {
        let counters = &mut self.cache.diagnostics;
        counters.disk_failures = counters.disk_failures.saturating_add(1);
    }
}
