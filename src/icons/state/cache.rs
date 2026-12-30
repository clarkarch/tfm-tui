//! The bounded icon cache and its single transition owner.

use super::super::IconRecipe;
use super::super::glyph::FontError;
use super::super::raster::{Coverage, RasterError, RgbaPixels};
use super::ColorChange;
use super::DEFAULT_CACHE_BYTES;
use super::bounded::BoundedCache;
use super::diagnostics::IconDiagnostics;
use super::keys::{FinalRasterKey, RasterKey, RasterRequest};
use super::records::{CacheRecord, IconEvent, RenderSpec, TransitionReason, TransitionResult};
use crate::cache::CacheMode;
use std::sync::Arc;
use std::time::Duration;

/// The single owner of icon cache state and transitions.
#[derive(Debug)]
pub struct IconCache {
    mode: CacheMode,
    generation: u64,
    next_request_id: u64,
    byte_budget: u64,
    records: BoundedCache<FinalRasterKey, CacheRecord>,
    coverage: BoundedCache<RasterKey, Coverage>,
    final_pixels: BoundedCache<FinalRasterKey, Arc<RgbaPixels>>,
    pub(super) diagnostics: IconDiagnostics,
}

/// The byte weight of one lifecycle record: its ready pixels, if any.
fn record_weight(record: &CacheRecord) -> u64 {
    match record {
        CacheRecord::Ready { pixels } => u64::try_from(pixels.bytes().len()).unwrap_or(u64::MAX),
        CacheRecord::Queued { .. } | CacheRecord::Rendering { .. } | CacheRecord::Failed { .. } => 0,
    }
}

/// The byte weight of one coverage layer.
fn coverage_weight(coverage: &Coverage) -> u64 {
    u64::try_from(coverage.alpha().len()).unwrap_or(u64::MAX)
}

/// The byte weight of one final-pixel layer entry.
fn final_pixels_weight(pixels: &Arc<RgbaPixels>) -> u64 {
    u64::try_from(pixels.bytes().len()).unwrap_or(u64::MAX)
}

impl IconCache {
    /// Create an empty icon cache with one shared byte budget across layers.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self::with_budget(capacity, DEFAULT_CACHE_BYTES)
    }

    pub(super) fn with_budget(capacity: usize, byte_budget: u64) -> Self {
        Self {
            mode: CacheMode::Memory,
            generation: 0,
            next_request_id: 0,
            byte_budget,
            records: BoundedCache::with_byte_cap(capacity, byte_budget, record_weight),
            coverage: BoundedCache::with_byte_cap(capacity, byte_budget, coverage_weight),
            final_pixels: BoundedCache::with_byte_cap(capacity, byte_budget, final_pixels_weight),
            diagnostics: IconDiagnostics::default(),
        }
    }

    /// The total weighted bytes across every layer.
    pub(super) fn memory_bytes(&self) -> u64 {
        self.records.bytes().saturating_add(self.coverage.bytes()).saturating_add(self.final_pixels.bytes())
    }

    /// Evict oldest entries across layers until the shared budget holds.
    fn trim_memory(&mut self) {
        while self.memory_bytes() > self.byte_budget {
            if self.records.evict_oldest() || self.final_pixels.evict_oldest() || self.coverage.evict_oldest() {
                continue;
            }
            break;
        }
    }

    /// The current generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The current cache mode.
    #[must_use]
    pub const fn mode(&self) -> CacheMode {
        self.mode
    }

    /// Apply one event through the cache's only transition owner.
    pub fn transition(&mut self, event: IconEvent) -> TransitionResult {
        match event {
            IconEvent::Request { key, recipe, pixel_box, tint, accent, background, transparency, look, generation } => {
                self.request(
                    &key,
                    RenderSpec { recipe, pixel_box, tint, accent, background, transparency, look, generation },
                )
            }
            IconEvent::CoverageReady { key, coverage } => self.coverage_ready(key, coverage),
            IconEvent::RenderStarted { key, generation, request_id } => {
                self.render_started(&key, generation, request_id)
            }
            IconEvent::RenderFinished { key, generation, request_id, pixels } => {
                self.render_finished(&key, generation, request_id, pixels)
            }
            IconEvent::RenderFailed { key, generation, request_id, error } => {
                self.render_failed(&key, generation, request_id, error)
            }
            IconEvent::ThemeChanged { generation, changed_colors } => self.theme_changed(generation, &changed_colors),
            IconEvent::PixelSizeChanged { generation } | IconEvent::IconSizeChanged { generation } => {
                self.size_changed(generation)
            }
            IconEvent::Invalidate { generation } => self.invalidate(generation),
            IconEvent::ScrimChanged { generation } => self.scrim_changed(generation),
            IconEvent::EffectChanged { generation } => self.effect_changed(generation),
            IconEvent::CacheModeChanged { mode, generation } => self.cache_mode_changed(mode, generation),
        }
    }

    /// Read one lifecycle record.
    #[must_use]
    pub fn record(&self, key: &FinalRasterKey) -> Option<&CacheRecord> {
        self.records.peek(key)
    }

    /// Read normalized coverage from the coverage cache.
    pub fn coverage(&mut self, key: &RasterKey) -> Option<&Coverage> {
        if self.mode == CacheMode::Off {
            return None;
        }
        self.coverage.get(key)
    }

    /// Read final pixels from the final-pixel cache.
    pub fn final_pixels(&mut self, key: &FinalRasterKey) -> Option<&RgbaPixels> {
        if self.mode == CacheMode::Off {
            return None;
        }
        self.final_pixels.get(key).map(Arc::as_ref)
    }

    /// The number of lifecycle records.
    #[must_use]
    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    /// The number of coverage entries.
    #[must_use]
    pub fn coverage_count(&self) -> usize {
        self.coverage.len()
    }

    /// The number of final-pixel entries.
    #[must_use]
    pub fn final_pixel_count(&self) -> usize {
        self.final_pixels.len()
    }

    /// The current diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> IconDiagnostics {
        let mut diagnostics = self.diagnostics;
        diagnostics.evictions = self
            .records
            .evictions()
            .saturating_add(self.coverage.evictions())
            .saturating_add(self.final_pixels.evictions());
        diagnostics
    }

    /// Record measured raster time.
    pub fn record_raster_duration(&mut self, duration: Duration) {
        self.diagnostics.raster_microseconds = self
            .diagnostics
            .raster_microseconds
            .saturating_add(u64::try_from(duration.as_micros()).unwrap_or_default());
    }

    /// Record one terminal-glyph fallback selection.
    pub fn record_fallback(&mut self) {
        self.diagnostics.fallback_selections = self.diagnostics.fallback_selections.saturating_add(1);
    }

    fn coverage_ready(&mut self, key: RasterKey, coverage: Coverage) -> TransitionResult {
        if coverage.width() != key.pixel_box().width() || coverage.height() != key.pixel_box().height() {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        if self.mode != CacheMode::Off {
            self.coverage.insert(key, coverage);
            self.trim_memory();
        }
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn request(&mut self, key: &RasterKey, spec: RenderSpec) -> TransitionResult {
        if spec.generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        // Validate before advancing: a malformed request must not drop the
        // active records of the generation it claims to belong to.
        if key.recipe() != &spec.recipe.identity()
            || key.pixel_box() != spec.pixel_box
            || key.frame() != spec.look.frame()
        {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        if spec.generation > self.generation {
            self.generation = spec.generation;
            self.remove_active_records();
        }

        self.diagnostics.requests = self.diagnostics.requests.saturating_add(1);
        if matches!(spec.recipe, IconRecipe::ProceduralFile { .. }) {
            self.diagnostics.procedural_fallbacks = self.diagnostics.procedural_fallbacks.saturating_add(1);
        }

        self.next_request_id = self.next_request_id.saturating_add(1);
        let request_id = self.next_request_id;
        let request = RasterRequest {
            key: key.clone(),
            recipe: spec.recipe,
            pixel_box: spec.pixel_box,
            tint: spec.tint,
            accent: spec.accent,
            background: spec.background,
            transparency: spec.transparency,
            look: spec.look,
            generation: spec.generation,
            request_id,
        };
        let final_key = request.final_key();
        if self.mode != CacheMode::Off
            && let Some(pixels) = self.final_pixels.get(&final_key)
        {
            self.diagnostics.cache_hits = self.diagnostics.cache_hits.saturating_add(1);
            self.records.insert(final_key, CacheRecord::Ready { pixels: Arc::clone(pixels) });
            self.trim_memory();
            return TransitionResult { changed: true, reason: TransitionReason::Accepted };
        }

        self.diagnostics.cache_misses = self.diagnostics.cache_misses.saturating_add(1);
        self.records.insert(final_key, CacheRecord::Queued { request });
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn render_started(&mut self, key: &FinalRasterKey, generation: u64, request_id: u64) -> TransitionResult {
        if generation != self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        let Some(CacheRecord::Queued { request }) = self.records.get(key) else {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        };
        if request.request_id() != request_id {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        let request = request.clone();
        self.records.insert(key.clone(), CacheRecord::Rendering { request, generation });
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn check_rendering(
        &mut self,
        key: &FinalRasterKey,
        generation: u64,
        request_id: u64,
    ) -> Result<(), TransitionResult> {
        if generation != self.generation {
            return Err(TransitionResult { changed: false, reason: TransitionReason::StaleGeneration });
        }
        let Some(CacheRecord::Rendering { request, .. }) = self.records.get(key) else {
            return Err(TransitionResult { changed: false, reason: TransitionReason::InvalidTransition });
        };
        if request.request_id() != request_id {
            return Err(TransitionResult { changed: false, reason: TransitionReason::InvalidTransition });
        }
        Ok(())
    }

    fn render_finished(
        &mut self,
        key: &FinalRasterKey,
        generation: u64,
        request_id: u64,
        pixels: RgbaPixels,
    ) -> TransitionResult {
        if let Err(result) = self.check_rendering(key, generation, request_id) {
            return result;
        }
        if pixels.width() != key.coverage().pixel_box().width()
            || pixels.height() != key.coverage().pixel_box().height()
        {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        let pixels = Arc::new(pixels);
        if self.mode != CacheMode::Off {
            self.final_pixels.insert(key.clone(), Arc::clone(&pixels));
        }
        self.records.insert(key.clone(), CacheRecord::Ready { pixels });
        self.trim_memory();
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn render_failed(
        &mut self,
        key: &FinalRasterKey,
        generation: u64,
        request_id: u64,
        error: RasterError,
    ) -> TransitionResult {
        if let Err(result) = self.check_rendering(key, generation, request_id) {
            return result;
        }
        if matches!(error, RasterError::Font(FontError::MissingGlyph { .. })) {
            self.diagnostics.missing_glyphs = self.diagnostics.missing_glyphs.saturating_add(1);
        }
        self.diagnostics.failures = self.diagnostics.failures.saturating_add(1);
        crate::log::debug("icons", &format!("raster failed: {error}"));
        self.records.insert(key.clone(), CacheRecord::Failed { error });
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn cache_mode_changed(&mut self, mode: CacheMode, generation: u64) -> TransitionResult {
        if generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        self.generation = generation;
        self.mode = mode;
        match mode {
            CacheMode::Off => {
                self.records.clear();
                self.coverage.clear();
                self.final_pixels.clear();
            }
            CacheMode::Memory | CacheMode::Disk => {
                // A mounted slot keeps its settled pixels. Active records from
                // the older generation are dropped; the settling request is
                // stale and the repaint starts fresh.
                self.remove_active_records();
            }
        }
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn theme_changed(&mut self, generation: u64, changed_colors: &[ColorChange]) -> TransitionResult {
        if generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        self.generation = generation;
        self.records.clear();
        self.final_pixels.remove_if(|key| {
            changed_colors.iter().any(|change| {
                change.old != change.new
                    && (key.tint() == change.old || key.accent() == change.old || key.background() == Some(change.old))
            })
        });
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn size_changed(&mut self, generation: u64) -> TransitionResult {
        if generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        self.generation = generation;
        self.records.clear();
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn invalidate(&mut self, generation: u64) -> TransitionResult {
        if generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        self.generation = generation;
        self.records.clear();
        self.final_pixels.clear();
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    /// Advance the generation for a scrim change while keeping settled pixels.
    ///
    /// The scrim darkening is part of the tint and background, so dimmed and
    /// undimmed pixels have distinct final keys. Keeping them lets a scrim
    /// open or close reuse the other variant instead of re-rasterizing every
    /// icon from scratch.
    fn scrim_changed(&mut self, generation: u64) -> TransitionResult {
        self.keep_settled_pixels(generation)
    }

    /// Advance the generation for an effect change while keeping settled
    /// pixels and their coverage. A canonical look is part of the final key,
    /// so switching back to an earlier effect is a cache hit.
    fn effect_changed(&mut self, generation: u64) -> TransitionResult {
        self.keep_settled_pixels(generation)
    }

    fn keep_settled_pixels(&mut self, generation: u64) -> TransitionResult {
        if generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        self.generation = generation;
        self.remove_active_records();
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn remove_active_records(&mut self) {
        self.records.retain(|_, record| !matches!(record, CacheRecord::Queued { .. } | CacheRecord::Rendering { .. }));
    }
}
