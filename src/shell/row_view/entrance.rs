//! Entrance and exit spans for the file view family.
//!
//! The spans are entry-index keyed and live beside the mounted-row pool. The
//! listing generation decides what a sync means: a new generation is a new
//! document, so the mounted rows leave while the window enters; the same
//! generation is a streamed page or a resort, so the running span is resynced.
//!
//! ## States
//!
//! A slot is [`SlotState::Vacant`], [`SlotState::Mounted`] for one entry of the
//! current document, or [`SlotState::Leaving`] for one entry of the document
//! being replaced. A leaving slot keeps its widget until the exit span settles,
//! and its pointer target is [`RowTarget::Inert`], so it can never report the
//! entry it used to hold.
//!
//! ## Events
//!
//! - `New document`: the listing generation changed, or the first content of a
//!   document arrives. The mounted rows become the leaving span and the current
//!   window becomes the entering span.
//! - `Streamed page or resort`: the same generation. The entering span is
//!   resynced with the window's entry indices.
//! - `Tick`: one animation frame. The shared ticker in [`super::Rows`] drives
//!   both the scroll glide and this span.
//! - `Freeze`: a live drag gesture holds the old document until release.
//!
//! ## Invariants
//!
//! - A slot is in exactly one state, and `slot_for` never returns a leaving
//!   slot.
//! - The pool bound during a transition is the base bound plus the leaving
//!   count, capped at twice the base bound, and it returns to the base after
//!   settle.
//! - Every tracked list is window- or pool-bounded: the entering ids are the
//!   current window, the leaving ids are mounted rows, and no document-sized
//!   state exists.
//! - A frame paints a mounted slot by its current entry index and a leaving
//!   slot by its old entry index under the current transition stamp.
//! - A row that mounts after the run started joins the next `sync`: it starts
//!   from the current frame when its stagger slot has passed, or at rest when
//!   no span runs.

use super::super::ease;
use super::super::entrance::{Entrance, Frame, Paint};
use super::{Rows, Slot};
use crate::config::animation::{AnimationSpec, AnimationSurface, SlideDir};
use opentui::widget::Widget;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::time::Instant;

/// What one mounted row's pointer handlers may report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowTarget {
    /// No entry: a leaving or vacant row.
    Inert,
    /// The entry the row shows.
    Entry(u32),
}

/// What one reusable row currently holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotState {
    /// No entry. The widget is hidden and reusable.
    Vacant,
    /// Shows one entry of the current document.
    Mounted {
        /// The entry index.
        index: u32,
    },
    /// Shows one entry of the document being replaced.
    Leaving {
        /// The old entry index.
        index: u32,
        /// The listing generation the entry belonged to.
        generation: u64,
        /// The transition start.
        started: Instant,
    },
}

impl SlotState {
    /// The entry index, for mounted slots only.
    pub(super) const fn mounted_index(self) -> Option<u32> {
        match self {
            Self::Mounted { index } => Some(index),
            Self::Vacant | Self::Leaving { .. } => None,
        }
    }

    /// Whether the slot is empty and reusable.
    pub(super) const fn is_vacant(self) -> bool {
        matches!(self, Self::Vacant)
    }

    /// Whether the slot is running an exit.
    pub(super) const fn is_leaving(self) -> bool {
        matches!(self, Self::Leaving { .. })
    }
}

/// The file view's shared entrance state.
pub(super) struct RowEntrance {
    machine: Entrance<u32>,
    spec: AnimationSpec,
    slide_dir: SlideDir,
    /// The generation of the tracked document.
    generation: Option<u64>,
    /// The generation the leaving span came from.
    previous_generation: u64,
    /// The transition start, while one runs.
    started: Option<Instant>,
    /// The entering entry indices, aligned with the running span.
    entering: Vec<u32>,
    /// Leaving rows captured before a navigation resets the window.
    pending_leaving: Option<Vec<u32>>,
    /// The leaving span in frame order.
    leaving: Vec<u32>,
    /// Whether a frozen replacement deferred a pool reshape.
    shape_pending: bool,
}

impl Default for RowEntrance {
    fn default() -> Self {
        Self::new()
    }
}

impl RowEntrance {
    /// Start stable with the files defaults.
    pub(super) fn new() -> Self {
        let spec = AnimationSpec::for_surface(AnimationSurface::Files);
        Self {
            machine: Entrance::new(),
            spec,
            slide_dir: spec.slide_dir(),
            generation: None,
            previous_generation: 0,
            started: None,
            entering: Vec::new(),
            pending_leaving: None,
            leaving: Vec::new(),
            shape_pending: false,
        }
    }
}

/// The signed cell offset for one paint value.
///
/// The direction comes from the live spec; the row adapter does not resolve it.
fn offset(dir: SlideDir, travel: f64, leaving: bool) -> (f64, f64) {
    let half = if leaving { crate::shell::motion::Half::Leaving } else { crate::shell::motion::Half::Entering };
    crate::shell::motion::travel_offset(dir, travel, half)
}

/// Write one frame's paint onto a row root.
fn paint_root(slot: &mut Slot, paint: Paint, dir: SlideDir, leaving: bool) {
    let opacity = f32::from(paint.opacity()) / 100.0;
    let (x, y) = offset(dir, f64::from(paint.translate()), leaving);
    slot.root.opacity(opacity);
    slot.root.translate(x, y);
}

impl super::RowView {
    /// Settle any running entrance on this view, for a view that stops painting.
    pub(crate) fn stop_entrance(&mut self) {
        self.rows.borrow_mut().settle_entrance();
    }

    /// Whether an entrance or exit transition is in flight.
    pub(crate) fn is_transitioning(&self) -> bool {
        self.rows.borrow().entrance_running()
    }
}

impl Rows {
    /// Adopt one surface spec for this pass.
    pub(super) fn set_animation(&mut self, spec: AnimationSpec) {
        self.entrance.spec = spec;
        self.entrance.slide_dir = spec.slide_dir();
    }

    /// Whether a frozen press holds a replacement that has not been presented.
    pub(super) fn pending_replacement(&self, generation: u64) -> bool {
        self.frozen && self.entrance.generation.is_some_and(|tracked| tracked != generation)
    }

    /// Reshape only when no frozen replacement is waiting.
    ///
    /// `reshape` clears the pool and canvas, so doing it while a drag holds the
    /// old document would blank the file area until release.
    #[allow(clippy::fn_params_excessive_bools, reason = "two independent facts from the sync pass")]
    pub(super) fn apply_shape_guard(&mut self, shape_changed: bool, pending_replacement: bool) {
        if shape_changed {
            self.entrance.shape_pending = true;
        }
        if self.entrance.shape_pending && !pending_replacement {
            self.entrance.shape_pending = false;
            // A reshape clears the pool and canvas. Settle first so the guard
            // never unmounts Leaving slots mid-entrance.
            if self.entrance_running() {
                self.settle_entrance();
            }
            self.reshape();
        }
    }

    /// The entry indices the current window mounts.
    fn window_entering(&self) -> Vec<u32> {
        self.window.rows().map(|rows| self.row_entries(rows)).unwrap_or_default()
    }

    /// Drive the spans from the current window.
    pub(super) fn drive_entrance_entries(&mut self, generation: u64) {
        let entering = self.window_entering();
        self.drive_entrance_indices(entering, generation);
    }

    /// Drive the spans from one bounded entering index list.
    fn drive_entrance_indices(&mut self, entering: Vec<u32>, generation: u64) {
        let spec = self.entrance.spec;
        if self.frozen || !spec.enabled() {
            self.skip_entrance(generation);
            return;
        }
        let changed = self.entrance.generation != Some(generation);
        let boot = self.entrance.generation.is_none();
        if changed || boot {
            self.start_entrance(entering, generation);
            return;
        }
        // Same generation: a streamed page or a slide resyncs the window span.
        self.entrance.entering.clone_from(&entering);
        if self.entrance.machine.is_running() {
            self.entrance.machine.sync(entering);
            let now = self.app.now();
            self.advance_entrance(now);
        }
    }

    /// Test shim: drive by path list, where the harness mounts index `i` for
    /// `paths[i]`. Production always drives the window.
    #[cfg(test)]
    pub(super) fn drive_entrance_paths(&mut self, paths: &[std::path::PathBuf], generation: u64) {
        let entering: Vec<u32> = (0..u32::try_from(paths.len()).unwrap_or(u32::MAX)).collect();
        self.drive_entrance_indices(entering, generation);
    }

    /// Drop the spans for a frozen window or a listing above the ceiling.
    ///
    /// A frozen window keeps the old document as its baseline: the sync does
    /// not present the replacement into the pool, so on release the normal
    /// exit and entrance run. An over-limit listing has nothing to animate, so
    /// it becomes the new baseline at once.
    fn skip_entrance(&mut self, generation: u64) {
        if self.entrance_running() || self.pool.iter().any(|slot| slot.state.is_leaving()) {
            self.settle_entrance();
        }
        if self.frozen {
            return;
        }
        self.entrance.generation = Some(generation);
        self.entrance.entering.clear();
        self.entrance.pending_leaving = None;
    }

    /// Start a new document transition.
    fn start_entrance(&mut self, entering: Vec<u32>, generation: u64) {
        // A navigation captured its outgoing rows before resetting the window;
        // otherwise fall back to the live mounted set. Capture before any
        // settle so a replacement during a running exit still sees them.
        let leaving = if self.entrance.generation.is_none() {
            // Boot replaces nothing: the first window only enters.
            Vec::new()
        } else {
            self.entrance.pending_leaving.take().unwrap_or_else(|| self.leaving_indices())
        };
        // Old leaving rows that the new document does not replace are dropped;
        // the rest are re-stamped below under the new token.
        for at in 0..self.pool.len() {
            if let Some(SlotState::Leaving { index, .. }) = self.pool.get(at).map(|slot| slot.state)
                && !leaving.contains(&index)
            {
                self.unmount(at);
            }
        }
        let old_generation = self.entrance.generation.unwrap_or(generation);
        let token = self.entrance.machine.replace(entering.clone(), leaving.clone(), &self.entrance.spec);
        self.entrance.generation = Some(generation);
        self.entrance.previous_generation = old_generation;
        self.entrance.entering = entering;
        if token.is_some() {
            self.entrance.started = Some(self.app.now());
            if self.entrance.spec.exit() {
                self.entrance.leaving = leaving;
                if !self.entrance.leaving.is_empty() {
                    self.begin_leaving();
                }
            } else {
                self.entrance.leaving.clear();
            }
            self.resize_pool();
        } else {
            self.entrance.started = None;
            self.entrance.leaving.clear();
        }
        self.sync_ticker();
    }

    /// Capture the outgoing visible rows before a navigation resets the
    /// window, scroll, and geometry.
    pub(super) fn capture_leaving(&mut self) {
        if self.entrance.pending_leaving.is_some() {
            return;
        }
        self.entrance.pending_leaving = Some(self.leaving_indices());
    }

    /// The visible mounted rows of the old document, in pool order.
    ///
    /// The exit is capped at the visible rows: overscan rows are dropped at
    /// once instead of growing the pool.
    fn leaving_indices(&self) -> Vec<u32> {
        let mut items = Vec::new();
        for slot in &self.pool {
            let Some(index) = slot.state.mounted_index() else { continue };
            if self.visible_rows.contains(&self.geometry.row_of(index)) {
                items.push(index);
            }
        }
        if items.is_empty() {
            // Nothing is mounted (a settled run in a test, or a rapid second
            // replacement): the previous window is still the document that was
            // shown, so exit the part of it that was visible.
            items = self
                .entrance
                .entering
                .iter()
                .copied()
                .filter(|index| self.visible_rows.contains(&self.geometry.row_of(*index)))
                .collect();
        }
        items
    }

    /// Turn the old mounted rows into leaving rows under one stamp.
    fn begin_leaving(&mut self) {
        let Some(started) = self.entrance.started else { return };
        let generation = self.entrance.previous_generation;
        let indices: BTreeSet<u32> = self.entrance.leaving.iter().copied().collect();
        for slot in &mut self.pool {
            match slot.state {
                SlotState::Mounted { index } if indices.contains(&index) => {
                    slot.state = SlotState::Leaving { index, generation, started };
                    slot.target.set(RowTarget::Inert);
                }
                SlotState::Leaving { index, .. } if indices.contains(&index) => {
                    // A replacement during a running exit keeps the row and
                    // restamps it under the new token.
                    slot.state = SlotState::Leaving { index, generation, started };
                }
                _ => {}
            }
        }
    }

    /// Advance the running span by one frame.
    pub(super) fn advance_entrance(&mut self, now: Instant) {
        let Some(started) = self.entrance.started else { return };
        let Some(token) = self.entrance.machine.token() else {
            self.settle_entrance();
            return;
        };
        let elapsed = u32::try_from(now.saturating_duration_since(started).as_millis()).unwrap_or(u32::MAX);
        let easing = self.entrance.spec.ease();
        let frame = self.entrance.machine.frame(token, elapsed, |progress| ease::milli(easing, progress));
        match frame {
            Some(frame) => {
                let running = frame.running();
                self.apply_entrance_frame(&frame);
                if frame.phase() == crate::shell::entrance::Phase::Entering {
                    // The exit is complete: release the old rows before the
                    // entrance paints, so a soft exit never shows under them.
                    self.finish_leaving();
                }
                if !running {
                    self.settle_entrance();
                }
            }
            None => self.settle_entrance(),
        }
    }

    /// Paint one frame onto every row it names.
    ///
    /// The maps are built from the bounded entering and leaving lists, so a
    /// tick costs O(pool), never O(document).
    fn apply_entrance_frame(&mut self, frame: &Frame) {
        let dir = self.entrance.slide_dir;
        let started = self.entrance.started;
        let generation = self.entrance.previous_generation;
        let entering: BTreeMap<u32, Paint> =
            self.entrance.entering.iter().copied().zip(frame.entering().iter().copied()).collect();
        let leaving: BTreeMap<u32, Paint> =
            self.entrance.leaving.iter().copied().zip(frame.leaving().iter().copied()).collect();
        for slot in &mut self.pool {
            match slot.state {
                SlotState::Mounted { index } => {
                    if let Some(paint) = entering.get(&index).copied() {
                        paint_root(slot, paint, dir, false);
                    }
                }
                SlotState::Leaving { index, generation: old, started: at } => {
                    if Some(at) != started || old != generation {
                        continue;
                    }
                    if let Some(paint) = leaving.get(&index).copied() {
                        paint_root(slot, paint, dir, true);
                    }
                }
                SlotState::Vacant => {}
            }
        }
    }

    /// Drop the leaving rows once the exit phase ends.
    ///
    /// The pool is not shrunk here: entering rows may sit above a vacant slot,
    /// so the final settle owns the resize.
    fn finish_leaving(&mut self) {
        self.entrance.leaving.clear();
        for at in 0..self.pool.len() {
            if matches!(self.pool.get(at).map(|slot| slot.state), Some(SlotState::Leaving { .. })) {
                self.unmount(at);
            }
        }
    }

    /// Settle both spans, drop every leaving row, and shrink the pool.
    pub(super) fn settle_entrance(&mut self) {
        self.entrance.machine.cancel();
        self.entrance.started = None;
        self.entrance.leaving.clear();
        for at in 0..self.pool.len() {
            match self.pool.get(at).map(|slot| slot.state) {
                Some(SlotState::Leaving { .. }) => self.unmount(at),
                Some(_) => {
                    if let Some(slot) = self.pool.get(at) {
                        slot.root.opacity(1.0);
                        slot.root.translate(0.0, 0.0);
                    }
                }
                None => {}
            }
        }
        self.resize_pool();
        self.sync_ticker();
    }

    /// Whether any row still runs an entrance or exit.
    pub(super) fn entrance_running(&self) -> bool {
        self.entrance.machine.is_running()
    }
}

#[cfg(test)]
mod tests {
    use super::{Rows, SlotState};
    use crate::config::animation::{AnimationSettings, AnimationSpec, AnimationSurface, AnimationValue};
    use crate::panes::layout::PaneSide;
    use crate::shell::ease;
    use crate::shell::row_view::{RowGeometry, RowStyle, RowView};
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::view_window::RowWindow;
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::testing::TestApp;
    use opentui::widget::{Container, Widget};
    use std::cell::Cell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::time::Duration;

    fn resolved() -> ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        *resolution.theme()
    }

    fn harness(entries: u32, windowed: bool) -> (TestApp, RowView) {
        let app = TestApp::new(60, 20);
        let view = RowView::new(&app, &app.proxy(), resolved(), RowStyle::List, PaneSide::First);
        view.set_viewport_height(20);
        view.widget().content_view().height(1000).width(60);
        {
            let mut rows = view.rows.borrow_mut();
            rows.geometry = RowGeometry::List { row_height: 1, name_width: 20, usable_width: 60 };
            rows.stride = 1;
            rows.entry_count = entries;
            rows.viewport_rows = 20;
            rows.total_rows = entries;
            rows.windowed = windowed;
            rows.window = if windowed {
                RowWindow::Sliding { first: 0, count: entries }
            } else {
                RowWindow::Full { total: entries }
            };
            rows.visible_rows = 0..entries;
            rows.resize_pool();
            for index in 0..entries {
                rows.mount_at(usize::try_from(index).unwrap_or(0), index);
            }
        }
        app.root().add(view.widget());
        let _ = app.render();
        (app, view)
    }

    fn spec(edit: impl FnOnce(&mut AnimationSettings)) -> AnimationSpec {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        settings.set(files, AnimationValue::Enabled(true));
        edit(&mut settings);
        settings.spec(files)
    }

    fn enabled() -> AnimationSpec {
        spec(|_| {})
    }

    fn exiting() -> AnimationSpec {
        spec(|settings| {
            settings.set(AnimationSurface::Files, AnimationValue::Ms(100));
        })
    }

    fn staggered() -> AnimationSpec {
        spec(|settings| {
            settings.set(AnimationSurface::Files, AnimationValue::Ms(100));
            settings.set(AnimationSurface::Files, AnimationValue::Stagger(100));
        })
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    /// Every entering paint by entry index, from a clone of the live machine.
    fn frame_paints(rows: &Rows) -> BTreeMap<u32, (u8, u16)> {
        let token = rows.entrance.machine.token().expect("a running entrance");
        let started = rows.entrance.started.expect("a transition start");
        let elapsed = u32::try_from(rows.app.now().saturating_duration_since(started).as_millis()).unwrap_or(u32::MAX);
        let easing = rows.entrance.spec.ease();
        let mut machine = rows.entrance.machine.clone();
        let frame = machine.frame(token, elapsed, |progress| ease::milli(easing, progress)).expect("a frame");
        rows.entrance
            .entering
            .iter()
            .copied()
            .zip(frame.entering().iter().map(|paint| (paint.opacity(), paint.translate())))
            .collect()
    }

    #[test]
    fn a_new_listing_starts_and_a_streamed_page_never_restarts() {
        let (_app, view) = harness(4, true);
        let mut rows = view.rows.borrow_mut();
        rows.set_animation(enabled());
        rows.drive_entrance_paths(&paths(&["a", "b", "c", "d"]), 1);
        let token = rows.entrance.machine.token().expect("the listing starts an entrance");
        assert!(rows.ticker.is_some(), "the entrance owns the ticker");

        rows.drive_entrance_paths(&paths(&["a", "b", "c", "d", "e"]), 1);
        assert_eq!(rows.entrance.machine.token(), Some(token), "a streamed page keeps the token");
        assert!(rows.entrance.leaving.is_empty(), "appended rows never exit");

        rows.drive_entrance_paths(&paths(&["x", "y"]), 2);
        assert_ne!(rows.entrance.machine.token(), Some(token), "a new listing starts over");
    }

    #[test]
    fn a_settled_document_tracks_appended_pages_before_the_next_replacement() {
        let (app, view) = harness(4, true);
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(exiting());
            rows.drive_entrance_entries(1);
        }
        let _ = app.idle(Duration::from_millis(400));
        {
            let mut rows = view.rows.borrow_mut();
            assert!(!rows.entrance.machine.is_running(), "the first document settled");
            // The window grows to show the appended rows, then a streamed
            // page arrives through the same entry point the sync pass uses.
            rows.entry_count = 6;
            rows.total_rows = 6;
            rows.visible_rows = 0..6;
            rows.window = RowWindow::Sliding { first: 0, count: 6 };
            rows.drive_entrance_entries(1);
            for index in 4..6 {
                let at = rows.free_slot().expect("a free slot");
                rows.mount_at(at, index);
            }
            // A navigation replaces the document.
            rows.drive_entrance_entries(2);
            let leaving: BTreeSet<u32> = rows.entrance.leaving.iter().copied().collect();
            for index in 0..6 {
                assert!(leaving.contains(&index), "row {index} leaves as its own index");
                assert!(
                    rows.pool.iter().any(|slot| matches!(
                        slot.state,
                        SlotState::Leaving { index: held, .. } if held == index
                    )),
                    "row {index} is leaving"
                );
            }
        }
    }

    #[test]
    fn a_resorted_page_keeps_each_paths_paint() {
        let (app, view) = harness(3, true);
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(staggered());
            rows.drive_entrance_paths(&paths(&["a", "b", "c"]), 1);
        }
        app.advance(Duration::from_millis(90));
        let before = {
            let rows = view.rows.borrow();
            frame_paints(&rows)
        };
        {
            let mut rows = view.rows.borrow_mut();
            rows.drive_entrance_paths(&paths(&["c", "a", "b"]), 1);
        }
        let after = {
            let rows = view.rows.borrow();
            frame_paints(&rows)
        };
        for index in 0..3 {
            assert_eq!(before.get(&index), after.get(&index), "index {index} keeps its paint through the resort");
        }
        assert_ne!(before.get(&0), before.get(&2), "the paints differ at 90 ms");
    }

    #[test]
    fn a_replacement_reads_the_new_windows_paint() {
        let (app, view) = harness(2, true);
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(staggered());
            rows.drive_entrance_paths(&paths(&["a", "b"]), 1);
        }
        app.advance(Duration::from_millis(200));
        {
            let mut rows = view.rows.borrow_mut();
            // The replacement exits first; the new rows mount after it.
            rows.drive_entrance_paths(&paths(&["c", "d"]), 2);
            assert!(rows.pool.iter().any(|slot| slot.state.is_leaving()), "the old rows leave first");
        }
        app.advance(Duration::from_secs(2));
        {
            let mut rows = view.rows.borrow_mut();
            rows.settle_entrance();
            rows.drive_entrance_paths(&paths(&["e", "f"]), 3);
            let paints = frame_paints(&rows);
            assert!(paints.contains_key(&0), "index 0 enters");
            assert!(!paints.contains_key(&2), "no paint outside the window");
        }
    }

    #[test]
    fn leaving_slots_are_never_reused() {
        let (_app, view) = harness(6, true);
        let mut rows = view.rows.borrow_mut();
        rows.set_animation(exiting());
        rows.drive_entrance_paths(&paths(&["a", "b", "c", "d", "e", "f"]), 1);
        rows.drive_entrance_paths(&paths(&["g", "h", "i", "j", "k", "l"]), 2);
        let leaving: Vec<usize> =
            (0..rows.pool.len()).filter(|at| rows.pool.get(*at).is_some_and(|slot| slot.state.is_leaving())).collect();
        assert_eq!(leaving.len(), 6, "every old mounted row is leaving");
        assert!(rows.pool.len() > rows.bound(), "the pool grew for the leaving rows");
        for index in 0..6 {
            if let Some(at) = rows.slot_for(index) {
                assert!(
                    !rows.pool.get(at).is_some_and(|slot| slot.state.is_leaving()),
                    "slot_for skipped the leaving slot"
                );
            }
        }
        assert!(!rows.free_slot().is_some_and(|at| rows.pool.get(at).is_some_and(|slot| slot.state.is_leaving())));
    }

    #[test]
    fn a_leaving_row_cannot_press() {
        let (app, view) = harness(1, true);
        let seen = Rc::new(Cell::new(u32::MAX));
        let sink = Rc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::FilePress { index, .. } = event {
                sink.set(u32::try_from(*index).unwrap_or(u32::MAX));
            }
        });
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(exiting());
            rows.drive_entrance_paths(&paths(&["old"]), 1);
            rows.drive_entrance_paths(&paths(&["new"]), 2);
            let slot = rows.pool.first().expect("one slot");
            assert!(slot.state.is_leaving());
            assert_eq!(slot.target.get(), super::RowTarget::Inert);
        }
        app.click(1, 0);
        app.advance(Duration::from_millis(20));
        assert_eq!(seen.get(), u32::MAX, "a leaving row reports no entry");
    }

    #[test]
    fn the_pool_returns_to_its_bound_after_settle() {
        let (app, view) = harness(6, true);
        let base = {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(exiting());
            let base = rows.bound();
            rows.drive_entrance_paths(&paths(&["a", "b", "c", "d", "e", "f"]), 1);
            rows.drive_entrance_paths(&paths(&["g", "h", "i", "j", "k", "l"]), 2);
            assert!(rows.pool.len() >= base);
            assert!(rows.pool.len() <= base.saturating_mul(2));
            assert!(rows.ticker.is_some());
            base
        };
        let _ = app.idle(Duration::from_millis(400));
        let rows = view.rows.borrow();
        assert!(!rows.entrance.machine.is_running(), "the spans settled");
        assert_eq!(rows.pool.len(), base, "the pool shrinks back");
        assert!(rows.ticker.is_none(), "the ticker is dropped");
    }

    #[test]
    fn a_frozen_window_cancels_both_spans() {
        let (_app, mut view) = harness(4, true);
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(exiting());
            rows.drive_entrance_paths(&paths(&["a", "b", "c", "d"]), 1);
            rows.drive_entrance_paths(&paths(&["e", "f", "g", "h"]), 2);
            assert!(rows.entrance_running());
        }
        view.freeze_window(true);
        let rows = view.rows.borrow();
        assert!(!rows.entrance_running(), "both spans settle");
        assert!(rows.pool.iter().all(|slot| !slot.state.is_leaving()), "the leaving rows are dropped");
        assert!(rows.ticker.is_none());
    }

    #[test]
    fn a_frozen_replacement_animates_after_release() {
        let (_app, view) = harness(4, true);
        let mut rows = view.rows.borrow_mut();
        rows.set_animation(enabled());
        rows.drive_entrance_paths(&paths(&["a", "b"]), 1);
        rows.settle_entrance();

        rows.frozen = true;
        rows.drive_entrance_paths(&paths(&["c", "d"]), 2);
        assert_eq!(rows.entrance.generation, Some(1), "the old document stays the baseline");
        assert_eq!(rows.entrance.entering, vec![0, 1]);
        // Even when the new listing changes geometry, the sync must hold the
        // pool: a reshape would clear the rows the release is about to exit.
        let pool = rows.pool.len();
        assert!(rows.pending_replacement(2), "the replacement is held before reshape");
        assert_eq!(rows.pool.len(), pool, "the old rows stay mounted");

        rows.frozen = false;
        assert!(!rows.pending_replacement(2), "the release stops holding");
        rows.drive_entrance_paths(&paths(&["c", "d"]), 2);
        assert!(rows.entrance.machine.is_running(), "the release runs the exit and entrance");
        assert_eq!(rows.entrance.leaving, vec![0, 1, 2, 3], "every mounted row exits");
    }

    #[test]
    fn a_navigation_captures_the_scrolled_outgoing_rows_before_reset() {
        let (_app, mut view) = harness(4, true);
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(enabled());
            rows.drive_entrance_paths(&paths(&["a", "b", "c", "d"]), 1);
            rows.settle_entrance();
            // The old directory was scrolled to rows 2 and 3.
            rows.visible_rows = 2..4;
        }
        view.reset_scroll();

        let mut rows = view.rows.borrow_mut();
        rows.visible_rows = 0..1;
        rows.drive_entrance_paths(&paths(&["e"]), 2);
        assert_eq!(rows.entrance.leaving, vec![2, 3], "the leaving span uses the old visible rows, not the new window");
    }

    #[test]
    fn the_wheel_waits_for_a_running_transition() {
        let (_app, view) = harness(4, true);
        let mut rows = view.rows.borrow_mut();
        rows.set_animation(enabled());
        rows.drive_entrance_paths(&paths(&["a", "b"]), 1);
        let before = rows.current_cells();
        rows.push_wheel(1);
        assert_eq!(rows.current_cells(), before, "the wheel is dropped during the transition");
        rows.settle_entrance();
        rows.push_wheel(1);
        assert_ne!(rows.current_cells(), before, "the wheel works after settle");
    }

    #[test]
    fn the_view_reports_a_transition_until_it_settles() {
        let (_app, view) = harness(4, true);
        {
            let mut rows = view.rows.borrow_mut();
            rows.set_animation(enabled());
            rows.drive_entrance_paths(&paths(&["a", "b"]), 1);
        }
        assert!(view.is_transitioning(), "input waits while the document enters");
        {
            let mut rows = view.rows.borrow_mut();
            rows.settle_entrance();
        }
        assert!(!view.is_transitioning(), "the same input works after settle");
    }

    #[test]
    fn a_deferred_shape_change_stays_pending_after_release() {
        let (_app, view) = harness(4, true);
        let mut rows = view.rows.borrow_mut();
        let root = rows.pool.first().expect("a slot").root.clone();
        rows.apply_shape_guard(true, true);
        assert!(root.is_visible(), "the frozen pool keeps its rows");
        rows.apply_shape_guard(false, false);
        assert!(!root.is_visible(), "the deferred reshape runs when the release reports the same shape");
    }

    #[test]
    fn a_shape_change_settles_a_running_entrance_first() {
        let (_app, view) = harness(4, true);
        let mut rows = view.rows.borrow_mut();
        rows.set_animation(exiting());
        rows.drive_entrance_paths(&paths(&["a", "b", "c", "d"]), 1);
        rows.drive_entrance_paths(&paths(&["e", "f", "g", "h"]), 2);
        assert!(rows.entrance_running(), "the replacement is exiting");
        assert!(rows.pool.iter().any(|slot| slot.state.is_leaving()), "old rows leave");

        rows.apply_shape_guard(true, false);

        assert!(!rows.entrance_running(), "the guard settles before reshaping");
        assert!(rows.pool.iter().all(|slot| !slot.state.is_leaving()), "no leaving slot survives the reshape");
    }

    #[test]
    fn a_frozen_replacement_holds_the_shape_until_release() {
        let (_app, view) = harness(4, true);
        let mut rows = view.rows.borrow_mut();
        rows.set_animation(enabled());
        rows.drive_entrance_paths(&paths(&["a", "b"]), 1);
        rows.settle_entrance();
        rows.frozen = true;

        assert!(rows.pending_replacement(2), "the replacement is waiting");
        let root = rows.pool.first().expect("a slot").root.clone();
        assert!(root.is_visible(), "the old rows are mounted");
        rows.apply_shape_guard(true, true);
        assert!(root.is_visible(), "a shape change does not reshape while the press holds");
        assert_eq!(rows.pool.first().and_then(|slot| slot.state.mounted_index()), Some(0));

        rows.frozen = false;
        rows.apply_shape_guard(true, false);
        assert!(!root.is_visible(), "after release the shape rebuild runs");
    }

    #[test]
    fn a_huge_document_animates_only_its_window() {
        let (_app, view) = harness(20, true);
        let mut rows = view.rows.borrow_mut();
        // A 100k document with a realistic viewport window over a 20-slot pool.
        rows.entry_count = 100_000;
        rows.total_rows = 100_000;
        rows.window = RowWindow::Sliding { first: 0, count: 20 };
        rows.visible_rows = 0..20;
        rows.set_animation(enabled());

        rows.drive_entrance_entries(1);
        let bound = rows.bound();
        assert!(rows.entrance.entering.len() <= bound, "span length is bounded by the pool, not 100k");
        assert!(rows.entrance.entering.len() < 100_000);
        let painted: Vec<u32> = frame_paints(&rows).keys().copied().collect();
        assert_eq!(painted, (0..20).collect::<Vec<u32>>(), "every window slot is painted");
        assert!(!painted.contains(&20), "nothing outside the window is tracked");

        // Slide the window forward: the tracked list stays window-sized.
        rows.window = RowWindow::Sliding { first: 10, count: 20 };
        rows.visible_rows = 10..30;
        rows.drive_entrance_entries(1);
        assert_eq!(rows.entrance.entering, (10..30).collect::<Vec<u32>>(), "the window resynced");
        assert_eq!(rows.entrance.entering.len(), 20, "a slide does not grow the span");
    }

    #[test]
    fn windowing_on_and_off_both_grow_and_shrink() {
        for windowed in [true, false] {
            let (app, view) = harness(6, windowed);
            let base = {
                let mut rows = view.rows.borrow_mut();
                rows.set_animation(exiting());
                let base = rows.bound();
                rows.drive_entrance_paths(&paths(&["a", "b", "c", "d", "e", "f"]), 1);
                rows.drive_entrance_paths(&paths(&["g", "h", "i", "j", "k", "l"]), 2);
                assert!(rows.pool.len() <= base.saturating_mul(2), "windowed {windowed}");
                base
            };
            let _ = app.idle(Duration::from_millis(400));
            let rows = view.rows.borrow();
            assert_eq!(rows.pool.len(), base, "windowed {windowed} returns to the bound");
            assert!(rows.pool.iter().all(|slot| !matches!(slot.state, SlotState::Leaving { .. })));
        }
    }
}
