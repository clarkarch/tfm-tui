//! The runtime thumbnail owner table, planner, and settle path.
//!
//! ## States
//!
//! One owner per `(ViewMode, index)` slot:
//!
//! - `Absent` (no map entry) shows the ordinary icon.
//! - `Pending` owns one token, planned key, request identity, and generation.
//! - `Ready` owns the final key whose pixels are cached.
//! - `Failed` owns the final failure key and keeps the icon.
//!
//! ## Events
//!
//! - A plan for a different key or generation replaces the owner and starts a
//!   new token.
//! - A plan for the same key reuses `Pending`, serves `Ready` from the cache,
//!   or keeps the icon for `Failed`.
//! - `ThumbnailSettled` paints only when the token, path, box, and planned key
//!   still match the owner.
//! - Navigation and listing replacement clear every owner.
//! - Turning thumbnails off clears owners and queued work but keeps the cache.
//! - Shutdown stops the queue and joins the workers.
//!
//! ## Invariants
//!
//! - One owner exists per slot at most.
//! - A result from an older pixel box, generation, path, or token is dropped.
//! - A pending slot keeps its wide reservation, so no icon flashes before the
//!   photo.
//! - The cache and the pool are the only shared state, each behind a mutex
//!   held for one short lookup or insert.

use super::{RuntimeEvent, ShellRuntime};
use crate::browser::ViewMode;
use crate::config::ThumbnailFit;
use crate::fs::listing::Entry;
use crate::thumbs::cache::{DISK_BUDGET, DiskTier, ThumbnailCache};
use crate::thumbs::pool::{self, ThumbJob, ThumbnailOutcome, ThumbnailPriority, ThumbnailRequest, ThumbnailResult};
use crate::thumbs::{
    COOL_OFF, CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailPixels, ThumbnailPolicy, ThumbnailSlot,
    cool_off_remaining, eligible,
};
use crate::work::WorkPool;
use crate::work::cpu::CpuPool;
use crate::work::gate::Gate;
use opentui::native::ImageFit;
use opentui::prelude::{App, AppProxy};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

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

#[derive(Clone, Debug)]
enum Owner {
    Pending {
        token: u64,
        key: ThumbnailKey,
        path: PathBuf,
        box_pixels: ThumbnailBox,
        generation: u64,
        priority: ThumbnailPriority,
    },
    Ready {
        planned: ThumbnailKey,
        key: ThumbnailKey,
        pixels: Option<Arc<ThumbnailPixels>>,
    },
    Failed {
        planned: ThumbnailKey,
    },
}

/// What one present pass should paint.
pub(crate) enum ThumbnailDecision {
    /// Mount these cached pixels.
    Ready {
        /// The key the mounted descriptor stores.
        key: ThumbnailKey,
        /// The pixels.
        pixels: Arc<ThumbnailPixels>,
    },
    /// Reserve the wide slot and wait.
    Pending {
        /// The key the mounted descriptor stores.
        key: ThumbnailKey,
        /// The generation the request was keyed under.
        generation: u64,
    },
    /// Paint the ordinary icon.
    Icon,
}

/// What one accepted settle tells the adapter to do.
pub(super) enum ThumbnailSettle {
    /// Mount into the matching slot.
    Ready {
        /// The view that owns the slot.
        view: ViewMode,
        /// The slot index.
        index: u32,
        /// The final cache key.
        key: ThumbnailKey,
        /// The key the reservation stored.
        planned_key: ThumbnailKey,
        /// The pixels.
        pixels: Arc<ThumbnailPixels>,
        /// The generation.
        generation: u64,
    },
    /// Repaint the icon in the matching slot.
    Failed {
        /// The view that owns the slot.
        view: ViewMode,
        /// The slot index.
        index: u32,
    },
}

/// The live thumbnail owners and shared decode machinery.
#[allow(clippy::struct_excessive_bools, reason = "each bool is one independent live policy flag")]
pub(crate) struct ThumbnailState {
    owners: BTreeMap<(ViewMode, u32), Owner>,
    next_token: u64,
    enabled: bool,
    forced_glyphs: bool,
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
    pool: Arc<WorkPool<ThumbJob>>,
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
        forced_glyphs: bool,
        text_only: bool,
    ) -> Self {
        let disk = cache_directory().and_then(|root| DiskTier::open(root, DISK_BUDGET).ok());
        Self::with_parts(
            proxy,
            enabled,
            fit,
            cap_mib,
            cache_mode,
            forced_glyphs,
            text_only,
            crate::thumbs::video::find_ffmpeg(),
            disk,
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
        forced_glyphs: bool,
        text_only: bool,
        ffmpeg: Option<PathBuf>,
        disk: Option<DiskTier>,
    ) -> Self {
        let mut cache = ThumbnailCache::new(MEMORY_BYTES, MEMORY_ENTRIES, disk);
        cache.set_mode(cache_mode);
        let cache = Arc::new(Mutex::new(cache));
        let sink_proxy = proxy.clone();
        let sink: pool::ThumbnailSink = Arc::new(move |result: ThumbnailResult| {
            let _ = sink_proxy.send(RuntimeEvent::ThumbnailSettled(result));
        });
        let has_ffmpeg = ffmpeg.is_some();
        let cpu_threads = cpu_count();
        let cpu = Arc::new(CpuPool::new(cpu_threads));
        let gate = Arc::new(Gate::new(cpu_threads));
        let pool = pool::new(worker_count(), &cache, ffmpeg, &cpu, &gate, &sink);
        Self {
            owners: BTreeMap::new(),
            next_token: 1,
            enabled,
            forced_glyphs,
            text_only,
            fit,
            cache_mode,
            cap_mib,
            cap_bytes: u64::from(cap_mib).saturating_mul(1024 * 1024),
            ffmpeg: has_ffmpeg,
            active: enabled && !forced_glyphs && !text_only,
            cell: (8, 16),
            cache,
            cpu,
            gate,
            pool,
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

    /// The one cell size used to turn cell slots into pixel boxes.
    pub(crate) fn set_cell(&mut self, width: u32, height: u32) {
        self.cell = (width.max(1), height.max(1));
    }

    /// Replace the live policy. Turning thumbnails off clears the owners.
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent policy flags")]
    pub(super) fn apply_policy(&mut self, enabled: bool, forced_glyphs: bool, text_only: bool, cap_mib: u16) {
        self.forced_glyphs = forced_glyphs;
        self.text_only = text_only;
        self.cap_mib = cap_mib;
        self.cap_bytes = u64::from(cap_mib).saturating_mul(1024 * 1024);
        let active = enabled && !forced_glyphs && !text_only;
        if self.active && !active {
            self.clear_slots();
            self.pool.clear();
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
        if let Ok(mut cache) = self.cache.lock() {
            cache.set_mode(mode);
        }
    }

    /// Drop every owner. In-flight results become stale.
    pub(super) fn clear_slots(&mut self) {
        self.owners.clear();
    }

    /// Stop the workers and join them.
    pub(super) fn shutdown(&mut self) {
        if let Some(pool) = Arc::get_mut(&mut self.pool) {
            pool.shutdown();
        }
    }

    fn policy(&self) -> ThumbnailPolicy {
        ThumbnailPolicy {
            enabled: self.enabled,
            forced_glyphs: self.forced_glyphs,
            text_only: self.text_only,
            ffmpeg: self.ffmpeg,
            file_cap_bytes: self.cap_bytes,
        }
    }

    /// Decide what one slot should paint, enqueueing work when needed.
    #[allow(clippy::too_many_arguments, reason = "one slot identity plus its entry, box, generation, and rank")]
    pub(crate) fn decide(
        &mut self,
        view: ViewMode,
        index: u32,
        entry: &Entry,
        cells: (u16, u16),
        generation: u64,
        priority: ThumbnailPriority,
        now: SystemTime,
    ) -> ThumbnailDecision {
        let slot = (view, index);
        let slot_id = ThumbnailSlot { view, index };
        let Some(kind) = eligible(entry, self.policy()) else {
            self.owners.remove(&slot);
            return ThumbnailDecision::Icon;
        };
        let box_pixels = ThumbnailBox::from_cells(cells.0, cells.1, self.cell.0, self.cell.1);
        let Some(key) = ThumbnailKey::from_entry(entry, box_pixels, kind) else {
            self.owners.remove(&slot);
            return ThumbnailDecision::Icon;
        };

        match self.owners.get(&slot).cloned() {
            Some(Owner::Ready { planned, key: ready, pixels }) if planned == key => {
                if let Some(pixels) = pixels {
                    return ThumbnailDecision::Ready { key: ready, pixels };
                }
                if let Some(pixels) = self.cache.lock().ok().and_then(|mut cache| cache.get(&ready)) {
                    return ThumbnailDecision::Ready { key: ready, pixels };
                }
            }
            Some(Owner::Failed { planned: failed }) if failed == key => return ThumbnailDecision::Icon,
            Some(Owner::Pending {
                key: pending, token, generation: pending_generation, priority: previous, ..
            }) if pending == key && pending_generation == generation => {
                if previous != priority {
                    self.enqueue(token, slot_id, entry, key.clone(), box_pixels, generation, priority, now);
                }
                return ThumbnailDecision::Pending { key, generation };
            }
            _ => {}
        }

        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        let path = entry.path.clone();
        self.enqueue(token, slot_id, entry, key.clone(), box_pixels, generation, priority, now);
        self.owners.insert(slot, Owner::Pending { token, key: key.clone(), path, box_pixels, generation, priority });
        ThumbnailDecision::Pending { key, generation }
    }

    #[allow(clippy::too_many_arguments, reason = "one request identity, slot, key, box, generation, and rank")]
    fn enqueue(
        &mut self,
        token: u64,
        slot: ThumbnailSlot,
        entry: &Entry,
        key: ThumbnailKey,
        box_pixels: ThumbnailBox,
        _generation: u64,
        priority: ThumbnailPriority,
        now: SystemTime,
    ) {
        let request = ThumbnailRequest {
            token,
            slot,
            path: entry.path.clone(),
            kind: key.kind(),
            planned_key: key,
            box_pixels,
            priority,
            delay: cool_off_remaining(entry.modified, now, COOL_OFF),
            cap_bytes: self.cap_bytes,
        };
        pool::enqueue(&self.pool, request);
    }

    /// Accept one worker result while its owner still matches.
    pub(super) fn settle(&mut self, result: &ThumbnailResult) -> Option<ThumbnailSettle> {
        let slot = (result.slot.view, result.slot.index);
        let Some(Owner::Pending { token, key, path, box_pixels, generation, .. }) = self.owners.get(&slot) else {
            return None;
        };
        if *token != result.token
            || *key != result.planned_key
            || *path != result.path
            || *box_pixels != result.box_pixels
        {
            return None;
        }
        let (view, index) = slot;
        let generation = *generation;
        match &result.outcome {
            ThumbnailOutcome::Ready { key: final_key, pixels } => {
                let held = (self.cache_mode == CacheMode::Off).then(|| Arc::clone(pixels));
                self.owners.insert(
                    slot,
                    Owner::Ready { planned: result.planned_key.clone(), key: final_key.clone(), pixels: held },
                );
                Some(ThumbnailSettle::Ready {
                    view,
                    index,
                    key: final_key.clone(),
                    planned_key: result.planned_key.clone(),
                    pixels: Arc::clone(pixels),
                    generation,
                })
            }
            ThumbnailOutcome::Failed { .. } => {
                self.owners.insert(slot, Owner::Failed { planned: result.planned_key.clone() });
                Some(ThumbnailSettle::Failed { view, index })
            }
        }
    }

    /// Insert one ready result into the cache, for a direct test mount.
    #[cfg(test)]
    pub(super) fn cache_for_test(&self, key: ThumbnailKey, pixels: Arc<ThumbnailPixels>) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(key, pixels);
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(proxy: &AppProxy, ffmpeg: Option<PathBuf>, cache_root: Option<PathBuf>) -> Self {
        let disk = cache_root.and_then(|root| DiskTier::open(root, DISK_BUDGET).ok());
        Self::with_parts(proxy, true, ThumbnailFit::Fit, 25, CacheMode::Disk, false, false, ffmpeg, disk)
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

/// The XDG cache directory for thumbnails, when one is available.
#[must_use]
pub(super) fn cache_directory() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))?;
    Some(base.join("tfm").join("thumbs"))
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
            icons.forced_glyphs(),
            text_only,
            self.state.thumbnail_file_cap(),
        );
        self.sync_file_area(app);
    }

    /// Apply one settled worker result into the matching mounted slot.
    pub(super) fn apply_thumbnail_settle(&mut self, app: &App, result: &ThumbnailResult) {
        let Some(settle) = self.thumbs.settle(result) else {
            return;
        };
        match settle {
            ThumbnailSettle::Ready { view, index, key, planned_key, pixels, generation } => {
                let fit = self.thumbs.fit();
                let mounted = match view {
                    ViewMode::Grid => self.grid.mount_thumbnail(index, &key, &planned_key, &pixels, fit, generation),
                    ViewMode::List => self.list.mount_thumbnail(index, &key, &planned_key, &pixels, fit, generation),
                };
                if !mounted {
                    // The slot scrolled away or was reused; the cache serves the
                    // next mount. No repaint is needed for a pending slot.
                    return;
                }
                let _ = app;
            }
            ThumbnailSettle::Failed { view, index } => {
                let _ = (view, index);
                self.sync_file_area(app);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ThumbnailDecision, ThumbnailState};
    use crate::browser::ViewMode;
    use crate::fs::listing::{Entry, EntryKind};
    use crate::thumbs::pool::{ThumbnailOutcome, ThumbnailPriority, ThumbnailResult};
    use crate::thumbs::{CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels, ThumbnailSlot};
    use opentui::testing::TestApp;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    fn make_entry(name: &str) -> Entry {
        Entry { path: PathBuf::from(name), name: name.into(), kind: EntryKind::File, size: Some(10), modified: None }
    }

    fn state(app: &opentui::prelude::App) -> ThumbnailState {
        ThumbnailState::for_test(&app.proxy(), None, None)
    }

    fn result(state: &mut ThumbnailState, entry: &Entry, token: u64, outcome: ThumbnailOutcome) -> ThumbnailResult {
        let box_pixels = ThumbnailBox::from_cells(4, 2, 8, 16);
        let key = ThumbnailKey::from_entry(entry, box_pixels, ThumbnailKind::Image).expect("the entry keys");
        let slot = match state.owners.iter().find_map(|(slot, owner)| match owner {
            super::Owner::Pending { token: found, .. } if *found == token => Some(*slot),
            _ => None,
        }) {
            Some((view, index)) => ThumbnailSlot { view, index },
            None => ThumbnailSlot { view: ViewMode::List, index: 0 },
        };
        ThumbnailResult { token, slot, path: entry.path.clone(), planned_key: key, box_pixels, outcome }
    }

    #[test]
    fn an_ineligible_entry_keeps_the_icon() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let dir = Entry {
            path: PathBuf::from("dir"),
            name: "dir".into(),
            kind: EntryKind::Directory,
            size: Some(10),
            modified: None,
        };
        assert!(matches!(
            state.decide(ViewMode::Grid, 0, &dir, (4, 2), 1, ThumbnailPriority::Visible(0), SystemTime::now()),
            ThumbnailDecision::Icon
        ));
        assert_eq!(state.owner_count(), 0);
    }

    #[test]
    fn the_same_key_reuses_the_pending_owner() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        assert!(matches!(
            state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now),
            ThumbnailDecision::Pending { .. }
        ));
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        assert!(matches!(
            state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now),
            ThumbnailDecision::Pending { .. }
        ));
        match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token: next, .. }) => assert_eq!(*next, token),
            _ => panic!("the owner stays pending"),
        }
        assert_eq!(state.pending_count(), 1);
    }

    #[test]
    fn a_late_result_from_a_replaced_token_is_dropped() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let first = make_entry("a.png");
        let second = make_entry("b.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::Grid, 0, &first, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let _ = state.decide(ViewMode::Grid, 0, &second, (4, 2), 1, ThumbnailPriority::Visible(0), now);

        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        let key =
            ThumbnailKey::from_entry(&first, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image).expect("key");
        let late = ThumbnailResult {
            token,
            slot: ThumbnailSlot { view: ViewMode::Grid, index: 0 },
            path: first.path.clone(),
            planned_key: key.clone(),
            box_pixels: ThumbnailBox::from_cells(4, 2, 8, 16),
            outcome: ThumbnailOutcome::Ready { key, pixels },
        };
        assert!(state.settle(&late).is_none(), "the replaced token cannot paint");
    }

    #[test]
    fn a_result_for_the_same_index_but_a_different_path_is_dropped() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let other = make_entry("b.png");
        let result = result(
            &mut state,
            &other,
            token,
            ThumbnailOutcome::Failed {
                key: ThumbnailKey::from_entry(&other, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image)
                    .expect("key"),
            },
        );
        assert!(state.settle(&result).is_none());
    }

    #[test]
    fn a_matching_ready_result_lands_and_a_failure_repaints() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        let key =
            ThumbnailKey::from_entry(&entry, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image).expect("key");
        state.cache_for_test(key.clone(), Arc::clone(&pixels));
        let ready = ThumbnailResult {
            token,
            slot: ThumbnailSlot { view: ViewMode::Grid, index: 0 },
            path: entry.path.clone(),
            planned_key: key.clone(),
            box_pixels: ThumbnailBox::from_cells(4, 2, 8, 16),
            outcome: ThumbnailOutcome::Ready { key, pixels },
        };
        assert!(matches!(state.settle(&ready), Some(super::ThumbnailSettle::Ready { .. })));
        assert!(
            matches!(
                state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now),
                ThumbnailDecision::Ready { .. }
            ),
            "a ready key serves its cached pixels"
        );
        assert_eq!(state.cap_mib(), 25);

        let _ = state.decide(ViewMode::Grid, 1, &entry, (4, 2), 1, ThumbnailPriority::Visible(1), now);
        let failed_key =
            ThumbnailKey::from_entry(&entry, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image).expect("key");
        let token = match state.owners.get(&(ViewMode::Grid, 1)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let failed = ThumbnailResult {
            token,
            slot: ThumbnailSlot { view: ViewMode::Grid, index: 1 },
            path: entry.path.clone(),
            planned_key: failed_key.clone(),
            box_pixels: ThumbnailBox::from_cells(4, 2, 8, 16),
            outcome: ThumbnailOutcome::Failed { key: failed_key },
        };
        assert!(matches!(state.settle(&failed), Some(super::ThumbnailSettle::Failed { .. })));
    }

    #[test]
    fn clearing_owners_makes_an_old_settle_stale() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::List, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let token = match state.owners.get(&(ViewMode::List, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        state.clear_slots();
        let result = result(
            &mut state,
            &entry,
            token,
            ThumbnailOutcome::Failed {
                key: ThumbnailKey::from_entry(&entry, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image)
                    .expect("key"),
            },
        );
        assert!(state.settle(&result).is_none());
        assert_eq!(state.owner_count(), 0);
    }

    fn cache_entries(path: &std::path::Path) -> usize {
        std::fs::read_dir(path).map_or(0, |entries| entries.flatten().count())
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
            size: Some(metadata.len()),
            modified: Some(modified),
        };
        let cache_root = root.join("cache");
        let box_pixels = ThumbnailBox::from_cells(4, 2, 8, 16);

        let app1 = TestApp::new(120, 24);
        let first = Rc::new(RefCell::new(ThumbnailState::for_test(&app1.proxy(), None, Some(cache_root.clone()))));
        attach(&app1, &first);
        let _ = first.borrow_mut().decide(
            ViewMode::Grid,
            0,
            &entry,
            (4, 2),
            1,
            ThumbnailPriority::Visible(0),
            SystemTime::now(),
        );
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
        let _ = second.borrow_mut().decide(
            ViewMode::Grid,
            0,
            &entry,
            (4, 2),
            1,
            ThumbnailPriority::Visible(0),
            SystemTime::now(),
        );
        assert!(wait_ready(&app2, &second), "a restart must reuse the disk entry");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stale_listing_serves_the_fresher_ready_key() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let planned = ThumbnailKey::from_entry(&entry, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image)
            .expect("the planned key");
        let mut changed = entry.clone();
        changed.size = Some(11);
        let fresh = ThumbnailKey::from_entry(&changed, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image)
            .expect("the fresh key");
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [4, 5, 6, 255].repeat(4)).expect("valid pixels"));
        state.cache_for_test(fresh.clone(), Arc::clone(&pixels));
        let ready = ThumbnailResult {
            token,
            slot: ThumbnailSlot { view: ViewMode::Grid, index: 0 },
            path: entry.path.clone(),
            planned_key: planned,
            box_pixels: ThumbnailBox::from_cells(4, 2, 8, 16),
            outcome: ThumbnailOutcome::Ready { key: fresh, pixels },
        };
        assert!(matches!(state.settle(&ready), Some(super::ThumbnailSettle::Ready { .. })));

        assert!(
            matches!(
                state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now),
                ThumbnailDecision::Ready { .. }
            ),
            "the old listing still serves the fresher key instead of re-enqueueing"
        );
    }

    #[test]
    fn an_inactive_policy_clears_pending_owners() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let _ = state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), SystemTime::now());
        assert_eq!(state.pending_count(), 1);

        state.apply_policy(true, true, false, 25);
        assert_eq!(state.owner_count(), 0, "forced glyph mode drops the queue");
        assert!(!state.active());
        state.apply_policy(true, false, false, 25);
        assert!(state.active());
    }

    #[test]
    fn off_mode_keeps_the_mounted_result_without_a_new_request() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        state.set_cache_mode(CacheMode::Off);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let key = ThumbnailKey::from_entry(&entry, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image)
            .expect("the key");
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        let ready = ThumbnailResult {
            token,
            slot: ThumbnailSlot { view: ViewMode::Grid, index: 0 },
            path: entry.path.clone(),
            planned_key: key.clone(),
            box_pixels: ThumbnailBox::from_cells(4, 2, 8, 16),
            outcome: ThumbnailOutcome::Ready { key, pixels },
        };
        assert!(matches!(state.settle(&ready), Some(super::ThumbnailSettle::Ready { .. })));

        assert!(matches!(
            state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now),
            ThumbnailDecision::Ready { .. }
        ));
        assert_eq!(state.pending_count(), 0, "off mode serves the slot result without a new job");
    }

    #[test]
    fn a_failed_key_keeps_the_icon_until_the_key_changes() {
        let app = TestApp::new(20, 5);
        let mut state = state(&app);
        let entry = make_entry("a.png");
        let now = SystemTime::now();
        let _ = state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now);
        let key =
            ThumbnailKey::from_entry(&entry, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image).expect("key");
        let token = match state.owners.get(&(ViewMode::Grid, 0)) {
            Some(super::Owner::Pending { token, .. }) => *token,
            _ => 0,
        };
        let failed = ThumbnailResult {
            token,
            slot: ThumbnailSlot { view: ViewMode::Grid, index: 0 },
            path: entry.path.clone(),
            planned_key: key.clone(),
            box_pixels: ThumbnailBox::from_cells(4, 2, 8, 16),
            outcome: ThumbnailOutcome::Failed { key },
        };
        assert!(state.settle(&failed).is_some());
        assert!(matches!(
            state.decide(ViewMode::Grid, 0, &entry, (4, 2), 1, ThumbnailPriority::Visible(0), now),
            ThumbnailDecision::Icon
        ));

        let mut changed = entry.clone();
        changed.size = Some(11);
        assert!(matches!(
            state.decide(ViewMode::Grid, 0, &changed, (4, 2), 1, ThumbnailPriority::Visible(0), now),
            ThumbnailDecision::Pending { .. }
        ));
    }
}
