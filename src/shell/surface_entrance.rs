//! The shared item entrance for the small shell surfaces.
//!
//! Each of the sidebar, top bar, and tab strip owns exactly one
//! [`SurfaceEntrance`] and only ever arms one ticker while a transition runs.
//! The pure machine lives in [`crate::shell::entrance`]; this adapter adds the
//! clock, the ticker, and the paint application the surfaces share.
//!
//! ## States
//!
//! - `Stable`: nothing runs and no ticker is armed.
//! - `Transition`: one token, an entering span, a leaving span, and one ticker.
//!
//! ## Events
//!
//! - `Begin`: a document replacement. It settles any earlier run first.
//! - `Resync`: a rebuild re-mounted the entering items under the same token.
//! - `Advance`: one tick. A stale token changes nothing.
//! - `Settle`: the final frame drops the ticker and hides the leaving roots.
//!
//! ## Invariants
//!
//! - One entrance arms at most one ticker, and none after settle.
//! - A frame's paints align with the item roots kept for the current spans.
//! - Only item roots are painted, never a container or a background.

use crate::config::animation::{AnimationSpec, AnimationSurface, SlideDir};
use crate::shell::ease;
use crate::shell::entrance::{Entrance, Frame, Paint};
use opentui::app::AnimationTick;
use opentui::prelude::{App, View, Widget};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// One surface's item entrance: the pure machine, its clock, and its one ticker.
///
/// This is the shared adapter for the small surfaces (sidebar, top bar, tab
/// strip). A surface owns exactly one, keeps its item roots aligned with the
/// ids it hands the machine, and arms at most one ticker while a transition
/// runs. The ideal home is beside [`Entrance`] itself; it lives here because
/// this change may only touch the surface files.
///
/// ## States
///
/// - `Stable`: nothing runs and no ticker is armed.
/// - `Transition`: one token, an entering span, a leaving span, and one ticker.
///
/// ## Events
///
/// - `Begin`: a document replacement. It settles any earlier run first.
/// - `Resync`: a rebuild re-mounted the entering items under the same token.
/// - `Advance`: one tick. A stale token changes nothing.
/// - `Settle`: the final frame drops the ticker and hides the leaving roots.
pub(crate) struct SurfaceEntrance<I> {
    entrance: Entrance<I>,
    /// The surface, so `Auto` resolves to its documented default direction.
    surface: AnimationSurface,
    spec: AnimationSpec,
    /// The one global item ceiling.
    max_items: u32,
    started: Option<Instant>,
    entering: Vec<(I, View)>,
    leaving: Vec<(I, View)>,
    ticker: Option<AnimationTick>,
}

impl<I: Clone + PartialEq> SurfaceEntrance<I> {
    /// Build one stable entrance for a surface.
    pub(crate) fn new(surface: AnimationSurface) -> Self {
        Self {
            entrance: Entrance::new(),
            surface,
            spec: AnimationSpec::for_surface(surface),
            max_items: crate::config::performance::ANIMATION_MAX_ITEMS_DEFAULT,
            started: None,
            entering: Vec::new(),
            leaving: Vec::new(),
            ticker: None,
        }
    }

    /// Start one transition over the entering and leaving item roots.
    ///
    /// Returns its token, or `None` when the spec is disabled or both spans
    /// are empty. A run already in flight is settled first.
    pub(crate) fn begin(&mut self, entering: Vec<(I, View)>, leaving: Vec<(I, View)>) -> Option<u64> {
        self.ticker = None;
        self.hide_leaving();
        // Above the item ceiling the surface skips the animation entirely.
        if !self.spec.runs_for(entering.len().max(leaving.len()), self.max_items) {
            self.entrance.cancel();
            self.entering.clear();
            self.leaving.clear();
            self.started = None;
            return None;
        }
        let entering_ids = entering.iter().map(|(id, _)| id.clone()).collect();
        let leaving_ids = leaving.iter().map(|(id, _)| id.clone()).collect();
        let Some(token) = self.entrance.replace(entering_ids, leaving_ids, &self.spec) else {
            self.entering.clear();
            self.leaving.clear();
            self.started = None;
            return None;
        };
        self.started = Some(Instant::now());
        self.entering = entering;
        // A leaving root is kept only when the exit can paint. A zero
        // duration, or an adapter that passed no leaving roots, drops them now
        // instead of leaving them mounted below the new rows.
        if self.spec.ms() > 0 && self.spec.exit() && !leaving.is_empty() {
            self.leaving = leaving;
        } else {
            for (_, root) in leaving {
                root.visible(false);
            }
        }
        self.advance(token, 0);
        // A zero duration paints the final frame at once and needs no ticker.
        self.entrance.is_running().then_some(token)
    }

    /// Re-pair the entering span with rebuilt item roots and keep the clock.
    pub(crate) fn resync(&mut self, items: &[(I, View)]) {
        if !self.entrance.is_running() {
            return;
        }
        let kept: Vec<(I, View)> =
            items.iter().filter(|(id, _)| self.entering.iter().any(|(other, _)| other == id)).cloned().collect();
        let ids = kept.iter().map(|(id, _)| id.clone()).collect();
        self.entrance.sync(ids);
        self.entering = kept;
        if let Some(token) = self.entrance.token() {
            self.advance(token, self.elapsed_ms());
        }
    }

    /// Milliseconds since this run started.
    pub(crate) fn elapsed_ms(&self) -> u32 {
        self.started.map_or(0, |started| u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX))
    }

    /// Advance one token and paint its frame.
    ///
    /// Returns whether the transition still runs. A stale token returns the
    /// current running state unchanged.
    pub(crate) fn advance(&mut self, token: u64, elapsed_ms: u32) -> bool {
        let ease = self.spec.ease();
        let Some(frame) = self.entrance.frame(token, elapsed_ms, |progress| ease::milli(ease, progress)) else {
            return self.entrance.is_running();
        };
        self.paint(&frame);
        if frame.phase() == crate::shell::entrance::Phase::Entering {
            // The exit is complete: drop the old roots before the entrance
            // paints, so a soft exit never shows under the new document.
            self.hide_leaving();
        }
        if !frame.running() {
            self.ticker = None;
            self.hide_leaving();
            self.started = None;
            return false;
        }
        true
    }

    /// The travel direction, resolving `Auto` to the surface's default.
    fn direction(&self) -> SlideDir {
        match self.spec.slide_dir() {
            SlideDir::Auto => default_direction(self.surface),
            explicit => explicit,
        }
    }

    fn paint(&self, frame: &Frame) {
        let direction = self.direction();
        for (paint, (_, root)) in frame.entering().iter().zip(&self.entering) {
            apply_paint(root, *paint, direction);
        }
        for (paint, (_, root)) in frame.leaving().iter().zip(&self.leaving) {
            apply_paint(root, *paint, direction);
        }
    }

    fn hide_leaving(&mut self) {
        for (_, root) in self.leaving.drain(..) {
            root.visible(false);
        }
    }

    /// The token of the running transition, if any.
    #[cfg(test)]
    pub(crate) fn token(&self) -> Option<u64> {
        self.entrance.token()
    }

    /// Whether a transition runs.
    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.entrance.is_running()
    }

    /// The leaving item roots, for a caller that must keep them mounted.
    pub(crate) fn leaving_roots(&self) -> Vec<View> {
        self.leaving.iter().map(|(_, root)| root.clone()).collect()
    }

    /// The entering item identities, in paint order.
    #[cfg(test)]
    pub(crate) fn entering_ids(&self) -> Vec<I> {
        self.entering.iter().map(|(id, _)| id.clone()).collect()
    }

    /// The leaving item identities, in paint order.
    #[cfg(test)]
    pub(crate) fn leaving_ids(&self) -> Vec<I> {
        self.leaving.iter().map(|(id, _)| id.clone()).collect()
    }

    /// Keep one armed ticker.
    pub(crate) fn set_ticker(&mut self, ticker: AnimationTick) {
        self.ticker = Some(ticker);
    }

    /// Replace the spec from the live config.
    pub(crate) fn set_spec(&mut self, spec: AnimationSpec) {
        self.spec = spec;
    }

    /// Replace the global item ceiling from the live config.
    pub(crate) fn set_max_items(&mut self, max_items: u32) {
        self.max_items = max_items;
    }

    /// Whether a ticker is armed, for tests.
    #[cfg(test)]
    pub(crate) fn ticker_armed(&self) -> bool {
        self.ticker.is_some()
    }
}

/// Arm the one ticker for a running entrance.
///
/// The callback reads the live clock, advances the current token, and lets
/// `advance` drop the handle when the transition settles.
pub(crate) fn arm_entrance<I: Clone + PartialEq + 'static>(
    app: &App,
    shared: &Rc<RefCell<SurfaceEntrance<I>>>,
    token: u64,
) {
    // A weak handle: the ticker lives inside the entrance, so a strong one
    // would make a cycle that never drops.
    let weak = Rc::downgrade(shared);
    let ticker = app.on_animation_tick(60.0, move |_, _| {
        let Some(animation) = weak.upgrade() else {
            return;
        };
        let Ok(mut animation) = animation.try_borrow_mut() else {
            return;
        };
        let elapsed = animation.elapsed_ms();
        let _ = animation.advance(token, elapsed);
    });
    shared.borrow_mut().set_ticker(ticker);
}

/// Paint one item's opacity and offset on its root.
///
/// Both halves move opposite the configured travel direction: an entering item
/// starts away from its cell and moves in, and a leaving item moves further
/// away. A magnitude of 0 paints the resting cell.
pub(crate) fn apply_paint(root: &View, paint: Paint, direction: SlideDir) {
    let opacity = f32::from(paint.opacity()) / 100.0;
    let magnitude = f64::from(paint.translate());
    let (x, y) = match direction {
        SlideDir::Auto | SlideDir::Right => (-magnitude, 0.0),
        SlideDir::Left => (magnitude, 0.0),
        SlideDir::Up => (0.0, magnitude),
        SlideDir::Down => (0.0, -magnitude),
    };
    root.opacity(opacity).translate(x, y);
}

/// The direction a surface travels when the config says `Auto`.
///
/// This mirrors the plan's resolved-direction table. A surface whose direction
/// depends on live geometry (files navigation, a menu anchor, a toast side)
/// still picks it in its own adapter; this is only the resting default.
pub(crate) fn default_direction(surface: AnimationSurface) -> SlideDir {
    match surface {
        AnimationSurface::Sidebar => SlideDir::Left,
        AnimationSurface::StatusBar => SlideDir::Down,
        AnimationSurface::Dialog => SlideDir::Up,
        AnimationSurface::Files
        | AnimationSurface::TopBar
        | AnimationSurface::DirectoryBar
        | AnimationSurface::TabStrip
        | AnimationSurface::Menu
        | AnimationSurface::ContextMenu
        | AnimationSurface::Toast
        | AnimationSurface::Preview
        | AnimationSurface::Terminal => SlideDir::Right,
    }
}
