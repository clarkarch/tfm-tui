//! The bounded icon caches and their single transition owner.
//!
//! ## States
//!
//! - The cache mode is `Off`, `Memory`, or `Disk`.
//! - Each request record is `Queued`, `Rendering`, `Ready`, or `Failed`.
//!
//! ## Events
//!
//! - `CacheModeChanged { mode, generation }`.
//! - A request, coverage completion, render start/finish/failure, and the
//!   generation-advancing invalidation events.
//!
//! ## Invariants
//!
//! - Entering `Off` advances the generation and clears every pixel layer.
//! - Leaving `Off` keeps every layer, including mounted ready pixels.
//! - `request` never serves from `final_pixels` in `Off`.
//! - In `Off`, a coverage or finished render skips its pixel store but still
//!   records the handoff, so the request can still settle.
//! - A stale mode change is discarded.

use super::glyph::{BUNDLED_FONT_CACHE_SALT, FontError};
use super::raster::{Coverage, PixelBox, RasterError, Rasterizer, RgbaPixels};
use super::{IconRecipe, IconTransparency, RasterTransparency, RecipeIdentity};
use crate::cache::CacheMode;
use crate::theme::Color;
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

mod bounded;
mod diagnostics;
pub use bounded::BoundedCache;
pub use diagnostics::IconDiagnostics;

/// The current pure rasterizer version.
pub const RENDERER_VERSION: u32 = 2;

/// The default number of entries in each icon cache layer.
pub const DEFAULT_CACHE_CAPACITY: usize = 512;

/// One theme color that changed between two published themes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorChange {
    old: Color,
    new: Color,
}

impl ColorChange {
    /// Create one changed theme color.
    #[must_use]
    pub const fn new(old: Color, new: Color) -> Self {
        Self { old, new }
    }

    /// The color used before the theme change.
    pub const fn old_color(self) -> Color {
        self.old
    }

    /// The color used after the theme change.
    pub const fn new_color(self) -> Color {
        self.new
    }
}

/// The identity of normalized glyph coverage.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RasterKey {
    recipe: RecipeIdentity,
    pixel_box: PixelBox,
    font_version: String,
    renderer_version: u32,
}

impl RasterKey {
    /// Create a coverage cache key.
    #[must_use]
    pub fn new(recipe: &IconRecipe, pixel_box: PixelBox, font_version: &str, renderer_version: u32) -> Self {
        Self { recipe: recipe.identity(), pixel_box, font_version: font_version.to_owned(), renderer_version }
    }

    /// The recipe identity.
    #[must_use]
    pub fn recipe(&self) -> &RecipeIdentity {
        &self.recipe
    }

    /// The physical pixel box.
    #[must_use]
    pub fn pixel_box(&self) -> PixelBox {
        self.pixel_box
    }

    /// The bundled font version.
    #[must_use]
    pub fn font_version(&self) -> &str {
        &self.font_version
    }

    /// The rasterizer version.
    #[must_use]
    pub fn renderer_version(&self) -> u32 {
        self.renderer_version
    }

    /// The stable disk hash for this coverage key.
    ///
    /// Every key field feeds the shared hash core in a fixed order after the
    /// first byte of an `ICON_DISK_LAYOUT` marker, so a stored
    /// alpha run can never answer for a different recipe, box, font, or
    /// renderer.
    #[must_use]
    pub fn disk_hash(&self) -> u64 {
        use crate::cache::disk::HashFold;
        let mut hash = HashFold::new();
        hash.feed(super::disk::ICON_DISK_LAYOUT);
        hash.feed(self.recipe.to_string().as_bytes());
        hash.feed(self.pixel_box.width().to_le_bytes().as_slice());
        hash.feed(self.pixel_box.height().to_le_bytes().as_slice());
        hash.feed(self.font_version.as_bytes());
        hash.feed(self.renderer_version.to_le_bytes().as_slice());
        hash.feed(BUNDLED_FONT_CACHE_SALT.as_bytes());
        hash.finish()
    }
}

/// The identity of final RGBA pixels.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FinalRasterKey {
    coverage: RasterKey,
    tint: Color,
    background: Option<Color>,
    transparency: RasterTransparency,
    renderer_version: u32,
}

impl FinalRasterKey {
    /// Create a final-pixel cache key.
    ///
    /// The background is omitted in alpha modes because it cannot affect the
    /// output pixels.
    #[must_use]
    pub fn new(
        coverage: RasterKey,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
        renderer_version: u32,
    ) -> Self {
        let background = match transparency {
            RasterTransparency::Flatten => Some(background),
            RasterTransparency::Alpha => None,
        };
        Self { coverage, tint, background, transparency, renderer_version }
    }

    /// The coverage key.
    #[must_use]
    pub fn coverage(&self) -> &RasterKey {
        &self.coverage
    }

    /// The requested tint.
    pub fn tint(&self) -> Color {
        self.tint
    }

    /// The background, or `None` in an alpha mode.
    #[must_use]
    pub fn background(&self) -> Option<Color> {
        self.background
    }

    /// The transparency mode.
    #[must_use]
    pub fn transparency(&self) -> RasterTransparency {
        self.transparency
    }

    /// The rasterizer version.
    #[must_use]
    pub fn renderer_version(&self) -> u32 {
        self.renderer_version
    }
}

/// One queued render request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterRequest {
    key: RasterKey,
    recipe: IconRecipe,
    pixel_box: PixelBox,
    tint: Color,
    background: Color,
    transparency: RasterTransparency,
    generation: u64,
    request_id: u64,
}

impl RasterRequest {
    /// The coverage cache key.
    #[must_use]
    pub fn key(&self) -> &RasterKey {
        &self.key
    }

    /// The complete icon recipe.
    #[must_use]
    pub fn recipe(&self) -> &IconRecipe {
        &self.recipe
    }

    /// The physical pixel box.
    #[must_use]
    pub fn pixel_box(&self) -> PixelBox {
        self.pixel_box
    }

    /// The requested tint.
    pub fn tint(&self) -> Color {
        self.tint
    }

    /// The requested background.
    pub fn background(&self) -> Color {
        self.background
    }

    /// The requested transparency mode.
    #[must_use]
    pub fn transparency(&self) -> RasterTransparency {
        self.transparency
    }

    /// The request generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The unique request identity.
    #[must_use]
    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    fn final_key(&self) -> FinalRasterKey {
        FinalRasterKey::new(
            self.key.clone(),
            self.tint,
            self.background,
            self.transparency,
            self.key.renderer_version(),
        )
    }
}

/// The lifecycle record for one coverage request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheRecord {
    /// The request is waiting for a renderer.
    Queued {
        /// The exact request.
        request: RasterRequest,
    },
    /// The request is being rendered.
    Rendering {
        /// The exact request.
        request: RasterRequest,
        /// The generation that must match completion.
        generation: u64,
    },
    /// The request has final pixels.
    Ready {
        /// The final pixels.
        pixels: RgbaPixels,
    },
    /// The request failed.
    Failed {
        /// The typed raster error.
        error: RasterError,
    },
}

impl CacheRecord {
    /// The request generation, when the record belongs to one.
    #[must_use]
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Queued { request } => Some(request.generation()),
            Self::Rendering { generation, .. } => Some(*generation),
            Self::Ready { .. } | Self::Failed { .. } => None,
        }
    }

    /// The unique request identity, when the record belongs to one.
    #[must_use]
    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Queued { request } | Self::Rendering { request, .. } => Some(request.request_id()),
            Self::Ready { .. } | Self::Failed { .. } => None,
        }
    }

    /// The ready pixels, when present.
    #[must_use]
    pub fn ready_pixels(&self) -> Option<&RgbaPixels> {
        match self {
            Self::Ready { pixels } => Some(pixels),
            _ => None,
        }
    }

    /// The failure, when present.
    #[must_use]
    pub fn failure(&self) -> Option<&RasterError> {
        match self {
            Self::Failed { error } => Some(error),
            _ => None,
        }
    }
}

/// One event accepted by the icon cache transition owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconEvent {
    /// Queue one render.
    Request {
        /// The coverage cache key.
        key: RasterKey,
        /// The complete recipe.
        recipe: IconRecipe,
        /// The physical pixel box.
        pixel_box: PixelBox,
        /// The requested tint.
        tint: Color,
        /// The requested background.
        background: Color,
        /// The requested transparency mode.
        transparency: RasterTransparency,
        /// The request generation.
        generation: u64,
    },
    /// Store normalized coverage for one recipe and size.
    CoverageReady {
        /// The coverage cache key.
        key: RasterKey,
        /// The normalized alpha coverage.
        coverage: Coverage,
    },
    /// Mark one queued request as rendering.
    RenderStarted {
        /// The final-pixel cache key.
        key: FinalRasterKey,
        /// The request generation.
        generation: u64,
        /// The unique request identity.
        request_id: u64,
    },
    /// Complete one rendering request.
    RenderFinished {
        /// The final-pixel cache key.
        key: FinalRasterKey,
        /// The request generation.
        generation: u64,
        /// The unique request identity.
        request_id: u64,
        /// The final pixels.
        pixels: RgbaPixels,
    },
    /// Fail one rendering request.
    RenderFailed {
        /// The final-pixel cache key.
        key: FinalRasterKey,
        /// The request generation.
        generation: u64,
        /// The unique request identity.
        request_id: u64,
        /// The raster error.
        error: RasterError,
    },
    /// Advance the generation after a theme change.
    ThemeChanged {
        /// The new generation.
        generation: u64,
        /// Every theme color whose value changed.
        changed_colors: Vec<ColorChange>,
    },
    /// Advance the generation after a physical pixel-size change.
    PixelSizeChanged {
        /// The new generation.
        generation: u64,
    },
    /// Advance the generation after an icon-slot size change.
    IconSizeChanged {
        /// The new generation.
        generation: u64,
    },
    /// Invalidate final pixels and active requests.
    Invalidate {
        /// The new generation.
        generation: u64,
    },
    /// Change the cache mode.
    CacheModeChanged {
        /// The accepted cache mode.
        mode: CacheMode,
        /// The new generation.
        generation: u64,
    },
    /// Advance the generation for a presentation change that keeps pixels.
    ScrimChanged {
        /// The new generation.
        generation: u64,
    },
}

struct RenderSpec {
    recipe: IconRecipe,
    pixel_box: PixelBox,
    tint: Color,
    background: Color,
    transparency: RasterTransparency,
    generation: u64,
}

/// Why one event did not change the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionReason {
    /// The event belonged to an older generation.
    StaleGeneration,
    /// The event did not match the record's current phase.
    InvalidTransition,
    /// The event was accepted.
    Accepted,
}

/// The observable result of one cache transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransitionResult {
    changed: bool,
    reason: TransitionReason,
}

impl TransitionResult {
    /// Whether the event changed the cache.
    #[must_use]
    pub fn changed(self) -> bool {
        self.changed
    }

    /// The transition reason.
    #[must_use]
    pub fn reason(self) -> TransitionReason {
        self.reason
    }
}

/// The single owner of icon cache state and transitions.
#[derive(Debug)]
pub struct IconCache {
    mode: CacheMode,
    generation: u64,
    next_request_id: u64,
    records: BoundedCache<FinalRasterKey, CacheRecord>,
    coverage: BoundedCache<RasterKey, Coverage>,
    final_pixels: BoundedCache<FinalRasterKey, RgbaPixels>,
    diagnostics: IconDiagnostics,
}

impl IconCache {
    /// Create an empty icon cache.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            mode: CacheMode::Memory,
            generation: 0,
            next_request_id: 0,
            records: BoundedCache::new(capacity),
            coverage: BoundedCache::new(capacity),
            final_pixels: BoundedCache::new(capacity),
            diagnostics: IconDiagnostics::default(),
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
            IconEvent::Request { key, recipe, pixel_box, tint, background, transparency, generation } => {
                self.request(&key, RenderSpec { recipe, pixel_box, tint, background, transparency, generation })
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
        self.final_pixels.get(key)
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
        }
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn request(&mut self, key: &RasterKey, spec: RenderSpec) -> TransitionResult {
        if spec.generation < self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        if spec.generation > self.generation {
            self.generation = spec.generation;
            self.remove_active_records();
        }
        if key.recipe() != &spec.recipe.identity() || key.pixel_box() != spec.pixel_box {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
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
            background: spec.background,
            transparency: spec.transparency,
            generation: spec.generation,
            request_id,
        };
        let final_key = request.final_key();
        if self.mode != CacheMode::Off
            && let Some(pixels) = self.final_pixels.get(&final_key)
        {
            self.diagnostics.cache_hits = self.diagnostics.cache_hits.saturating_add(1);
            self.records.insert(final_key, CacheRecord::Ready { pixels: pixels.clone() });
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

    fn render_finished(
        &mut self,
        key: &FinalRasterKey,
        generation: u64,
        request_id: u64,
        pixels: RgbaPixels,
    ) -> TransitionResult {
        if generation != self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        let Some(CacheRecord::Rendering { request, .. }) = self.records.get(key) else {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        };
        if request.request_id() != request_id {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        if pixels.width() != key.coverage().pixel_box().width()
            || pixels.height() != key.coverage().pixel_box().height()
        {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        if self.mode != CacheMode::Off {
            self.final_pixels.insert(key.clone(), pixels.clone());
        }
        self.records.insert(key.clone(), CacheRecord::Ready { pixels });
        TransitionResult { changed: true, reason: TransitionReason::Accepted }
    }

    fn render_failed(
        &mut self,
        key: &FinalRasterKey,
        generation: u64,
        request_id: u64,
        error: RasterError,
    ) -> TransitionResult {
        if generation != self.generation {
            return TransitionResult { changed: false, reason: TransitionReason::StaleGeneration };
        }
        let Some(CacheRecord::Rendering { request, .. }) = self.records.get(key) else {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        };
        if request.request_id() != request_id {
            return TransitionResult { changed: false, reason: TransitionReason::InvalidTransition };
        }
        if matches!(error, RasterError::Font(FontError::MissingGlyph { .. })) {
            self.diagnostics.missing_glyphs = self.diagnostics.missing_glyphs.saturating_add(1);
        }
        self.diagnostics.failures = self.diagnostics.failures.saturating_add(1);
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
                change.old != change.new && (key.tint() == change.old || key.background() == Some(change.old))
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

/// The runtime icon engine that connects rasterization to the cache states.
///
/// The engine owns one shared bundled-font rasterizer and one cache. The shell
/// looks a request up on the event thread and hands a miss to the CPU pool; the
/// worker rasterizes and the settle stores coverage and final pixels back here.
#[derive(Debug)]
pub struct IconEngine {
    rasterizer: Arc<Rasterizer>,
    cache: IconCache,
}

impl IconEngine {
    /// Create an engine with the bundled font.
    ///
    /// # Errors
    ///
    /// Return [`FontError`] when the compiled-in font cannot be loaded.
    pub fn new(capacity: usize) -> Result<Self, FontError> {
        let font = super::glyph::BundledFont::load()?;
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

    /// Record one disk probe hit.
    pub fn record_disk_hit(&mut self) {
        self.cache.diagnostics.disk_hits = self.cache.diagnostics.disk_hits.saturating_add(1);
    }

    /// Record one successful disk write.
    pub fn record_disk_write(&mut self) {
        self.cache.diagnostics.disk_writes = self.cache.diagnostics.disk_writes.saturating_add(1);
    }

    /// Record one failed disk read or write.
    pub fn record_disk_failure(&mut self) {
        self.cache.diagnostics.disk_failures = self.cache.diagnostics.disk_failures.saturating_add(1);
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
    pub fn render(
        &mut self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: IconTransparency,
        in_floating_layer: bool,
    ) -> Result<RgbaPixels, IconRenderError> {
        let started = std::time::Instant::now();
        let result = self.render_inner(recipe, pixel_box, tint, background, transparency, in_floating_layer);
        self.cache.record_raster_duration(started.elapsed());
        result
    }

    fn render_inner(
        &mut self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: IconTransparency,
        in_floating_layer: bool,
    ) -> Result<RgbaPixels, IconRenderError> {
        let effective = transparency.resolve(in_floating_layer);
        let outcome = self.lookup_final(recipe, pixel_box, tint, background, transparency, in_floating_layer, false);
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
        match Self::raster(&rasterizer, recipe, pixel_box, tint, background, effective) {
            Ok((coverage, pixels)) => {
                if !self.finish(&key, generation, request_id, coverage, pixels.clone()) {
                    return Err(IconRenderError::RequestSuperseded);
                }
                Ok(pixels)
            }
            Err(error) => {
                self.fail(&key, generation, request_id, error.clone());
                let procedure =
                    IconRecipe::ProceduralFile { extension: String::new(), category: super::FileCategory::Generic };
                let outcome =
                    self.lookup_final(&procedure, pixel_box, tint, background, transparency, in_floating_layer, false);
                let (key, request_id, generation) = match outcome {
                    LookupOutcome::Hit(pixels) => return Ok(pixels),
                    LookupOutcome::Join { request_id, generation, record_key }
                    | LookupOutcome::New { request_id, generation, record_key } => (record_key, request_id, generation),
                    LookupOutcome::Stale => return Err(IconRenderError::StaleGeneration),
                };
                if !self.start(&key, generation, request_id) {
                    return Err(IconRenderError::RequestSuperseded);
                }
                match Self::raster(&rasterizer, &procedure, pixel_box, tint, background, effective) {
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
        force_new: bool,
    ) -> LookupOutcome {
        let effective_transparency = transparency.resolve(in_floating_layer);
        let key = RasterKey::new(recipe, pixel_box, BUNDLED_FONT_CACHE_SALT, RENDERER_VERSION);
        let record_key = FinalRasterKey::new(key.clone(), tint, background, effective_transparency, RENDERER_VERSION);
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
            key,
            recipe: recipe.clone(),
            pixel_box,
            tint,
            background,
            transparency: effective_transparency,
            generation: self.cache.generation(),
        });
        if !request.changed() {
            return LookupOutcome::Stale;
        }
        match self.cache.record(&record_key) {
            Some(CacheRecord::Ready { pixels }) => LookupOutcome::Hit(pixels.clone()),
            Some(CacheRecord::Queued { request }) => {
                LookupOutcome::New { request_id: request.request_id(), generation: request.generation(), record_key }
            }
            _ => LookupOutcome::Stale,
        }
    }

    /// Rasterize one request without touching the cache.
    ///
    /// # Errors
    ///
    /// Return [`RasterError`] when coverage or compositing fails.
    pub fn raster(
        rasterizer: &Rasterizer,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
    ) -> Result<(Coverage, RgbaPixels), RasterError> {
        let coverage = rasterizer.coverage(recipe, pixel_box)?;
        let pixels = rasterizer.finalize(coverage.clone(), tint, background, transparency)?;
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
}

/// What one cache lookup produced.
#[derive(Debug)]
pub enum LookupOutcome {
    /// Final pixels were already cached.
    Hit(RgbaPixels),
    /// Another request with the same key and pixels is queued or rendering.
    Join {
        /// The existing request identity.
        request_id: u64,
        /// The generation the request belongs to.
        generation: u64,
        /// The final-pixel key.
        record_key: FinalRasterKey,
    },
    /// A new request identity was recorded.
    New {
        /// The new request identity.
        request_id: u64,
        /// The current generation.
        generation: u64,
        /// The final-pixel key.
        record_key: FinalRasterKey,
    },
    /// The request belongs to an older generation.
    Stale,
}

/// Explain why an icon render request did not produce pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRenderError {
    /// The request belonged to an older cache generation.
    StaleGeneration,
    /// Another request replaced the request before it completed.
    RequestSuperseded,
    /// The rasterizer failed.
    Raster(RasterError),
}

impl fmt::Display for IconRenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleGeneration => formatter.write_str("the icon request belongs to an older generation"),
            Self::RequestSuperseded => formatter.write_str("the icon request was superseded"),
            Self::Raster(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for IconRenderError {}

impl From<RasterError> for IconRenderError {
    fn from(error: RasterError) -> Self {
        Self::Raster(error)
    }
}

/// Explain why an icon cache operation failed outside the transition owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconCacheError {
    /// The requested cache key was not present.
    MissingKey,
}

impl fmt::Display for IconCacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the requested icon cache key is missing")
    }
}

impl Error for IconCacheError {}

#[cfg(test)]
mod tests {
    use super::{FinalRasterKey, IconCache, IconEvent, RasterKey, TransitionReason};
    use crate::icons::catalog::Catalog;
    use crate::icons::raster::{PixelBox, RgbaPixels};
    use crate::icons::{IconRecipe, IconStyle, RasterTransparency};
    use crate::theme::Color;

    fn recipe() -> IconRecipe {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist");
        IconRecipe::Glyph {
            role: role.clone(),
            codepoint: catalog.glyph(role).expect("the Rust glyph should exist").filled(),
            style: IconStyle::Filled,
        }
    }

    fn key(recipe: &IconRecipe, pixel_box: PixelBox) -> RasterKey {
        RasterKey::new(recipe, pixel_box, "font-v1", 1)
    }

    /// The final key every test uses for its request tint pair.
    fn record_key(key: &RasterKey) -> FinalRasterKey {
        FinalRasterKey::new(
            key.clone(),
            Color::from_rgb(1, 2, 3),
            Color::from_rgb(4, 5, 6),
            RasterTransparency::Flatten,
            1,
        )
    }

    fn pixels(width: u32, height: u32) -> RgbaPixels {
        RgbaPixels::test_fixture(width, height)
    }

    fn request_id(cache: &IconCache, key: &RasterKey) -> u64 {
        cache
            .record(&record_key(key))
            .and_then(super::CacheRecord::request_id)
            .expect("the queued request should have an identity")
    }

    fn request_id_for(cache: &IconCache, key: &FinalRasterKey) -> u64 {
        cache.record(key).and_then(super::CacheRecord::request_id).expect("the queued request should have an identity")
    }

    #[test]
    fn the_final_key_ignores_background_in_alpha_mode() {
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let coverage = key(&recipe, pixel_box);
        let first = FinalRasterKey::new(
            coverage.clone(),
            Color::from_rgb(1, 2, 3),
            Color::from_rgb(4, 5, 6),
            RasterTransparency::Alpha,
            1,
        );
        let second = FinalRasterKey::new(
            coverage,
            Color::from_rgb(1, 2, 3),
            Color::from_rgb(40, 50, 60),
            RasterTransparency::Alpha,
            1,
        );

        assert_eq!(first, second);
    }

    #[test]
    fn a_stale_completion_is_discarded() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe: recipe.clone(),
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::IconSizeChanged { generation: 1 });

        let result = cache.transition(IconEvent::RenderFinished {
            key: record_key,
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });

        assert!(!result.changed());
        assert_eq!(result.reason(), TransitionReason::StaleGeneration);
        assert_eq!(cache.record_count(), 0);
    }

    #[test]
    fn entering_off_clears_every_layer_and_blocks_final_hits() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe: recipe.clone(),
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::CoverageReady {
            key: key.clone(),
            coverage: crate::icons::raster::Coverage::test_fixture(32, 32),
        });
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });
        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 1);

        let changed =
            cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 1 });

        assert!(changed.changed());
        assert_eq!(cache.mode(), crate::cache::CacheMode::Off);
        assert_eq!(cache.record_count(), 0);
        assert_eq!(cache.coverage_count(), 0);
        assert_eq!(cache.final_pixel_count(), 0);
        assert!(cache.final_pixels(&record_key).is_none());

        let outcome = cache.transition(IconEvent::Request {
            key,
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 1,
        });
        assert!(outcome.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Queued { .. })), "off never hits");
    }

    #[test]
    fn off_skips_pixel_stores_but_still_records_the_handoff() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 1 });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 1,
        });
        let request_id = request_id(&cache, &key);

        let stored = cache.transition(IconEvent::CoverageReady {
            key: key.clone(),
            coverage: crate::icons::raster::Coverage::test_fixture(32, 32),
        });
        assert!(stored.changed());
        assert_eq!(cache.coverage_count(), 0);

        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 1, request_id });
        let finished = cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 1,
            request_id,
            pixels: pixels(32, 32),
        });
        assert!(finished.changed(), "the handoff still settles");
        assert_eq!(cache.final_pixel_count(), 0);
        assert!(cache.record(&record_key).and_then(super::CacheRecord::ready_pixels).is_some());
    }

    #[test]
    fn leaving_off_keeps_every_layer_and_mounted_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 1 });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 1,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 1, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 1,
            request_id,
            pixels: pixels(32, 32),
        });

        let changed =
            cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Disk, generation: 2 });

        assert!(changed.changed());
        assert!(cache.record(&record_key).and_then(super::CacheRecord::ready_pixels).is_some());
        assert_eq!(cache.mode(), crate::cache::CacheMode::Disk);

        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Memory, generation: 3 });
        assert!(cache.record(&record_key).is_some(), "memory keeps the mounted record");
    }

    #[test]
    fn a_stale_mode_change_is_discarded() {
        let mut cache = IconCache::new(4);
        cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Off, generation: 3 });
        let stale =
            cache.transition(IconEvent::CacheModeChanged { mode: crate::cache::CacheMode::Disk, generation: 2 });
        assert!(!stale.changed());
        assert_eq!(stale.reason(), TransitionReason::StaleGeneration);
        assert_eq!(cache.mode(), crate::cache::CacheMode::Off);
    }

    #[test]
    fn a_failed_render_leaves_no_ready_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFailed {
            key: record_key.clone(),
            generation: 0,
            request_id,
            error: crate::icons::raster::RasterError::Paint("test"),
        });

        let record = cache.record(&record_key).expect("the failed record should exist");
        assert!(record.ready_pixels().is_none());
        assert!(record.failure().is_some());
        assert_eq!(cache.final_pixel_count(), 0);
    }

    #[test]
    fn a_theme_change_keeps_coverage_and_removes_only_changed_final_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);

        cache.transition(IconEvent::CoverageReady {
            key: key.clone(),
            coverage: crate::icons::raster::Coverage::test_fixture(32, 32),
        });
        for tint in [Color::from_rgb(1, 2, 3), Color::from_rgb(20, 30, 40)] {
            let record =
                FinalRasterKey::new(key.clone(), tint, Color::from_rgb(4, 5, 6), RasterTransparency::Flatten, 1);
            cache.transition(IconEvent::Request {
                key: key.clone(),
                recipe: recipe.clone(),
                pixel_box,
                tint,
                background: Color::from_rgb(4, 5, 6),
                transparency: RasterTransparency::Flatten,
                generation: 0,
            });
            let request_id = request_id_for(&cache, &record);
            cache.transition(IconEvent::RenderStarted { key: record.clone(), generation: 0, request_id });
            cache.transition(IconEvent::RenderFinished {
                key: record,
                generation: 0,
                request_id,
                pixels: pixels(32, 32),
            });
        }

        cache.transition(IconEvent::ThemeChanged {
            generation: 1,
            changed_colors: vec![super::ColorChange::new(Color::from_rgb(1, 2, 3), Color::from_rgb(10, 20, 30))],
        });

        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 1);
    }

    #[test]
    fn the_final_key_tracks_every_output_affecting_input() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let rust_role = catalog.role("language-rust").expect("the Rust role should exist").clone();
        let python_role = catalog.role("language-python").expect("the Python role should exist").clone();
        let rust = IconRecipe::Glyph {
            role: rust_role.clone(),
            codepoint: catalog.glyph(&rust_role).expect("the Rust glyph should exist").filled(),
            style: IconStyle::Filled,
        };
        let python = IconRecipe::Glyph {
            role: python_role.clone(),
            codepoint: catalog.glyph(&python_role).expect("the Python glyph should exist").filled(),
            style: IconStyle::Filled,
        };
        let rust_codepoint = catalog.glyph(&rust_role).expect("the Rust glyph should exist").filled();
        let outline = IconRecipe::Glyph { role: rust_role, codepoint: rust_codepoint, style: IconStyle::Outline };
        let size = PixelBox::new(32, 32).expect("the size should be valid");
        let other_size = PixelBox::new(33, 32).expect("the size should be valid");
        let tint = Color::from_rgb(1, 2, 3);
        let background = Color::from_rgb(4, 5, 6);
        let base = RasterKey::new(&rust, size, "font-v1", 1);
        let keys = [
            FinalRasterKey::new(base.clone(), tint, background, RasterTransparency::Flatten, 1),
            FinalRasterKey::new(
                RasterKey::new(&python, size, "font-v1", 1),
                tint,
                background,
                RasterTransparency::Flatten,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&outline, size, "font-v1", 1),
                tint,
                background,
                RasterTransparency::Flatten,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&rust, other_size, "font-v1", 1),
                tint,
                background,
                RasterTransparency::Flatten,
                1,
            ),
            FinalRasterKey::new(base.clone(), Color::from_rgb(7, 8, 9), background, RasterTransparency::Flatten, 1),
            FinalRasterKey::new(base.clone(), tint, Color::from_rgb(9, 10, 11), RasterTransparency::Flatten, 1),
            FinalRasterKey::new(base.clone(), tint, background, RasterTransparency::Alpha, 1),
            FinalRasterKey::new(
                RasterKey::new(&rust, size, "font-v2", 1),
                tint,
                background,
                RasterTransparency::Flatten,
                1,
            ),
            FinalRasterKey::new(
                RasterKey::new(&rust, size, "font-v1", 2),
                tint,
                background,
                RasterTransparency::Flatten,
                1,
            ),
        ];

        assert_eq!(keys.iter().collect::<std::collections::BTreeSet<_>>().len(), keys.len());
    }

    #[test]
    fn a_request_moves_through_queued_rendering_and_ready() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        let request = cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        assert!(request.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Queued { .. })));

        let request_id = request_id(&cache, &key);
        let started = cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        assert!(started.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Rendering { .. })));

        let finished = cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });
        assert!(finished.changed());
        assert!(matches!(cache.record(&record_key), Some(super::CacheRecord::Ready { .. })));
        assert_eq!(cache.final_pixel_count(), 1);
    }

    #[test]
    fn invalid_cache_transitions_are_rejected() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        let missing =
            cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id: 1 });
        assert_eq!(missing.reason(), TransitionReason::InvalidTransition);

        let wrong_coverage = cache.transition(IconEvent::CoverageReady {
            key: key.clone(),
            coverage: crate::icons::raster::Coverage::test_fixture(16, 16),
        });
        assert_eq!(wrong_coverage.reason(), TransitionReason::InvalidTransition);

        let mismatched = cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe: IconRecipe::ProceduralFile {
                extension: "rs".to_owned(),
                category: crate::icons::FileCategory::Code,
            },
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        assert_eq!(mismatched.reason(), TransitionReason::InvalidTransition);

        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        let wrong_id =
            cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id: 99 });
        assert_eq!(wrong_id.reason(), TransitionReason::InvalidTransition);

        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        let wrong_size = cache.transition(IconEvent::RenderFinished {
            key: record_key.clone(),
            generation: 0,
            request_id,
            pixels: pixels(16, 16),
        });
        assert_eq!(wrong_size.reason(), TransitionReason::InvalidTransition);
        assert_eq!(cache.final_pixel_count(), 0);
    }

    #[test]
    fn invalidation_events_keep_coverage_and_follow_generation_order() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        cache.transition(IconEvent::CoverageReady {
            key: key.clone(),
            coverage: crate::icons::raster::Coverage::test_fixture(32, 32),
        });
        cache.transition(IconEvent::Request {
            key: key.clone(),
            recipe,
            pixel_box,
            tint: Color::from_rgb(1, 2, 3),
            background: Color::from_rgb(4, 5, 6),
            transparency: RasterTransparency::Flatten,
            generation: 0,
        });
        let request_id = request_id(&cache, &key);
        cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
        cache.transition(IconEvent::RenderFinished {
            key: record_key,
            generation: 0,
            request_id,
            pixels: pixels(32, 32),
        });

        let invalidated = cache.transition(IconEvent::Invalidate { generation: 1 });
        assert!(invalidated.changed());
        assert_eq!(cache.generation(), 1);
        assert_eq!(cache.coverage_count(), 1);
        assert_eq!(cache.final_pixel_count(), 0);

        let stale = cache.transition(IconEvent::ThemeChanged { generation: 0, changed_colors: Vec::new() });
        assert_eq!(stale.reason(), TransitionReason::StaleGeneration);
        let resized = cache.transition(IconEvent::PixelSizeChanged { generation: 2 });
        assert!(resized.changed());
        assert_eq!(cache.coverage_count(), 1);
        let icon_resized = cache.transition(IconEvent::IconSizeChanged { generation: 3 });
        assert!(icon_resized.changed());
        assert_eq!(cache.generation(), 3);
    }

    #[test]
    fn a_final_pixel_hit_reuses_the_cached_pixels() {
        let mut cache = IconCache::new(4);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);
        let record_key = record_key(&key);
        for _ in 0..2 {
            cache.transition(IconEvent::Request {
                key: key.clone(),
                recipe: recipe.clone(),
                pixel_box,
                tint: Color::from_rgb(1, 2, 3),
                background: Color::from_rgb(4, 5, 6),
                transparency: RasterTransparency::Flatten,
                generation: 0,
            });
            if let Some(super::CacheRecord::Queued { request }) = cache.record(&record_key) {
                let request_id = request.request_id();
                cache.transition(IconEvent::RenderStarted { key: record_key.clone(), generation: 0, request_id });
                cache.transition(IconEvent::RenderFinished {
                    key: record_key.clone(),
                    generation: 0,
                    request_id,
                    pixels: pixels(32, 32),
                });
            }
        }

        assert_eq!(cache.final_pixel_count(), 1);
        assert_eq!(cache.diagnostics().cache_hits(), 1);
        assert_eq!(cache.diagnostics().cache_misses(), 1);
    }

    #[test]
    fn cache_bounds_are_enforced() {
        let mut cache = IconCache::new(2);
        let recipe = recipe();
        for width in [32, 33, 34] {
            let size = PixelBox::new(width, 32).expect("the size should be valid");
            let key = key(&recipe, size);
            cache.transition(IconEvent::CoverageReady {
                key,
                coverage: crate::icons::raster::Coverage::test_fixture(width, 32),
            });
        }

        assert_eq!(cache.coverage_count(), 2);
        assert_eq!(cache.diagnostics().evictions(), 1);
    }

    #[test]
    fn the_final_pixel_cache_is_bounded() {
        let mut cache = IconCache::new(2);
        let recipe = recipe();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let key = key(&recipe, pixel_box);

        for tint in [Color::from_rgb(1, 2, 3), Color::from_rgb(4, 5, 6), Color::from_rgb(7, 8, 9)] {
            let record =
                FinalRasterKey::new(key.clone(), tint, Color::from_rgb(10, 11, 12), RasterTransparency::Flatten, 1);
            cache.transition(IconEvent::Request {
                key: key.clone(),
                recipe: recipe.clone(),
                pixel_box,
                tint,
                background: Color::from_rgb(10, 11, 12),
                transparency: RasterTransparency::Flatten,
                generation: 0,
            });
            let request_id = request_id_for(&cache, &record);
            cache.transition(IconEvent::RenderStarted { key: record.clone(), generation: 0, request_id });
            cache.transition(IconEvent::RenderFinished {
                key: record,
                generation: 0,
                request_id,
                pixels: pixels(32, 32),
            });
        }

        assert_eq!(cache.final_pixel_count(), 2);
        // The record and final-pixel caches share the bound, so both evict.
        assert!(cache.diagnostics().evictions() >= 1);
    }
}
