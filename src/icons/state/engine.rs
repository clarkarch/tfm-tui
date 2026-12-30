//! The icon engine: one cache plus the rasterizer that feeds it.

use super::super::effect::IconEffectLook;
use super::super::glyph::{BUNDLED_FONT_CACHE_SALT, FontError};
use super::super::raster::RasterError;
use super::super::raster::{Coverage, PixelBox, Rasterizer, RgbaPixels};
use super::super::{FileCategory, IconRecipe, IconTransparency, RasterTransparency};
use super::ColorChange;
use super::RENDERER_VERSION;
use super::cache::IconCache;
use super::diagnostics::IconDiagnostics;
use super::errors::{IconRenderError, LookupOutcome};
use super::keys::{FinalRasterKey, RasterKey};
use super::records::{CacheRecord, IconEvent};
use crate::cache::CacheMode;
use crate::theme::Color;
use std::sync::Arc;

/// One rasterized procedural fallback and the exact inputs that key it.
///
/// The worker computes it after the primary failed; the event thread stores it
/// under the fallback recipe's own key, never the primary's.
#[derive(Clone, Debug)]
pub struct FallbackRaster {
    /// The fallback recipe that produced these pixels.
    pub recipe: IconRecipe,
    /// The physical pixel box.
    pub pixel_box: PixelBox,
    /// The requested tint.
    pub tint: Color,
    /// The requested background.
    pub background: Color,
    /// The resolved transparency mode.
    pub transparency: RasterTransparency,
    /// The canonical effect look.
    pub look: IconEffectLook,
    /// The normalized alpha coverage.
    pub coverage: Coverage,
    /// The final pixels.
    pub pixels: RgbaPixels,
}

/// The icon engine: one shared rasterizer over one bounded cache.
///
/// The shell looks a request up on the event thread and hands a miss to the CPU
/// pool; the worker rasterizes and the settle stores coverage and final pixels
/// back here.
#[derive(Debug)]
pub struct IconEngine {
    rasterizer: Arc<Rasterizer>,
    pub(super) cache: IconCache,
}

impl IconEngine {
    /// Create an engine with the bundled font.
    ///
    /// # Errors
    ///
    /// Return [`FontError`] when the compiled-in font cannot be loaded.
    pub fn new(capacity: usize) -> Result<Self, FontError> {
        let font = super::super::glyph::BundledFont::load()?;
        Ok(Self { rasterizer: Arc::new(Rasterizer::new(font)), cache: IconCache::new(capacity) })
    }

    /// The current cache generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.cache.generation()
    }

    /// The cache diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> IconDiagnostics {
        self.cache.diagnostics()
    }

    /// Record one terminal-glyph fallback selection.
    pub fn record_fallback(&mut self) {
        self.cache.record_fallback();
    }

    /// The owned cache.
    #[must_use]
    pub const fn cache(&self) -> &IconCache {
        &self.cache
    }

    /// The shared rasterizer, cloned for one worker job.
    #[must_use]
    pub fn rasterizer(&self) -> Arc<Rasterizer> {
        Arc::clone(&self.rasterizer)
    }

    /// Render one icon request at the current generation.
    ///
    /// This is the synchronous convenience path for callers without a worker
    /// pool. The shell uses [`Self::lookup_final`] plus worker rasterization.
    ///
    /// # Errors
    ///
    /// Return [`IconRenderError`] when the request is stale, superseded, or the
    /// rasterizer fails.
    #[allow(clippy::too_many_arguments, reason = "the synchronous helper mirrors one complete render request")]
    pub fn render(
        &mut self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: IconTransparency,
        in_floating_layer: bool,
        look: IconEffectLook,
    ) -> Result<RgbaPixels, IconRenderError> {
        let started = std::time::Instant::now();
        let result = self.render_inner(recipe, pixel_box, tint, background, transparency, in_floating_layer, look);
        self.cache.record_raster_duration(started.elapsed());
        result
    }

    #[allow(clippy::too_many_arguments, reason = "the synchronous helper mirrors one complete render request")]
    fn render_inner(
        &mut self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: IconTransparency,
        in_floating_layer: bool,
        look: IconEffectLook,
    ) -> Result<RgbaPixels, IconRenderError> {
        let effective = transparency.resolve(in_floating_layer);
        let outcome =
            self.lookup_final(recipe, pixel_box, tint, background, transparency, in_floating_layer, look, false);
        let (key, request_id, generation) = match outcome {
            LookupOutcome::Hit(pixels) => return Ok(pixels),
            LookupOutcome::Join { request_id, generation, record_key }
            | LookupOutcome::New { request_id, generation, record_key } => (record_key, request_id, generation),
            LookupOutcome::Stale => return Err(IconRenderError::StaleGeneration),
        };
        if !self.start(&key, generation, request_id) {
            return Err(IconRenderError::RequestSuperseded);
        }
        let rasterizer = Arc::clone(&self.rasterizer);
        match Self::raster(&rasterizer, recipe, pixel_box, tint, background, effective, look) {
            Ok((coverage, pixels)) => {
                if !self.finish(&key, generation, request_id, coverage, pixels.clone()) {
                    return Err(IconRenderError::RequestSuperseded);
                }
                Ok(pixels)
            }
            Err(error) => {
                self.fail(&key, generation, request_id, error.clone());
                let procedure =
                    IconRecipe::ProceduralFile { extension: String::new(), category: FileCategory::Generic };
                let outcome = self.lookup_final(
                    &procedure,
                    pixel_box,
                    tint,
                    background,
                    transparency,
                    in_floating_layer,
                    look,
                    false,
                );
                let (key, request_id, generation) = match outcome {
                    LookupOutcome::Hit(pixels) => return Ok(pixels),
                    LookupOutcome::Join { request_id, generation, record_key }
                    | LookupOutcome::New { request_id, generation, record_key } => (record_key, request_id, generation),
                    LookupOutcome::Stale => return Err(IconRenderError::StaleGeneration),
                };
                if !self.start(&key, generation, request_id) {
                    return Err(IconRenderError::RequestSuperseded);
                }
                match Self::raster(&rasterizer, &procedure, pixel_box, tint, background, effective, look) {
                    Ok((coverage, pixels)) => {
                        if !self.finish(&key, generation, request_id, coverage, pixels.clone()) {
                            return Err(IconRenderError::RequestSuperseded);
                        }
                        Ok(pixels)
                    }
                    Err(fallback_error) => {
                        self.fail(&key, generation, request_id, fallback_error.clone());
                        Err(IconRenderError::Raster(fallback_error))
                    }
                }
            }
        }
    }

    /// Read coverage for one key from the in-memory layer.
    ///
    /// Coverage is theme-independent, so a changed tint can finalize it
    /// without touching the disk or the rasterizer.
    pub fn cached_coverage(&mut self, key: &RasterKey) -> Option<Coverage> {
        self.cache.coverage(key).cloned()
    }

    /// Resolve a request to cached pixels, a joined request, or new work.
    ///
    /// A final-pixel hit inserts a ready record and returns it. A queued or
    /// rendering request with the same key and pixel inputs is joined instead
    /// of rasterizing twice. Otherwise a new request identity is recorded and
    /// returned for the worker. `force_new` skips the join, for a caller that
    /// knows the recorded request has no live job behind it.
    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "the lookup mirrors one render request plus the join override"
    )]
    pub fn lookup_final(
        &mut self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: IconTransparency,
        in_floating_layer: bool,
        look: IconEffectLook,
        force_new: bool,
    ) -> LookupOutcome {
        self.lookup_resolved(
            recipe,
            pixel_box,
            tint,
            background,
            transparency.resolve(in_floating_layer),
            look,
            force_new,
        )
    }

    /// Resolve a request whose transparency is already resolved.
    ///
    /// The runtime resolves the placement policy once (blocks, force, and
    /// floating) and then keys both the primary raster and its fallback by that
    /// exact treatment, so a cached fallback is found by the value that
    /// rendered it.
    #[allow(clippy::too_many_arguments, reason = "the lookup names one complete render request")]
    pub fn lookup_resolved(
        &mut self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
        force_new: bool,
    ) -> LookupOutcome {
        let record_key = Self::record_key(recipe, pixel_box, tint, background, transparency, look);
        if !force_new
            && let Some(CacheRecord::Queued { request } | CacheRecord::Rendering { request, .. }) =
                self.cache.record(&record_key)
        {
            return LookupOutcome::Join {
                request_id: request.request_id(),
                generation: request.generation(),
                record_key,
            };
        }

        let request = self.cache.transition(IconEvent::Request {
            key: record_key.coverage().clone(),
            recipe: recipe.clone(),
            pixel_box,
            tint,
            background,
            transparency,
            look,
            generation: self.cache.generation(),
        });
        if !request.changed() {
            return LookupOutcome::Stale;
        }
        match self.cache.record(&record_key) {
            Some(CacheRecord::Ready { pixels }) => LookupOutcome::Hit(pixels.as_ref().clone()),
            Some(CacheRecord::Queued { request }) => {
                LookupOutcome::New { request_id: request.request_id(), generation: request.generation(), record_key }
            }
            _ => LookupOutcome::Stale,
        }
    }

    /// The lifecycle key for one raster request at one resolved transparency.
    fn record_key(
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
    ) -> FinalRasterKey {
        let coverage = RasterKey::new(recipe, pixel_box, look.frame(), BUNDLED_FONT_CACHE_SALT, RENDERER_VERSION);
        FinalRasterKey::new(coverage, tint, background, transparency, look, RENDERER_VERSION)
    }

    /// Whether the last settled request for this raster failed.
    ///
    /// The runtime uses it to retry the procedural fallback instead of the
    /// primary that just failed, so a transient failure never reads back as a
    /// primary cache hit.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "the check names one complete raster request")]
    pub fn last_failed(
        &self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
    ) -> bool {
        matches!(
            self.cache.record(&Self::record_key(recipe, pixel_box, tint, background, transparency, look)),
            Some(CacheRecord::Failed { .. })
        )
    }

    /// Store one already-rasterized fallback under its own recipe key.
    ///
    /// The fallback was rasterized off-thread after the primary failed. Its
    /// own key keeps the primary's failure record intact, and a second request
    /// for the same fallback reuses the same entry.
    pub fn finish_fallback(&mut self, fallback: FallbackRaster) -> bool {
        let LookupOutcome::New { request_id, generation, record_key } = self.lookup_resolved(
            &fallback.recipe,
            fallback.pixel_box,
            fallback.tint,
            fallback.background,
            fallback.transparency,
            fallback.look,
            false,
        ) else {
            return false;
        };
        if !self.start(&record_key, generation, request_id) {
            return false;
        }
        self.finish(&record_key, generation, request_id, fallback.coverage, fallback.pixels)
    }

    /// Rasterize one request without touching the cache.
    ///
    /// # Errors
    ///
    /// Return [`RasterError`] when coverage or compositing fails.
    #[allow(clippy::too_many_arguments, reason = "the helper names one complete raster request")]
    pub fn raster(
        rasterizer: &Rasterizer,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
    ) -> Result<(Coverage, RgbaPixels), RasterError> {
        let coverage = rasterizer.coverage(recipe, pixel_box, look.frame())?;
        let pixels = rasterizer.finalize(&coverage, tint, background, transparency, look)?;
        Ok((coverage, pixels))
    }

    /// Mark one settled request as rendering before its cache writes.
    ///
    /// Returns whether the generation and request id still matched.
    pub fn start(&mut self, key: &FinalRasterKey, generation: u64, request_id: u64) -> bool {
        self.cache.transition(IconEvent::RenderStarted { key: key.clone(), generation, request_id }).changed()
    }

    /// Store one settled raster on the event thread.
    ///
    /// Returns whether the generation and request id still matched.
    pub fn finish(
        &mut self,
        key: &FinalRasterKey,
        generation: u64,
        request_id: u64,
        coverage: Coverage,
        pixels: RgbaPixels,
    ) -> bool {
        let stored = self.cache.transition(IconEvent::CoverageReady { key: key.coverage().clone(), coverage });
        if !stored.changed() {
            return false;
        }
        self.cache.transition(IconEvent::RenderFinished { key: key.clone(), generation, request_id, pixels }).changed()
    }

    /// Store one failed raster on the event thread.
    ///
    /// Returns whether the generation and request id still matched.
    pub fn fail(&mut self, key: &FinalRasterKey, generation: u64, request_id: u64, error: RasterError) -> bool {
        self.cache.transition(IconEvent::RenderFailed { key: key.clone(), generation, request_id, error }).changed()
    }

    /// Change the cache mode through the transition owner.
    pub fn set_cache_mode(&mut self, mode: CacheMode) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::CacheModeChanged { mode, generation });
        generation
    }

    /// Advance the generation after a theme change.
    ///
    /// Coverage stays reusable. Final pixels for changed recipes are removed.
    pub fn theme_changed(&mut self, changed_colors: &[ColorChange]) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::ThemeChanged { generation, changed_colors: changed_colors.to_vec() });
        generation
    }

    /// Advance the generation after a physical pixel-size change.
    pub fn pixel_size_changed(&mut self) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::PixelSizeChanged { generation });
        generation
    }

    /// Advance the generation after an icon-slot size change.
    pub fn icon_size_changed(&mut self) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::IconSizeChanged { generation });
        generation
    }

    /// Clear final pixels and active requests.
    pub fn invalidate(&mut self) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::Invalidate { generation });
        generation
    }

    /// Advance the generation for a scrim change while keeping settled pixels.
    pub fn scrim_changed(&mut self) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::ScrimChanged { generation });
        generation
    }

    /// Advance the generation for an icon effect change while keeping settled
    /// pixels and coverage.
    pub fn effect_changed(&mut self) -> u64 {
        let generation = self.cache.generation().saturating_add(1);
        self.cache.transition(IconEvent::EffectChanged { generation });
        generation
    }
}
