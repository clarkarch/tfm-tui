//! The runtime thumbnail owner table, planner, and settle path.
//!
//! ## States
//!
//! One owner per `(ViewMode, index)` slot:
//!
//! - `Absent` (no map entry) shows the ordinary icon.
//! - `Pending` owns one token, a cancellation guard, a target, and its rank.
//! - `Ready` owns the target, the final key whose pixels are cached, and the
//!   pixels themselves in Off mode.
//! - `Failed` owns the target and an optional sentinel key and keeps the icon.
//!
//! A target carries a `ThumbnailPlan`. `Listed` already has a key; `Shape`
//! only knows the extension and kind and leaves the stat to the worker.
//!
//! ## Events
//!
//! - A candidate for the same target reuses the owner.
//! - A candidate for a different target replaces the owner, drops the pending
//!   guard, and starts a new token.
//! - A `Backlog` to `Window` upgrade re-enqueues the same token; a downgrade
//!   only rewrites the stored rank.
//! - `ThumbnailSettled` paints only when the token, plan, path, kind, and box
//!   still match the owner and the guard is live. The owner's generation is
//!   rewritten by the deciding pass, so a scrim or theme change reuses the
//!   owner instead of re-planning it through a placeholder.
//! - Navigation, a listing replacement, and turning thumbnails off clear every
//!   owner.
//! - A pane swap re-keys the focused pane's settled owners onto the surviving
//!   side and drops the hidden pane's owners.
//! - The worker re-enqueues a cooling request with its measured delay.
//!
//! ## Invariants
//!
//! - One owner exists per slot at most.
//! - A `Listed` candidate never replaces a `Shape` pending owner.
//! - A `Ready` owner serves a `Shape` candidate from its pixels, so a stat
//!   landing mid-flight does not re-plan a mounted thumbnail.
//! - An owner is matched by path, kind, and box, never by the view generation.
//!   A reuse rewrites the stored generation.
//! - A keyed candidate replaces a `Ready` owner only when it matches neither
//!   the final key nor the planned key.
//! - A failure is keyed and is not retried until its key changes. A stat
//!   failure has no key, so only the mounted owner blocks its retry.
//! - A settled owner with no cached pixels re-plans with a new token.
//! - A first decision mounts in-memory cached pixels while its request still
//!   revalidates the key; the disk tier is read only on the thumbnail worker.
//! - A render pass never touches the disk tier.
//! - The wide slot, or a preview, exists from the first paint of every
//!   eligible row.
//! - A cancelled request settles nothing.
//! - The cache and the pool are the only shared state, each behind a mutex
//!   held for one short lookup or insert.

mod settle;

pub(super) use settle::ThumbnailSettle;

use super::{RuntimeEvent, ShellRuntime};
use crate::browser::ViewMode;
use crate::cache::disk::ClearReport;
use crate::config::ThumbnailFit;
use crate::fs::listing::Entry;
use crate::panes::layout::PaneSide;
use crate::thumbs::cache::{DISK_BUDGET, DiskTier, ThumbnailCache};
use crate::thumbs::pool::{self, ThumbJob, ThumbnailPriority, ThumbnailRequest, ThumbnailResult};
use crate::thumbs::{
    CacheMode, Cancel, Live, SlotToken, ThumbnailBox, ThumbnailKey, ThumbnailPixels, ThumbnailPlan, ThumbnailPolicy,
    ThumbnailSlot, shape_eligible,
};
use crate::work::WorkPool;
use crate::work::cpu::CpuPool;
use crate::work::gate::Gate;
use opentui::native::ImageFit;
use opentui::prelude::{App, AppProxy};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The decoded memory cache byte cap.
const MEMORY_BYTES: u64 = 64 * 1024 * 1024;
/// The decoded memory cache entry cap.
const MEMORY_ENTRIES: usize = 512;
/// The worker bound: enough parallel decodes to fill the first screen, capped
/// so a big folder cannot flood the CPU, and never below two.
fn worker_count() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZero::get).clamp(2, 8)
}

/// The CPU bound and decode permit count: one core left for the UI, clamped to
/// the range that keeps the rayon queue shallow.
fn cpu_count() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZero::get).saturating_sub(1).clamp(1, 4)
}

/// The slot intent one owner stores: its plan, path, kind, box, and generation.
#[derive(Clone, Debug)]
struct Target {
    plan: ThumbnailPlan,
    path: PathBuf,
    kind: crate::thumbs::ThumbnailKind,
    box_pixels: ThumbnailBox,
    generation: u64,
}

impl Target {
    /// Whether a candidate names the same file, kind, and pixel box.
    ///
    /// The view generation is deliberately not an input. A theme, scrim, or
    /// capability change only re-renders the same pixels, so a match can reuse
    /// the owner and the caller rewrites the stored generation instead of
    /// re-planning through a placeholder.
    fn matches(&self, path: &Path, kind: crate::thumbs::ThumbnailKind, box_pixels: ThumbnailBox) -> bool {
        self.path == path && self.kind == kind && self.box_pixels == box_pixels
    }
}

#[derive(Debug)]
struct Pending {
    token: u64,
    cancel: Cancel,
    target: Target,
    priority: ThumbnailPriority,
}

impl Pending {
    fn live(&self) -> Live {
        self.cancel.live()
    }
}

#[derive(Debug)]
struct Ready {
    target: Target,
    key: ThumbnailKey,
    pixels: Option<Arc<ThumbnailPixels>>,
}

#[derive(Debug)]
struct Failed {
    target: Target,
    sentinel: Option<ThumbnailKey>,
}

#[derive(Debug)]
enum Owner {
    Pending(Pending),
    Ready(Ready),
    Failed(Failed),
}

/// The owner fields one decide pass copies out before mutating the table.
enum ExistingOwner {
    Ready { target: Target, key: ThumbnailKey, pixels: Option<Arc<ThumbnailPixels>> },
    Failed { target: Target, sentinel: Option<ThumbnailKey> },
    Pending { target: Target, token: u64, priority: ThumbnailPriority },
    None,
}

/// What one present pass should paint.
pub(crate) enum ThumbnailDecision {
    /// Mount these cached pixels.
    Ready {
        /// The slot's key intent.
        plan: ThumbnailPlan,
        /// The key the mounted descriptor stores.
        key: ThumbnailKey,
        /// The pixels.
        pixels: Arc<ThumbnailPixels>,
    },
    /// Reserve the wide slot and wait.
    Pending {
        /// The slot's key intent.
        plan: ThumbnailPlan,
        /// The generation the request was keyed under.
        generation: u64,
        /// Cached pixels to mount until the request revalidates them.
        preview: Option<(ThumbnailKey, Arc<ThumbnailPixels>)>,
    },
    /// Paint the ordinary icon.
    Icon,
}

/// The live thumbnail pool, or the stopped phase after shutdown.
///
/// Dropping the last strong handle runs the pool's own `Drop`, which stops the
/// queue and joins every worker. `Arc::get_mut` cannot do that while the
/// processor holds a `Weak`, so the phase decides instead.
enum Pool {
    /// Workers are alive and accept jobs.
    Running(Arc<WorkPool<ThumbJob>>),
    /// Workers are stopped and no job is accepted.
    Stopped,
}

impl Pool {
    fn running(&self) -> Option<&Arc<WorkPool<ThumbJob>>> {
        match self {
            Self::Running(pool) => Some(pool),
            Self::Stopped => None,
        }
    }

    fn clear(&self) {
        if let Self::Running(pool) = self {
            pool.clear();
        }
    }

    fn stop(&mut self) {
        if let Self::Running(mut pool) = std::mem::replace(self, Self::Stopped)
            && let Some(inner) = Arc::get_mut(&mut pool)
        {
            // A decode or ffmpeg wait is not cancellable, so quit detaches the
            // workers instead of joining one on the UI thread.
            inner.detach();
        }
    }
}

/// The live thumbnail owners and shared decode machinery.
#[allow(clippy::struct_excessive_bools, reason = "each bool is one independent live policy flag")]
pub(crate) struct ThumbnailState {
    owners: BTreeMap<ThumbnailSlot, Owner>,
    next_token: u64,
    enabled: bool,
    uses_glyphs: bool,
    text_only: bool,
    fit: ThumbnailFit,
    cache_mode: CacheMode,
    cap_mib: u16,
    cap_bytes: u64,
    ffmpeg: bool,
    active: bool,
    cell: (u32, u32),
    cache: Arc<Mutex<ThumbnailCache>>,
    cpu: Arc<CpuPool>,
    gate: Arc<Gate>,
    pool: Pool,
    #[cfg(test)]
    ffmpeg_path: Option<PathBuf>,
    #[cfg(test)]
    sink: pool::ThumbnailSink,
    #[cfg(test)]
    enqueued: u64,
}

impl std::fmt::Debug for ThumbnailState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ThumbnailState")
            .field("owners", &self.owners.len())
            .field("enabled", &self.enabled)
            .field("fit", &self.fit)
            .field("cpu", &self.cpu)
            .field("gate", &self.gate)
            .finish_non_exhaustive()
    }
}

impl ThumbnailState {
    /// Build the state, discover `ffmpeg`, and spawn the workers.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent policy flags")]
    pub(super) fn new(
        proxy: &AppProxy,
        enabled: bool,
        fit: ThumbnailFit,
        cap_mib: u16,
        cache_mode: CacheMode,
        uses_glyphs: bool,
        text_only: bool,
    ) -> Self {
        // Lazy: the boot path runs on the event thread before the first frame,
        // so the over-budget scan and evictions defer to the first persist on a
        // thumbnail worker.
        let disk =
            crate::cache::base_directory().and_then(|root| DiskTier::open_lazy(root.join("thumbs"), DISK_BUDGET).ok());
        let ffmpeg = crate::thumbs::video::find_ffmpeg();
        Self::with_parts(
            proxy,
            enabled,
            fit,
            cap_mib,
            cache_mode,
            uses_glyphs,
            text_only,
            ffmpeg.as_deref(),
            disk,
            None,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one explicit snapshot per live policy field"
    )]
    fn with_parts(
        proxy: &AppProxy,
        enabled: bool,
        fit: ThumbnailFit,
        cap_mib: u16,
        cache_mode: CacheMode,
        uses_glyphs: bool,
        text_only: bool,
        ffmpeg: Option<&Path>,
        disk: Option<DiskTier>,
        gate: Option<Arc<Gate>>,
    ) -> Self {
        let mut cache = ThumbnailCache::new(MEMORY_BYTES, MEMORY_ENTRIES, disk);
        cache.set_mode(cache_mode);
        let cache = Arc::new(Mutex::new(cache));
        let sink_proxy = proxy.clone();
        let sink: pool::ThumbnailSink = Arc::new(move |result: ThumbnailResult| {
            super::listing::send_must_deliver(&sink_proxy, RuntimeEvent::ThumbnailSettled(result));
        });
        let has_ffmpeg = ffmpeg.is_some();
        let cpu_threads = cpu_count();
        let cpu = Arc::new(CpuPool::new(cpu_threads));
        let gate = gate.unwrap_or_else(|| Arc::new(Gate::new(cpu_threads)));
        let pool = pool::new(worker_count(), &cache, ffmpeg.map(Path::to_path_buf), &cpu, &gate, &sink);
        Self {
            owners: BTreeMap::new(),
            next_token: 1,
            enabled,
            uses_glyphs,
            text_only,
            fit,
            cache_mode,
            cap_mib,
            cap_bytes: u64::from(cap_mib).saturating_mul(1024 * 1024),
            ffmpeg: has_ffmpeg,
            active: enabled && !uses_glyphs && !text_only,
            cell: (8, 16),
            cache,
            cpu,
            gate,
            pool: Pool::Running(pool),
            #[cfg(test)]
            ffmpeg_path: ffmpeg.map(Path::to_path_buf),
            #[cfg(test)]
            sink,
            #[cfg(test)]
            enqueued: 0,
        }
    }

    /// The active fit.
    #[must_use]
    pub(crate) const fn fit(&self) -> ThumbnailFit {
        self.fit
    }

    /// The active native fit.
    #[must_use]
    pub(crate) const fn image_fit(&self) -> ImageFit {
        match self.fit {
            ThumbnailFit::Fit => ImageFit::Contain,
            ThumbnailFit::Crop => ImageFit::Cover,
            ThumbnailFit::Stretch => ImageFit::Fill,
        }
    }

    /// Whether thumbnails can paint at all right now.
    #[must_use]
    pub(crate) const fn active(&self) -> bool {
        self.active
    }

    /// The owner count, for tests and diagnostics.
    #[cfg(test)]
    #[must_use]
    pub(super) fn owner_count(&self) -> usize {
        self.owners.len()
    }

    /// The ready owner count, for tests.
    #[cfg(test)]
    pub(super) fn ready_count(&self) -> usize {
        self.owners.values().filter(|owner| matches!(owner, Owner::Ready { .. })).count()
    }

    /// The pending owner count, for tests.
    #[cfg(test)]
    pub(super) fn pending_count(&self) -> usize {
        self.owners.values().filter(|owner| matches!(owner, Owner::Pending { .. })).count()
    }

    /// One pane's file-view owner count, for tests.
    #[cfg(test)]
    pub(super) fn pane_owner_count(&self, side: PaneSide) -> usize {
        self.owners
            .keys()
            .filter(|slot| matches!(slot, ThumbnailSlot::File { side: owner, .. } if *owner == side))
            .count()
    }

    /// The number of enqueued requests, for tests.
    #[cfg(test)]
    pub(super) fn enqueued(&self) -> u64 {
        self.enqueued
    }

    /// The shared CPU pool used by decodes and raster jobs.
    pub(crate) fn cpu(&self) -> Arc<CpuPool> {
        Arc::clone(&self.cpu)
    }

    /// The one cell size used to turn cell slots into pixel boxes.
    pub(crate) fn set_cell(&mut self, width: u32, height: u32) {
        self.cell = (width.max(1), height.max(1));
    }

    /// Replace the live policy. Turning thumbnails off clears the owners, and a
    /// changed file cap clears the owners and failure sentinels so a file the
    /// old cap rejected is retried.
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent policy flags")]
    pub(super) fn apply_policy(&mut self, enabled: bool, uses_glyphs: bool, text_only: bool, cap_mib: u16) {
        let cap_changed = cap_mib != self.cap_mib;
        self.uses_glyphs = uses_glyphs;
        self.text_only = text_only;
        self.cap_mib = cap_mib;
        self.cap_bytes = u64::from(cap_mib).saturating_mul(1024 * 1024);
        let active = enabled && !uses_glyphs && !text_only;
        if self.active && !active {
            self.clear_slots();
            self.pool.clear();
        }
        if cap_changed {
            self.clear_slots();
            self.pool.clear();
            if let Ok(mut cache) = self.cache.lock() {
                cache.clear_failures();
            }
        }
        self.enabled = enabled;
        self.active = active;
    }

    /// Replace the fit without touching keys.
    pub(super) fn set_fit(&mut self, fit: ThumbnailFit) {
        self.fit = fit;
    }

    /// Replace the cache mode, freeing cached pixels when it turns off.
    pub(super) fn set_cache_mode(&mut self, mode: CacheMode) {
        self.cache_mode = mode;
        if mode == CacheMode::Off {
            // The cache drops its rasters when it turns off; an owner that kept
            // its own `Arc` would silently keep them alive.
            for owner in self.owners.values_mut() {
                if let Owner::Ready(ready) = owner {
                    ready.pixels = None;
                }
            }
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.set_mode(mode);
        }
    }

    /// Drop every owner. In-flight results become stale.
    pub(super) fn clear_slots(&mut self) {
        self.owners.clear();
    }

    /// Drop one pane's file-view owners, keeping the other pane and preview.
    pub(super) fn clear_pane(&mut self, side: PaneSide) {
        self.owners.retain(|slot, _| match slot {
            ThumbnailSlot::File { side: owner, .. } => *owner != side,
            ThumbnailSlot::Preview => true,
        });
    }

    /// Re-key one pane's file-view owners onto another side after a swap.
    ///
    /// The target's old owners are dropped: after closing the split only the
    /// moved (focused) pane can paint, so keeping the hidden pane's slots would
    /// leave stale owners under the visible side.
    pub(super) fn move_pane(&mut self, from: PaneSide, to: PaneSide) {
        if from == to {
            return;
        }
        let owners = std::mem::take(&mut self.owners);
        self.owners = owners
            .into_iter()
            .filter_map(|(slot, owner)| match slot {
                ThumbnailSlot::File { side, view, index } if side == from => {
                    // A pending request still carries the old slot on its
                    // result, so it could never settle under the new key. Drop
                    // it (which cancels it) and let the next decide re-request.
                    if let Owner::Pending(_) = &owner {
                        return None;
                    }
                    Some((ThumbnailSlot::file(to, view, index), owner))
                }
                ThumbnailSlot::File { side, .. } if side == to => None,
                other => Some((other, owner)),
            })
            .collect();
    }

    /// Drop the owners outside one pane view's mounted window.
    ///
    /// The window is the only set of rows that can paint, so an owner for a
    /// row that scrolled away only holds pixels or a queued decode. Dropping a
    /// pending owner cancels its token, and a result that lands late is then
    /// refused by [`Self::settle`].
    pub(super) fn prune(&mut self, side: PaneSide, view: ViewMode, mounted: &[u32]) {
        let mounted: std::collections::BTreeSet<u32> = mounted.iter().copied().collect();
        self.owners.retain(|slot, _| match slot {
            ThumbnailSlot::File { side: owner_side, view: owner_view, index } => {
                *owner_side != side || *owner_view != view || mounted.contains(index)
            }
            ThumbnailSlot::Preview => true,
        });
    }

    /// Cancel live requests, drop queued jobs, and empty the memory and disk
    /// thumbnail caches. Owners are gone before the caches clear, so every
    /// late result sees a cancelled token under the cache lock.
    ///
    /// # Errors
    ///
    /// Return the disk clear failure; the in-memory state is already empty.
    pub(super) fn clear_cache(&mut self) -> io::Result<ClearReport> {
        self.clear_slots();
        self.pool.clear();
        // Hold the cache lock only for the in-memory clear and the token
        // cancel. The disk scan runs after it is released, so workers that
        // only need the in-memory cache are not blocked behind a directory
        // walk.
        let disk = {
            let mut cache = match self.cache.lock() {
                Ok(cache) => cache,
                Err(poisoned) => poisoned.into_inner(),
            };
            cache.clear_memory()
        };
        match disk {
            Some(disk) => disk.clear(),
            None => Ok(ClearReport::default()),
        }
    }

    /// Stop the workers and join them.
    pub(super) fn shutdown(&mut self) {
        self.pool.stop();
    }

    fn policy(&self) -> ThumbnailPolicy {
        ThumbnailPolicy {
            enabled: self.enabled,
            uses_glyphs: self.uses_glyphs,
            text_only: self.text_only,
            ffmpeg: self.ffmpeg,
            file_cap_bytes: self.cap_bytes,
        }
    }

    /// Decide what one slot should paint, enqueueing work when needed.
    #[allow(clippy::too_many_arguments, reason = "one slot identity plus its entry, box, generation, and rank")]
    pub(crate) fn decide(
        &mut self,
        side: PaneSide,
        view: ViewMode,
        index: u32,
        entry: &Entry,
        cells: (u16, u16),
        generation: u64,
        priority: ThumbnailPriority,
    ) -> ThumbnailDecision {
        self.decide_slot(ThumbnailSlot::file(side, view, index), entry, cells, generation, priority)
    }

    /// Decide what the preview pane should paint, ranked above the grid backlog.
    pub(crate) fn decide_preview(&mut self, entry: &Entry, cells: (u16, u16), generation: u64) -> ThumbnailDecision {
        self.decide_slot(ThumbnailSlot::Preview, entry, cells, generation, ThumbnailPriority::Window)
    }

    /// Drop the preview owner, cancelling a pending decode.
    pub(crate) fn clear_preview_slot(&mut self) {
        self.owners.remove(&ThumbnailSlot::Preview);
    }

    fn decide_slot(
        &mut self,
        slot_id: ThumbnailSlot,
        entry: &Entry,
        cells: (u16, u16),
        generation: u64,
        priority: ThumbnailPriority,
    ) -> ThumbnailDecision {
        let slot = slot_id;
        let Some(kind) = shape_eligible(entry, self.policy()) else {
            self.owners.remove(&slot);
            return ThumbnailDecision::Icon;
        };
        let box_pixels = ThumbnailBox::from_cells(cells.0, cells.1, self.cell.0, self.cell.1);
        if matches!(entry.size, Some(0)) || entry.size.is_some_and(|size| size > self.cap_bytes) {
            self.owners.remove(&slot);
            return ThumbnailDecision::Icon;
        }
        let plan = match entry.size {
            Some(_) => {
                let Some(key) = ThumbnailKey::from_entry(entry, box_pixels, kind) else {
                    self.owners.remove(&slot);
                    return ThumbnailDecision::Icon;
                };
                ThumbnailPlan::Listed(key)
            }
            None => ThumbnailPlan::Shape,
        };

        // Copy the small match fields out first so the enqueue below can borrow
        // the whole state mutably.
        let existing = match self.owners.get(&slot) {
            Some(Owner::Ready(ready)) => ExistingOwner::Ready {
                target: ready.target.clone(),
                key: ready.key.clone(),
                pixels: ready.pixels.clone(),
            },
            Some(Owner::Failed(failed)) => {
                ExistingOwner::Failed { target: failed.target.clone(), sentinel: failed.sentinel.clone() }
            }
            Some(Owner::Pending(pending)) => ExistingOwner::Pending {
                target: pending.target.clone(),
                token: pending.token,
                priority: pending.priority,
            },
            None => ExistingOwner::None,
        };

        if let ExistingOwner::Pending { target, token, priority: previous } = &existing
            && target.matches(&entry.path, kind, box_pixels)
        {
            if let Some(Owner::Pending(pending)) = self.owners.get_mut(&slot) {
                pending.target.generation = generation;
            }
            if *previous != priority {
                if let Some(Owner::Pending(pending)) = self.owners.get_mut(&slot) {
                    pending.priority = priority;
                }
                if *previous == ThumbnailPriority::Backlog && priority == ThumbnailPriority::Window {
                    self.enqueue(*token, slot_id, entry, target.plan.clone(), kind, box_pixels, generation, priority);
                }
            }
            return ThumbnailDecision::Pending { plan: target.plan.clone(), generation, preview: None };
        }

        if let ExistingOwner::Ready { target, key: ready, pixels } = &existing
            && target.matches(&entry.path, kind, box_pixels)
        {
            if let Some(Owner::Ready(owner)) = self.owners.get_mut(&slot) {
                owner.target.generation = generation;
            }
            let served = match &plan {
                ThumbnailPlan::Shape => true,
                ThumbnailPlan::Listed(candidate) => {
                    candidate == ready || target.plan.key().is_some_and(|planned| planned == candidate)
                }
            };
            if served {
                let pixels = pixels.clone().or_else(|| self.cache.lock().ok().and_then(|mut cache| cache.get(ready)));
                if let Some(pixels) = pixels {
                    return ThumbnailDecision::Ready { plan: target.plan.clone(), key: ready.clone(), pixels };
                }
            }
        }

        if let ExistingOwner::Failed { target, sentinel } = &existing
            && target.matches(&entry.path, kind, box_pixels)
            && match &plan {
                ThumbnailPlan::Listed(candidate) => sentinel.as_ref().is_some_and(|failed| failed == candidate),
                ThumbnailPlan::Shape => true,
            }
        {
            if let Some(Owner::Failed(owner)) = self.owners.get_mut(&slot) {
                owner.target.generation = generation;
            }
            return ThumbnailDecision::Icon;
        }

        let preview = self.cached_preview(&plan, entry, kind, box_pixels);
        let (cancel, _) = Cancel::new();
        let token_id = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        self.owners.insert(
            slot,
            Owner::Pending(Pending {
                token: token_id,
                cancel,
                target: Target { plan: plan.clone(), path: entry.path.clone(), kind, box_pixels, generation },
                priority,
            }),
        );
        self.enqueue(token_id, slot_id, entry, plan.clone(), kind, box_pixels, generation, priority);
        ThumbnailDecision::Pending { plan, generation, preview }
    }

    /// Cached pixels this slot can paint before its request settles.
    ///
    /// Only the in-memory tier is read here: a render pass never touches the
    /// disk. A keyed plan reads its exact entry from memory, and a shape plan
    /// uses the hot index. The request is enqueued either way and revalidates,
    /// so a disk hit paints when its worker settles instead of blocking paint.
    fn cached_preview(
        &mut self,
        plan: &ThumbnailPlan,
        entry: &Entry,
        kind: crate::thumbs::ThumbnailKind,
        box_pixels: ThumbnailBox,
    ) -> Option<(ThumbnailKey, Arc<ThumbnailPixels>)> {
        let ThumbnailPlan::Listed(key) = plan else {
            return self.hot_preview(entry, kind, box_pixels);
        };
        let mut cache = self.cache.lock().ok()?;
        if cache.mode() == CacheMode::Off || cache.is_failed(key) {
            return None;
        }
        cache.get(key).map(|pixels| (key.clone(), pixels))
    }

    /// Cached pixels that a shape plan can show until the request revalidates
    /// them.
    fn hot_preview(
        &self,
        entry: &Entry,
        kind: crate::thumbs::ThumbnailKind,
        box_pixels: ThumbnailBox,
    ) -> Option<(ThumbnailKey, Arc<ThumbnailPixels>)> {
        let mut cache = self.cache.lock().ok()?;
        let key = cache.hot(&entry.path, kind, box_pixels)?;
        let pixels = cache.get(&key)?;
        Some((key, pixels))
    }

    #[allow(clippy::too_many_arguments, reason = "one request identity, slot, plan, box, generation, and rank")]
    fn enqueue(
        &mut self,
        token: u64,
        slot: ThumbnailSlot,
        entry: &Entry,
        plan: ThumbnailPlan,
        kind: crate::thumbs::ThumbnailKind,
        box_pixels: ThumbnailBox,
        _generation: u64,
        priority: ThumbnailPriority,
    ) {
        let live = match self.owners.get(&slot) {
            Some(Owner::Pending(pending)) if pending.token == token => pending.live(),
            _ => Live::new(SlotToken::new()),
        };
        let request = ThumbnailRequest {
            token,
            slot,
            path: entry.path.clone(),
            kind,
            plan,
            box_pixels,
            priority,
            delay: Duration::ZERO,
            cap_bytes: self.cap_bytes,
            live,
        };
        if let Some(pool) = self.pool.running() {
            #[cfg(test)]
            {
                self.enqueued = self.enqueued.saturating_add(1);
            }
            pool::enqueue(pool, request);
        }
    }

    /// Insert one ready result into the cache, for a direct test mount.
    #[cfg(test)]
    pub(super) fn cache_for_test(&self, key: ThumbnailKey, pixels: Arc<ThumbnailPixels>) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(key, pixels);
        }
    }

    /// The cached pixels for one key, without decoding or re-planning.
    pub(super) fn cached_pixels(&self, key: &ThumbnailKey) -> Option<Arc<ThumbnailPixels>> {
        let mut cache = self.cache.lock().ok()?;
        cache.get(key)
    }

    /// Drop every cached raster and hot record, keeping the live mode.
    #[cfg(test)]
    pub(super) fn clear_cache_for_test(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            let mode = cache.mode();
            cache.set_mode(CacheMode::Off);
            cache.set_mode(mode);
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(proxy: &AppProxy, ffmpeg: Option<&Path>, cache_root: Option<PathBuf>) -> Self {
        let disk = cache_root.and_then(|root| DiskTier::open(root, DISK_BUDGET).ok());
        Self::with_parts(proxy, true, ThumbnailFit::Fit, 25, CacheMode::Disk, false, false, ffmpeg, disk, None)
    }

    /// A test state whose decode permits the caller already holds.
    #[cfg(test)]
    pub(super) fn for_test_with(proxy: &AppProxy, gate: Arc<Gate>) -> Self {
        Self::with_parts(proxy, true, ThumbnailFit::Fit, 25, CacheMode::Disk, false, false, None, None, Some(gate))
    }

    /// Rebuild the pool around a gate the test can hold, for a runtime.
    #[cfg(test)]
    pub(super) fn replace_test_gate(&mut self, gate: Arc<Gate>) {
        let sink = Arc::clone(&self.sink);
        self.gate = gate;
        self.pool = Pool::Running(pool::new(
            worker_count(),
            &self.cache,
            self.ffmpeg_path.clone(),
            &self.cpu,
            &self.gate,
            &sink,
        ));
    }

    #[cfg(test)]
    pub(super) fn cap_mib(&self) -> u16 {
        self.cap_mib
    }

    #[cfg(test)]
    pub(super) fn cache_mode(&self) -> CacheMode {
        self.cache.lock().map_or(CacheMode::Disk, |cache| cache.mode())
    }
}

impl ShellRuntime {
    /// Keep the thumbnail cell size in step with the icon metrics.
    pub(super) fn sync_thumbnail_cell(&mut self) {
        let cell = self.icon_runtime.metrics().cell();
        self.thumbs.set_cell(cell.width(), cell.height());
    }

    /// Re-read the live thumbnail policy and optionally repaint.
    pub(super) fn refresh_thumbnail_policy(&mut self, app: &App) {
        self.thumbs.set_fit(self.state.thumbnail_fit());
        self.thumbs.set_cache_mode(self.state.thumbnail_cache());
        let icons = self.state.icons();
        let text_only = self.icon_runtime.graphics_support() == crate::icons::runtime::GraphicsSupport::TextOnly;
        self.thumbs.apply_policy(
            self.state.thumbnails(),
            icons.uses_glyphs(),
            text_only,
            self.state.thumbnail_file_cap(),
        );
        self.sync_file_area(app);
        self.remount_preview_thumbnail();
    }

    /// Apply one settled worker result into the matching mounted slot.
    pub(super) fn apply_thumbnail_settle(&mut self, app: &App, result: &ThumbnailResult) {
        let Some(settle) = self.thumbs.settle(result) else {
            return;
        };
        match settle {
            ThumbnailSettle::Ready { side, view, index, key, plan, pixels, generation } => {
                let fit = self.thumbs.fit();
                let pane = self.pane_mut(side);
                // A mounted slot repaints itself; a slot that scrolled away or
                // was reused is served by the cache on the next mount. Neither
                // needs a sync here.
                let _mounted = match view {
                    ViewMode::Grid => pane.grid.mount_thumbnail(index, &key, &plan, &pixels, fit, generation),
                    ViewMode::List => pane.list.mount_thumbnail(index, &key, &plan, &pixels, fit, generation),
                };
            }
            ThumbnailSettle::Failed { side, view, index } => {
                let _ = (view, index);
                self.in_pane(app, side, true, |this| this.sync_file_area(app));
            }
            ThumbnailSettle::Preview { key, pixels, generation } => {
                self.preview_thumbnail_ready(&key, &pixels, generation);
            }
            ThumbnailSettle::PreviewFailed => self.preview_thumbnail_failed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ThumbnailDecision, ThumbnailState};
    use crate::browser::ViewMode;
    use crate::fs::listing::{Entry, EntryAccess, EntryKind};
    use crate::panes::layout::PaneSide;
    use crate::thumbs::ThumbnailSlot;
    use crate::thumbs::pool::{ThumbnailOutcome, ThumbnailPriority, ThumbnailResult};
    use crate::thumbs::{CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels, ThumbnailPlan};
    use opentui::testing::TestApp;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    fn make_entry(name: &str) -> Entry {
        entry_with_size(name, Some(10))
    }

    fn entry_with_size(name: &str, size: Option<u64>) -> Entry {
        Entry {
            path: PathBuf::from(name),
            name: name.into(),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            size,
            modified: None,
            executable: false,
        }
    }

    fn state(app: &opentui::prelude::App) -> ThumbnailState {
        ThumbnailState::for_test(&app.proxy(), None, None)
    }

    fn box_pixels() -> ThumbnailBox {
        ThumbnailBox::from_cells(4, 2, 8, 16)
    }

    fn key(entry: &Entry) -> ThumbnailKey {
        ThumbnailKey::new(entry.path.clone(), None, entry.size.unwrap_or(10), box_pixels(), ThumbnailKind::Image)
    }

    fn pending_token(state: &ThumbnailState, view: ViewMode, index: u32) -> u64 {
        match state.owners.get(&ThumbnailSlot::file(PaneSide::First, view, index)) {
            Some(super::Owner::Pending(pending)) => pending.token,
            _ => 0,
        }
    }

    fn pending_plan(state: &ThumbnailState, view: ViewMode, index: u32) -> Option<ThumbnailPlan> {
        match state.owners.get(&ThumbnailSlot::file(PaneSide::First, view, index)) {
            Some(super::Owner::Pending(pending)) => Some(pending.target.plan.clone()),
            _ => None,
        }
    }

    fn result(
        state: &ThumbnailState,
        token: u64,
        entry: &Entry,
        plan: ThumbnailPlan,
        outcome: ThumbnailOutcome,
    ) -> ThumbnailResult {
        let slot = state.owners.iter().find_map(|(slot, owner)| match owner {
            super::Owner::Pending(pending) if pending.token == token => Some(*slot),
            _ => None,
        });
        let slot = slot.unwrap_or(ThumbnailSlot::file(PaneSide::First, ViewMode::List, 0));
        ThumbnailResult {
            token,
            slot,
            path: entry.path.clone(),
            kind: ThumbnailKind::Image,
            plan,
            box_pixels: box_pixels(),
            outcome,
        }
    }

    fn ready(entry: &Entry) -> ThumbnailOutcome {
        ThumbnailOutcome::Ready {
            key: key(entry),
            pixels: Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels")),
        }
    }

    #[test]
    fn a_shape_entry_pending_reserves_the_wide_box() {
        let app = TestApp::new(20, 5);
        let gate = Arc::new(crate::work::gate::Gate::new(1));
        let _held = gate.acquire();
        let mut state = ThumbnailState::for_test_with(&app.proxy(), gate);
        let entry = entry_with_size("a.png", None);
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { preview: None, .. }
        ));
        assert_eq!(state.owner_count(), 1);
        assert_eq!(state.pending_count(), 1);
        let Some(super::Owner::Pending(pending)) =
            state.owners.get(&ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 0))
        else {
            panic!("the owner is pending");
        };
        assert_eq!(pending.target.box_pixels, box_pixels());
        assert_eq!(pending.target.plan, ThumbnailPlan::Shape);
    }

    #[test]
    fn a_zero_byte_or_over_cap_listed_file_keeps_the_icon() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        for entry in [entry_with_size("empty.png", Some(0)), entry_with_size("huge.png", Some(26 * 1024 * 1024))] {
            assert!(matches!(
                state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
                ThumbnailDecision::Icon
            ));
            assert_eq!(state.owner_count(), 0);
        }
    }

    #[test]
    fn the_same_target_reuses_the_pending_owner() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { preview: None, .. }
        ));
        assert_eq!(pending_token(&state, ViewMode::Grid, 0), token);
        assert_eq!(state.pending_count(), 1);
        assert_eq!(state.enqueued, 1, "the same target never enqueues twice");
    }

    #[test]
    fn a_late_result_from_a_replaced_token_is_dropped() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let first = entry_with_size("a.png", None);
        let second = entry_with_size("b.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &first, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &second, (4, 2), 1, ThumbnailPriority::Window);
        let late = result(&state, token, &first, ThumbnailPlan::Shape, ready(&first));
        assert!(state.settle(&late).is_none(), "the replaced token cannot paint");
    }

    #[test]
    fn a_result_for_the_same_index_but_a_different_path_is_dropped() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let other = entry_with_size("b.png", None);
        let result = result(&state, token, &other, ThumbnailPlan::Shape, ready(&other));
        assert!(state.settle(&result).is_none());
    }

    #[test]
    fn a_result_for_a_different_box_is_dropped() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let mut result = result(&state, token, &entry, ThumbnailPlan::Shape, ready(&entry));
        result.box_pixels = ThumbnailBox::from_cells(5, 2, 8, 16);
        assert!(state.settle(&result).is_none(), "a different box is stale");
    }

    #[test]
    fn a_listed_candidate_does_not_replace_a_shape_pending_owner() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let shape = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &shape, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let listed = entry_with_size("a.png", Some(10));
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &listed, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { plan: ThumbnailPlan::Shape, .. }
        ));
        assert_eq!(pending_token(&state, ViewMode::Grid, 0), token);
        assert_eq!(state.pending_count(), 1);
        assert_eq!(state.enqueued, 1, "the shape request stays authoritative");
    }

    #[test]
    fn a_ready_owner_serves_a_shape_candidate_without_enqueueing() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Shape, ready(&entry));
        let ThumbnailOutcome::Ready { key: settled_key, pixels } = &settled.outcome else {
            panic!("the result is ready");
        };
        state.cache_for_test(settled_key.clone(), Arc::clone(pixels));
        assert!(matches!(state.settle(&settled), Some(super::ThumbnailSettle::Ready { .. })));
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Ready { .. }
        ));
        assert_eq!(state.enqueued, 1, "a stat landing mid-flight does not re-plan");
    }

    #[test]
    fn a_changed_listed_key_on_a_ready_owner_replans() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Listed(key(&entry)), ready(&entry));
        assert!(state.settle(&settled).is_some());

        let mut changed = entry.clone();
        changed.size = Some(11);
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &changed, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { .. }
        ));
        assert_eq!(state.enqueued, 2);
    }

    #[test]
    fn a_stale_listing_serves_the_fresher_ready_key() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let planned = ThumbnailPlan::Listed(key(&entry));
        let mut changed = entry.clone();
        changed.size = Some(11);
        let fresh = key(&changed);
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [4, 5, 6, 255].repeat(4)).expect("valid pixels"));
        state.cache_for_test(fresh.clone(), Arc::clone(&pixels));
        let settled = result(&state, token, &entry, planned.clone(), ThumbnailOutcome::Ready { key: fresh, pixels });
        assert!(state.settle(&settled).is_some());

        assert!(
            matches!(
                state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
                ThumbnailDecision::Ready { .. }
            ),
            "the old listing still serves the fresher key instead of re-enqueueing"
        );
    }

    #[test]
    fn a_shape_settle_with_the_worker_key_mounts() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Shape, ready(&entry));
        let Some(super::ThumbnailSettle::Ready { plan, .. }) = state.settle(&settled) else {
            panic!("the shape result mounts");
        };
        assert_eq!(plan, ThumbnailPlan::Shape);
        assert_eq!(state.ready_count(), 1);
    }

    #[test]
    fn an_over_cap_failure_keeps_its_sentinel() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let mut listed = entry.clone();
        listed.size = Some(10);
        let sentinel = key(&listed);
        let failed = result(
            &state,
            token,
            &entry,
            ThumbnailPlan::Shape,
            ThumbnailOutcome::Failed { sentinel: Some(sentinel.clone()) },
        );
        assert!(state.settle(&failed).is_some());
        // A shape candidate has no key to compare, so the mounted sentinel
        // keeps the icon too.
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Icon
        ));
        // The listed candidate whose key matches the sentinel keeps the icon.
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &listed, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Icon
        ));
        let mut changed = listed;
        changed.size = Some(11);
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &changed, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { .. }
        ));
    }

    #[test]
    fn a_stat_failure_without_a_sentinel_blocks_only_the_mounted_owner() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let failed = result(&state, token, &entry, ThumbnailPlan::Shape, ThumbnailOutcome::Failed { sentinel: None });
        assert!(state.settle(&failed).is_some());
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Icon
        ));
        state.clear_slots();
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { .. }
        ));
    }

    #[test]
    fn a_matching_ready_result_lands_and_a_keyed_failure_repaints() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let planned = ThumbnailPlan::Listed(key(&entry));
        let settled = result(&state, token, &entry, planned.clone(), ready(&entry));
        let ThumbnailOutcome::Ready { key: settled_key, pixels } = &settled.outcome else {
            panic!("the result is ready");
        };
        state.cache_for_test(settled_key.clone(), Arc::clone(pixels));
        assert!(matches!(state.settle(&settled), Some(super::ThumbnailSettle::Ready { .. })));
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Ready { .. }
        ));
        assert_eq!(state.cap_mib(), 25);

        let _ = state.decide(PaneSide::First, ViewMode::Grid, 1, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 1);
        let failed = result(&state, token, &entry, planned, ThumbnailOutcome::Failed { sentinel: Some(key(&entry)) });
        assert!(matches!(state.settle(&failed), Some(super::ThumbnailSettle::Failed { .. })));
    }

    #[test]
    fn clearing_owners_makes_an_old_settle_stale() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::List, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::List, 0);
        state.clear_slots();
        let late = result(&state, token, &entry, ThumbnailPlan::Shape, ready(&entry));
        assert!(state.settle(&late).is_none());
        assert_eq!(state.owner_count(), 0);
    }

    #[test]
    fn clear_cache_drops_owners_and_queued_jobs_and_empties_the_cache() {
        let app = TestApp::new(20, 5);
        let gate = Arc::new(crate::work::gate::Gate::new(1));
        let held = gate.acquire();
        let mut state = ThumbnailState::for_test_with(&app.proxy(), gate);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(state.owner_count(), 1);
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        state.cache_for_test(key(&entry), pixels);

        let report = state.clear_cache().expect("the clear runs");

        assert_eq!(report.entries, 0, "this test opens no disk tier");
        assert_eq!(state.owner_count(), 0, "every owner is dropped");
        drop(held);
        assert!(state.cache.lock().is_ok_and(|cache| cache.is_empty() && cache.hot_len() == 0));
    }

    #[test]
    fn shutdown_stops_the_pool_and_refuses_new_work() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(state.enqueued(), 1);

        state.shutdown();

        assert!(matches!(&state.pool, super::Pool::Stopped), "the pool phase is stopped");
        state.clear_slots();
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 1, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(state.enqueued(), 1, "a stopped pool refuses the request");
    }

    #[test]
    fn a_cancelled_request_settles_nothing_and_leaves_the_cache_empty() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::List, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::List, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Shape, ready(&entry));
        if let Some(super::Owner::Pending(pending)) =
            state.owners.get(&ThumbnailSlot::file(PaneSide::First, ViewMode::List, 0))
        {
            pending.cancel.cancel();
        }
        assert!(state.settle(&settled).is_none());
        assert!(state.cache.lock().is_ok_and(|cache| cache.is_empty()));
    }

    #[test]
    fn a_backlog_downgrade_enqueues_nothing_but_an_upgrade_does() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(state.enqueued, 1);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Backlog);
        assert_eq!(state.enqueued, 1, "a downgrade only rewrites the rank");
        assert_eq!(pending_token(&state, ViewMode::Grid, 0), token);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(state.enqueued, 2, "an upgrade re-enqueues the same token");
    }

    #[test]
    fn a_generation_change_reuses_a_ready_owner_without_enqueueing() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Listed(key(&entry)), ready(&entry));
        let ThumbnailOutcome::Ready { key: settled_key, pixels } = &settled.outcome else {
            panic!("the result is ready");
        };
        state.cache_for_test(settled_key.clone(), Arc::clone(pixels));
        assert!(state.settle(&settled).is_some());

        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 2, ThumbnailPriority::Window),
            ThumbnailDecision::Ready { .. }
        ));
        assert_eq!(state.enqueued, 1, "a scrim or theme generation does not re-plan");
    }

    #[test]
    fn a_generation_change_keeps_a_pending_owner_and_mounts_on_the_new_generation() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 2, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { .. }
        ));
        assert_eq!(pending_token(&state, ViewMode::Grid, 0), token);
        assert_eq!(state.enqueued, 1, "the request stays live across the generation");

        let settled = result(&state, token, &entry, ThumbnailPlan::Shape, ready(&entry));
        let Some(super::ThumbnailSettle::Ready { generation, .. }) = state.settle(&settled) else {
            panic!("the live request settles");
        };
        assert_eq!(generation, 2, "the settle mounts on the current generation");
    }

    #[test]
    fn a_hot_revisit_previews_in_the_first_pending_decision() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let cached = key(&entry);
        state.cache_for_test(
            cached.clone(),
            Arc::new(ThumbnailPixels::from_rgba(2, 2, [7, 8, 9, 255].repeat(4)).expect("valid pixels")),
        );
        let ThumbnailDecision::Pending { preview: Some((key, _)), .. } =
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window)
        else {
            panic!("the cached key previews");
        };
        assert_eq!(key, cached);
    }

    #[test]
    fn a_listed_memory_hit_previews_in_the_first_pending_decision() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let cached = key(&entry);
        state.cache_for_test(
            cached.clone(),
            Arc::new(ThumbnailPixels::from_rgba(2, 2, [7, 8, 9, 255].repeat(4)).expect("valid pixels")),
        );
        let ThumbnailDecision::Pending { plan: ThumbnailPlan::Listed(_), preview: Some((key, _)), .. } =
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window)
        else {
            panic!("the listed key previews from memory");
        };
        assert_eq!(key, cached);
        assert_eq!(state.pending_count(), 1, "the preview still revalidates through the pool");
    }

    #[test]
    fn a_memory_cache_never_previews_from_the_disk_tier() {
        let root = std::env::temp_dir().join(format!("tfm-thumb-memory-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cache_root = root.join("cache");
        let app = TestApp::new(20, 5);
        let mut state = ThumbnailState::for_test(&app.proxy(), None, Some(cache_root));
        let entry = make_entry("a.png");
        let disk_key = key(&entry);
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [7, 8, 9, 255].repeat(4)).expect("valid pixels"));
        state
            .cache
            .lock()
            .expect("the cache locks")
            .disk()
            .expect("the tier exists")
            .write(&disk_key, &pixels)
            .expect("the disk entry writes");
        state.set_cache_mode(CacheMode::Memory);

        let decision = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);

        assert!(
            matches!(decision, ThumbnailDecision::Pending { preview: None, .. }),
            "Memory mode never reads the disk tier"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn cache_entries(path: &std::path::Path) -> usize {
        std::fs::read_dir(path).map_or(0, |entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "tfn"))
                .count()
        })
    }

    fn wait_cache_entry(path: &std::path::Path) -> usize {
        for _ in 0..200 {
            let count = cache_entries(path);
            if count == 1 {
                return count;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        cache_entries(path)
    }

    #[test]
    fn a_restart_serves_the_disk_cache() {
        use crate::thumbs::cache::DiskTier;
        use crate::thumbs::decode;
        use std::cell::RefCell;
        use std::fs::FileTimes;
        use std::rc::Rc;

        fn attach(app: &TestApp, state: &Rc<RefCell<ThumbnailState>>) {
            let handler = Rc::clone(state);
            app.on_message(move |_, event| {
                if let super::RuntimeEvent::ThumbnailSettled(result) = event
                    && let Ok(mut state) = handler.try_borrow_mut()
                {
                    let _ = state.settle(result);
                }
            });
        }

        fn wait_ready(app: &TestApp, state: &Rc<RefCell<ThumbnailState>>) -> bool {
            for _ in 0..500 {
                app.advance(Duration::from_millis(5));
                if state.borrow().ready_count() == 1 {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            false
        }

        let root = std::env::temp_dir().join(format!("tfm-thumb-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the source directory");
        let path = root.join("a.png");
        std::fs::write(&path, super::super::tests::thumbnail_png()).expect("the fixture writes");
        let metadata = std::fs::metadata(&path).expect("the fixture stats");
        let modified = metadata.modified().expect("the fixture has a time");
        let entry = Entry {
            path: path.clone(),
            name: "a.png".into(),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            size: Some(metadata.len()),
            modified: Some(modified),
            executable: false,
        };
        let cache_root = root.join("cache");
        let box_pixels = ThumbnailBox::from_cells(4, 2, 8, 16);

        let app1 = TestApp::new(120, 24);
        let first = Rc::new(RefCell::new(ThumbnailState::for_test(&app1.proxy(), None, Some(cache_root.clone()))));
        attach(&app1, &first);
        let _ =
            first.borrow_mut().decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert!(wait_ready(&app1, &first), "the first run generates and writes the disk entry");
        let written = wait_cache_entry(&cache_root);
        assert_eq!(written, 1, "one disk entry exists before the restart");

        // Keep the size and time, but replace the pixels with something no
        // decoder accepts. A ready second run therefore proves the disk hit.
        let garbage = vec![0u8; usize::try_from(metadata.len()).expect("the fixture fits")];
        std::fs::write(&path, &garbage).expect("the corrupt fixture writes");
        let file = std::fs::OpenOptions::new().write(true).open(&path).expect("the fixture opens");
        file.set_times(FileTimes::new().set_modified(modified)).expect("the fixture time restores");
        assert!(decode::decode(&garbage, box_pixels).is_err(), "the corrupt fixture no longer decodes");
        assert!(DiskTier::open(cache_root.clone(), 1024 * 1024).is_ok());

        let first_key = ThumbnailKey::from_entry(&entry, box_pixels, ThumbnailKind::Image).expect("the first key");
        let on_disk: Vec<String> = std::fs::read_dir(&cache_root)
            .expect("the cache lists")
            .flatten()
            .map(|item| item.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(on_disk, vec![DiskTier::file_name(&first_key)], "the disk entry keeps the first final key");
        let restored = std::fs::metadata(&path).and_then(|metadata| metadata.modified()).expect("the time reads");
        let restored_key = ThumbnailKey::new(
            path.clone(),
            crate::thumbs::modified_from(Some(restored)),
            metadata.len(),
            box_pixels,
            ThumbnailKind::Image,
        );
        assert_eq!(
            DiskTier::file_name(&restored_key),
            DiskTier::file_name(&first_key),
            "the restored time keys the same entry"
        );

        let app2 = TestApp::new(120, 24);
        let second = Rc::new(RefCell::new(ThumbnailState::for_test(&app2.proxy(), None, Some(cache_root))));
        attach(&app2, &second);
        let decision = second.borrow_mut().decide(
            PaneSide::First,
            ViewMode::Grid,
            0,
            &entry,
            (4, 2),
            1,
            ThumbnailPriority::Window,
        );
        assert!(
            matches!(decision, ThumbnailDecision::Pending { preview: None, .. }),
            "the disk tier is never read in a render pass"
        );
        assert!(wait_ready(&app2, &second), "a restart must reuse the disk entry");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_inactive_policy_clears_pending_owners() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(state.pending_count(), 1);

        state.apply_policy(true, true, false, 25);
        assert_eq!(state.owner_count(), 0, "forced glyph mode drops the queue");
        assert!(!state.active());
        state.apply_policy(true, false, false, 25);
        assert!(state.active());
    }

    #[test]
    fn raising_the_file_cap_retries_a_sentinel_failure() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let sentinel = key(&entry);
        let failed = result(
            &state,
            token,
            &entry,
            ThumbnailPlan::Listed(sentinel.clone()),
            ThumbnailOutcome::Failed { sentinel: Some(sentinel.clone()) },
        );
        assert!(state.settle(&failed).is_some());
        state.cache.lock().expect("the cache locks").mark_failed(sentinel.clone());
        assert!(state.cache.lock().expect("the cache locks").is_failed(&sentinel));
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Icon
        ));

        state.apply_policy(true, false, false, 50);

        assert!(
            !state.cache.lock().expect("the cache locks").is_failed(&sentinel),
            "the changed cap clears the sentinel"
        );
        assert!(
            matches!(
                state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
                ThumbnailDecision::Pending { .. }
            ),
            "a higher cap retries the file the old cap rejected"
        );
    }

    #[test]
    fn off_mode_holds_no_pixels_so_the_next_decide_re_requests() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        state.set_cache_mode(CacheMode::Off);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Listed(key(&entry)), ready(&entry));
        assert!(matches!(state.settle(&settled), Some(super::ThumbnailSettle::Ready { .. })));
        let slot = ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 0);
        assert!(
            matches!(state.owners.get(&slot), Some(super::Owner::Ready(ready)) if ready.pixels.is_none()),
            "a cache that is off keeps no pixels in the owner"
        );

        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { .. }
        ));
        assert_eq!(state.pending_count(), 1, "without held pixels the slot asks again");
    }

    #[test]
    fn pruning_drops_owners_outside_the_mounted_window() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        for index in [0_u32, 5, 9] {
            let _ = state.decide(PaneSide::First, ViewMode::Grid, index, &entry, (4, 2), 1, ThumbnailPriority::Window);
        }
        let _ = state.decide(PaneSide::First, ViewMode::List, 5, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let _ = state.decide(PaneSide::Second, ViewMode::Grid, 5, &entry, (4, 2), 1, ThumbnailPriority::Window);

        state.prune(PaneSide::First, ViewMode::Grid, &[5]);

        assert!(!state.owners.contains_key(&ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 0)));
        assert!(state.owners.contains_key(&ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 5)));
        assert!(!state.owners.contains_key(&ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 9)));
        assert!(
            state.owners.contains_key(&ThumbnailSlot::file(PaneSide::First, ViewMode::List, 5)),
            "another view keeps its owner"
        );
        assert!(
            state.owners.contains_key(&ThumbnailSlot::file(PaneSide::Second, ViewMode::Grid, 5)),
            "another pane keeps its owner"
        );
    }

    #[test]
    fn turning_the_cache_off_drops_pixels_already_held_by_owners() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let settled = result(&state, token, &entry, ThumbnailPlan::Listed(key(&entry)), ready(&entry));
        assert!(state.settle(&settled).is_some());
        let slot = ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 0);
        assert!(
            matches!(state.owners.get(&slot), Some(super::Owner::Ready(ready)) if ready.pixels.is_some()),
            "a keeping cache lets the owner reuse its pixels"
        );

        state.set_cache_mode(CacheMode::Off);
        assert!(
            matches!(state.owners.get(&slot), Some(super::Owner::Ready(ready)) if ready.pixels.is_none()),
            "turning the cache off drops the owner's copy too"
        );
    }

    #[test]
    fn a_failed_key_keeps_the_icon_until_the_key_changes() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = pending_token(&state, ViewMode::Grid, 0);
        let failed = result(
            &state,
            token,
            &entry,
            ThumbnailPlan::Listed(key(&entry)),
            ThumbnailOutcome::Failed { sentinel: Some(key(&entry)) },
        );
        assert!(state.settle(&failed).is_some());
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Icon
        ));

        let mut changed = entry.clone();
        changed.size = Some(11);
        assert!(matches!(
            state.decide(PaneSide::First, ViewMode::Grid, 0, &changed, (4, 2), 1, ThumbnailPriority::Window),
            ThumbnailDecision::Pending { .. }
        ));
    }

    #[test]
    fn a_shape_pending_owner_keeps_its_plan_in_the_decision() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = entry_with_size("a.png", None);
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        assert_eq!(pending_plan(&state, ViewMode::Grid, 0), Some(ThumbnailPlan::Shape));
    }

    #[test]
    fn the_same_slot_index_in_two_panes_stays_distinct() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let _ = state.decide(PaneSide::Second, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);

        let first = ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 0);
        let second = ThumbnailSlot::file(PaneSide::Second, ViewMode::Grid, 0);
        assert!(state.owners.contains_key(&first));
        assert!(state.owners.contains_key(&second), "index zero in the second pane is its own slot");

        state.clear_pane(PaneSide::First);
        assert!(!state.owners.contains_key(&first));
        assert!(state.owners.contains_key(&second), "clearing one pane leaves the other");
    }

    #[test]
    fn moving_a_pane_rekeys_its_ready_owners_and_drops_the_target() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        // Settle the second pane's slot to a ready owner.
        let _ = state.decide(PaneSide::Second, ViewMode::Grid, 1, &entry, (4, 2), 1, ThumbnailPriority::Window);
        let token = state
            .owners
            .iter()
            .find_map(|(slot, owner)| match (slot, owner) {
                (ThumbnailSlot::File { side: PaneSide::Second, .. }, super::Owner::Pending(pending)) => {
                    Some(pending.token)
                }
                _ => None,
            })
            .expect("the second slot is pending");
        let settled = result(&state, token, &entry, ThumbnailPlan::Listed(key(&entry)), ready(&entry));
        assert!(state.settle(&settled).is_some());
        // A pending owner on the target side must be dropped, not rekeyed: its
        // in-flight result still names the old slot.
        let _ = state.decide(PaneSide::First, ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Window);

        state.move_pane(PaneSide::Second, PaneSide::First);

        assert!(
            matches!(
                state.owners.get(&ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 1)),
                Some(super::Owner::Ready(_))
            ),
            "the moved pane's ready owner is rekeyed onto the surviving side"
        );
        assert!(
            !state.owners.contains_key(&ThumbnailSlot::file(PaneSide::First, ViewMode::Grid, 0)),
            "the hidden pane's pending owner is dropped"
        );
        assert!(
            !state
                .owners
                .keys()
                .any(|slot| matches!(slot, ThumbnailSlot::File { side, .. } if *side == PaneSide::Second)),
            "no owner stays keyed to the hidden side"
        );
    }
}
