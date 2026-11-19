//! The runtime coordinator for physical icon geometry and presentation.

use super::catalog::{Catalog, CatalogError};
use super::glyph::FontError;
use super::raster::PixelBox;
use super::state::{ColorChange, IconDiagnostics, IconEngine};
use super::view::{IconView, MountOutcome};
use super::{IconRecipe, IconSettings, IconStyle};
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
}

impl fmt::Debug for IconRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IconRuntime")
            .field("backend", &self.backend)
            .field("metrics", &self.metrics)
            .field("graphics", &self.graphics)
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
        Self { backend, metrics: TerminalMetrics::new(80, 24, None), graphics: GraphicsSupport::default() }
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
    pub fn set_graphics_support(&mut self, support: GraphicsSupport) {
        self.graphics = support;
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
        let (generation, pixels, procedural_fallback) = {
            let RuntimeBackend::Ready { engine, .. } = &mut self.backend else {
                return Err(IconRuntimeError::RasterUnavailable);
            };
            let generation = engine.generation();
            if view.prepare_raster(generation) == MountOutcome::Stale {
                return Err(IconRuntimeError::StaleGeneration);
            }
            let (pixels, procedural_fallback) = if let Ok(pixels) = engine.render(
                request.recipe(),
                pixel_box,
                request.tint(),
                request.background(),
                request.settings().transparency(),
                request.in_floating_layer(),
            ) {
                (pixels, false)
            } else {
                let fallback = procedural_fallback_recipe(request.recipe());
                let pixels = engine
                    .render(
                        &fallback,
                        pixel_box,
                        request.tint(),
                        request.background(),
                        request.settings().transparency(),
                        request.in_floating_layer(),
                    )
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
    use crate::icons::catalog::{Catalog, INFORMATION_ROLE};
    use crate::icons::glyph::FontError;
    use crate::icons::raster::PixelBox;
    use crate::icons::view::{IconSlotPresentation, IconView};
    use crate::icons::{IconMode, IconRecipe, IconSettings, IconStyle};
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
        let settings =
            IconSettings::new(IconStyle::Filled, crate::icons::IconTransparency::Flatten, IconMode::ForcedGlyph);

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
        assert_eq!(view.presentation(), IconSlotPresentation::Glyph('\u{e7a8}'));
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
        let settings =
            IconSettings::new(IconStyle::Filled, crate::icons::IconTransparency::Flatten, IconMode::ForcedGlyph);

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
