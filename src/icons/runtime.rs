//! The runtime coordinator for physical icon geometry and presentation.
//!
//! ## Transparency policy
//!
//! The effective icon transparency combines the configured `icon-transparency`,
//! the workspace `transparent-bg` mode, the placement's floating flag, an
//! active modal scrim, and the terminal's image capability. Force keeps straight
//! alpha for resting icons on alpha-capable terminals (Kitty, Sixel) and keeps
//! flattening on the half-block fallback, which samples RGB only. An active scrim
//! instead flattens every resting icon and bakes its darkening into the tint and
//! background, because a transparent resting row would otherwise let the scrim
//! fill paint a square behind the icon. Floating layers keep their configured
//! treatment. A background-mode, scrim, or capability change advances the cache
//! generation so every mounted icon re-presents even when its tint and flatten
//! backdrop are unchanged.
//! The graphics flags settle from terminal setup replies after startup, so the
//! caller feeds a refreshed capability once the terminal reports itself; a
//! capability change advances the generation the same way.

use super::catalog::{Catalog, CatalogError};
use super::glyph::{BundledFont, FontError};
use super::raster::PixelBox;
use super::state::{ColorChange, IconDiagnostics, IconEngine};
use super::view::{IconView, MountOutcome};
use super::{IconRecipe, IconSettings, IconStyle, IconTransparency};
use crate::config::TransparentBg;
use crate::theme::Color;
use opentui::native::{Capabilities, CapabilityFlags};
use std::error::Error;
use std::fmt;

/// The nominal physical cell size used before the terminal reports its size.
pub const NOMINAL_CELL_WIDTH: u32 = 8;
/// The nominal physical cell height used before the terminal reports its size.
pub const NOMINAL_CELL_HEIGHT: u32 = 16;

/// The physical size of one terminal cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellPixelSize {
    width: u32,
    height: u32,
}

impl CellPixelSize {
    /// Create a cell size.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width: if width == 0 { 1 } else { width }, height: if height == 0 { 1 } else { height } }
    }

    /// The physical cell width.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// The physical cell height.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }
}

/// The terminal geometry used to turn icon cells into physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalMetrics {
    columns: u16,
    rows: u16,
    cell: CellPixelSize,
    physical_resolution: bool,
}

impl TerminalMetrics {
    /// Create terminal metrics from the cell count and an optional physical size.
    #[must_use]
    pub fn new(columns: u16, rows: u16, physical_size: Option<(u32, u32)>) -> Self {
        let physical_cell = physical_size.filter(|(width, height)| *width > 0 && *height > 0).map(|(width, height)| {
            CellPixelSize::new(width / u32::from(columns.max(1)), height / u32::from(rows.max(1)))
        });
        let cell = physical_cell.unwrap_or(CellPixelSize::new(NOMINAL_CELL_WIDTH, NOMINAL_CELL_HEIGHT));
        Self { columns, rows, cell, physical_resolution: physical_cell.is_some() }
    }

    /// Create terminal metrics that keep an already-known cell size.
    #[must_use]
    pub const fn from_cell(columns: u16, rows: u16, cell: CellPixelSize, physical_resolution: bool) -> Self {
        Self { columns, rows, cell, physical_resolution }
    }

    /// The terminal width in cells.
    #[must_use]
    pub const fn columns(self) -> u16 {
        self.columns
    }

    /// The terminal height in cells.
    #[must_use]
    pub const fn rows(self) -> u16 {
        self.rows
    }

    /// The physical size of one cell.
    #[must_use]
    pub const fn cell(self) -> CellPixelSize {
        self.cell
    }

    /// Whether the cell size came from a reported physical resolution.
    #[must_use]
    pub const fn has_physical_resolution(self) -> bool {
        self.physical_resolution
    }
}

/// The icon slot size in terminal cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconSlotSize {
    width: u16,
    height: u16,
}

impl IconSlotSize {
    /// Create an icon slot size.
    #[must_use]
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }

    /// The slot width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// The slot height in cells.
    #[must_use]
    pub const fn height(self) -> u16 {
        self.height
    }
}

/// One complete request to present an icon in a slot.
#[derive(Clone, Copy, Debug)]
pub struct IconRenderRequest<'a> {
    recipe: &'a IconRecipe,
    slot: IconSlotSize,
    settings: IconSettings,
    tint: Color,
    background: Color,
    in_floating_layer: bool,
}

impl<'a> IconRenderRequest<'a> {
    /// Create one icon presentation request.
    #[must_use]
    pub const fn new(
        recipe: &'a IconRecipe,
        slot: IconSlotSize,
        settings: IconSettings,
        tint: Color,
        background: Color,
        in_floating_layer: bool,
    ) -> Self {
        Self { recipe, slot, settings, tint, background, in_floating_layer }
    }

    /// The icon recipe.
    #[must_use]
    pub const fn recipe(&self) -> &'a IconRecipe {
        self.recipe
    }

    /// The terminal-cell size of the icon slot.
    #[must_use]
    pub const fn slot(&self) -> IconSlotSize {
        self.slot
    }

    /// The presentation settings.
    #[must_use]
    pub const fn settings(&self) -> IconSettings {
        self.settings
    }

    /// The icon tint.
    pub const fn tint(&self) -> Color {
        self.tint
    }

    /// The background behind the icon.
    pub const fn background(&self) -> Color {
        self.background
    }

    /// Whether the icon is inside a floating layer.
    #[must_use]
    pub const fn in_floating_layer(&self) -> bool {
        self.in_floating_layer
    }
}

/// One complete request to present a catalog-backed semantic icon.
#[derive(Clone, Copy, Debug)]
pub struct IconSemanticRequest<'a> {
    role_id: &'a str,
    slot: IconSlotSize,
    settings: IconSettings,
    tint: Color,
    background: Color,
    in_floating_layer: bool,
}

impl<'a> IconSemanticRequest<'a> {
    /// Create one semantic icon presentation request.
    #[must_use]
    pub const fn new(
        role_id: &'a str,
        slot: IconSlotSize,
        settings: IconSettings,
        tint: Color,
        background: Color,
        in_floating_layer: bool,
    ) -> Self {
        Self { role_id, slot, settings, tint, background, in_floating_layer }
    }

    /// The stable semantic role ID.
    #[must_use]
    pub const fn role_id(&self) -> &'a str {
        self.role_id
    }
}

/// Whether the current terminal can display raster images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsSupport {
    /// The terminal can display `OpenTUI` images.
    RasterCapable {
        /// The native graphics flags reported by `OpenTUI`.
        capabilities: CapabilityFlags,
    },
    /// The terminal needs ordinary terminal text.
    TextOnly,
}

impl Default for GraphicsSupport {
    fn default() -> Self {
        Self::RasterCapable { capabilities: CapabilityFlags::default() }
    }
}

impl GraphicsSupport {
    /// Whether `OpenTUI` reported Kitty graphics support.
    #[must_use]
    pub const fn supports_kitty_graphics(self) -> bool {
        match self {
            Self::RasterCapable { capabilities } => capabilities.contains(CapabilityFlags::KITTY_GRAPHICS),
            Self::TextOnly => false,
        }
    }

    /// Whether `OpenTUI` reported Sixel support.
    #[must_use]
    pub const fn supports_sixel(self) -> bool {
        match self {
            Self::RasterCapable { capabilities } => capabilities.contains(CapabilityFlags::SIXEL),
            Self::TextOnly => false,
        }
    }

    /// Whether `OpenTUI` reported SGR pixel support.
    #[must_use]
    pub const fn supports_sgr_pixels(self) -> bool {
        match self {
            Self::RasterCapable { capabilities } => capabilities.contains(CapabilityFlags::SGR_PIXELS),
            Self::TextOnly => false,
        }
    }

    /// Whether the terminal composites image alpha, so a straight-alpha icon
    /// keeps transparent margins instead of a painted square.
    ///
    /// Kitty transmits RGBA and Sixel drops fully transparent pixels, so both
    /// show the artwork over the backdrop. The half-block fallback samples
    /// pixels by RGB only and cannot represent alpha, so it is excluded.
    #[must_use]
    pub const fn supports_alpha_images(self) -> bool {
        self.supports_kitty_graphics() || self.supports_sixel()
    }
}

/// Detect terminals that cannot present terminal images.
///
/// The `TERM` value and `OpenTUI`'s reported terminal name are both checked.
/// Dumb terminals and the Linux console use ordinary text in tfm. Other
/// terminals keep `OpenTUI`'s automatic image protocol selection. A missing
/// Kitty, Sixel, or SGR pixel capability is not a text-only result because
/// `OpenTUI` can fall back to half-block images.
#[must_use]
pub fn graphics_support_for_session(term: Option<&str>, capabilities: Option<&Capabilities>) -> GraphicsSupport {
    let term_is_text_only = term.is_some_and(is_text_only_terminal);
    let detected_is_text_only =
        capabilities.is_some_and(|capabilities| is_text_only_terminal(&capabilities.terminal_name));
    if term_is_text_only || detected_is_text_only {
        GraphicsSupport::TextOnly
    } else {
        GraphicsSupport::RasterCapable {
            capabilities: capabilities.map_or_else(CapabilityFlags::default, |capabilities| capabilities.flags),
        }
    }
}

fn is_text_only_terminal(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "dumb" | "linux")
}

/// Why the runtime selected a terminal glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphFallbackReason {
    /// Forced-glyph mode was selected by the user.
    ForcedMode,
    /// The terminal cannot display raster images.
    UnsupportedTerminal,
    /// The bundled icon resources could not be loaded.
    BundledResourceUnavailable,
    /// `OpenTUI` rejected the raster image.
    GraphicsFailure,
}

/// The presentation mounted for one icon request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconPresentation {
    /// A raster image was mounted.
    Raster {
        /// The accepted cache generation.
        generation: u64,
        /// The exact physical pixel canvas.
        pixel_box: PixelBox,
        /// Whether a failed glyph recipe used the procedural fallback.
        procedural_fallback: bool,
    },
    /// A terminal glyph was mounted.
    Glyph {
        /// The accepted cache generation.
        generation: u64,
        /// The terminal character.
        glyph: char,
        /// Why the glyph was selected.
        reason: GlyphFallbackReason,
    },
}

#[derive(Clone, Copy, Debug)]
struct GenericGlyphs {
    filled: char,
    outline: char,
}

impl GenericGlyphs {
    fn codepoint(self, style: IconStyle) -> char {
        match style {
            IconStyle::Filled => self.filled,
            IconStyle::Outline => self.outline,
        }
    }
}

fn load_runtime_backend(capacity: usize) -> Result<RuntimeBackend, RuntimeUnavailable> {
    let catalog = Catalog::embedded().map_err(RuntimeUnavailable::Catalog)?;
    let font = BundledFont::load().map_err(RuntimeUnavailable::Font)?;
    font.validate_catalog(&catalog).map_err(RuntimeUnavailable::Font)?;
    let role = catalog.role("generic-file").map_err(RuntimeUnavailable::Catalog)?;
    let definition = catalog.glyph(role).map_err(RuntimeUnavailable::Catalog)?;
    let generic_glyphs =
        GenericGlyphs { filled: definition.filled(), outline: definition.outline().unwrap_or(definition.filled()) };
    let engine = IconEngine::new(capacity).map_err(RuntimeUnavailable::Font)?;
    Ok(RuntimeBackend::Ready { engine: Box::new(engine), generic_glyphs, catalog })
}

#[derive(Debug)]
enum RuntimeBackend {
    Ready { engine: Box<IconEngine>, generic_glyphs: GenericGlyphs, catalog: Catalog },
    Unavailable(RuntimeUnavailable),
}

/// The runtime icon engine that coordinates geometry, caching, and mounting.
///
/// The engine owns one bounded cache and one bundled-font rasterizer. It does
/// not own file entries or icon slots. A browser supplies each slot and mounts
/// the returned presentation through [`IconView`].
pub struct IconRuntime {
    backend: RuntimeBackend,
    metrics: TerminalMetrics,
    graphics: GraphicsSupport,
    transparent_bg: TransparentBg,
    scrim_dim: Option<u8>,
}

impl fmt::Debug for IconRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IconRuntime")
            .field("backend", &self.backend)
            .field("metrics", &self.metrics)
            .field("graphics", &self.graphics)
            .field("transparent_bg", &self.transparent_bg)
            .field("scrim_dim", &self.scrim_dim)
            .finish()
    }
}

impl IconRuntime {
    /// Create a runtime with the bundled font and default cache capacity.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(super::state::DEFAULT_CACHE_CAPACITY)
    }

    /// Create a runtime with one bounded capacity for each cache layer.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let backend = match load_runtime_backend(capacity) {
            Ok(backend) => backend,
            Err(error) => RuntimeBackend::Unavailable(error),
        };
        Self {
            backend,
            metrics: TerminalMetrics::new(80, 24, None),
            graphics: GraphicsSupport::default(),
            transparent_bg: TransparentBg::Off,
            scrim_dim: None,
        }
    }

    /// The current terminal metrics.
    #[must_use]
    pub const fn metrics(&self) -> TerminalMetrics {
        self.metrics
    }

    /// The current graphics capability.
    #[must_use]
    pub const fn graphics_support(&self) -> GraphicsSupport {
        self.graphics
    }

    /// The current cache generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        match &self.backend {
            RuntimeBackend::Ready { engine, .. } => engine.generation(),
            RuntimeBackend::Unavailable(_) => 0,
        }
    }

    /// Set whether the current terminal can display raster images.
    ///
    /// A change advances the generation so every mounted icon re-presents with
    /// the new effective transparency. The graphics flags settle from terminal
    /// setup replies after startup, so the caller re-reads them once the
    /// terminal reports itself and feeds the result here; an unchanged value
    /// does not churn the cache.
    pub fn set_graphics_support(&mut self, support: GraphicsSupport) {
        if self.graphics != support {
            self.graphics = support;
            self.invalidate();
        }
    }

    /// The current workspace background treatment.
    #[must_use]
    pub const fn transparent_bg(&self) -> TransparentBg {
        self.transparent_bg
    }

    /// Set the workspace background treatment.
    ///
    /// A change advances the generation so every mounted icon re-presents with
    /// the new effective transparency, even when its tint and flatten backdrop
    /// are unchanged.
    pub fn set_transparent_bg(&mut self, mode: TransparentBg) {
        if self.transparent_bg != mode {
            self.transparent_bg = mode;
            self.invalidate();
        }
    }

    /// Set the modal scrim's black alpha (`None` when it is hidden).
    ///
    /// The scrim fill darkens the cells behind it by `255 - alpha`, but a
    /// resting row stays transparent, so the fill would blend over the
    /// renderer backdrop and paint a square behind every icon. Resting rasters
    /// instead flatten onto their surface, bake the same darkening into their
    /// tint and background, and keep the slot background painted so the scrim
    /// darkens the cell to the same value. `None` restores the configured
    /// treatment. Floating layers sit above the scrim and keep their configured
    /// treatment. A change advances the generation so every mounted icon
    /// re-presents.
    ///
    /// Returns whether the value changed.
    pub fn set_scrim_dim(&mut self, alpha: Option<u8>) -> bool {
        if self.scrim_dim == alpha {
            return false;
        }
        self.scrim_dim = alpha;
        self.invalidate();
        true
    }

    /// The icon transparency one placement actually uses.
    ///
    /// Force keeps straight alpha for resting icons on terminals that composite
    /// image alpha, so the artwork floats without a painted square. An active
    /// scrim instead flattens every resting icon, because the scrim dim is baked
    /// into the pixels and needs an opaque slot background to darken with the
    /// cells. The half-block fallback ignores alpha and always flattens onto the
    /// detected backdrop. Floating layers keep their configured treatment so
    /// opaque islands stay readable. Explicit alpha choices are left untouched
    /// outside a scrim.
    const fn effective_transparency(&self, configured: IconTransparency, in_floating_layer: bool) -> IconTransparency {
        if self.scrim_dim.is_some() && !in_floating_layer {
            return IconTransparency::Flatten;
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

    /// Update the terminal geometry.
    ///
    /// The cache generation advances when the physical cell size changes.
    /// Returns whether mounted rasters need to be replaced.
    pub fn set_terminal_metrics(&mut self, columns: u16, rows: u16, physical_size: Option<(u32, u32)>) -> bool {
        let metrics = TerminalMetrics::new(columns, rows, physical_size);
        self.apply_metrics(metrics)
    }

    /// Update the cell count while keeping the last known physical cell size.
    ///
    /// A resize forgets the terminal's pixel resolution, but the cell size it
    /// described is still the best estimate until the next report. Dropping to
    /// nominal cells here would re-raster every icon at the wrong size.
    pub fn set_terminal_cells(&mut self, columns: u16, rows: u16) {
        let metrics =
            TerminalMetrics::from_cell(columns, rows, self.metrics.cell(), self.metrics.has_physical_resolution());
        self.apply_metrics(metrics);
    }

    fn apply_metrics(&mut self, metrics: TerminalMetrics) -> bool {
        let changed = metrics.cell() != self.metrics.cell();
        self.metrics = metrics;
        if changed && let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.pixel_size_changed();
        }
        changed
    }

    /// Advance the generation after an icon-slot size change.
    pub fn icon_size_changed(&mut self) {
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.icon_size_changed();
        }
    }

    /// Advance the generation and discard final pixels after a presentation setting changes.
    pub fn invalidate(&mut self) {
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.invalidate();
        }
    }

    /// Keep coverage and invalidate only final pixels changed by a theme.
    pub fn theme_changed(&mut self, changed_colors: &[ColorChange]) {
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.theme_changed(changed_colors);
        }
    }

    /// The runtime diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> IconRuntimeDiagnostics {
        match &self.backend {
            RuntimeBackend::Ready { engine, .. } => IconRuntimeDiagnostics::Ready(engine.diagnostics()),
            RuntimeBackend::Unavailable(error) => IconRuntimeDiagnostics::Unavailable(error.clone()),
        }
    }

    /// Replace the backend with one unavailable error, for startup tests.
    #[cfg(test)]
    pub(crate) fn force_unavailable(&mut self, error: RuntimeUnavailable) {
        self.backend = RuntimeBackend::Unavailable(error);
    }

    /// Render one recipe and mount the selected presentation.
    ///
    /// Raster mode reserves the slot without showing a terminal glyph while the
    /// raster is prepared. A failed recipe uses the procedural raster. A
    /// graphics failure selects the terminal-glyph fallback only after the
    /// failure is known.
    ///
    /// # Errors
    ///
    /// Return [`IconRuntimeError`] when the requested physical canvas is
    /// invalid or a mounted slot belongs to a newer generation.
    pub fn present(
        &mut self,
        view: &mut IconView,
        request: IconRenderRequest<'_>,
    ) -> Result<IconPresentation, IconRuntimeError> {
        let pixel_box = self.physical_pixel_box(request.slot())?;
        let style = request.settings().style();

        if matches!(&self.backend, RuntimeBackend::Unavailable(_)) {
            let glyph = self.fallback_glyph(request.recipe(), style, GlyphFallbackReason::BundledResourceUnavailable);
            return self.mount_glyph_presentation(
                view,
                glyph,
                GlyphFallbackReason::BundledResourceUnavailable,
                request.tint(),
            );
        }
        if request.settings().mode() == super::IconMode::ForcedGlyph {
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
        let transparency = self.effective_transparency(request.settings().transparency(), request.in_floating_layer());
        let shade = self.scrim_dim.filter(|_| !request.in_floating_layer()).map(|alpha| 255 - alpha);
        view.set_scrim_surface(shade.is_some(), shade.map(|_| request.background()));
        view.set_scrim_exempt(shade.is_some());
        let tint = shade.map_or_else(|| request.tint(), |remaining| request.tint().shaded(remaining));
        let background = shade.map_or_else(|| request.background(), |remaining| request.background().shaded(remaining));
        let (generation, pixels, procedural_fallback) = {
            let RuntimeBackend::Ready { engine, .. } = &mut self.backend else {
                return Err(IconRuntimeError::RasterUnavailable);
            };
            let generation = engine.generation();
            if view.prepare_raster(generation) == MountOutcome::Stale {
                return Err(IconRuntimeError::StaleGeneration);
            }
            let (pixels, procedural_fallback) = if let Ok(pixels) =
                engine.render(request.recipe(), pixel_box, tint, background, transparency, request.in_floating_layer())
            {
                (pixels, false)
            } else {
                let fallback = procedural_fallback_recipe(request.recipe());
                let pixels = engine
                    .render(&fallback, pixel_box, tint, background, transparency, request.in_floating_layer())
                    .map_err(|_| IconRuntimeError::RasterUnavailable)?;
                (pixels, true)
            };
            (generation, pixels, procedural_fallback)
        };

        match view.mount_raster(&pixels, generation) {
            Ok(MountOutcome::Accepted) => Ok(IconPresentation::Raster { generation, pixel_box, procedural_fallback }),
            Ok(MountOutcome::Stale) => Err(IconRuntimeError::StaleGeneration),
            Err(_) => self.mount_glyph_presentation(
                view,
                graphics_fallback,
                GlyphFallbackReason::GraphicsFailure,
                request.tint(),
            ),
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
                IconRecipe::ProceduralFile { extension: String::new(), category: super::FileCategory::Generic }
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

fn simple_text_glyph(recipe: &IconRecipe) -> char {
    match recipe {
        IconRecipe::Glyph { role, .. } if role.as_str() == "folder" => '/',
        IconRecipe::Glyph { .. } | IconRecipe::ProceduralFile { .. } => '*',
    }
}

fn procedural_fallback_recipe(_recipe: &IconRecipe) -> IconRecipe {
    IconRecipe::ProceduralFile { extension: String::new(), category: super::FileCategory::Generic }
}

impl Default for IconRuntime {
    fn default() -> Self {
        Self::new()
    }
}

/// Explain why the runtime's compiled-in icon resources are unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeUnavailable {
    /// The bundled font could not load.
    Font(FontError),
    /// The embedded semantic manifest could not load.
    Catalog(CatalogError),
}

impl fmt::Display for RuntimeUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Font(error) => write!(formatter, "{error}"),
            Self::Catalog(error) => write!(formatter, "cannot load the embedded icon manifest: {error}"),
        }
    }
}

impl Error for RuntimeUnavailable {}

/// The diagnostics state for one icon runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRuntimeDiagnostics {
    /// The bundled resources loaded and cache diagnostics are available.
    Ready(IconDiagnostics),
    /// The bundled resources could not load.
    Unavailable(RuntimeUnavailable),
}

/// Explain why an icon runtime could not complete a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRuntimeError {
    /// The requested semantic role does not exist in the catalog.
    UnknownSemanticRole {
        /// The requested stable role ID.
        role: String,
    },
    /// The physical icon canvas was empty or too large.
    InvalidPixelSize {
        /// The requested physical width.
        width: u32,
        /// The requested physical height.
        height: u32,
    },
    /// The mounted slot belonged to a newer generation.
    StaleGeneration,
    /// Neither the requested recipe nor its procedural fallback could rasterize.
    RasterUnavailable,
}

impl fmt::Display for IconRuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSemanticRole { role } => write!(formatter, "unknown semantic icon role {role}"),
            Self::InvalidPixelSize { width, height } => {
                write!(formatter, "invalid physical icon size {width} by {height}")
            }
            Self::StaleGeneration => formatter.write_str("the icon slot belongs to a newer generation"),
            Self::RasterUnavailable => formatter.write_str("the icon and its procedural fallback could not rasterize"),
        }
    }
}

impl Error for IconRuntimeError {}

#[cfg(test)]
mod tests {
    use super::{
        CellPixelSize, GlyphFallbackReason, GraphicsSupport, IconPresentation, IconRenderRequest, IconRuntime,
        IconSemanticRequest, IconSlotSize, RuntimeBackend, RuntimeUnavailable, TerminalMetrics,
        graphics_support_for_session,
    };
    use crate::config::TransparentBg;
    use crate::icons::catalog::{Catalog, INFORMATION_ROLE};
    use crate::icons::glyph::FontError;
    use crate::icons::raster::PixelBox;
    use crate::icons::view::{IconSlotPresentation, IconView};
    use crate::icons::{IconMode, IconRecipe, IconSettings, IconStyle, IconTransparency};
    use crate::theme::Color;
    use opentui::native::CapabilityFlags;
    use opentui::testing::TestApp;

    fn recipe() -> IconRecipe {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist");
        IconRecipe::Glyph {
            role: role.clone(),
            codepoint: catalog.glyph(role).expect("the Rust glyph should exist").filled(),
            style: IconStyle::Filled,
        }
    }

    #[test]
    fn dumb_and_linux_consoles_use_text_fallbacks() {
        let linux = opentui::native::Capabilities { terminal_name: "linux".to_owned(), ..Default::default() };
        let ordinary =
            opentui::native::Capabilities { terminal_name: "xterm-256color".to_owned(), ..Default::default() };

        assert_eq!(graphics_support_for_session(Some("dumb"), None), GraphicsSupport::TextOnly);
        assert_eq!(graphics_support_for_session(None, Some(&linux)), GraphicsSupport::TextOnly);
        assert!(matches!(
            graphics_support_for_session(Some("xterm-kitty"), Some(&ordinary)),
            GraphicsSupport::RasterCapable { .. }
        ));
    }

    #[test]
    fn a_terminal_without_native_graphics_still_uses_the_block_image_fallback() {
        let capabilities = opentui::native::Capabilities::default();

        assert!(matches!(
            graphics_support_for_session(Some("xterm-256color"), Some(&capabilities)),
            GraphicsSupport::RasterCapable { .. }
        ));
    }

    #[test]
    fn reported_native_graphics_flags_are_preserved() {
        for (flags, expected) in
            [(CapabilityFlags::KITTY_GRAPHICS, 0), (CapabilityFlags::SIXEL, 1), (CapabilityFlags::SGR_PIXELS, 2)]
        {
            let capabilities = opentui::native::Capabilities { flags, ..Default::default() };
            let support = graphics_support_for_session(Some("xterm-256color"), Some(&capabilities));

            assert!(matches!(support, GraphicsSupport::RasterCapable { .. }));
            assert_eq!(support.supports_kitty_graphics(), expected == 0);
            assert_eq!(support.supports_sixel(), expected == 1);
            assert_eq!(support.supports_sgr_pixels(), expected == 2);
        }
    }

    #[test]
    fn alpha_image_support_follows_kitty_and_sixel() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let sixel = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::SIXEL };
        let sgr_only = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::SGR_PIXELS };
        let blocks = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::default() };

        assert!(kitty.supports_alpha_images(), "kitty composites image alpha");
        assert!(sixel.supports_alpha_images(), "sixel drops fully transparent pixels");
        assert!(!sgr_only.supports_alpha_images(), "SGR pixels alone are not an alpha image protocol");
        assert!(!blocks.supports_alpha_images(), "the half-block fallback samples RGB only");
        assert!(!GraphicsSupport::TextOnly.supports_alpha_images());
    }

    /// A runtime with one capability and background mode, for the policy tests.
    fn policy_runtime(support: GraphicsSupport, mode: TransparentBg) -> IconRuntime {
        let mut runtime = IconRuntime::new();
        runtime.set_graphics_support(support);
        runtime.set_transparent_bg(mode);
        runtime
    }

    #[test]
    fn force_keeps_alpha_for_resting_icons_on_alpha_terminals() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::AlphaExceptFloating,
            "force upgrades flattened resting icons to alpha"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false).resolve(false),
            crate::icons::RasterTransparency::Alpha,
            "the resting placement keeps straight alpha"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Alpha, false),
            IconTransparency::Alpha,
            "an explicit alpha choice is left untouched"
        );
    }

    #[test]
    fn force_keeps_floating_icons_flattened() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, true),
            IconTransparency::Flatten,
            "floating islands keep flattening so they stay readable"
        );
    }

    #[test]
    fn force_keeps_flatten_in_the_half_block_fallback() {
        let blocks = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::default() };
        let runtime = policy_runtime(blocks, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::Flatten,
            "the half-block fallback cannot show alpha, so it keeps the detected backdrop"
        );
    }

    #[test]
    fn off_keeps_the_configured_transparency() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Off);

        assert_eq!(runtime.effective_transparency(IconTransparency::Flatten, false), IconTransparency::Flatten);
        assert_eq!(
            runtime.effective_transparency(IconTransparency::AlphaExceptFloating, false),
            IconTransparency::AlphaExceptFloating
        );
    }

    #[test]
    fn an_active_scrim_flattens_resting_icons() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        assert_eq!(runtime.effective_transparency(IconTransparency::Flatten, false), IconTransparency::Flatten);

        runtime.set_scrim_dim(Some(89));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::Flatten,
            "the scrim dim is baked into the pixels, so the raster stays opaque"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Alpha, false),
            IconTransparency::Flatten,
            "even an alpha choice flattens under the scrim so its background can dim with the cells"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, true),
            IconTransparency::Flatten,
            "panel icons sit above the scrim and keep their readable flatten"
        );
    }

    #[test]
    fn an_active_scrim_flattens_force_icons_too() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Force);
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::AlphaExceptFloating
        );

        runtime.set_scrim_dim(Some(89));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::Flatten,
            "the force alpha path would otherwise show the undimmed desktop behind the icon"
        );
    }

    #[test]
    fn the_scrim_leaves_half_block_flattening_alone() {
        let blocks = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::default() };
        let mut runtime = policy_runtime(blocks, TransparentBg::Off);

        runtime.set_scrim_dim(Some(89));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::Flatten,
            "the half-block fallback samples RGB only, so it keeps the flatten backdrop"
        );
    }

    #[test]
    fn a_scrim_change_advances_the_generation_once() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();

        assert!(runtime.set_scrim_dim(Some(89)));
        let dimmed = runtime.generation();
        assert!(dimmed > before, "showing the scrim re-presents every resting icon");

        assert!(!runtime.set_scrim_dim(Some(89)));
        assert_eq!(runtime.generation(), dimmed, "setting the same dim does not churn the cache");

        assert!(runtime.set_scrim_dim(None));
        assert!(runtime.generation() > dimmed, "clearing the scrim re-presents again");
    }

    #[test]
    fn a_scrimmed_presentation_paints_the_slot_and_stays_opaque() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        runtime.set_scrim_dim(Some(89));
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        let request = IconRenderRequest::new(
            &file_recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(10, 20, 30),
            false,
        );

        let mounted = runtime.present(&mut view, request).expect("the scrimmed raster should mount");

        assert!(matches!(mounted, IconPresentation::Raster { .. }));
        assert!(view.has_image(), "the icon stays a raster");
    }

    #[test]
    fn changing_the_background_mode_advances_the_generation() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();

        runtime.set_transparent_bg(TransparentBg::Force);
        let forced = runtime.generation();
        assert!(forced > before, "a mode change re-presents every icon");

        runtime.set_transparent_bg(TransparentBg::Force);
        assert_eq!(runtime.generation(), forced, "setting the same mode does not churn the cache");

        runtime.set_transparent_bg(TransparentBg::Off);
        assert!(runtime.generation() > forced, "switching back re-presents again");
    }

    #[test]
    fn a_graphics_support_change_advances_the_generation() {
        let mut runtime = IconRuntime::new();
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let before = runtime.generation();

        runtime.set_graphics_support(kitty);
        let upgraded = runtime.generation();
        assert!(upgraded > before, "a new capability re-presents every icon");

        runtime.set_graphics_support(kitty);
        assert_eq!(runtime.generation(), upgraded, "the same capability does not churn the cache");

        runtime.set_graphics_support(GraphicsSupport::default());
        assert!(runtime.generation() > upgraded, "losing the capability re-presents again");
    }

    #[test]
    fn a_late_alpha_capability_upgrades_force_resting_icons() {
        // The startup snapshot sees no graphics flags, so Force keeps flattening.
        let mut runtime = policy_runtime(GraphicsSupport::default(), TransparentBg::Force);
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::Flatten,
            "before the terminal reports itself, the resting icon flattens"
        );

        // The terminal then reports Kitty graphics; the refresh feeds it in.
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let before = runtime.generation();
        runtime.set_graphics_support(kitty);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false),
            IconTransparency::AlphaExceptFloating,
            "the late capability upgrades the resting icon to alpha"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, false).resolve(false),
            crate::icons::RasterTransparency::Alpha,
            "the resting placement keeps straight alpha"
        );
        assert!(runtime.generation() > before, "the upgrade re-presents the mounted icon");
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, true),
            IconTransparency::Flatten,
            "floating icons keep flattening even after the upgrade"
        );
    }

    #[test]
    fn a_late_alpha_capability_re_presents_a_mounted_force_icon() {
        let app = TestApp::new(20, 5);
        let mut runtime = policy_runtime(GraphicsSupport::default(), TransparentBg::Force);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        let request = IconRenderRequest::new(
            &file_recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(0, 0, 0),
            false,
        );

        let flattened = runtime.present(&mut view, request).expect("the resting raster should mount");
        let IconPresentation::Raster { generation: before, .. } = flattened else {
            panic!("the resting icon should be a raster");
        };

        // The terminal reports Kitty graphics after the icon already mounted.
        runtime.set_graphics_support(GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS });
        let upgraded = runtime.present(&mut view, request).expect("the upgraded raster should mount");
        let IconPresentation::Raster { generation: after, .. } = upgraded else {
            panic!("the upgraded icon should still be a raster");
        };
        assert!(after > before, "the capability upgrade re-presents the mounted icon");
        assert!(view.has_image());
    }

    #[test]
    fn reported_resolution_produces_exact_physical_cell_geometry() {
        let metrics = TerminalMetrics::new(100, 50, Some((1000, 800)));

        assert_eq!(metrics.cell(), CellPixelSize::new(10, 16));
        assert!(metrics.has_physical_resolution());
    }

    #[test]
    fn a_missing_resolution_uses_nominal_cell_geometry() {
        let metrics = TerminalMetrics::new(100, 50, None);

        assert_eq!(metrics.cell(), CellPixelSize::new(8, 16));
        assert!(!metrics.has_physical_resolution());
    }

    #[test]
    fn a_physical_slot_uses_the_reported_cell_size() {
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));

        let pixel_box = runtime.physical_pixel_box(IconSlotSize::new(2, 2)).expect("the physical slot should be valid");

        assert_eq!(pixel_box, PixelBox::new(20, 32).expect("the expected size should be valid"));
    }

    #[test]
    fn a_pixel_resolution_change_advances_the_generation() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();

        assert!(runtime.set_terminal_metrics(100, 50, Some((1000, 800))));

        assert_ne!(before, runtime.generation());
    }

    #[test]
    fn a_cell_count_update_keeps_the_last_known_cell_size() {
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let generation = runtime.generation();

        runtime.set_terminal_cells(80, 40);

        assert_eq!(runtime.metrics().cell(), CellPixelSize::new(10, 16));
        assert_eq!(runtime.metrics().columns(), 80);
        assert_eq!(runtime.generation(), generation, "no re-raster when the cell size did not change");
    }

    #[test]
    fn a_cell_count_update_before_any_report_keeps_nominal_cells() {
        let mut runtime = IconRuntime::new();
        let generation = runtime.generation();

        runtime.set_terminal_cells(120, 30);

        assert_eq!(runtime.metrics().cell(), CellPixelSize::new(8, 16));
        assert!(!runtime.metrics().has_physical_resolution());
        assert_eq!(runtime.generation(), generation);
    }

    #[test]
    fn a_report_after_a_resize_uses_the_new_cell_count() {
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.set_terminal_cells(80, 40);

        assert!(runtime.set_terminal_metrics(80, 40, Some((960, 800))));

        assert_eq!(runtime.metrics().cell(), CellPixelSize::new(12, 20));
    }

    #[test]
    fn an_unchanged_cell_size_does_not_advance_the_generation() {
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let generation = runtime.generation();

        assert!(!runtime.set_terminal_metrics(120, 60, Some((1200, 960))));

        assert_eq!(runtime.generation(), generation);
    }

    #[test]
    fn a_square_cell_slot_rasters_a_square_pixel_box() {
        let mut runtime = IconRuntime::new();
        // 100x50 cells at 1000x1000 pixels is a 10x20 cell, the 1:2 aspect.
        runtime.set_terminal_metrics(100, 50, Some((1000, 1000)));

        let pixel_box = runtime.physical_pixel_box(IconSlotSize::new(4, 2)).expect("the slot should be valid");

        assert_eq!(pixel_box.width(), pixel_box.height());
    }

    #[test]
    fn forced_mode_mounts_a_glyph_without_a_raster() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let settings = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);

        let presentation = runtime
            .present(
                &mut view,
                IconRenderRequest::new(
                    &recipe(),
                    IconSlotSize::new(2, 2),
                    settings,
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    false,
                ),
            )
            .expect("the fallback should mount");

        assert!(matches!(presentation, IconPresentation::Glyph { reason: GlyphFallbackReason::ForcedMode, .. }));
        assert!(!view.has_image());
    }

    #[test]
    fn an_unsupported_terminal_mounts_a_glyph() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_graphics_support(GraphicsSupport::TextOnly);
        let mut view = IconView::new(&app, 2, 2);

        let presentation = runtime
            .present(
                &mut view,
                IconRenderRequest::new(
                    &recipe(),
                    IconSlotSize::new(2, 2),
                    IconSettings::default(),
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    false,
                ),
            )
            .expect("the fallback should mount");

        assert!(matches!(
            presentation,
            IconPresentation::Glyph { reason: GlyphFallbackReason::UnsupportedTerminal, .. }
        ));
        assert_eq!(view.presentation(), IconSlotPresentation::Glyph('*'));
    }

    #[test]
    fn unavailable_bundled_resources_use_a_simple_text_fallback() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.backend = RuntimeBackend::Unavailable(RuntimeUnavailable::Font(FontError::Load("test failure")));
        let mut view = IconView::new(&app, 2, 2);

        let presentation = runtime
            .present(
                &mut view,
                IconRenderRequest::new(
                    &recipe(),
                    IconSlotSize::new(2, 2),
                    IconSettings::default(),
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    false,
                ),
            )
            .expect("the fallback should mount");

        assert!(matches!(
            presentation,
            IconPresentation::Glyph { reason: GlyphFallbackReason::BundledResourceUnavailable, .. }
        ));
        assert_eq!(view.presentation(), IconSlotPresentation::Glyph('?'));
        assert!(!view.has_image());
    }

    #[test]
    fn a_graphics_failure_selects_the_terminal_glyph_fallback() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        let mut view = IconView::new(&app, 2, 2);
        view.reject_next_raster_mount();

        let presentation = runtime
            .present(
                &mut view,
                IconRenderRequest::new(
                    &recipe(),
                    IconSlotSize::new(2, 2),
                    IconSettings::default(),
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    false,
                ),
            )
            .expect("the fallback should mount");

        assert!(matches!(presentation, IconPresentation::Glyph { reason: GlyphFallbackReason::GraphicsFailure, .. }));
        assert_eq!(view.presentation(), IconSlotPresentation::Glyph('\u{f1617}'));
        assert!(!view.has_image());
    }

    #[test]
    fn a_failed_glyph_uses_the_procedural_raster_instead_of_terminal_text() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist").clone();
        let failed = IconRecipe::Glyph { role, codepoint: '\u{10fffe}', style: IconStyle::Filled };

        let presentation = runtime
            .present(
                &mut view,
                IconRenderRequest::new(
                    &failed,
                    IconSlotSize::new(2, 2),
                    IconSettings::default(),
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    false,
                ),
            )
            .expect("the procedural fallback should mount");

        assert!(matches!(presentation, IconPresentation::Raster { procedural_fallback: true, .. }));
        assert!(view.has_image());
        let super::IconRuntimeDiagnostics::Ready(diagnostics) = runtime.diagnostics() else {
            panic!("the bundled resources should load");
        };
        assert!(diagnostics.missing_glyphs() >= 1);
        assert!(diagnostics.procedural_fallbacks() >= 1);
    }

    #[test]
    fn a_semantic_ui_role_mounts_a_raster_in_normal_mode() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 1, 1);

        let presentation = runtime
            .present_semantic(
                &mut view,
                IconSemanticRequest::new(
                    INFORMATION_ROLE,
                    IconSlotSize::new(1, 1),
                    IconSettings::default(),
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    true,
                ),
            )
            .expect("the semantic raster should mount");

        assert!(matches!(presentation, IconPresentation::Raster { .. }));
        assert!(view.has_image());
        assert_eq!(view.raster_size(), Some((10, 16)));
    }

    #[test]
    fn a_semantic_ui_role_mounts_a_glyph_only_in_forced_mode() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        let mut view = IconView::new(&app, 1, 1);
        let settings = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);

        let presentation = runtime
            .present_semantic(
                &mut view,
                IconSemanticRequest::new(
                    INFORMATION_ROLE,
                    IconSlotSize::new(1, 1),
                    settings,
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    true,
                ),
            )
            .expect("the semantic fallback should mount");

        assert!(matches!(presentation, IconPresentation::Glyph { reason: GlyphFallbackReason::ForcedMode, .. }));
        assert!(!view.has_image());
    }

    #[test]
    fn normal_mode_mounts_a_raster_without_a_glyph() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);

        let presentation = runtime
            .present(
                &mut view,
                IconRenderRequest::new(
                    &recipe(),
                    IconSlotSize::new(2, 2),
                    IconSettings::default(),
                    Color::from_rgb(200, 200, 200),
                    Color::from_rgb(0, 0, 0),
                    false,
                ),
            )
            .expect("the raster should mount");

        assert!(matches!(presentation, IconPresentation::Raster { .. }));
        assert!(view.has_image());
        assert_eq!(view.raster_size(), Some((20, 32)));
    }
}
