//! Raster and disk jobs, their specs, tokens, and worker plumbing.

use super::super::disk::IconDiskTier;
use super::super::raster::{Coverage, PixelBox, RasterError, Rasterizer, RgbaPixels};
use super::super::state::{FinalRasterKey, IconEngine, RasterKey};
use super::super::{IconRecipe, RasterTransparency};
use super::trace;
use crate::cache::CacheMode;
use crate::theme::Color;
use crate::work::cpu::CpuPool;
use crate::work::gate::{Gate, Permit};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// One request cancellation token. The worker reads it; the event thread cancels.
#[derive(Clone, Debug)]
pub(crate) struct RasterToken(Arc<AtomicBool>);

impl RasterToken {
    pub(super) fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    pub(super) fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// One request snapshot shared by the probe, raster, and settle paths.
#[derive(Clone, Debug)]
pub(crate) struct RasterSpec {
    pub(super) request_id: u64,
    pub(super) key: FinalRasterKey,
    pub(super) recipe: IconRecipe,
    pub(super) pixel_box: PixelBox,
    pub(super) tint: Color,
    pub(super) background: Color,
    pub(super) transparency: RasterTransparency,
    pub(super) generation: u64,
    /// The request guard that cancels this raster.
    pub(super) live: RasterToken,
}

/// One raster job for the shared CPU pool.
pub(crate) struct RasterJob {
    pub(super) spec: RasterSpec,
    pub(super) fallback: IconRecipe,
    pub(super) rasterizer: Arc<Rasterizer>,
    pub(super) gate: Arc<Gate>,
    pub(super) sink: RasterSink,
    /// The tier to persist into when the result is cancelled before delivery.
    pub(super) tier: Option<Arc<IconDiskTier>>,
    /// The live mode snapshot, so a late write still respects `Off`/`Memory`.
    pub(super) live_mode: Arc<AtomicU8>,
    /// The clear-cycle guard the persist re-checks under the disk gate.
    pub(super) clear: RasterToken,
}

/// One settled raster handed to the event thread.
#[derive(Clone, Debug)]
pub(crate) struct RasterResult {
    /// The request identity.
    pub(crate) request_id: u64,
    /// The coverage key.
    pub(crate) key: FinalRasterKey,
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

pub(super) struct RasterWorkers {
    pub(super) cpu: Arc<CpuPool>,
    pub(super) gate: Arc<Gate>,
    pub(super) sink: RasterSink,
}

/// One probe or persist job for the single disk worker.
pub(super) enum DiskJob {
    Probe {
        spec: RasterSpec,
        tier: Arc<IconDiskTier>,
    },
    Persist {
        key: RasterKey,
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
pub(super) struct DiskPolicy {
    pub(super) mode: CacheMode,
    pub(super) tier: Option<Arc<IconDiskTier>>,
    pub(super) root: Option<PathBuf>,
    pub(super) live_mode: Arc<AtomicU8>,
}

impl DiskPolicy {
    pub(super) fn new() -> Self {
        Self {
            mode: CacheMode::Memory,
            tier: None,
            root: None,
            live_mode: Arc::new(AtomicU8::new(mode_byte(CacheMode::Memory))),
        }
    }

    pub(super) fn set_live_mode(&self, mode: CacheMode) {
        self.live_mode.store(mode_byte(mode), Ordering::Relaxed);
    }
}

pub(super) struct PendingRaster {
    pub(super) spec: RasterSpec,
    pub(super) stage: PendingStage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingStage {
    /// Waiting on the disk probe.
    Probe,
    /// Waiting on the CPU rasterizer.
    Raster,
}

pub(super) const fn mode_byte(mode: CacheMode) -> u8 {
    match mode {
        CacheMode::Off => 0,
        CacheMode::Memory => 1,
        CacheMode::Disk => 2,
    }
}

/// Run one raster job on a CPU worker, behind the shared permit gate.
pub(super) fn run_raster(job: RasterJob) {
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
pub(super) fn run_disk_job(job: DiskJob, sink: &DiskSink) {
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
