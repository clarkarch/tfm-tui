//! Presenting one icon request through the cache, disk tier, and workers.

use super::super::effect::IconEffectLook;
use super::super::raster::{PixelBox, RgbaPixels};
use super::super::state::{FinalRasterKey, IconEngine, LookupOutcome};
use super::super::view::{IconView, MountOutcome};
use super::super::{FileCategory, IconMode, IconRecipe, IconStyle, IconTransparency, RasterTransparency};
use super::backend::RuntimeBackend;
use super::errors::IconRuntimeError;
use super::geometry::IconSlotSize;
use super::graphics::{GlyphFallbackReason, GraphicsSupport, IconPresentation, ProtocolSettlement};
use super::jobs::{PendingStage, RasterSpec, RasterToken};
use super::request::IconRenderRequest;
use super::request::IconSemanticRequest;
use super::{IconRuntime, procedural_fallback_recipe, simple_text_glyph};
use crate::cache::CacheMode;
use crate::config::TransparentBg;
use crate::theme::Color;

/// One placement's resolved paint decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IconPaint {
    /// Pixel treatment for this placement.
    pub(super) transparency: RasterTransparency,
    /// Opaque slot surface, or `None` to leave the slot transparent.
    pub(super) surface: Option<Color>,
    /// Foreground tint, with the scrim shade baked in.
    pub(super) tint: Color,
    /// Resolved theme accent, with the scrim shade and post transform baked in.
    pub(super) accent: Color,
    /// Flatten background, with the scrim shade baked in.
    pub(super) background: Color,
    /// Whether the placement opts out of the scrim's own opacity.
    pub(super) exempt_from_dim: bool,
    /// The canonical icon effect look.
    pub(super) look: IconEffectLook,
}

/// What one present pass should do after its cache lookup.
enum PresentStep {
    /// Mount these cached or synchronously rasterized pixels.
    Mount { pixels: RgbaPixels, procedural_fallback: bool },
    /// Join an existing worker request.
    Join,
    /// Enqueue a new worker request for one recipe.
    Submit { request_id: u64, key: FinalRasterKey, recipe: IconRecipe },
}

impl IconRuntime {
    /// The icon transparency one placement actually uses.
    ///
    /// `Blocks` always flattens, in every layer and before the force upgrade,
    /// because the half-block protocol samples RGB only. An active
    /// post-processing effect keeps straight alpha in every layer on terminals
    /// that composite image alpha, so transparent margins show the filtered
    /// cell background instead of a baked square the cell filter cannot change.
    /// Without an effect, Force keeps straight alpha for resting icons only
    /// and floating layers keep their configured treatment. A scrim never
    /// changes this result: it only shades the pixels and decides whether the
    /// slot needs an opaque surface.
    pub(super) const fn effective_transparency(
        &self,
        configured: IconTransparency,
        mode: IconMode,
        in_floating_layer: bool,
    ) -> IconTransparency {
        if matches!(mode, IconMode::Blocks) {
            return IconTransparency::Flatten;
        }
        if self.post_tint.is_some() && self.graphics.supports_alpha_images() {
            return IconTransparency::Alpha;
        }
        if matches!(self.transparent_bg, TransparentBg::Force)
            && !in_floating_layer
            && self.graphics.supports_alpha_images()
            && matches!(configured, IconTransparency::Flatten)
        {
            return IconTransparency::AlphaExceptFloating;
        }
        configured
    }

    /// Resolve one placement's transparency, slot surface, and shades.
    ///
    /// This is the single owner of the scrim paint decision. A scrim shades the
    /// raster but never changes its transparency: an alpha raster stays
    /// transparent and exempt from the scrim's opacity, while a flattened one
    /// paints its slot surface so the scrim darkens it like its neighbours.
    pub(super) fn paint_plan(&self, request: IconRenderRequest<'_>, mode: IconMode) -> IconPaint {
        let floating = request.in_floating_layer();
        let transparency =
            self.effective_transparency(request.settings().transparency(), mode, floating).resolve(floating);
        let shade = self.scrim_shade.filter(|_| !floating);
        let (tint, accent, background) = match shade {
            Some(shade) => (
                request.tint().shaded(shade.foreground),
                self.accent.shaded(shade.foreground),
                request.background().shaded(shade.background),
            ),
            None => (request.tint(), self.accent, request.background()),
        };
        let (tint, accent, background) = match self.post_tint() {
            Some(post) => {
                let tint = post.foreground(tint);
                let accent = post.foreground(accent);
                let force_translucent = matches!(self.transparent_bg, TransparentBg::Force) && !floating;
                let background = post.background(background, request.background(), force_translucent);
                (tint, accent, background)
            }
            None => (tint, accent, background),
        };
        // A floating layer sits above the scrim, so its slot keeps the layer's
        // own opaque surface. A resting placement under a scrim is always
        // exempt: its pixels carry the shade, and an alpha raster must not be
        // alpha-faded a second time. Only an actually opaque raster paints the
        // slot; an alpha one leaves it clear so its empty pixels show the faded
        // workspace. The surface stays unfiltered: the post filter transforms
        // the cell background after paint, just like its neighbours.
        let opaque = matches!(transparency, RasterTransparency::Flatten);
        let surface = (floating || (shade.is_some() && opaque)).then(|| request.background());
        IconPaint {
            transparency,
            surface,
            tint,
            accent,
            background,
            exempt_from_dim: floating || shade.is_some(),
            look: self.icon_effect.look(),
        }
    }

    /// Render one recipe and mount the selected presentation.
    ///
    /// A raster reserves the slot without showing a terminal glyph while it is
    /// prepared. A failed recipe uses the procedural raster. A graphics failure
    /// selects the terminal-glyph fallback only after the failure is known.
    ///
    /// `Glyph` mode and text-only terminals mount the codepoint immediately.
    /// Every raster mode waits for [`ProtocolSettlement::Settled`]: while
    /// `Pending` the raster is cached and [`IconPresentation::Pending`] is
    /// returned without mounting, so the first visible frame never paints the
    /// half-block fallback. Before the terminal reports a physical resolution
    /// nothing is submitted, because the nominal cell would key the caches to
    /// a box the report is about to replace. `Off` rasterizes in this pass,
    /// because it keeps no handoff for a later one to mount.
    ///
    /// # Errors
    ///
    /// Return [`IconRuntimeError`] when the requested physical canvas is
    /// invalid or a mounted slot belongs to a newer generation.
    #[allow(clippy::too_many_lines, reason = "the cache, sync, and worker paths stay beside their guards")]
    pub fn present(
        &mut self,
        view: &mut IconView,
        request: IconRenderRequest<'_>,
    ) -> Result<IconPresentation, IconRuntimeError> {
        let pixel_box = self.physical_pixel_box(request.slot())?;
        let style = request.settings().style();
        let mode = request.settings().mode();
        view.set_protocol(self.protocol_for(mode));

        if matches!(&self.backend, RuntimeBackend::Unavailable(_)) {
            let glyph = self.fallback_glyph(request.recipe(), style, GlyphFallbackReason::BundledResourceUnavailable);
            return self.mount_glyph_presentation(
                view,
                glyph,
                GlyphFallbackReason::BundledResourceUnavailable,
                request.tint(),
            );
        }
        if matches!(mode, IconMode::Glyph) {
            let glyph = self.fallback_glyph(request.recipe(), style, GlyphFallbackReason::ForcedMode);
            return self.mount_glyph_presentation(view, glyph, GlyphFallbackReason::ForcedMode, request.tint());
        }
        if matches!(self.graphics, GraphicsSupport::TextOnly) {
            let glyph = self.fallback_glyph(request.recipe(), style, GlyphFallbackReason::UnsupportedTerminal);
            return self.mount_glyph_presentation(
                view,
                glyph,
                GlyphFallbackReason::UnsupportedTerminal,
                request.tint(),
            );
        }

        let graphics_fallback = self.fallback_glyph(request.recipe(), style, GlyphFallbackReason::GraphicsFailure);
        let paint = self.paint_plan(request, mode);
        view.set_scrim_surface(paint.surface.is_some(), paint.surface);
        view.set_scrim_exempt(paint.exempt_from_dim);
        let tint = paint.tint;
        let accent = paint.accent;
        let background = paint.background;
        let raster_transparency = paint.transparency;
        let look = paint.look;
        let settled = matches!(self.settlement, ProtocolSettlement::Settled);
        let (generation, step) = {
            let RuntimeBackend::Ready { engine, .. } = &mut self.backend else {
                return Err(IconRuntimeError::RasterUnavailable);
            };
            let generation = engine.generation();
            if view.prepare_raster(generation) == MountOutcome::Stale {
                return Err(IconRuntimeError::StaleGeneration);
            }
            if !settled && !self.metrics.has_physical_resolution() {
                // The nominal cell is only an estimate. Keying a raster or a
                // tier probe to it would be thrown away by the real report, so
                // wait for the settled pass, which is one geometry per launch.
                return Ok(IconPresentation::Pending { generation });
            }
            // `Off` keeps no pixels between visits, so its settled handoff can
            // never be read back by a later present: run it synchronously and
            // mount in the same pass instead of losing the icon forever.
            let async_workers = self.workers.is_some() && self.policy.mode != CacheMode::Off;
            // A failed raster stays failed under its own key. Retry the
            // procedural fallback instead, which the workers cache under its
            // own recipe key, so a transient primary failure never reads back
            // as a primary cache hit.
            let fallback = procedural_fallback_recipe(request.recipe());
            let retrying_fallback =
                engine.last_failed(request.recipe(), pixel_box, tint, accent, background, raster_transparency, look);
            let selected = if retrying_fallback { &fallback } else { request.recipe() };
            let mut outcome =
                engine.lookup_resolved(selected, pixel_box, tint, accent, background, raster_transparency, look, false);
            // A cancelled request can leave its cache record queued with no job
            // behind it, so a join against a dead request id is retried as new.
            if async_workers
                && let LookupOutcome::Join { request_id, .. } = &outcome
                && !self.pending.contains_key(request_id)
            {
                outcome = engine.lookup_resolved(
                    selected,
                    pixel_box,
                    tint,
                    accent,
                    background,
                    raster_transparency,
                    look,
                    true,
                );
            }
            match outcome {
                LookupOutcome::Hit(pixels) => {
                    (generation, PresentStep::Mount { pixels, procedural_fallback: retrying_fallback })
                }
                LookupOutcome::Stale => return Err(IconRuntimeError::StaleGeneration),
                LookupOutcome::Join { .. } if async_workers => (generation, PresentStep::Join),
                LookupOutcome::New { request_id, generation: stamped, record_key } if async_workers => {
                    if let Some(pixels) = cached_coverage_pixels(
                        engine,
                        &record_key,
                        tint,
                        accent,
                        background,
                        raster_transparency,
                        look,
                        request_id,
                        stamped,
                    ) {
                        (generation, PresentStep::Mount { pixels, procedural_fallback: retrying_fallback })
                    } else {
                        (generation, PresentStep::Submit { request_id, key: record_key, recipe: selected.clone() })
                    }
                }
                LookupOutcome::Join { request_id, generation: stamped, record_key }
                | LookupOutcome::New { request_id, generation: stamped, record_key } => {
                    // Coverage is theme-independent and already in memory, so
                    // try it before the disk tier and the rasterizer.
                    let mut inline_pixels = cached_coverage_pixels(
                        engine,
                        &record_key,
                        tint,
                        accent,
                        background,
                        raster_transparency,
                        look,
                        request_id,
                        stamped,
                    );
                    // The synchronous path reads the tier inline, so tests and
                    // the no-worker path exercise the cache without a pool.
                    let disk_tier = (self.policy.mode == CacheMode::Disk).then(|| self.policy.tier.clone()).flatten();
                    if inline_pixels.is_none()
                        && let Some(tier) = &disk_tier
                    {
                        match tier.read_coverage(record_key.coverage()) {
                            Ok(Some(coverage)) => {
                                let rasterizer = engine.rasterizer();
                                match rasterizer.finalize(
                                    &coverage,
                                    tint,
                                    accent,
                                    background,
                                    raster_transparency,
                                    look,
                                ) {
                                    Ok(pixels) => {
                                        if !engine.start(&record_key, stamped, request_id) {
                                            return Err(IconRuntimeError::StaleGeneration);
                                        }
                                        if !engine.finish(
                                            &record_key,
                                            stamped,
                                            request_id,
                                            coverage.clone(),
                                            pixels.clone(),
                                        ) {
                                            return Err(IconRuntimeError::StaleGeneration);
                                        }
                                        engine.record_disk_hit();
                                        inline_pixels = Some(pixels);
                                    }
                                    Err(_) => engine.record_disk_failure(),
                                }
                            }
                            Ok(None) => {}
                            Err(_) => engine.record_disk_failure(),
                        }
                    }
                    if let Some(pixels) = inline_pixels {
                        (generation, PresentStep::Mount { pixels, procedural_fallback: retrying_fallback })
                    } else {
                        if !engine.start(&record_key, stamped, request_id) {
                            return Err(IconRuntimeError::StaleGeneration);
                        }
                        match IconEngine::raster(
                            &engine.rasterizer(),
                            selected,
                            pixel_box,
                            tint,
                            accent,
                            background,
                            raster_transparency,
                            look,
                        ) {
                            Ok((coverage, pixels)) => {
                                if !engine.finish(&record_key, stamped, request_id, coverage.clone(), pixels.clone()) {
                                    return Err(IconRuntimeError::StaleGeneration);
                                }
                                if let Some(tier) = &disk_tier {
                                    let _ = tier.write_coverage(record_key.coverage(), &coverage);
                                }
                                (generation, PresentStep::Mount { pixels, procedural_fallback: retrying_fallback })
                            }
                            Err(error) => {
                                engine.fail(&record_key, stamped, request_id, error);
                                match engine.lookup_resolved(
                                    &fallback,
                                    pixel_box,
                                    tint,
                                    accent,
                                    background,
                                    raster_transparency,
                                    look,
                                    false,
                                ) {
                                    LookupOutcome::Hit(pixels) => {
                                        (generation, PresentStep::Mount { pixels, procedural_fallback: true })
                                    }
                                    LookupOutcome::New { request_id, record_key, generation: fallback_generation }
                                    | LookupOutcome::Join { request_id, record_key, generation: fallback_generation } =>
                                    {
                                        if !engine.start(&record_key, fallback_generation, request_id) {
                                            return Err(IconRuntimeError::StaleGeneration);
                                        }
                                        let (coverage, pixels) = match IconEngine::raster(
                                            &engine.rasterizer(),
                                            &fallback,
                                            pixel_box,
                                            tint,
                                            accent,
                                            background,
                                            raster_transparency,
                                            look,
                                        ) {
                                            Ok(pair) => pair,
                                            Err(error) => {
                                                engine.fail(&record_key, fallback_generation, request_id, error);
                                                return Err(IconRuntimeError::RasterUnavailable);
                                            }
                                        };
                                        if !engine.finish(
                                            &record_key,
                                            fallback_generation,
                                            request_id,
                                            coverage,
                                            pixels.clone(),
                                        ) {
                                            return Err(IconRuntimeError::StaleGeneration);
                                        }
                                        (generation, PresentStep::Mount { pixels, procedural_fallback: true })
                                    }
                                    LookupOutcome::Stale => return Err(IconRuntimeError::StaleGeneration),
                                }
                            }
                        }
                    }
                }
            }
        };

        match step {
            PresentStep::Join => Ok(IconPresentation::Pending { generation }),
            PresentStep::Submit { request_id, key, recipe } => {
                let spec = RasterSpec {
                    request_id,
                    key,
                    recipe,
                    pixel_box,
                    tint,
                    accent,
                    background,
                    transparency: raster_transparency,
                    look,
                    generation,
                    live: RasterToken::new(),
                };
                let stage = if self.policy.mode == CacheMode::Disk && self.policy.tier.is_some() && self.disk.is_some()
                {
                    PendingStage::Probe
                } else {
                    PendingStage::Raster
                };
                self.submit(spec, stage);
                Ok(IconPresentation::Pending { generation })
            }
            PresentStep::Mount { pixels, procedural_fallback } => {
                if !settled {
                    // The pixels are already in the cache; the reserved slot
                    // stays empty until the protocol settles.
                    return Ok(IconPresentation::Pending { generation });
                }
                match view.mount_raster(&pixels, generation) {
                    Ok(MountOutcome::Accepted) => {
                        Ok(IconPresentation::Raster { generation, pixel_box, procedural_fallback })
                    }
                    Ok(MountOutcome::Stale) => Err(IconRuntimeError::StaleGeneration),
                    Err(_) => self.mount_glyph_presentation(
                        view,
                        graphics_fallback,
                        GlyphFallbackReason::GraphicsFailure,
                        request.tint(),
                    ),
                }
            }
        }
    }

    /// Present one catalog-backed semantic role.
    ///
    /// Semantic UI icons use the same raster engine, cache, capability policy,
    /// and explicit fallback rules as file icons. If the bundled resources are
    /// unavailable, the normal bundled-resource fallback is used.
    ///
    /// # Errors
    ///
    /// Return [`IconRuntimeError::UnknownSemanticRole`] when the catalog does
    /// not contain the requested role. Return the other runtime errors when
    /// the requested physical canvas is invalid or stale.
    pub fn present_semantic(
        &mut self,
        view: &mut IconView,
        request: IconSemanticRequest<'_>,
    ) -> Result<IconPresentation, IconRuntimeError> {
        let recipe = match &self.backend {
            RuntimeBackend::Ready { catalog, .. } => {
                let role = catalog
                    .role(request.role_id)
                    .map_err(|_| IconRuntimeError::UnknownSemanticRole { role: request.role_id.to_owned() })?;
                let definition = catalog
                    .glyph(role)
                    .map_err(|_| IconRuntimeError::UnknownSemanticRole { role: request.role_id.to_owned() })?;
                IconRecipe::Glyph {
                    role: role.clone(),
                    codepoint: definition.codepoint(request.settings.style()),
                    style: request.settings.style(),
                }
            }
            RuntimeBackend::Unavailable(_) => {
                IconRecipe::ProceduralFile { extension: String::new(), category: FileCategory::Generic }
            }
        };
        self.present(
            view,
            IconRenderRequest::new(
                &recipe,
                request.slot,
                request.settings,
                request.tint,
                request.background,
                request.in_floating_layer,
            ),
        )
    }

    /// Return the exact physical canvas for one icon slot.
    ///
    /// # Errors
    ///
    /// Return [`IconRuntimeError::InvalidPixelSize`] when the slot is empty or
    /// exceeds the rasterizer's bounded dimensions.
    pub fn physical_pixel_box(&self, slot: IconSlotSize) -> Result<PixelBox, IconRuntimeError> {
        let width = u32::from(slot.width()).saturating_mul(self.metrics.cell().width());
        let height = u32::from(slot.height()).saturating_mul(self.metrics.cell().height());
        PixelBox::new(width, height).map_err(|_| IconRuntimeError::InvalidPixelSize { width, height })
    }

    fn mount_glyph_presentation(
        &mut self,
        view: &mut IconView,
        glyph: char,
        reason: GlyphFallbackReason,
        tint: Color,
    ) -> Result<IconPresentation, IconRuntimeError> {
        let generation = match &mut self.backend {
            RuntimeBackend::Ready { engine, .. } => {
                engine.record_fallback();
                engine.generation()
            }
            RuntimeBackend::Unavailable(_) => 0,
        };
        if view.mount_glyph(glyph, generation, tint) == MountOutcome::Stale {
            return Err(IconRuntimeError::StaleGeneration);
        }
        Ok(IconPresentation::Glyph { generation, glyph, reason })
    }

    fn fallback_glyph(&self, recipe: &IconRecipe, style: IconStyle, reason: GlyphFallbackReason) -> char {
        match reason {
            GlyphFallbackReason::UnsupportedTerminal => simple_text_glyph(recipe),
            GlyphFallbackReason::BundledResourceUnavailable => '?',
            GlyphFallbackReason::ForcedMode | GlyphFallbackReason::GraphicsFailure => {
                recipe.terminal_glyph().unwrap_or_else(|| match &self.backend {
                    RuntimeBackend::Ready { generic_glyphs, .. } => generic_glyphs.codepoint(style),
                    RuntimeBackend::Unavailable(_) => '?',
                })
            }
        }
    }
}

/// Finalize cached coverage for one request and settle the mount.
#[allow(clippy::too_many_arguments, reason = "the helper names one complete finalization request")]
fn cached_coverage_pixels(
    engine: &mut IconEngine,
    key: &FinalRasterKey,
    tint: Color,
    accent: Color,
    background: Color,
    transparency: RasterTransparency,
    look: IconEffectLook,
    request_id: u64,
    generation: u64,
) -> Option<RgbaPixels> {
    let coverage = engine.cached_coverage(key.coverage())?;
    let pixels = engine.rasterizer().finalize(&coverage, tint, accent, background, transparency, look).ok()?;
    if !engine.start(key, generation, request_id) {
        return None;
    }
    engine.finish(key, generation, request_id, coverage, pixels.clone()).then_some(pixels)
}
