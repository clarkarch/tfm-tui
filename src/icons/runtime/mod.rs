//! The runtime coordinator for physical icon geometry and presentation.
//!
//! ## Transparency policy
//!
//! The effective icon transparency combines the icon's configured treatment
//! (the internal `IconTransparency`, `Flatten` by default), the workspace
//! `transparent-bg` mode, the placement's floating flag, and the terminal's
//! image capability. Force keeps straight alpha for resting icons on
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
//! A background-mode, scrim, effect, or capability change advances the cache
//! generation so every mounted icon re-presents even when its tint and flatten
//! backdrop are unchanged. Settled pixels survive a scrim or effect toggle
//! because both are part of the final key, so only the missing variant renders
//! and coverage stays shared across active effects with the same art frame.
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
//! - A cancelled request still persists its computed coverage when the event
//!   thread settles it, unless a clear cancelled the clear-cycle token first,
//!   so a cleared tier stays empty. The CPU worker never writes to disk.
//! - The disk backlog is bounded: a persist past
//!   `DISK_BACKLOG_LIMIT` waiting jobs is dropped, never queued.
//! - A persist job re-reads the live mode and skips the write when it is no
//!   longer `Disk`.
//! - A failed raster records the failure under the primary key and caches its
//!   procedural fallback under the fallback recipe's own key.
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

mod backend;
mod errors;
mod geometry;
mod graphics;
mod jobs;
mod metrics;
mod post;
mod present;
mod request;

pub use errors::{IconRuntimeDiagnostics, IconRuntimeError, RuntimeUnavailable};
pub use geometry::{CellPixelSize, IconSlotSize, NOMINAL_CELL_HEIGHT, NOMINAL_CELL_WIDTH, TerminalMetrics};
pub use graphics::{
    GlyphFallbackReason, GraphicsSupport, IconPresentation, ProtocolSettlement, graphics_support_for_session,
};
pub use post::PostTint;
pub use request::{IconRenderRequest, IconSemanticRequest};

use self::backend::{RuntimeBackend, load_runtime_backend};
use self::jobs::{
    DiskJob, DiskPolicy, DiskSink, PendingRaster, PendingStage, RasterJob, RasterSink, RasterSpec, RasterToken,
    RasterWorkers, run_disk_job, run_raster,
};
pub(crate) use self::jobs::{DiskResult, RasterResult};
use super::disk::IconDiskTier;
use super::effect::IconEffectSettings;
use super::raster::Coverage;
use super::view::IconView;
use super::{IconMode, IconRecipe};
use crate::cache::CacheMode;
use crate::cache::disk::ClearReport;
use crate::config::{ScrimShade, TransparentBg};
use crate::theme::Color;
use crate::work::cpu::CpuPool;
use crate::work::gate::Gate;
use crate::work::{Priority, WorkPool};
use opentui::native::ImageProtocol;
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Deliver one settle, retrying while the bounded proxy queue is full.
///
/// `RasterSettled` and `DiskSettled` are the only events that clear a pending
/// slot, so dropping one wedges that slot forever. They are not droppable
/// traffic like a progress update. The shared runtime helper is not reachable
/// from this module, so the retry loop lives here.
fn send_settle(proxy: &opentui::prelude::AppProxy, event: crate::shell::runtime::RuntimeEvent) {
    for _ in 0..1000 {
        match proxy.send(event.clone()) {
            Ok(()) | Err(opentui::app::ProxyError::Closed) => return,
            Err(opentui::app::ProxyError::Full) => {
                let _ = crate::sys::time::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
    let _ = proxy.send(event);
}

/// The most disk jobs allowed to wait behind the single disk worker.
///
/// Each queued persist holds one cloned coverage buffer, so an unbounded
/// backlog would pin memory once rasters settle faster than the worker writes.
/// A dropped persist only costs a later re-raster.
const DISK_BACKLOG_LIMIT: usize = 32;

/// The default Tokyo Night accent used before the first theme publish.
const DEFAULT_ACCENT: Color = Color::from_rgb(0x7a, 0xa2, 0xf7);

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
    post_tint: Option<PostTint>,
    icon_effect: IconEffectSettings,
    accent: Color,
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
            .field("post_tint", &self.post_tint)
            .field("icon_effect", &self.icon_effect)
            .field("accent", &self.accent)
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
            post_tint: None,
            icon_effect: IconEffectSettings::default(),
            accent: DEFAULT_ACCENT,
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
            send_settle(&proxy, crate::shell::runtime::RuntimeEvent::RasterSettled(result));
        });
        let gate = Arc::new(Gate::new(cpu.threads()));
        self.workers = Some(RasterWorkers { cpu, gate, sink });
        let disk_sink: DiskSink = Arc::new(move |result| {
            send_settle(&disk_proxy, crate::shell::runtime::RuntimeEvent::DiskSettled(result));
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
        if let Some(mut disk) = self.disk.take() {
            disk.detach();
        }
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
                if let Some(fallback) = result.fallback {
                    // The fallback is keyed by its own recipe, exactly like the
                    // synchronous path, so the primary key keeps its failure.
                    engine.finish_fallback(fallback);
                }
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
        let Ok(pixels) =
            rasterizer.finalize(&coverage, spec.tint, spec.accent, spec.background, spec.transparency, spec.look)
        else {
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
            clear: self.clear.clone(),
        };
        workers.cpu.spawn(move || run_raster(job));
    }

    /// Enqueue one coverage write when the live mode is still `Disk`.
    ///
    /// A persist is a best-effort cache write. Once the disk backlog holds
    /// [`DISK_BACKLOG_LIMIT`] jobs the new one is dropped instead of cloning
    /// another coverage buffer into an unbounded queue; a later request
    /// rasterizes the icon again.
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
        if disk.queued() >= DISK_BACKLOG_LIMIT {
            return;
        }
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
    /// and its row keep saying `Disk`, and the next boot retries the open. Only
    /// the directory is opened here; the budget prune runs on the first write,
    /// on the disk worker, so a Settings change never scans the tier on the
    /// event thread.
    pub fn set_cache_mode(&mut self, mut mode: CacheMode) {
        if mode == CacheMode::Disk && self.policy.tier.is_none() {
            let opened = self.policy.root.clone().and_then(|root| IconDiskTier::open_lazy(root).ok());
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

    /// The protocol one raster request mounts with.
    ///
    /// `Blocks` mode forces half blocks. `Raster` follows the live capability,
    /// including an explicit passthrough protocol selected for tmux.
    #[must_use]
    pub(crate) fn protocol_for(&self, mode: IconMode) -> ImageProtocol {
        if matches!(mode, IconMode::Blocks) { ImageProtocol::Blocks } else { self.graphics.image_protocol() }
    }

    /// Keep an image view on the active protocol when it mounts pixels
    /// directly, as a thumbnail does without a normal icon presentation.
    pub(crate) fn apply_protocol(&self, view: &mut IconView, mode: IconMode) {
        view.set_protocol(self.protocol_for(mode));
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

    /// The post-processing color transform, or `None` when no effect is active.
    ///
    /// A change advances the generation but keeps settled pixels: the
    /// transformed tint and background are part of the final key, so switching
    /// back to an earlier effect reuses its cached variant.
    pub(crate) fn set_post_tint(&mut self, tint: Option<PostTint>) -> bool {
        if self.post_tint == tint {
            return false;
        }
        self.post_tint = tint;
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.scrim_changed();
        }
        true
    }

    /// The active post-processing icon tint.
    #[must_use]
    pub(super) const fn post_tint(&self) -> Option<PostTint> {
        self.post_tint
    }

    /// The validated icon effect settings.
    #[must_use]
    pub const fn icon_effect(&self) -> IconEffectSettings {
        self.icon_effect
    }

    /// Apply validated icon effect settings.
    ///
    /// A change cancels pending work, advances the generation, and keeps both
    /// coverage and settled final variants, so switching back to an earlier
    /// effect is a cache hit. Returns whether the settings changed.
    pub fn set_icon_effect(&mut self, settings: IconEffectSettings) -> bool {
        if self.icon_effect == settings {
            return false;
        }
        self.icon_effect = settings;
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.effect_changed();
        }
        true
    }

    /// The resolved theme accent used by effect colors.
    pub const fn accent(&self) -> Color {
        self.accent
    }

    /// Apply the resolved theme accent.
    ///
    /// The accent is part of every final raster key, so a change cancels
    /// pending work and advances the generation while keeping coverage and
    /// settled variants.
    pub fn set_accent(&mut self, accent: Color) -> bool {
        if self.accent == accent {
            return false;
        }
        self.accent = accent;
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.effect_changed();
        }
        true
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
}

/// Write one opt-in `TFM_DEBUG_KEY` trace line to the log.
fn trace(message: fmt::Arguments<'_>) {
    crate::log::debug("icons", &message.to_string());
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

#[cfg(test)]
mod tests {
    use super::{
        CellPixelSize, GlyphFallbackReason, GraphicsSupport, IconPresentation, IconRenderRequest, IconRuntime,
        IconSemanticRequest, IconSlotSize, PostTint, ProtocolSettlement, RuntimeBackend, RuntimeUnavailable,
        TerminalMetrics, graphics_support_for_session,
    };
    use crate::cache::CacheMode;
    use crate::config::{ScrimSettings, ScrimStyle, TransparentBg};
    use crate::icons::catalog::{Catalog, INFORMATION_ROLE};
    use crate::icons::effect::{IconEffect, IconEffectSettings};
    use crate::icons::glyph::FontError;
    use crate::icons::raster::PixelBox;
    use crate::icons::state::ColorChange;
    use crate::icons::view::{IconSlotPresentation, IconView};
    use crate::icons::{IconMode, IconRecipe, IconSettings, IconStyle, IconTransparency};
    use crate::theme::Color;
    use crate::work::cpu::CpuPool;
    use crate::work::gate::Gate;
    use opentui::native::{CapabilityFlags, ImageProtocol};
    use opentui::post::ColorMatrix;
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
    fn an_explicit_protocol_adds_its_capability_and_alpha() {
        let auto = GraphicsSupport::raster(CapabilityFlags::default());
        let kitty = auto.with_protocol(ImageProtocol::Kitty);

        assert_eq!(auto.image_protocol(), ImageProtocol::Auto);
        assert_eq!(kitty.image_protocol(), ImageProtocol::Kitty);
        assert!(kitty.supports_kitty_graphics());
        assert!(kitty.supports_alpha_images());
        assert_eq!(GraphicsSupport::TextOnly.with_protocol(ImageProtocol::Kitty), GraphicsSupport::TextOnly);
    }

    #[test]
    fn alpha_image_support_follows_kitty_and_sixel() {
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let sixel = GraphicsSupport::raster(CapabilityFlags::SIXEL);
        let sgr_only = GraphicsSupport::raster(CapabilityFlags::SGR_PIXELS);
        let blocks = GraphicsSupport::raster(CapabilityFlags::default());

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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, true),
            IconTransparency::Flatten,
            "floating islands keep flattening so they stay readable"
        );
    }

    #[test]
    fn force_keeps_flatten_in_the_half_block_fallback() {
        let blocks = GraphicsSupport::raster(CapabilityFlags::default());
        let runtime = policy_runtime(blocks, TransparentBg::Force);

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "the half-block fallback cannot show alpha, so it keeps the detected backdrop"
        );
    }

    #[test]
    fn off_keeps_the_configured_transparency() {
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let blocks = GraphicsSupport::raster(CapabilityFlags::default());
        let mut runtime = policy_runtime(blocks, TransparentBg::Off);

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "the half-block fallback samples RGB only, so it keeps the flatten backdrop"
        );
    }

    #[test]
    fn post_processing_keeps_alpha_for_every_layer_on_alpha_terminals() {
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        runtime.set_post_tint(Some(PostTint::new(ColorMatrix::SEPIA, None)));

        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Alpha,
            "resting icons keep alpha while an effect is active"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Raster, true),
            IconTransparency::Alpha,
            "floating icons also keep alpha so their panel background is filtered"
        );
        assert_eq!(
            runtime.effective_transparency(IconTransparency::Flatten, IconMode::Blocks, false),
            IconTransparency::Flatten,
            "the half-block protocol still flattens"
        );

        let blocks = GraphicsSupport::raster(CapabilityFlags::default());
        let mut fallback = policy_runtime(blocks, TransparentBg::Off);
        fallback.set_post_tint(Some(PostTint::new(ColorMatrix::SEPIA, None)));
        assert_eq!(
            fallback.effective_transparency(IconTransparency::Flatten, IconMode::Raster, false),
            IconTransparency::Flatten,
            "the half-block fallback still flattens"
        );
    }

    #[test]
    fn post_processing_transforms_icon_tint_and_flattened_background() {
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        let matrix = ColorMatrix::SEPIA.strength(0.5);
        runtime.set_post_tint(Some(PostTint::new(matrix, None)));
        let recipe = recipe();
        let tint = Color::from_rgb(200, 120, 60);
        let accent = Color::from_rgb(60, 130, 230);
        runtime.set_accent(accent);
        let surface = Color::from_rgb(30, 40, 50);
        let request =
            IconRenderRequest::new(&recipe, IconSlotSize::new(2, 2), IconSettings::default(), tint, surface, false);
        let paint = runtime.paint_plan(request, IconMode::Raster);
        let expected_tint = matrix.apply(OpenColor::rgba(tint.red(), tint.green(), tint.blue(), tint.alpha()));
        assert_eq!(
            paint.tint,
            Color::from_rgba(expected_tint.r, expected_tint.g, expected_tint.b, expected_tint.a),
            "the icon tint goes through the effect matrix"
        );
        let expected_bg =
            matrix.apply(OpenColor::rgba(surface.red(), surface.green(), surface.blue(), surface.alpha()));
        assert_eq!(
            paint.background,
            Color::from_rgba(expected_bg.r, expected_bg.g, expected_bg.b, expected_bg.a),
            "the flatten background matches the filtered cell background"
        );
        assert_ne!(paint.background, surface, "the background is not left as an unfiltered square");
        let expected_accent =
            matrix.apply(OpenColor::rgba(accent.red(), accent.green(), accent.blue(), accent.alpha()));
        assert_eq!(
            paint.accent,
            Color::from_rgba(expected_accent.r, expected_accent.g, expected_accent.b, expected_accent.a),
            "the accent goes through the effect matrix too"
        );
    }

    #[test]
    fn post_processing_background_uses_the_translucent_backing_alpha() {
        let blocks = GraphicsSupport::raster(CapabilityFlags::default());
        let mut runtime = policy_runtime(blocks, TransparentBg::Force);
        let base = Color::from_rgb(30, 40, 50);
        let matrix = ColorMatrix::INVERT;
        runtime.set_post_tint(Some(PostTint::new(matrix, Some((base, 128)))));
        let recipe = recipe();
        let request = IconRenderRequest::new(
            &recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 120, 60),
            base,
            false,
        );
        let paint = runtime.paint_plan(request, IconMode::Raster);
        let expected = matrix.apply(OpenColor::rgba(base.red(), base.green(), base.blue(), 128));
        assert_eq!(
            paint.background,
            Color::from_rgba(expected.r, expected.g, expected.b, base.alpha()),
            "an alpha-sensitive matrix sees the translucent backing alpha, not opaque"
        );
        assert_ne!(
            paint.background,
            Color::from_rgba(255 - base.red(), 255 - base.green(), 255 - base.blue(), 255),
            "the opaque invert result is not used under a translucent backing"
        );
    }

    #[test]
    fn post_tint_changes_advance_generation_and_keep_the_other_variant_cached() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();
        let tint = Some(PostTint::new(ColorMatrix::SEPIA, None));
        assert!(runtime.set_post_tint(tint));
        let sepia = runtime.generation();
        assert!(sepia > before, "a post tint change re-presents every icon");
        assert!(!runtime.set_post_tint(tint));
        assert_eq!(runtime.generation(), sepia, "an equal tint does not churn the cache");
        assert!(runtime.set_post_tint(None));
        assert!(runtime.generation() > sepia, "leaving the effect re-presents again");

        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let mut cache_runtime = policy_runtime(kitty, TransparentBg::Off);
        let recipe = recipe();
        let request = IconRenderRequest::new(
            &recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 200, 200),
            Color::from_rgb(10, 20, 30),
            false,
        );
        let mut first = IconView::new(&app, 2, 2);
        let _ = cache_runtime.present(&mut first, request).expect("the plain raster should mount");
        let hits_before = hits(&cache_runtime);
        cache_runtime.set_post_tint(tint);
        let mut sepia_view = IconView::new(&app, 2, 2);
        let _ = cache_runtime.present(&mut sepia_view, request).expect("the sepia raster should mount");
        cache_runtime.set_post_tint(None);
        let mut restored = IconView::new(&app, 2, 2);
        let _ = cache_runtime.present(&mut restored, request).expect("the plain raster should re-present");
        assert!(
            hits(&cache_runtime) > hits_before,
            "switching back reuses the cached plain pixels instead of rasterizing again"
        );
    }

    #[test]
    fn icon_effect_setter_is_no_op_on_equal_settings_and_advances_once() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();
        let settings = IconEffectSettings::default();
        assert!(!runtime.set_icon_effect(settings));
        assert_eq!(runtime.generation(), before, "the default effect does not churn the cache");
        assert_eq!(runtime.icon_effect(), settings);

        let shadow = settings.with_effect(IconEffect::Shadow);
        assert!(runtime.set_icon_effect(shadow));
        let changed = runtime.generation();
        assert!(changed > before, "a new effect advances the generation");
        assert!(!runtime.set_icon_effect(shadow));
        assert_eq!(runtime.generation(), changed, "an equal effect advances once");
        assert!(runtime.set_icon_effect(settings));
        assert!(runtime.generation() > changed);
    }

    #[test]
    fn accent_setter_is_no_op_on_equal_values_and_advances_once() {
        let mut runtime = IconRuntime::new();
        let before = runtime.generation();
        let accent = runtime.accent();
        assert!(!runtime.set_accent(accent));
        assert_eq!(runtime.generation(), before, "the default accent does not churn the cache");

        let changed = Color::from_rgb(220, 120, 40);
        assert!(runtime.set_accent(changed));
        let generation = runtime.generation();
        assert!(generation > before, "a new accent advances the generation");
        assert_eq!(runtime.accent(), changed);
        assert!(!runtime.set_accent(changed));
        assert_eq!(runtime.generation(), generation, "an equal accent advances once");
    }

    #[test]
    fn switching_the_icon_effect_reuses_coverage_and_the_other_final_variant() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let recipe = recipe();
        let request = IconRenderRequest::new(
            &recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 120, 60),
            Color::from_rgb(30, 40, 50),
            false,
        );
        let shadow = IconEffectSettings::default().with_effect(IconEffect::Shadow);
        let glow = IconEffectSettings::default().with_effect(IconEffect::Glow);

        runtime.set_icon_effect(shadow);
        let mut first = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut first, request).expect("the shadow presents");
        let shadow_bytes = first.mounted_pixels().expect("the shadow mounts").clone();
        assert_eq!(runtime.coverage_count(), 1);
        assert_eq!(runtime.final_pixel_count(), 1);

        runtime.set_icon_effect(glow);
        if let RuntimeBackend::Ready { engine, .. } = &mut runtime.backend {
            engine.rasterizer().fail_next_for_test(1);
        }
        let mut second = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut second, request).expect("the glow finalizes cached coverage");
        let glow_bytes = second.mounted_pixels().expect("the glow mounts").clone();
        assert_ne!(glow_bytes, shadow_bytes, "each effect has distinct final pixels");
        assert_eq!(runtime.coverage_count(), 1, "active effects share the inset coverage");
        assert_eq!(runtime.final_pixel_count(), 2);

        let hits_before = hits(&runtime);
        runtime.set_icon_effect(shadow);
        let mut restored = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut restored, request).expect("the shadow re-presents");
        assert_eq!(restored.mounted_pixels().expect("mounted"), shadow_bytes.as_slice());
        assert!(hits(&runtime) > hits_before, "switching back hits the settled shadow variant");
    }

    #[test]
    fn post_tint_and_scrim_transforms_reach_effect_palette_inputs() {
        let app = TestApp::new(20, 5);
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let mut runtime = policy_runtime(kitty, TransparentBg::Off);
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.set_icon_effect(IconEffectSettings::default().with_effect(IconEffect::Shadow));
        let recipe = recipe();
        let request = IconRenderRequest::new(
            &recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default(),
            Color::from_rgb(200, 120, 60),
            Color::from_rgb(30, 40, 50),
            false,
        );
        let brightness = |bytes: &[u8]| -> u64 {
            let total: u64 = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]))
                .sum();
            total / u64::try_from(bytes.len() / 4 * 3).unwrap_or(u64::MAX)
        };
        let mut plain = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut plain, request).expect("the plain effect presents");
        let plain_bytes = plain.mounted_pixels().expect("mounted").clone();

        runtime.set_scrim_shade(Some(crate::config::ScrimShade::uniform(166)));
        let mut dimmed = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut dimmed, request).expect("the dimmed effect presents");
        let dimmed_bytes = dimmed.mounted_pixels().expect("mounted").clone();
        assert!(brightness(&dimmed_bytes) < brightness(&plain_bytes), "the shadow palette sees the scrim shade");

        runtime.set_scrim_shade(None);
        runtime.set_post_tint(Some(PostTint::new(ColorMatrix::SEPIA, None)));
        let mut filtered = IconView::new(&app, 2, 2);
        let _ = runtime.present(&mut filtered, request).expect("the filtered effect presents");
        let filtered_bytes = filtered.mounted_pixels().expect("mounted").clone();
        assert_ne!(filtered_bytes, plain_bytes, "the effect palette sees the post-filtered tint");
    }

    #[test]
    fn glyph_mode_ignores_the_active_icon_effect() {
        let app = TestApp::new(20, 5);
        let mut runtime = policy_runtime(GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS), TransparentBg::Off);
        runtime.set_icon_effect(IconEffectSettings::default().with_effect(IconEffect::Glow));
        let recipe = recipe();
        let request = IconRenderRequest::new(
            &recipe,
            IconSlotSize::new(2, 2),
            IconSettings::default().with_mode(IconMode::Glyph),
            Color::from_rgb(200, 120, 60),
            Color::from_rgb(30, 40, 50),
            false,
        );
        let mut view = IconView::new(&app, 2, 2);
        let presentation = runtime.present(&mut view, request).expect("the glyph mounts");
        assert!(matches!(presentation, IconPresentation::Glyph { .. }), "glyph mode stays a glyph");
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
            let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        runtime.set_graphics_support(GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS));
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

        runtime.set_graphics_support(GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS));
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
    fn an_explicit_protocol_mounts_raster_mode_with_that_protocol() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.settle();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime.set_graphics_support(GraphicsSupport::default().with_protocol(ImageProtocol::Kitty));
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
        assert_eq!(view.protocol(), ImageProtocol::Kitty, "raster mode keeps the passthrough protocol");
    }

    #[test]
    fn direct_image_views_follow_the_runtime_protocol() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_graphics_support(GraphicsSupport::default().with_protocol(ImageProtocol::Kitty));
        let mut view = IconView::new(&app, 2, 2);

        runtime.apply_protocol(&mut view, IconMode::Raster);
        assert_eq!(view.protocol(), ImageProtocol::Kitty, "a direct thumbnail keeps the passthrough protocol");
        runtime.apply_protocol(&mut view, IconMode::Blocks);
        assert_eq!(view.protocol(), ImageProtocol::Blocks, "blocks mode still forces half blocks");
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
            fallback: None,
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
            fallback: None,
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
    fn a_synchronous_fallback_failure_records_the_failure_not_rendering() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let _results = wire(&mut runtime, Arc::new(Gate::new(1)));
        runtime.set_cache_mode(CacheMode::Off);
        let RuntimeBackend::Ready { engine, .. } = &mut runtime.backend else {
            panic!("the bundled backend is ready");
        };
        engine.rasterizer().fail_next_for_test(2);
        let mut view = IconView::new(&app, 2, 2);
        let file_recipe = recipe();

        let result = runtime.present(&mut view, worker_request(&file_recipe));

        assert_eq!(result, Err(super::IconRuntimeError::RasterUnavailable));
        let fallback =
            IconRecipe::ProceduralFile { extension: String::new(), category: crate::icons::FileCategory::Generic };
        let pixel_box = runtime.physical_pixel_box(IconSlotSize::new(2, 2)).expect("the box is valid");
        let RuntimeBackend::Ready { engine, .. } = &runtime.backend else {
            panic!("the bundled backend is ready");
        };
        assert!(
            engine.last_failed(
                &fallback,
                pixel_box,
                Color::from_rgb(200, 200, 200),
                runtime.accent(),
                Color::from_rgb(0, 0, 0),
                crate::icons::RasterTransparency::Flatten,
                crate::icons::effect::IconEffectLook::Off,
            ),
            "the fallback record is Failed instead of stuck Rendering"
        );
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
            crate::icons::effect::ArtFrame::Full,
            crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
            super::super::state::RENDERER_VERSION,
        );
        let final_key = super::super::state::FinalRasterKey::new(
            key.clone(),
            Color::from_rgb(200, 200, 200),
            runtime.accent(),
            Color::from_rgb(20, 20, 20),
            crate::icons::RasterTransparency::Flatten,
            crate::icons::effect::IconEffectLook::Off,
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
            accent: runtime.accent(),
            background: Color::from_rgb(20, 20, 20),
            transparency: crate::icons::RasterTransparency::Flatten,
            look: crate::icons::effect::IconEffectLook::Off,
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
                spec.accent,
                spec.background,
                IconTransparency::Flatten,
                false,
                crate::icons::effect::IconEffectLook::Off,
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
            crate::icons::effect::ArtFrame::Full,
            crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
            super::super::state::RENDERER_VERSION,
        );
        let final_key = super::super::state::FinalRasterKey::new(
            key,
            request.tint(),
            runtime.accent(),
            request.background(),
            crate::icons::RasterTransparency::Flatten,
            crate::icons::effect::IconEffectLook::Off,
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
            accent: runtime.accent(),
            background: request.background(),
            transparency: crate::icons::RasterTransparency::Flatten,
            look: crate::icons::effect::IconEffectLook::Off,
            generation: runtime.generation(),
            live: token.clone(),
        };
        if let RuntimeBackend::Ready { engine, .. } = &mut runtime.backend {
            let _ = engine.lookup_final(
                &recipe,
                pixel_box,
                request.tint(),
                spec.accent,
                request.background(),
                IconTransparency::Flatten,
                false,
                crate::icons::effect::IconEffectLook::Off,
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
            fallback: None,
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
            crate::icons::effect::ArtFrame::Full,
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
            fallback: None,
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
    fn a_cancelled_raster_persists_when_the_event_thread_settles_it() {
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
        assert!(entries(&root).is_empty(), "the CPU worker performs no blocking disk write");
        assert!(!runtime.settle_raster(settled), "the cancelled result mounts nothing");
        assert_eq!(entries(&root).len(), 1, "the event thread persists the coverage it already computed");
    }

    #[test]
    fn a_failed_primary_raster_caches_the_fallback_under_its_own_key() {
        let app = TestApp::new(20, 5);
        let mut runtime = IconRuntime::new();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        let results = wire(&mut runtime, Arc::new(Gate::new(1)));
        let mut view = IconView::new(&app, 2, 2);
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist").clone();
        let failed = IconRecipe::Glyph { role, codepoint: '\u{10fffe}', style: IconStyle::Filled };

        runtime.present(&mut view, worker_request(&failed)).expect("the miss queues");
        let settled = results.recv_timeout(Duration::from_secs(5)).expect("the raster settles");
        assert!(!runtime.settle_raster(settled), "the failed primary mounts nothing");

        let presentation = runtime.present(&mut view, worker_request(&failed)).expect("the fallback presents");

        assert!(
            matches!(presentation, IconPresentation::Raster { procedural_fallback: true, .. }),
            "the fallback is reported as one, not as a primary cache hit"
        );
        assert!(view.has_image());
    }

    #[test]
    fn a_full_disk_backlog_drops_the_new_persist() {
        let root = TempRoot::new("persist-backlog");
        let mut runtime = disk_runtime(&root);
        let (release, released) = channel::<()>();
        let released = std::sync::Mutex::new(released);
        let processor: Arc<dyn Fn(super::DiskJob) + Send + Sync> = Arc::new(move |_job| {
            if let Ok(released) = released.lock() {
                let _ = released.recv();
            }
        });
        runtime.disk = Some(crate::work::WorkPool::new(1, processor));
        let key = super::super::state::RasterKey::new(
            &recipe(),
            PixelBox::new(8, 8).expect("the box is valid"),
            crate::icons::effect::ArtFrame::Full,
            crate::icons::glyph::BUNDLED_FONT_CACHE_SALT,
            super::super::state::RENDERER_VERSION,
        );
        let coverage = crate::icons::raster::Coverage::test_fixture(8, 8);
        let clear = super::RasterToken::new();

        for _ in 0..(super::DISK_BACKLOG_LIMIT * 2) {
            runtime.persist_coverage(&key, &coverage, &clear);
        }

        let queued = match runtime.disk.as_ref() {
            Some(disk) => disk.queued(),
            None => 0,
        };
        assert!(queued > 0, "the worker accepts persists until the backlog is full");
        assert!(queued <= super::DISK_BACKLOG_LIMIT, "the backlog is bounded: {queued}");
        drop(release);
        runtime.shutdown();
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        let runtime = policy_runtime(kitty, TransparentBg::Force);

        for configured in [IconTransparency::Flatten, IconTransparency::Alpha] {
            let effective = runtime.effective_transparency(configured, IconMode::Blocks, false);
            assert_eq!(effective, IconTransparency::Flatten, "force cannot upgrade half blocks");
            assert_eq!(effective.resolve(false), crate::icons::RasterTransparency::Flatten);
        }
    }

    #[test]
    fn blocks_always_flattens_inside_a_floating_layer() {
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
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
