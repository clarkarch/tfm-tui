//! The runtime coordinator for physical icon geometry and presentation.
//!
//! ## Transparency policy
//!
//! The effective icon transparency combines the configured `icon-transparency`,
//! the workspace `transparent-bg` mode, the placement's floating flag, and the
//! terminal's image capability. Force keeps straight alpha for resting icons on
//! alpha-capable terminals (Kitty, Sixel) and keeps flattening on the half-block
//! fallback, which samples RGB only.
//!
//! A scrim changes a raster's shade, never its transparency. It darkens the tint
//! (and the flattened background) and exempts the placement from the scrim's own
//! opacity, so an alpha raster's transparent pixels keep showing the faded
//! workspace instead of a painted square. Only a raster that actually resolves to
//! flatten paints an opaque slot surface, so the scrim darkens that surface
//! exactly like its neighbours. Floating layers sit above the scrim: they keep
//! their configured treatment, an opaque slot surface, and full placement
//! opacity.
//!
//! A background-mode, scrim, or capability change advances the cache generation
//! so every mounted icon re-presents even when its tint and flatten backdrop are
//! unchanged. Settled pixels survive a scrim toggle because the dim is part of
//! the final key, so only the missing variant renders.
//! The graphics flags settle from terminal setup replies after startup, so the
//! caller feeds a refreshed capability once the terminal reports itself; a
//! capability change advances the generation the same way.
//!
//! ## Disk policy
//!
//! The runtime owns the disk tier, its root, and a live mode snapshot for jobs.
//! This is adapter state because it holds a pool and a sink.
//!
//! - State: `DiskPolicy { mode, tier, root }`.
//! - Events: `set_cache_mode`, `DiskSettled`.
//! - A `DiskSettled` probe hit finalizes and settles; a miss submits the same
//!   request as a raster under the same request id and token.
//!
//! Invariants:
//!
//! - A probe hit mounts only while the pending token, key, and generation
//!   still match.
//! - A probe hit never rasterizes.
//! - A miss falls through to the raster path, never to a placeholder.
//! - `Off` and `Memory` enqueue no disk work.
//! - A cancelled request still persists its computed coverage, unless a clear
//!   cancelled the clear-cycle token first, so a cleared tier stays empty.
//! - A persist job re-reads the live mode and skips the write when it is no
//!   longer `Disk`.
//! - A tier that fails to open degrades to `Memory`; it never fails a present.
//! - Shutdown cancels pending probes and joins the disk pool.
//!
//! ## Protocol settlement
//!
//! `ImageProtocol::Auto` resolves to the half-block fallback until the terminal
//! answers its capability query, so a raster mounted before that answer paints
//! blocks and is then replaced by Kitty/Sixel after a second raster. The
//! runtime instead waits for [`ProtocolSettlement`] before mounting any raster.
//!
//! - States: `Pending` (the terminal has not answered; pixels are cached but
//!   never mounted) and `Settled` (the protocol is known; cached pixels mount in
//!   the same pass).
//! - Event: [`IconRuntime::settle`] moves `Pending -> Settled`; it is idempotent.
//! - Invariants:
//!   - A non-glyph presentation never calls `mount_raster` while `Pending`.
//!   - Once the terminal reports a physical resolution, a `Pending`
//!     presentation still resolves or submits the raster, so the final cache
//!     holds the pixels before settlement.
//!   - With no physical resolution yet, a `Pending` presentation submits
//!     nothing: the nominal cell is only an estimate, and a raster or tier
//!     probe keyed to it would be thrown away by the real report.
//!   - Settlement never advances the generation and never clears cached pixels,
//!     so the settled pass is a cache hit.
//!   - `Glyph` mode and `GraphicsSupport::TextOnly` ignore settlement and mount
//!     the codepoint at once.
//!   - `Blocks` mounts the explicit half-block protocol and always flattens.

use super::catalog::{Catalog, CatalogError};
use super::disk::IconDiskTier;
use super::glyph::{BundledFont, FontError};
use super::raster::{Coverage, PixelBox, RasterError, Rasterizer, RgbaPixels};
use super::state::{ColorChange, IconDiagnostics, IconEngine, LookupOutcome};
use super::view::{IconView, MountOutcome};
use super::{IconMode, IconRecipe, IconSettings, IconStyle, IconTransparency, RasterTransparency};
use crate::cache::CacheMode;
use crate::cache::disk::ClearReport;
use crate::config::{ScrimShade, TransparentBg};
use crate::theme::Color;
use crate::work::cpu::CpuPool;
use crate::work::gate::{Gate, Permit};
use crate::work::{Priority, WorkPool};
use opentui::native::{Capabilities, CapabilityFlags, ImageProtocol};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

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

/// Whether the terminal has answered the image capability query.
///
/// The runtime starts `Pending` so no raster is mounted while `OpenTUI`'s
/// `Auto` protocol would still resolve to the half-block fallback. A `Pending`
/// presentation still caches its pixels; settlement turns them into a mount
/// without invalidating anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProtocolSettlement {
    /// The protocol is not known yet; cached pixels stay unmounted.
    #[default]
    Pending,
    /// The protocol is known; cached pixels mount in the same pass.
    Settled,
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
    /// A raster replacement is queued or the protocol has not settled; the
    /// slot keeps its reserved state.
    Pending {
        /// The request generation.
        generation: u64,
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

/// One request cancellation token. The worker reads it; the event thread cancels.
#[derive(Clone, Debug)]
pub(crate) struct RasterToken(Arc<AtomicBool>);

impl RasterToken {
    fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// One request snapshot shared by the probe, raster, and settle paths.
#[derive(Clone, Debug)]
pub(crate) struct RasterSpec {
    request_id: u64,
    key: super::state::FinalRasterKey,
    recipe: IconRecipe,
    pixel_box: PixelBox,
    tint: Color,
    background: Color,
    transparency: RasterTransparency,
    generation: u64,
    /// The request guard that cancels this raster.
    live: RasterToken,
}

/// One raster job for the shared CPU pool.
pub(crate) struct RasterJob {
    spec: RasterSpec,
    fallback: IconRecipe,
    rasterizer: Arc<Rasterizer>,
    gate: Arc<Gate>,
    sink: RasterSink,
    /// The tier to persist into when the result is cancelled before delivery.
    tier: Option<Arc<IconDiskTier>>,
    /// The live mode snapshot, so a late write still respects `Off`/`Memory`.
    live_mode: Arc<AtomicU8>,
    /// The clear-cycle guard the persist re-checks under the disk gate.
    clear: RasterToken,
}

/// One settled raster handed to the event thread.
#[derive(Clone, Debug)]
pub(crate) struct RasterResult {
    /// The request identity.
    pub(crate) request_id: u64,
    /// The coverage key.
    pub(crate) key: super::state::FinalRasterKey,
    /// The request generation.
    pub(crate) generation: u64,
    /// The coverage and final pixels, or the failure.
    pub(crate) outcome: Result<(Coverage, RgbaPixels), RasterError>,
    /// The failure text, kept for diagnostics.
    pub(crate) _fallback_used: bool,
    /// The clear-cycle guard the persist re-checks under the disk gate.
    pub(crate) clear: RasterToken,
}

/// A result sink. It runs on a CPU worker.
pub(crate) type RasterSink = Arc<dyn Fn(RasterResult) + Send + Sync>;

struct RasterWorkers {
    cpu: Arc<CpuPool>,
    gate: Arc<Gate>,
    sink: RasterSink,
}

/// One probe or persist job for the single disk worker.
enum DiskJob {
    Probe {
        spec: RasterSpec,
        tier: Arc<IconDiskTier>,
    },
    Persist {
        key: super::state::RasterKey,
        coverage: Coverage,
        tier: Arc<IconDiskTier>,
        live_mode: Arc<AtomicU8>,
        clear: RasterToken,
    },
}

/// One disk job result handed to the event thread.
#[derive(Clone, Debug)]
pub(crate) enum DiskResult {
    /// A probe finished with coverage, a miss, or a read failure.
    Probe { spec: RasterSpec, outcome: Result<Option<Coverage>, ()> },
    /// A persist finished and reports whether it wrote.
    Persist { wrote: bool },
}

/// A disk result sink. It runs on the disk worker.
pub(crate) type DiskSink = Arc<dyn Fn(DiskResult) + Send + Sync>;

/// The icon tier, root, and live mode snapshot.
struct DiskPolicy {
    mode: CacheMode,
    tier: Option<Arc<IconDiskTier>>,
    root: Option<PathBuf>,
    live_mode: Arc<AtomicU8>,
}

impl DiskPolicy {
    fn new() -> Self {
        Self {
            mode: CacheMode::Memory,
            tier: None,
            root: None,
            live_mode: Arc::new(AtomicU8::new(mode_byte(CacheMode::Memory))),
        }
    }

    fn set_live_mode(&self, mode: CacheMode) {
        self.live_mode.store(mode_byte(mode), Ordering::Relaxed);
    }
}

const fn mode_byte(mode: CacheMode) -> u8 {
    match mode {
        CacheMode::Off => 0,
        CacheMode::Memory => 1,
        CacheMode::Disk => 2,
    }
}

struct PendingRaster {
    spec: RasterSpec,
    stage: PendingStage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingStage {
    /// Waiting on the disk probe.
    Probe,
    /// Waiting on the CPU rasterizer.
    Raster,
}

/// One placement's resolved paint decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IconPaint {
    /// Pixel treatment for this placement.
    transparency: RasterTransparency,
    /// Opaque slot surface, or `None` to leave the slot transparent.
    surface: Option<Color>,
    /// Foreground tint, with the scrim shade baked in.
    tint: Color,
    /// Flatten background, with the scrim shade baked in.
    background: Color,
    /// Whether the placement opts out of the scrim's own opacity.
    exempt_from_dim: bool,
}

/// What one present pass should do after its cache lookup.
enum PresentStep {
    /// Mount these cached or synchronously rasterized pixels.
    Mount { pixels: RgbaPixels, procedural_fallback: bool },
    /// Join an existing worker request.
    Join,
    /// Enqueue a new worker request.
    Submit { request_id: u64, key: super::state::FinalRasterKey },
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
    scrim_shade: Option<ScrimShade>,
    settlement: ProtocolSettlement,
    workers: Option<RasterWorkers>,
    disk: Option<WorkPool<DiskJob>>,
    policy: DiskPolicy,
    pending: BTreeMap<u64, PendingRaster>,
    pending_counter: Arc<std::sync::atomic::AtomicUsize>,
    /// Cancelled and replaced by every clear, so a persist knows whether a
    /// clear happened after its raster request.
    clear: RasterToken,
}

impl fmt::Debug for IconRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IconRuntime")
            .field("backend", &self.backend)
            .field("metrics", &self.metrics)
            .field("graphics", &self.graphics)
            .field("transparent_bg", &self.transparent_bg)
            .field("scrim_shade", &self.scrim_shade)
            .field("settlement", &self.settlement)
            .field("pending", &self.pending.len())
            .field("workers", &self.workers.is_some())
            .field("disk", &self.disk.is_some())
            .field("policy", &self.policy.mode)
            .field("pending_counter", &self.pending_counter)
            .field("clear_cancelled", &self.clear.is_cancelled())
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
            scrim_shade: None,
            settlement: ProtocolSettlement::Pending,
            workers: None,
            disk: None,
            policy: DiskPolicy::new(),
            pending: BTreeMap::new(),
            pending_counter: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            clear: RasterToken::new(),
        }
    }

    /// The current terminal metrics.
    #[must_use]
    pub const fn metrics(&self) -> TerminalMetrics {
        self.metrics
    }

    /// The shared count of queued or rendering rasters.
    pub(crate) fn pending_counter(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        Arc::clone(&self.pending_counter)
    }

    /// Give the runtime the shared CPU pool, its own permit gate, and a sink.
    ///
    /// The gate is dedicated to rasters. Sharing the thumbnail gate deadlocks:
    /// a thumbnail holds its permit on the work-pool thread while waiting for a
    /// CPU thread, and an icon raster holds a CPU thread while waiting for a
    /// permit, so the two classes can wait on each other forever.
    pub(crate) fn set_raster_workers(&mut self, cpu: Arc<CpuPool>, proxy: opentui::prelude::AppProxy) {
        let disk_proxy = proxy.clone();
        let sink: RasterSink = Arc::new(move |result| {
            let _ = proxy.send(crate::shell::runtime::RuntimeEvent::RasterSettled(result));
        });
        let gate = Arc::new(Gate::new(cpu.threads()));
        self.workers = Some(RasterWorkers { cpu, gate, sink });
        let disk_sink: DiskSink = Arc::new(move |result| {
            let _ = disk_proxy.send(crate::shell::runtime::RuntimeEvent::DiskSettled(result));
        });
        let processor: Arc<dyn Fn(DiskJob) + Send + Sync> = Arc::new(move |job| run_disk_job(job, &disk_sink));
        self.disk = Some(WorkPool::new(1, processor));
    }

    /// Whether a raster or disk probe is still queued or rendering.
    ///
    /// Settles that arrive while this is true are still cached, so the caller
    /// can wait for the last one and repaint every mounted slot once.
    #[must_use]
    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The number of queued or rendering rasters, for tests.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.len()
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn coverage_count(&self) -> usize {
        match &self.backend {
            RuntimeBackend::Ready { engine, .. } => engine.cache().coverage_count(),
            RuntimeBackend::Unavailable(_) => 0,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn final_pixel_count(&self) -> usize {
        match &self.backend {
            RuntimeBackend::Ready { engine, .. } => engine.cache().final_pixel_count(),
            RuntimeBackend::Unavailable(_) => 0,
        }
    }

    /// Cancel every pending request and forget it.
    fn cancel_pending(&mut self) {
        for pending in self.pending.values() {
            pending.spec.live.cancel();
        }
        let released = self.pending.len();
        self.pending.clear();
        self.pending_counter.fetch_sub(released, Ordering::Relaxed);
    }

    /// Cancel every pending request before quit.
    pub(crate) fn shutdown(&mut self) {
        self.cancel_pending();
        self.disk.take();
    }

    /// Store one settled raster and report whether it still matches a slot.
    pub(crate) fn settle_raster(&mut self, result: RasterResult) -> bool {
        // A cancelled or stale request still computed coverage, and the entry
        // is content-keyed, so persist it before the match checks.
        if let Ok((coverage, _)) = &result.outcome {
            self.persist_coverage(result.key.coverage(), coverage, &result.clear);
        }
        let Some(pending) = self.pending.remove(&result.request_id) else {
            return false;
        };
        self.pending_counter.fetch_sub(1, Ordering::Relaxed);
        if pending.spec.live.is_cancelled()
            || pending.spec.generation != result.generation
            || pending.spec.key != result.key
        {
            return false;
        }
        let RuntimeBackend::Ready { engine, .. } = &mut self.backend else {
            return false;
        };
        if !engine.start(&pending.spec.key, result.generation, result.request_id) {
            return false;
        }
        match result.outcome {
            Ok((coverage, pixels)) => {
                engine.finish(&pending.spec.key, result.generation, result.request_id, coverage, pixels)
            }
            Err(error) => {
                engine.fail(&pending.spec.key, result.generation, result.request_id, error);
                false
            }
        }
    }

    /// Settle one disk probe or persist result.
    ///
    /// Returns true only when a probe actually mounted coverage, because only
    /// then is a surface repaint needed. A persist or a dropped probe leaves
    /// the already-presented raster alone.
    pub(crate) fn settle_disk(&mut self, result: DiskResult) -> bool {
        match result {
            DiskResult::Persist { wrote } => {
                if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
                    if wrote {
                        engine.record_disk_write();
                    } else {
                        engine.record_disk_failure();
                    }
                }
                false
            }
            DiskResult::Probe { spec, outcome } => {
                let matches = self.pending.get(&spec.request_id).is_some_and(|pending| {
                    pending.stage == PendingStage::Probe
                        && pending.spec.key == spec.key
                        && !pending.spec.live.is_cancelled()
                });
                if !matches {
                    return false;
                }
                match outcome {
                    Ok(Some(coverage)) => self.settle_probe_hit(spec, coverage),
                    Ok(None) => {
                        self.fall_through_to_raster(spec, false);
                        false
                    }
                    Err(()) => {
                        self.fall_through_to_raster(spec, true);
                        false
                    }
                }
            }
        }
    }

    /// Finalize one stored coverage and settle it without rasterizing.
    fn settle_probe_hit(&mut self, spec: RasterSpec, coverage: Coverage) -> bool {
        let rasterizer = match &self.backend {
            RuntimeBackend::Ready { engine, .. } => engine.rasterizer(),
            RuntimeBackend::Unavailable(_) => return false,
        };
        let Ok(pixels) = rasterizer.finalize(coverage.clone(), spec.tint, spec.background, spec.transparency) else {
            self.fall_through_to_raster(spec, false);
            return false;
        };
        let Some(pending) = self.pending.remove(&spec.request_id) else {
            return false;
        };
        self.pending_counter.fetch_sub(1, Ordering::Relaxed);
        if pending.spec.live.is_cancelled()
            || pending.spec.generation != spec.generation
            || pending.spec.key != spec.key
        {
            return false;
        }
        let RuntimeBackend::Ready { engine, .. } = &mut self.backend else {
            return false;
        };
        if !engine.start(&spec.key, spec.generation, spec.request_id) {
            return false;
        }
        let mounted = engine.finish(&spec.key, spec.generation, spec.request_id, coverage, pixels);
        if mounted {
            engine.record_disk_hit();
        }
        mounted
    }

    /// Turn a probe miss into the same request on the raster path.
    fn fall_through_to_raster(&mut self, spec: RasterSpec, failed: bool) {
        if failed && let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.record_disk_failure();
        }
        if let Some(pending) = self.pending.get_mut(&spec.request_id) {
            pending.stage = PendingStage::Raster;
        }
        self.dispatch_raster(spec);
    }

    /// Submit one request to its stage.
    fn submit(&mut self, spec: RasterSpec, stage: PendingStage) {
        self.pending.insert(spec.request_id, PendingRaster { spec: spec.clone(), stage });
        self.pending_counter.fetch_add(1, Ordering::Relaxed);
        match stage {
            PendingStage::Probe => self.dispatch_probe(spec),
            PendingStage::Raster => self.dispatch_raster(spec),
        }
    }

    /// Enqueue one request on the disk worker.
    ///
    /// The caller selects `Probe` only when both the tier and the pool exist,
    /// so the early return cannot leak a pending entry.
    fn dispatch_probe(&self, spec: RasterSpec) {
        let (Some(tier), Some(disk)) = (self.policy.tier.as_ref(), self.disk.as_ref()) else {
            return;
        };
        disk.enqueue(DiskJob::Probe { spec, tier: Arc::clone(tier) }, Priority::Visible(0), std::time::Duration::ZERO);
    }

    /// Enqueue one request on the CPU raster pool.
    fn dispatch_raster(&self, spec: RasterSpec) {
        let Some(workers) = &self.workers else {
            return;
        };
        let fallback = procedural_fallback_recipe(&spec.recipe);
        let job = RasterJob {
            spec,
            fallback,
            rasterizer: match &self.backend {
                RuntimeBackend::Ready { engine, .. } => engine.rasterizer(),
                RuntimeBackend::Unavailable(_) => return,
            },
            gate: Arc::clone(&workers.gate),
            sink: Arc::clone(&workers.sink),
            tier: if self.policy.mode == CacheMode::Disk { self.policy.tier.clone() } else { None },
            live_mode: Arc::clone(&self.policy.live_mode),
            clear: self.clear.clone(),
        };
        workers.cpu.spawn(move || run_raster(job));
    }

    /// Enqueue one coverage write when the live mode is still `Disk`.
    fn persist_coverage(&self, key: &super::state::RasterKey, coverage: &Coverage, clear: &RasterToken) {
        if self.policy.mode != CacheMode::Disk {
            return;
        }
        if std::env::var_os("TFM_DEBUG_KEY").is_some() {
            trace(format_args!(
                "DBGKEY persist {} ({}, {}) {:016x}",
                key.recipe(),
                key.pixel_box().width(),
                key.pixel_box().height(),
                key.disk_hash()
            ));
        }
        let Some(tier) = self.policy.tier.as_ref() else {
            return;
        };
        let Some(disk) = self.disk.as_ref() else {
            // The no-worker path persists inline so tests keep exercising the
            // tier without a pool.
            let _ = tier.write_coverage_guarded(key, coverage, || !clear.is_cancelled());
            return;
        };
        let job = DiskJob::Persist {
            key: key.clone(),
            coverage: coverage.clone(),
            tier: Arc::clone(tier),
            live_mode: Arc::clone(&self.policy.live_mode),
            clear: clear.clone(),
        };
        disk.enqueue(job, Priority::Backlog, std::time::Duration::ZERO);
    }

    /// The current cache mode.
    #[must_use]
    pub const fn cache_mode(&self) -> CacheMode {
        self.policy.mode
    }

    /// Set the disk tier root, before the first `Disk` mode.
    pub fn set_cache_root(&mut self, root: Option<PathBuf>) {
        self.policy.root = root;
    }

    /// Change the cache mode and open the tier lazily for `Disk`.
    ///
    /// An open failure degrades to `Memory`, so a present never fails because
    /// the cache root is unavailable. The degrade is silent: the saved setting
    /// and its row keep saying `Disk`, and the next boot retries the open. The
    /// open runs on the caller's thread and prunes the tier; a Settings change
    /// pays a short one-off hitch.
    pub fn set_cache_mode(&mut self, mut mode: CacheMode) {
        if mode == CacheMode::Disk && self.policy.tier.is_none() {
            let opened = self.policy.root.clone().and_then(|root| IconDiskTier::open(root).ok());
            match opened {
                Some(tier) => self.policy.tier = Some(Arc::new(tier)),
                None => mode = CacheMode::Memory,
            }
        }
        self.cancel_pending();
        self.policy.mode = mode;
        self.policy.set_live_mode(mode);
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.set_cache_mode(mode);
        }
    }

    /// The current graphics capability.
    #[must_use]
    pub const fn graphics_support(&self) -> GraphicsSupport {
        self.graphics
    }

    /// Cancel live requests and empty the icon caches on disk and in memory.
    ///
    /// Pending tokens are cancelled before the tier clears, so a late raster
    /// result cannot repopulate it. The in-memory engine runs the existing
    /// `Off` transition, which empties records, coverage, and final pixels and
    /// advances the generation, then restores the live mode.
    ///
    /// # Errors
    ///
    /// Return the disk clear failure; the in-memory state is already empty.
    pub(crate) fn clear_cache(&mut self) -> io::Result<ClearReport> {
        self.cancel_pending();
        // A persist queued before this point re-checks the old token under the
        // disk gate; one queued later gets the fresh token.
        self.clear.cancel();
        self.clear = RasterToken::new();
        let live_mode = self.policy.mode;
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.set_cache_mode(CacheMode::Off);
            engine.set_cache_mode(live_mode);
        }
        match self.policy.tier.as_ref() {
            Some(tier) => tier.clear(),
            None => match self.policy.root.as_ref() {
                Some(root) => IconDiskTier::clear_root(root.clone()),
                None => Ok(ClearReport::default()),
            },
        }
    }

    /// Whether the terminal has answered the image capability query.
    #[must_use]
    pub const fn protocol_settlement(&self) -> ProtocolSettlement {
        self.settlement
    }

    /// Mark the image protocol settled so pending rasters may mount.
    ///
    /// Settlement is idempotent and deliberately touches nothing else: the
    /// generation and every cached pixel stay exactly as they were, so the next
    /// presentation is a cache hit instead of a second raster.
    pub fn settle(&mut self) {
        self.settlement = ProtocolSettlement::Settled;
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
    ///
    /// Settled pixels stay cached. Settlement races the first rasters, and
    /// discarding them re-rasterizes the whole visible set the instant the
    /// terminal answers. The effective transparency is part of the final key,
    /// so the unchanged variant stays a hit and only the changed one misses.
    pub fn set_graphics_support(&mut self, support: GraphicsSupport) {
        if self.graphics != support {
            self.graphics = support;
            self.cancel_pending();
            if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
                engine.scrim_changed();
            }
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

    /// The modal scrim's raster shade, or `None` when it is hidden.
    #[must_use]
    pub const fn scrim_shade(&self) -> Option<ScrimShade> {
        self.scrim_shade
    }

    /// Set the modal scrim's raster shade (`None` when it is hidden).
    ///
    /// A scrim changes a raster's shade, never its transparency. The shade is
    /// baked into the tint, and into the flattened background, while the
    /// placement is exempted from the scrim's own opacity. An alpha raster
    /// therefore stays transparent and its empty pixels show the faded
    /// workspace; a flattened one paints its slot surface so the scrim darkens
    /// that surface exactly like its neighbours. `None` restores the configured
    /// treatment. Floating layers sit above the scrim and keep their configured
    /// treatment and opaque slot surface. A change advances the generation so
    /// every mounted icon re-presents, but settled pixels stay cached: the
    /// shade is part of the final key, so switching the scrim only renders the
    /// variant that is actually missing.
    ///
    /// Returns whether the value changed.
    pub fn set_scrim_shade(&mut self, shade: Option<ScrimShade>) -> bool {
        if self.scrim_shade == shade {
            return false;
        }
        self.scrim_shade = shade;
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.scrim_changed();
        }
        true
    }

    /// The icon transparency one placement actually uses.
    ///
    /// `Blocks` always flattens, in every layer and before the force upgrade,
    /// because the half-block protocol samples RGB only. Force keeps straight
    /// alpha for resting icons on terminals that composite image alpha, so the
    /// artwork floats without a painted square. Floating layers keep their
    /// configured treatment so opaque islands stay readable. A scrim never
    /// changes this result: it only shades the pixels and decides whether the
    /// slot needs an opaque surface.
    const fn effective_transparency(
        &self,
        configured: IconTransparency,
        mode: IconMode,
        in_floating_layer: bool,
    ) -> IconTransparency {
        if matches!(mode, IconMode::Blocks) {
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

    /// Resolve one placement's transparency, slot surface, and shades.
    ///
    /// This is the single owner of the scrim paint decision. A scrim shades the
    /// raster but never changes its transparency: an alpha raster stays
    /// transparent and exempt from the scrim's opacity, while a flattened one
    /// paints its slot surface so the scrim darkens it like its neighbours.
    fn paint_plan(&self, request: IconRenderRequest<'_>, mode: IconMode) -> IconPaint {
        let floating = request.in_floating_layer();
        let transparency =
            self.effective_transparency(request.settings().transparency(), mode, floating).resolve(floating);
        let shade = self.scrim_shade.filter(|_| !floating);
        let (tint, background) = match shade {
            Some(shade) => (request.tint().shaded(shade.foreground), request.background().shaded(shade.background)),
            None => (request.tint(), request.background()),
        };
        // A floating layer sits above the scrim, so its slot keeps the layer's
        // own opaque surface. A resting placement under a scrim is always
        // exempt: its pixels carry the shade, and an alpha raster must not be
        // alpha-faded a second time. Only an actually opaque raster paints the
        // slot; an alpha one leaves it clear so its empty pixels show the faded
        // workspace.
        let opaque = matches!(transparency, RasterTransparency::Flatten);
        let surface = (floating || (shade.is_some() && opaque)).then(|| request.background());
        IconPaint { transparency, surface, tint, background, exempt_from_dim: floating || shade.is_some() }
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
        if changed {
            self.cancel_pending();
            if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
                engine.pixel_size_changed();
            }
        }
        changed
    }

    /// Advance the generation after an icon-slot size change.
    pub fn icon_size_changed(&mut self) {
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.icon_size_changed();
        }
    }

    /// Advance the generation and discard final pixels after a presentation setting changes.
    pub fn invalidate(&mut self) {
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.invalidate();
        }
    }

    /// Keep coverage and invalidate only final pixels changed by a theme.
    pub fn theme_changed(&mut self, changed_colors: &[ColorChange]) {
        self.cancel_pending();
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
        let protocol = if matches!(mode, IconMode::Blocks) { ImageProtocol::Blocks } else { ImageProtocol::Auto };
        view.set_protocol(protocol);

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
        let background = paint.background;
        let raster_transparency = paint.transparency;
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
            let mut outcome = engine.lookup_final(
                request.recipe(),
                pixel_box,
                tint,
                background,
                request.settings().transparency(),
                request.in_floating_layer(),
                false,
            );
            // `Off` keeps no pixels between visits, so its settled handoff can
            // never be read back by a later present: run it synchronously and
            // mount in the same pass instead of losing the icon forever.
            let async_workers = self.workers.is_some() && self.policy.mode != CacheMode::Off;
            // A cancelled request can leave its cache record queued with no job
            // behind it, so a join against a dead request id is retried as new.
            if async_workers
                && let LookupOutcome::Join { request_id, .. } = &outcome
                && !self.pending.contains_key(request_id)
            {
                outcome = engine.lookup_final(
                    request.recipe(),
                    pixel_box,
                    tint,
                    background,
                    request.settings().transparency(),
                    request.in_floating_layer(),
                    true,
                );
            }
            match outcome {
                LookupOutcome::Hit(pixels) => (generation, PresentStep::Mount { pixels, procedural_fallback: false }),
                LookupOutcome::Stale => return Err(IconRuntimeError::StaleGeneration),
                LookupOutcome::Join { .. } if async_workers => (generation, PresentStep::Join),
                LookupOutcome::New { request_id, generation: stamped, record_key } if async_workers => {
                    if let Some(pixels) = cached_coverage_pixels(
                        engine,
                        &record_key,
                        tint,
                        background,
                        raster_transparency,
                        request_id,
                        stamped,
                    ) {
                        (generation, PresentStep::Mount { pixels, procedural_fallback: false })
                    } else {
                        (generation, PresentStep::Submit { request_id, key: record_key })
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
                        background,
                        raster_transparency,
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
                                match rasterizer.finalize(coverage.clone(), tint, background, raster_transparency) {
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
                        (generation, PresentStep::Mount { pixels, procedural_fallback: false })
                    } else {
                        if !engine.start(&record_key, stamped, request_id) {
                            return Err(IconRuntimeError::StaleGeneration);
                        }
                        match IconEngine::raster(
                            &engine.rasterizer(),
                            request.recipe(),
                            pixel_box,
                            tint,
                            background,
                            raster_transparency,
                        ) {
                            Ok((coverage, pixels)) => {
                                if !engine.finish(&record_key, stamped, request_id, coverage.clone(), pixels.clone()) {
                                    return Err(IconRuntimeError::StaleGeneration);
                                }
                                if let Some(tier) = &disk_tier {
                                    let _ = tier.write_coverage(record_key.coverage(), &coverage);
                                }
                                (generation, PresentStep::Mount { pixels, procedural_fallback: false })
                            }
                            Err(error) => {
                                engine.fail(&record_key, stamped, request_id, error);
                                let fallback = procedural_fallback_recipe(request.recipe());
                                match engine.lookup_final(
                                    &fallback,
                                    pixel_box,
                                    tint,
                                    background,
                                    request.settings().transparency(),
                                    request.in_floating_layer(),
                                    false,
                                ) {
                                    LookupOutcome::Hit(pixels) => {
                                        (generation, PresentStep::Mount { pixels, procedural_fallback: true })
                                    }
                                    LookupOutcome::New { request_id, record_key, .. }
                                    | LookupOutcome::Join { request_id, record_key, .. } => {
                                        if !engine.start(&record_key, stamped, request_id) {
                                            return Err(IconRuntimeError::StaleGeneration);
                                        }
                                        let Ok((coverage, pixels)) = IconEngine::raster(
                                            &engine.rasterizer(),
                                            &fallback,
                                            pixel_box,
                                            tint,
                                            background,
                                            raster_transparency,
                                        ) else {
                                            return Err(IconRuntimeError::RasterUnavailable);
                                        };
                                        if !engine.finish(&record_key, stamped, request_id, coverage, pixels.clone()) {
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
            PresentStep::Submit { request_id, key } => {
                let spec = RasterSpec {
                    request_id,
                    key,
                    recipe: request.recipe().clone(),
                    pixel_box,
                    tint,
                    background,
                    transparency: raster_transparency,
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

/// Finalize cached coverage for one request and settle the mount.
fn cached_coverage_pixels(
    engine: &mut IconEngine,
    key: &super::state::FinalRasterKey,
    tint: Color,
    background: Color,
    transparency: RasterTransparency,
    request_id: u64,
    generation: u64,
) -> Option<RgbaPixels> {
    let coverage = engine.cached_coverage(key.coverage())?;
    let pixels = engine.rasterizer().finalize(coverage.clone(), tint, background, transparency).ok()?;
    if !engine.start(key, generation, request_id) {
        return None;
    }
    engine.finish(key, generation, request_id, coverage, pixels.clone()).then_some(pixels)
}

/// Write one opt-in `TFM_DEBUG_KEY` trace line to the terminal.
#[allow(clippy::print_stderr, reason = "the key trace is an opt-in diagnostic on the alternate screen")]
fn trace(message: fmt::Arguments<'_>) {
    eprintln!("{message}");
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

/// Run one raster job on a CPU worker, behind the shared permit gate.
fn run_raster(job: RasterJob) {
    // A job cancelled before it reached a permit still computes: the coverage
    // is content-keyed, so it is exactly what a later request wants and the
    // disk tier keeps it even though the mount is dropped.
    let _permit: Permit = job.gate.acquire();
    let primary = IconEngine::raster(
        &job.rasterizer,
        &job.spec.recipe,
        job.spec.pixel_box,
        job.spec.tint,
        job.spec.background,
        job.spec.transparency,
    );
    let (outcome, fallback_used) = match primary {
        Ok(value) => (Ok(value), false),
        Err(_) => (
            IconEngine::raster(
                &job.rasterizer,
                &job.fallback,
                job.spec.pixel_box,
                job.spec.tint,
                job.spec.background,
                job.spec.transparency,
            ),
            true,
        ),
    };
    // A request cancelled while it ran (a theme, a resize, or shutdown) never
    // reaches the event thread. The coverage is content-keyed and still
    // correct, so persist it here instead of losing the work.
    if job.spec.live.is_cancelled()
        && let Some(tier) = &job.tier
        && job.live_mode.load(Ordering::Relaxed) == mode_byte(CacheMode::Disk)
        && let Ok((coverage, _)) = &outcome
    {
        let _ = tier.write_coverage_guarded(job.spec.key.coverage(), coverage, || !job.clear.is_cancelled());
    }
    // The sink still gets the result so a live event thread can mount it.
    (job.sink)(RasterResult {
        request_id: job.spec.request_id,
        key: job.spec.key,
        generation: job.spec.generation,
        outcome,
        _fallback_used: fallback_used,
        clear: job.clear,
    });
}

/// Run one disk probe or persist job.
fn run_disk_job(job: DiskJob, sink: &DiskSink) {
    match job {
        DiskJob::Probe { spec, tier } => {
            if spec.live.is_cancelled() {
                return;
            }
            let outcome = tier.read_coverage(spec.key.coverage()).map_err(|_| ());
            if std::env::var_os("TFM_DEBUG_KEY").is_some() {
                let hit = matches!(&outcome, Ok(Some(_)));
                let name = IconDiskTier::file_name(spec.key.coverage());
                let existed = tier.root().join(&name).exists();
                trace(format_args!(
                    "DBGKEY probe {} ({}, {}) {:016x} hit={hit} existed={existed}",
                    spec.key.coverage().recipe(),
                    spec.key.coverage().pixel_box().width(),
                    spec.key.coverage().pixel_box().height(),
                    spec.key.coverage().disk_hash()
                ));
            }
            (sink)(DiskResult::Probe { spec, outcome });
        }
        DiskJob::Persist { key, coverage, tier, live_mode, clear } => {
            if live_mode.load(Ordering::Relaxed) != mode_byte(CacheMode::Disk) {
                return;
            }
            let wrote = tier.write_coverage_guarded(&key, &coverage, || !clear.is_cancelled()).is_ok();
            (sink)(DiskResult::Persist { wrote });
        }
    }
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
        IconSemanticRequest, IconSlotSize, ProtocolSettlement, RuntimeBackend, RuntimeUnavailable, TerminalMetrics,
        graphics_support_for_session,
    };
    use crate::cache::CacheMode;
    use crate::config::{ScrimSettings, ScrimStyle, TransparentBg};
    use crate::icons::catalog::{Catalog, INFORMATION_ROLE};
    use crate::icons::glyph::FontError;
    use crate::icons::raster::PixelBox;
    use crate::icons::state::ColorChange;
    use crate::icons::view::{IconSlotPresentation, IconView};
    use crate::icons::{IconMode, IconRecipe, IconSettings, IconStyle, IconTransparency};
    use crate::theme::Color;
    use crate::work::cpu::CpuPool;
    use crate::work::gate::Gate;
    use opentui::native::{CapabilityFlags, ImageProtocol};
    use opentui::prelude::Color as OpenColor;
    use opentui::testing::TestApp;
    use opentui::widget::Container;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    fn wire(runtime: &mut IconRuntime, gate: Arc<Gate>) -> Receiver<super::RasterResult> {
        let (sender, receiver) = channel();
        let sink: super::RasterSink = Arc::new(move |result| {
            let _ = sender.send(result);
        });
        runtime.workers = Some(super::RasterWorkers { cpu: Arc::new(CpuPool::new(1)), gate, sink });
        runtime.settle();
        receiver
    }

    fn worker_request(recipe: &IconRecipe) -> IconRenderRequest<'_> {
        IconRenderRequest::new(
            recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(0, 0, 0),
            false,
        )
    }

    fn worker_request_tinted(recipe: &IconRecipe, tint: Color) -> IconRenderRequest<'_> {
        IconRenderRequest::new(
            recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            tint,
            Color::from_rgb(0, 0, 0),
            false,
        )
    }

    fn request_with(recipe: &IconRecipe, settings: IconSettings, in_floating_layer: bool) -> IconRenderRequest<'_> {
        IconRenderRequest::new(
            recipe,
            IconSlotSize::new(2, 2),
            settings,
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(0, 0, 0),
            in_floating_layer,
        )
    }

    fn hits(runtime: &IconRuntime) -> u64 {
        match runtime.diagnostics() {
            super::IconRuntimeDiagnostics::Ready(diagnostics) => diagnostics.cache_hits(),
            super::IconRuntimeDiagnostics::Unavailable(_) => 0,
        }
    }

    fn misses(runtime: &IconRuntime) -> u64 {
        match runtime.diagnostics() {
            super::IconRuntimeDiagnostics::Ready(diagnostics) => diagnostics.cache_misses(),
            super::IconRuntimeDiagnostics::Unavailable(_) => 0,
        }
    }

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

    /// A runtime with one capability, background mode, and a settled protocol.
    fn policy_runtime(support: GraphicsSupport, mode: TransparentBg) -> IconRuntime {
        let mut runtime = IconRuntime::new();
        runtime.set_graphics_support(support);
        runtime.set_transparent_bg(mode);
        runtime.settle();
        runtime
    }

    #[test]
    fn force_keeps_alpha_for_resting_icons_on_alpha_terminals() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::AlphaExceptFloating,
            "force upgrades flattened resting icons to alpha"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false).resolve(false),
            crate::icons::RasterTransparency::Alpha,
            "the resting placement keeps straight alpha"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Alpha, IconMode::Raster, false),
            IconTransparency::Alpha,
            "an explicit alpha choice is left untouched"
        );
    }

    #[test]
    fn force_keeps_floating_icons_flattened() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, true),
            IconTransparency::Flatten,
            "floating islands keep flattening so they stay readable"
        );
    }

    #[test]
    fn force_keeps_flatten_in_the_half_block_fallback() {
        let blocks = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::default() };
        let runtime = policy_runtime(blocks, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "the half-block fallback cannot show alpha, so it keeps the detected backdrop"
        );
    }

    #[test]
    fn off_keeps_the_configured_transparency() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Off);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::AlphaExceptFloating, IconMode::Raster, false),
            IconTransparency::AlphaExceptFloating
        );
    }

    #[test]
    fn a_scrim_never_changes_the_configured_transparency() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten
        );

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "a raster that already flattens keeps flattening"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Alpha, IconMode::Raster, false),
            IconTransparency::Alpha,
            "the scrim shades an alpha raster but never makes it opaque"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, true),
            IconTransparency::Flatten,
            "panel icons sit above the scrim and keep their readable flatten"
        );
    }

    #[test]
    fn an_active_scrim_keeps_force_alpha() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Force);
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::AlphaExceptFloating
        );

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::AlphaExceptFloating,
            "force keeps its alpha treatment under a scrim"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false).resolve(false),
            crate::icons::RasterTransparency::Alpha,
            "the resting placement still carries straight alpha"
        );
    }

    #[test]
    fn the_scrim_leaves_half_block_flattening_alone() {
        let blocks = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::default() };
        let mut runtime = policy_runtime(blocks, TransparentBg::Off);

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "the half-block fallback samples RGB only, so it keeps the flatten backdrop"
        );
    }

    #[test]
    fn a_scrim_change_advances_the_generation_once() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();

        assert!(runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166))));
        let dimmed = runtime.generation();
        assert!(dimmed > before, "showing the scrim re-presents every resting icon");

        assert!(!runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166))));
        assert_eq!(runtime.generation(), dimmed, "setting the same dim does not churn the cache");

        assert!(runtime.set_scrim_shade(None));
        assert!(runtime.generation() > dimmed, "clearing the scrim re-presents again");
    }

    #[test]
    fn a_stronger_scrim_darkens_the_same_icon_more() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let file_recipe = recipe();
        let request = IconRenderRequest::new(
            &file_recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(10, 20, 30),
            false,
        );
        let brightness = |runtime: &mut IconRuntime, strength| {
            runtime.set_scrim_shade(ScrimSettings::new(ScrimStyle::Fill, strength).plan().shade());
            let mut view = IconView::new(&app, 2, 2);
            let _ = runtime.present(&mut view, request).expect("the icon presents");
            let bytes = view.mounted_pixels().expect("the icon mounts a raster");
            let total: u64 = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]))
                .sum();
            let channels = u64::try_from(bytes.len() / 4 * 3).unwrap_or(u64::MAX);
            total / channels.max(1)
        };

        let light = brightness(&mut runtime, 10);
        let middle = brightness(&mut runtime, 50);
        let heavy = brightness(&mut runtime, 80);

        assert!(heavy < middle && middle < light, "80 < 50 < 10: {heavy} < {middle} < {light}");
    }

    #[test]
    fn a_floating_icon_stays_opaque_and_reuses_its_undimmed_pixels_under_a_scrim() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        let request = IconRenderRequest::new(
            &file_recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(10, 20, 30),
            true,
        );
        let _ = runtime.present(&mut view, request).expect("the floating raster should mount");
        let before = hits(&runtime);

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));
        let mut scrimmed = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut scrimmed, request).expect("the floating raster should re-present");

        assert!(hits(&runtime) > before, "the undimmed floating pixels stay cached");
        assert!(scrimmed.is_dim_exempt(), "the floating slot opts out of the scrim dim");
    }

    #[test]
    fn switching_the_scrim_keeps_the_other_pixel_variant_cached() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        let file_recipe = recipe();
        let request = IconRenderRequest::new(
            &file_recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(10, 20, 30),
            false,
        );
        let mut first = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut first, request).expect("the undimmed raster should mount");
        let before = hits(&runtime);

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));
        let mut dimmed = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut dimmed, request).expect("the dimmed variant should mount");

        runtime.set_scrim_shade(None);
        let mut restored = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut restored, request).expect("the undimmed raster should re-present");

        assert!(
            hits(&runtime) > before,
            "clearing the scrim reuses the cached undimmed pixels instead of rasterizing again"
        );
    }

    #[test]
    fn a_scrimmed_presentation_paints_the_slot_and_stays_opaque() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        // Leave the protocol pending so the first pass reserves the slot without
        // mounting pixels; the frame then shows exactly what the slot paints.
        let mut runtime = IconRuntime::new();
        runtime.set_graphics_support(kitty);
        runtime.set_transparent_bg(TransparentBg::Off);
        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));
        runtime.set_terminal_metrics(100, 50, None);
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        let surface = Color::from_rgb(10, 20, 30);
        let request = IconRenderRequest::new(
            &file_recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            surface,
            false,
        );
        let paint = runtime.paint_plan(request, IconMode::Raster);
        assert_eq!(paint.surface, Some(surface), "a flattened raster paints its slot surface");

        let pending = runtime.present(&mut view, request).expect("the scrimmed raster should reserve its slot");
        app.root().add(view.slot());
        let frame = app.render();

        assert!(matches!(pending, IconPresentation::Pending { .. }));
        let painted = OpenColor::rgba(surface.red(), surface.green(), surface.blue(), surface.alpha());
        assert!(
            frame.cells.iter().any(|cell| cell.bg == painted),
            "the flattened slot keeps an opaque surface for the scrim to darken"
        );

        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.settle();
        let mounted = runtime.present(&mut view, request).expect("the scrimmed raster should mount");
        assert!(matches!(mounted, IconPresentation::Raster { .. }));
        assert!(view.has_image(), "the icon stays a raster");
    }

    #[test]
    fn an_alpha_icon_paints_no_slot_surface_under_every_scrim_style() {
        for style in [ScrimStyle::Fill, ScrimStyle::Dim] {
            let app = TestApp::new(20, 5);
            let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
            let mut runtime = IconRuntime::new();
            runtime.set_graphics_support(kitty);
            runtime.set_transparent_bg(TransparentBg::Force);
            runtime.set_scrim_shade(ScrimSettings::new(style, 50).plan().shade());
            runtime.set_terminal_metrics(100, 50, None);
            let mut view = IconView::new(&app, 2, 2);
            let file_recipe = recipe();
            let surface = Color::from_rgb(10, 20, 30);
            let request = IconRenderRequest::new(
                &file_recipe,
                IconSlotSize::new(2, 2),
                IconSettings::default(),
                Color::from_rgb(200, 200, 200),
                surface,
                false,
            );
            let paint = runtime.paint_plan(request, IconMode::Raster);
            assert_eq!(paint.transparency, crate::icons::RasterTransparency::Alpha, "{style:?} keeps alpha");
            assert_eq!(paint.surface, None, "{style:?} paints no slot surface");

            let pending = runtime.present(&mut view, request).expect("the alpha raster should reserve its slot");
            app.root().add(view.slot());
            let frame = app.render();

            assert!(matches!(pending, IconPresentation::Pending { .. }));
            assert!(view.is_dim_exempt(), "{style:?} exempts the placement from the scrim");
            let painted = OpenColor::rgba(surface.red(), surface.green(), surface.blue(), surface.alpha());
            assert!(frame.cells.iter().all(|cell| cell.bg != painted), "{style:?} never paints the slot surface");
        }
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
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "before the terminal reports itself, the resting icon flattens"
        );

        // The terminal then reports Kitty graphics; the refresh feeds it in.
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let before = runtime.generation();
        runtime.set_graphics_support(kitty);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::AlphaExceptFloating,
            "the late capability upgrades the resting icon to alpha"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false).resolve(false),
            crate::icons::RasterTransparency::Alpha,
            "the resting placement keeps straight alpha"
        );
        assert!(runtime.generation() > before, "the upgrade re-presents the mounted icon");
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, true),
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
    fn a_capability_change_re_presents_without_discarding_the_cached_pixels() {
        let app = TestApp::new(20, 5);
        let mut runtime = policy_runtime(GraphicsSupport::default(), TransparentBg::Off);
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

        let first = runtime.present(&mut view, request).expect("the first raster should mount");
        let IconPresentation::Raster { generation: before, .. } = first else {
            panic!("the first icon should be a raster");
        };
        let misses_after_first = misses(&runtime);

        runtime.set_graphics_support(GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS });
        let second = runtime.present(&mut view, request).expect("the re-present should mount");
        let IconPresentation::Raster { generation: after, .. } = second else {
            panic!("the re-presented icon should be a raster");
        };

        assert!(after > before, "the capability change re-presents the mounted icon");
        assert_eq!(misses(&runtime), misses_after_first, "the cached pixels survive the capability change");
        assert!(hits(&runtime) > 0, "the re-present is a cache hit");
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
        let settings = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::Glyph);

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
        runtime.settle();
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
        runtime.settle();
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
        runtime.settle();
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
        let settings = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::Glyph);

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
        runtime.settle();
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
        assert_eq!(view.protocol(), ImageProtocol::Auto, "raster mode lets the terminal choose");
        assert_eq!(view.raster_size(), Some((20, 32)));
    }

    #[test]
    fn the_rasterizer_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<crate::icons::raster::Rasterizer>();
    }

    #[test]
    fn a_cache_miss_reserves_the_slot_and_paints_a_placeholder() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let _results = wire(&mut runtime, Arc::clone(&gate));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();

        let presentation = runtime.present(&mut view, worker_request(&file_recipe)).expect("the miss is accepted");

        assert!(matches!(presentation, IconPresentation::Pending { .. }));
        assert_eq!(view.presentation(), IconSlotPresentation::Pending);
        assert_eq!(runtime.pending_count(), 1, "the slot is reserved and the job is tracked");
        drop(held);
    }

    #[test]
    fn a_stale_generation_and_a_wrong_request_id_reject_the_settle() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        let _results = wire(&mut runtime, Arc::new(Gate::new(1)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the miss is accepted");
        let pending = runtime.pending.get(&1).expect("the request is pending");
        let key = pending.spec.key.clone();
        let generation = pending.spec.generation;
        let result = super::RasterResult {
            request_id: 1,
            key: key.clone(),
            generation: generation + 1,
            outcome: Ok((
                crate::icons::raster::Coverage::test_fixture(20, 32),
                crate::icons::raster::RgbaPixels::test_fixture(20, 32),
            )),
            _fallback_used: false,
            clear: super::RasterToken::new(),
        };
        assert!(!runtime.settle_raster(result), "a stale generation is rejected");
        assert!(!view.has_image());

        let result = super::RasterResult {
            request_id: 99,
            key,
            generation,
            outcome: Ok((
                crate::icons::raster::Coverage::test_fixture(20, 32),
                crate::icons::raster::RgbaPixels::test_fixture(20, 32),
            )),
            _fallback_used: false,
            clear: super::RasterToken::new(),
        };
        assert!(!runtime.settle_raster(result), "a wrong request id is rejected");
        assert!(!view.has_image());
    }

    #[test]
    fn a_theme_change_keeps_the_old_pixels_until_the_new_settle() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let results = wire(&mut runtime, Arc::new(Gate::new(1)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the first raster queues");
        let first = results.recv_timeout(Duration::from_secs(5)).expect("the first raster settles");
        assert!(runtime.settle_raster(first));
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the hit mounts");
        assert!(view.has_image());

        runtime.theme_changed(&[ColorChange::new(Color::from_rgb(200, 200, 200), Color::from_rgb(201, 201, 201))]);
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the retained coverage finalizes");
        assert!(view.has_image(), "the old pixels are replaced in place");
        assert_eq!(view.presentation(), IconSlotPresentation::Raster);
    }

    #[test]
    fn off_mode_mounts_in_the_present_pass() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let results = wire(&mut runtime, Arc::new(Gate::new(1)));
        runtime.set_cache_mode(CacheMode::Off);
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();

        let presentation = runtime.present(&mut view, worker_request(&file_recipe)).expect("off presents");

        assert!(matches!(presentation, IconPresentation::Raster { .. }), "off still mounts an icon");
        assert!(view.has_image());
        assert!(results.try_recv().is_err(), "off queues no worker raster to lose");
    }

    #[test]
    fn a_cache_hit_never_reaches_the_pool() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let results = wire(&mut runtime, Arc::new(Gate::new(1)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the first raster queues");
        let first = results.recv_timeout(Duration::from_secs(5)).expect("the first raster settles");
        assert!(runtime.settle_raster(first));

        let presentation = runtime.present(&mut view, worker_request(&file_recipe)).expect("the hit mounts");

        assert!(matches!(presentation, IconPresentation::Raster { .. }));
        assert_eq!(runtime.pending_count(), 0, "no job is queued for a hit");
    }

    #[test]
    fn a_cancelled_request_is_resubmitted_instead_of_joined_forever() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let results = wire(&mut runtime, Arc::clone(&gate));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();

        runtime.present(&mut view, worker_request(&file_recipe)).expect("the first miss queues");
        runtime.theme_changed(&[ColorChange::new(Color::from_rgb(200, 200, 200), Color::from_rgb(201, 201, 201))]);
        assert_eq!(runtime.pending_count(), 0, "the theme cancels the queued request");

        // The cache still records the cancelled request as queued, so a plain
        // join would wait on a job that is gone.
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the cancelled key requeues");
        assert_eq!(runtime.pending_count(), 1, "the requeue owns a fresh request");

        drop(held);
        // The cancelled job still runs and reports, so skip its dropped result
        // until the fresh request settles.
        let mut settled = false;
        for _ in 0..2 {
            let result = results.recv_timeout(Duration::from_secs(5)).expect("both jobs settle");
            settled |= runtime.settle_raster(result);
        }
        assert!(settled, "the fresh request settles");
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the settled hit mounts");
        assert!(view.has_image());
    }

    #[test]
    fn a_second_request_for_the_same_key_joins_the_first() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let results = wire(&mut runtime, Arc::clone(&gate));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();

        runtime.present(&mut view, worker_request(&file_recipe)).expect("the first miss queues");
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the second miss joins");
        assert_eq!(runtime.pending_count(), 1, "the second request joins instead of rasterizing");
        drop(held);

        let settled = results.recv_timeout(Duration::from_secs(5)).expect("the joined job settles once");
        assert!(runtime.settle_raster(settled));
        assert!(results.try_recv().is_err(), "no second job was queued");
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the settled hit mounts");
        assert!(view.has_image());
    }

    static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(label: &str) -> Self {
            let id = NEXT_ROOT.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-icon-runtime-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn disk_runtime(root: &TempRoot) -> IconRuntime {
        let mut runtime = IconRuntime::new();
        runtime.set_cache_root(Some(root.path.clone()));
        runtime.set_cache_mode(CacheMode::Disk);
        // These tests exercise the tier, not the startup protocol gate.
        runtime.settle();
        runtime
    }

    fn entries(root: &TempRoot) -> Vec<PathBuf> {
        std::fs::read_dir(&root.path).map(|dir| dir.flatten().map(|entry| entry.path()).collect()).unwrap_or_default()
    }

    fn disk_counts(runtime: &IconRuntime) -> (u64, u64, u64) {
        match runtime.diagnostics() {
            super::IconRuntimeDiagnostics::Ready(diagnostics) => {
                (diagnostics.disk_hits(), diagnostics.disk_writes(), diagnostics.disk_failures())
            }
            super::IconRuntimeDiagnostics::Unavailable(_) => (0, 0, 0),
        }
    }

    fn wire_disk(runtime: &mut IconRuntime) -> Receiver<super::DiskResult> {
        let (sender, receiver) = channel();
        let sink: super::DiskSink = Arc::new(move |result| {
            let _ = sender.send(result);
        });
        let processor: Arc<dyn Fn(super::DiskJob) + Send + Sync> = Arc::new(move |job| super::run_disk_job(job, &sink));
        runtime.disk = Some(crate::work::WorkPool::new(1, processor));
        receiver
    }

    fn booted_disk_runtime(root: &TempRoot) -> IconRuntime {
        let mut runtime = IconRuntime::new();
        runtime.set_cache_root(Some(root.path.clone()));
        runtime.set_cache_mode(CacheMode::Disk);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.settle();
        runtime
    }

    #[test]
    fn a_cold_boot_probe_hit_mounts_from_the_tier() {
        let root = TempRoot::new("probe-boot");
        let app = TestApp::new(40, 12);
        let file_recipe = recipe();

        // First boot: the probe misses, the raster runs, and its coverage persists.
        let mut first = booted_disk_runtime(&root);
        let rasters = wire(&mut first, Arc::new(Gate::new(1)));
        let disks = wire_disk(&mut first);
        let mut first_view = IconView::new(&app, 2, 2);
        first.present(&mut first_view, worker_request(&file_recipe)).expect("the first present queues a probe");
        let probe = disks.recv_timeout(Duration::from_secs(5)).expect("the probe settles");
        assert!(!first.settle_disk(probe), "a miss mounts nothing");
        let raster = rasters.recv_timeout(Duration::from_secs(5)).expect("the raster settles");
        assert!(first.settle_raster(raster), "the raster settles");
        let persist = disks.recv_timeout(Duration::from_secs(5)).expect("the persist settles");
        first.settle_disk(persist);
        assert_eq!(entries(&root).len(), 1, "the raster persisted one entry");
        first.shutdown();

        // Second boot: the probe hits and the next present mounts without a raster.
        let mut second = booted_disk_runtime(&root);
        let rasters = wire(&mut second, Arc::new(Gate::new(1)));
        let disks = wire_disk(&mut second);
        let mut view = IconView::new(&app, 2, 2);
        second.present(&mut view, worker_request(&file_recipe)).expect("the second present queues a probe");
        let probe = disks.recv_timeout(Duration::from_secs(5)).expect("the probe settles");
        assert!(second.settle_disk(probe), "the probe hit mounts");
        let presentation = second.present(&mut view, worker_request(&file_recipe)).expect("the mounted icon presents");
        assert!(matches!(presentation, IconPresentation::Raster { .. }), "the tier answers the cold boot");
        assert_eq!(disk_counts(&second).0, 1, "the hit is counted");
        assert!(rasters.try_recv().is_err(), "the hit never rasterizes");
        second.shutdown();
    }

    #[test]
    fn a_disk_hit_mounts_from_a_fresh_runtime_without_rasterizing() {
        let root = TempRoot::new("hit");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut first = disk_runtime(&root);
        let mut first_view = IconView::new(&app, 2, 2);
        first.present(&mut first_view, worker_request(&recipe)).expect("the first present rasters and writes");
        assert_eq!(entries(&root).len(), 1, "the cold present writes one entry");
        let path_for = entries(&root).into_iter().next().expect("one entry exists");
        let before_modified =
            std::fs::metadata(&path_for).and_then(|metadata| metadata.modified()).expect("the entry stat");
        std::thread::sleep(Duration::from_millis(5));

        // A fresh runtime has an empty coverage layer, so a mount can only come
        // from the tier.
        let mut second = disk_runtime(&root);
        let mut view = IconView::new(&app, 2, 2);
        let presented = second.present(&mut view, worker_request(&recipe)).expect("the stored entry mounts");
        assert!(matches!(presented, IconPresentation::Raster { .. }));
        assert_eq!(disk_counts(&second).0, 1, "the hit is counted");
        let modified = std::fs::metadata(&path_for).and_then(|metadata| metadata.modified()).expect("the entry stat");
        assert_eq!(modified, before_modified, "a hit does not rewrite the entry");
    }

    #[test]
    fn a_corrupt_entry_falls_back_and_is_rewritten() {
        let root = TempRoot::new("corrupt");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut first = disk_runtime(&root);
        let mut first_view = IconView::new(&app, 2, 2);
        first.present(&mut first_view, worker_request(&recipe)).expect("the entry writes");
        let path = entries(&root).into_iter().next().expect("one entry exists");
        std::fs::write(&path, b"TFMIbroken").expect("the entry corrupts");

        let mut second = disk_runtime(&root);
        let mut view = IconView::new(&app, 2, 2);
        let presented = second.present(&mut view, worker_request(&recipe)).expect("the corrupt entry falls back");
        assert!(matches!(presented, IconPresentation::Raster { .. }));
        assert!(disk_counts(&second).2 >= 1, "the corrupt read is counted");
        let rewritten = std::fs::read(&path).expect("the entry was rewritten");
        assert_eq!(rewritten.get(..4), Some(b"TFMI".as_slice()), "the miss overwrites the corrupt entry");
    }

    #[test]
    fn off_writes_nothing_and_clears_the_memory_layers() {
        let root = TempRoot::new("off");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut runtime = disk_runtime(&root);
        let mut view = IconView::new(&app, 2, 2);
        runtime.present(&mut view, worker_request(&recipe)).expect("the entry writes");
        let before = entries(&root).len();
        assert!(runtime.coverage_count() > 0);

        runtime.set_cache_mode(CacheMode::Off);
        assert_eq!(runtime.coverage_count(), 0);
        assert_eq!(runtime.final_pixel_count(), 0);
        runtime.present(&mut view, worker_request(&recipe)).expect("off still presents");
        assert_eq!(entries(&root).len(), before, "off writes no entry");
        assert_eq!(disk_counts(&runtime).0, 0, "off never reads the tier");
    }

    #[test]
    fn a_stale_generation_probe_hit_does_not_mount() {
        let root = TempRoot::new("stale");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut runtime = disk_runtime(&root);
        let mut view = IconView::new(&app, 2, 2);
        runtime.present(&mut view, worker_request(&recipe)).expect("the entry writes");
        runtime.invalidate();

        // Requeue the request and take its probe spec while the tier still holds
        // the coverage.
        let mut again = IconView::new(&app, 2, 2);
        runtime.present(&mut again, worker_request(&recipe)).expect("the second present runs the sync path");
        // The sync path settles synchronously, so force a stale async settle by
        // rewriting the pending generation.
        let key = super::super::state::RasterKey::new(
            &recipe,
            runtime.physical_pixel_box(IconSlotSize::new(2, 2)).expect("the box is valid"),
            crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
            super::super::state::RENDERER_VERSION,
        );
        let final_key = super::super::state::FinalRasterKey::new(
            key.clone(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(20, 20, 20),
            crate::icons::RasterTransparency::Flatten,
            super::super::state::RENDERER_VERSION,
        );
        let coverage = crate::icons::raster::Coverage::test_fixture(32, 32);
        let tier = runtime.policy.tier.clone().expect("the tier is open");
        let generation = runtime.generation();
        let spec = super::RasterSpec {
            request_id: 900,
            key: final_key,
            recipe,
            pixel_box: runtime.physical_pixel_box(IconSlotSize::new(2, 2)).expect("the box is valid"),
            tint: Color::from_rgb(200, 200, 200),
            background: Color::from_rgb(20, 20, 20),
            transparency: crate::icons::RasterTransparency::Flatten,
            generation,
            live: super::RasterToken::new(),
        };
        // Queue the record at the live generation, then advance the engine past
        // it without clearing the pending entry.
        if let RuntimeBackend::Ready { engine, .. } = &mut runtime.backend {
            let _ = engine.lookup_final(
                &spec.recipe,
                spec.pixel_box,
                spec.tint,
                spec.background,
                IconTransparency::Flatten,
                false,
                true,
            );
            engine.invalidate();
        }
        runtime.pending.insert(900, super::PendingRaster { spec: spec.clone(), stage: super::PendingStage::Probe });
        runtime.settle_disk(super::DiskResult::Probe { spec, outcome: Ok(Some(coverage)) });
        assert_eq!(runtime.final_pixel_count(), 0, "the older generation did not mount");
        drop(tier);
    }

    #[test]
    fn a_cancelled_raster_still_persists_its_coverage() {
        let root = TempRoot::new("cancelled");
        let recipe = recipe();
        let mut runtime = disk_runtime(&root);
        let request = worker_request(&recipe);
        let pixel_box = runtime.physical_pixel_box(request.slot()).expect("the box is valid");
        let key = super::super::state::RasterKey::new(
            &recipe,
            pixel_box,
            crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
            super::super::state::RENDERER_VERSION,
        );
        let final_key = super::super::state::FinalRasterKey::new(
            key,
            request.tint(),
            request.background(),
            crate::icons::RasterTransparency::Flatten,
            super::super::state::RENDERER_VERSION,
        );
        let token = super::RasterToken::new();
        let clear = super::RasterToken::new();
        let spec = super::RasterSpec {
            request_id: 7,
            key: final_key.clone(),
            recipe: recipe.clone(),
            pixel_box,
            tint: request.tint(),
            background: request.background(),
            transparency: crate::icons::RasterTransparency::Flatten,
            generation: runtime.generation(),
            live: token.clone(),
        };
        if let RuntimeBackend::Ready { engine, .. } = &mut runtime.backend {
            let _ = engine.lookup_final(
                &recipe,
                pixel_box,
                request.tint(),
                request.background(),
                IconTransparency::Flatten,
                false,
                true,
            );
        }
        runtime.pending.insert(7, super::PendingRaster { spec, stage: super::PendingStage::Raster });
        token.cancel();
        let coverage = crate::icons::raster::Coverage::test_fixture(pixel_box.width(), pixel_box.height());
        let pixels = crate::icons::raster::RgbaPixels::test_fixture(pixel_box.width(), pixel_box.height());
        let settled = runtime.settle_raster(super::RasterResult {
            request_id: 7,
            key: final_key,
            generation: runtime.generation(),
            outcome: Ok((coverage, pixels)),
            _fallback_used: false,
            clear: clear.clone(),
        });
        assert!(!settled, "the cancelled mount is dropped");
        assert_eq!(entries(&root).len(), 1, "the computed coverage still persisted");
    }

    #[test]
    fn clear_empties_the_tier_and_advances_the_generation() {
        let root = TempRoot::new("clear");
        let mut runtime = disk_runtime(&root);
        let tier = runtime.policy.tier.clone().expect("the tier is open");
        let pixel_box = PixelBox::new(8, 8).expect("the box is valid");
        let key = super::super::state::RasterKey::new(
            &recipe(),
            pixel_box,
            crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
            super::super::state::RENDERER_VERSION,
        );
        tier.write_coverage(&key, &crate::icons::raster::Coverage::test_fixture(8, 8)).expect("the entry writes");
        assert_ne!(entries(&root).len(), 0);
        let before = runtime.generation();

        let report = runtime.clear_cache().expect("the clear runs");

        assert_eq!(report.entries, 1);
        assert!(runtime.generation() > before, "the clear advances the generation");
        assert_eq!(entries(&root).len(), 0);
    }

    #[test]
    fn a_raster_settled_after_a_clear_does_not_repopulate_the_tier() {
        let root = TempRoot::new("clear-late");
        let app = TestApp::new(20, 5);
        let mut runtime = disk_runtime(&root);
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let _results = wire(&mut runtime, Arc::clone(&gate));
        let mut view = IconView::new(&app, 2, 2);
        runtime.present(&mut view, worker_request(&recipe())).expect("the miss queues");
        let spec = runtime.pending.values().next().expect("the request is pending").spec.clone();
        let clear = runtime.clear.clone();
        let before = runtime.generation();
        runtime.clear_cache().expect("the clear runs");
        assert!(runtime.generation() > before);
        drop(held);

        let width = spec.pixel_box.width();
        let height = spec.pixel_box.height();
        let result = super::RasterResult {
            request_id: spec.request_id,
            key: spec.key.clone(),
            generation: spec.generation,
            outcome: Ok((
                crate::icons::raster::Coverage::test_fixture(width, height),
                crate::icons::raster::RgbaPixels::test_fixture(width, height),
            )),
            _fallback_used: false,
            clear: clear.clone(),
        };

        assert!(!runtime.settle_raster(result), "the old request no longer matches");
        assert_eq!(runtime.coverage_count(), 0, "the cleared cache keeps nothing");
        assert!(entries(&root).is_empty(), "the late write is dropped");
    }

    #[test]
    fn cached_coverage_survives_a_theme_change_and_skips_the_disk() {
        let root = TempRoot::new("coverage-first");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut runtime = disk_runtime(&root);
        let mut view = IconView::new(&app, 2, 2);
        runtime.present(&mut view, worker_request(&recipe)).expect("the entry writes");
        let hits = disk_counts(&runtime).0;
        let count = entries(&root).len();
        let new_tint = Color::from_rgb(180, 180, 180);
        runtime.theme_changed(&[ColorChange::new(Color::from_rgb(200, 200, 200), new_tint)]);

        let presented =
            runtime.present(&mut view, worker_request_tinted(&recipe, new_tint)).expect("the rebuild mounts");
        assert!(matches!(presented, IconPresentation::Raster { .. }));
        assert_eq!(disk_counts(&runtime).0, hits, "the in-memory coverage answers, not the tier");
        assert_eq!(entries(&root).len(), count, "the hit writes no new entry");
    }

    #[test]
    fn invalidate_clears_coverage_so_a_disk_present_still_probes() {
        let root = TempRoot::new("coverage-cleared");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut runtime = disk_runtime(&root);
        let mut view = IconView::new(&app, 2, 2);
        runtime.present(&mut view, worker_request(&recipe)).expect("the entry writes");
        let hits = disk_counts(&runtime).0;
        runtime.set_cache_mode(CacheMode::Off);
        runtime.set_cache_mode(CacheMode::Disk);
        assert_eq!(runtime.coverage_count(), 0);

        let presented = runtime.present(&mut view, worker_request(&recipe)).expect("the tier answers");
        assert!(matches!(presented, IconPresentation::Raster { .. }));
        assert_eq!(disk_counts(&runtime).0, hits + 1, "the cleared coverage falls through to the probe");
    }

    #[test]
    fn a_raster_cancelled_while_queued_persists_without_the_event_thread() {
        let root = TempRoot::new("cancelled-persist");
        let app = TestApp::new(20, 5);
        let recipe = recipe();
        let mut runtime = IconRuntime::new();
        runtime.set_cache_root(Some(root.path.clone()));
        runtime.set_cache_mode(CacheMode::Disk);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.settle();
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let results = wire(&mut runtime, Arc::clone(&gate));
        let mut view = IconView::new(&app, 2, 2);

        runtime.present(&mut view, worker_request(&recipe)).expect("the raster queues");
        runtime.invalidate();
        drop(held);

        let settled = results.recv_timeout(Duration::from_secs(5)).expect("the cancelled raster still runs");
        assert_eq!(entries(&root).len(), 1, "the worker persists the coverage it already computed");
        assert!(!runtime.settle_raster(settled), "the cancelled result mounts nothing");
    }

    #[test]
    fn a_persist_settle_returns_false_and_mounts_nothing() {
        let mut runtime = IconRuntime::new();
        assert!(!runtime.settle_disk(super::DiskResult::Persist { wrote: true }));
        assert!(!runtime.settle_disk(super::DiskResult::Persist { wrote: false }));
        assert_eq!(runtime.final_pixel_count(), 0);
        match runtime.diagnostics() {
            super::IconRuntimeDiagnostics::Ready(diagnostics) => {
                assert_eq!(diagnostics.disk_writes(), 1);
                assert_eq!(diagnostics.disk_failures(), 1);
            }
            super::IconRuntimeDiagnostics::Unavailable(_) => panic!("the bundled resources load"),
        }
    }

    #[test]
    fn a_pending_protocol_never_mounts_but_fills_the_final_cache() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        assert_eq!(runtime.protocol_settlement(), ProtocolSettlement::Pending, "startup is pending");

        let presentation = runtime.present(&mut view, worker_request(&file_recipe)).expect("the miss is accepted");

        assert!(matches!(presentation, IconPresentation::Pending { .. }));
        assert!(!view.has_image(), "a pending presentation never mounts");
        assert_eq!(view.presentation(), IconSlotPresentation::Pending);
        assert_eq!(misses(&runtime), 1, "the pixels rasterize into the final cache anyway");

        let again = runtime.present(&mut view, worker_request(&file_recipe)).expect("the pending hit is accepted");
        assert!(matches!(again, IconPresentation::Pending { .. }));
        assert!(!view.has_image(), "a pending cache hit does not mount either");
        assert_eq!(hits(&runtime), 1, "the second pending presentation is already a hit");
        assert_eq!(misses(&runtime), 1, "the second pending presentation does not rasterize");
    }

    #[test]
    fn a_pending_present_waits_for_the_reported_geometry() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();

        let pending = runtime.present(&mut view, worker_request(&file_recipe)).expect("the present is accepted");
        assert!(matches!(pending, IconPresentation::Pending { .. }));
        assert_eq!(runtime.pending_count(), 0, "the nominal cell is not worth a raster");

        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.settle();
        let mounted = runtime.present(&mut view, worker_request(&file_recipe)).expect("the settled present");
        assert!(matches!(mounted, IconPresentation::Raster { .. }));
        assert_eq!(misses(&runtime), 1, "the raster happens once, at the reported box");
    }

    #[test]
    fn a_pending_disk_present_keys_only_the_reported_box() {
        let root = TempRoot::new("deferred-geometry");
        let app = TestApp::new(40, 12);
        let recipe = recipe();
        let mut runtime = IconRuntime::new();
        runtime.set_cache_root(Some(root.path.clone()));
        runtime.set_cache_mode(CacheMode::Disk);
        let mut view = IconView::new(&app, 2, 2);

        runtime.present(&mut view, worker_request(&recipe)).expect("the nominal present is accepted");
        assert_eq!(entries(&root).len(), 0, "no entry carries the nominal cell");

        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.settle();
        runtime.present(&mut view, worker_request(&recipe)).expect("the settled present writes");
        assert_eq!(entries(&root).len(), 1, "the entry carries the reported box");
    }

    #[test]
    fn settling_mounts_from_the_cache_without_a_second_raster() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();
        runtime.present(&mut view, worker_request(&file_recipe)).expect("the miss is cached");
        let generation = runtime.generation();

        runtime.settle();
        runtime.settle();
        assert_eq!(runtime.protocol_settlement(), ProtocolSettlement::Settled, "settling is idempotent");
        assert_eq!(runtime.generation(), generation, "settling does not advance the generation");
        assert_eq!(misses(&runtime), 1, "settling never clears the cached pixels");

        let presentation = runtime.present(&mut view, worker_request(&file_recipe)).expect("the hit mounts");

        assert!(matches!(presentation, IconPresentation::Raster { .. }));
        assert!(view.has_image(), "the settled present mounts the cached pixels");
        assert_eq!(misses(&runtime), 1, "the settled mount rasterizes nothing");
        assert_eq!(hits(&runtime), 1, "the settled mount reuses the cache");
    }

    #[test]
    fn blocks_always_flattens_under_force_on_an_alpha_terminal() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        for configured in [IconTransparency::Flatten, IconTransparency::Alpha] {
            let effective = runtime.effective_transparency(configured, IconMode::Blocks, false);
            assert_eq!(effective, IconTransparency::Flatten, "force cannot upgrade half blocks");
            assert_eq!(effective.resolve(false), crate::icons::RasterTransparency::Flatten);
        }
    }

    #[test]
    fn blocks_always_flattens_inside_a_floating_layer() {
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        for configured in [IconTransparency::Flatten, IconTransparency::Alpha] {
            let effective = runtime.effective_transparency(configured, IconMode::Blocks, true);
            assert_eq!(effective, IconTransparency::Flatten, "a floating half-block icon stays flat");
            assert_eq!(effective.resolve(true), crate::icons::RasterTransparency::Flatten);
        }
    }

    #[test]
    fn blocks_mode_mounts_a_half_block_raster() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::RasterCapable { capabilities: CapabilityFlags::KITTY_GRAPHICS };
        let mut runtime = policy_runtime(kitty, TransparentBg::Force);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let mut view = IconView::new(&app, 2, 2);
        let settings = IconSettings::new(IconStyle::Filled, IconTransparency::Alpha, IconMode::Blocks);

        let presentation = runtime
            .present(&mut view, request_with(&recipe(), settings, false))
            .expect("the block raster should mount");

        assert!(matches!(presentation, IconPresentation::Raster { .. }));
        assert!(view.has_image());
        assert_eq!(view.protocol(), ImageProtocol::Blocks, "blocks mode forces the half-block protocol");
    }

    #[test]
    fn glyph_mode_creates_no_image_and_queues_no_raster() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let _results = wire(&mut runtime, Arc::clone(&gate));
        let mut view = IconView::new(&app, 2, 2);
        let settings = IconSettings::new(IconStyle::Filled, IconTransparency::Alpha, IconMode::Glyph);

        let presentation =
            runtime.present(&mut view, request_with(&recipe(), settings, false)).expect("the glyph should mount");

        assert!(matches!(presentation, IconPresentation::Glyph { reason: GlyphFallbackReason::ForcedMode, .. }));
        assert!(!view.has_image());
        assert_eq!(runtime.pending_count(), 0, "glyph mode queues no raster");
        assert_eq!(misses(&runtime), 0, "glyph mode rasterizes nothing");
        drop(held);
    }
}
