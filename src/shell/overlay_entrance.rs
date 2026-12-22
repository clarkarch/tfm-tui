//! Shared per-row entrance and exit paint for the overlay views.
//!
//! The menu, context menu, and dialog all animate the rows they mount with one
//! [`Entrance`](crate::shell::entrance::Entrance) each. This adapter owns the
//! widget-facing half: it keeps the mounting row roots, arms one animation
//! ticker, paints each frame onto those roots, and reports the settling exit
//! token back to the shell state.
//!
//! ## States
//!
//! - `Stable`: no transition. The rows paint at rest.
//! - `Running`: one [`Entrance`] transition under a token, either an entrance
//!   for a replaced document or an exit for a closing overlay.
//!
//! ## Events
//!
//! - `enter(rows, document)`: the document changed, so start an entrance.
//! - `exit(token, rows)`: the shell entered `Closing`, so start the exit once.
//! - `sync(rows)`: a rebuild during a transition, re-applying the frame.
//! - `tick`: one 60 Hz frame. It settles the state and drops the ticker.
//!
//! ## Invariants
//!
//! - At most one ticker runs, and it is dropped on the tick that settles.
//! - A cursor move keeps the document key, so it never starts a transition.
//! - Only the item roots are painted; the scrim and panel background never are.
//! - A settling exit sends exactly one token event, and a stale token is
//!   ignored by the shell state.

use crate::config::animation::{AnimationSpec, SlideDir};
use crate::shell::ease;
use crate::shell::entrance::{Entrance, Frame};
use crate::shell::state::ShellEvent;
use opentui::app::AnimationTick;
use opentui::prelude::{App, AppProxy, View, Widget};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// One overlay's row animation.
#[derive(Debug)]
pub(crate) struct OverlayEntrance {
    entrance: Entrance<usize>,
    started: Instant,
    document: String,
    exit_token: Option<u64>,
    rows: Vec<View>,
    ticker: Option<AnimationTick>,
    spec: AnimationSpec,
    settle_event: fn(u64) -> ShellEvent,
    app: App,
    proxy: AppProxy,
}

impl OverlayEntrance {
    /// Build a stable animation for one surface.
    pub(crate) fn new(app: &App, proxy: &AppProxy, spec: AnimationSpec, settle_event: fn(u64) -> ShellEvent) -> Self {
        Self {
            entrance: Entrance::new(),
            started: app.now(),
            document: String::new(),
            exit_token: None,
            rows: Vec::new(),
            ticker: None,
            spec,
            settle_event,
            app: app.clone(),
            proxy: proxy.clone(),
        }
    }

    /// Adopt the live spec for this surface.
    pub(crate) fn set_spec(&mut self, spec: AnimationSpec) {
        self.spec = spec;
    }

    /// Start an entrance for a replaced document. Returns whether to arm.
    pub(crate) fn enter(&mut self, rows: Vec<View>, document: String) -> bool {
        self.rows = rows;
        if self.document == document {
            let ids: Vec<usize> = (0..self.rows.len()).collect();
            self.entrance.sync(ids);
            return false;
        }
        self.document = document;
        self.exit_token = None;
        let ids: Vec<usize> = (0..self.rows.len()).collect();
        if self.entrance.replace(ids, Vec::new(), &self.spec).is_some() {
            self.started = self.app.now();
            true
        } else {
            false
        }
    }

    /// Start the exit for one closing token, once. Returns whether to arm.
    pub(crate) fn exit(&mut self, token: u64, rows: Vec<View>) -> bool {
        self.rows = rows;
        if self.exit_token == Some(token) {
            let ids: Vec<usize> = (0..self.rows.len()).collect();
            self.entrance.sync(ids);
            return false;
        }
        self.exit_token = Some(token);
        let ids: Vec<usize> = (0..self.rows.len()).collect();
        if self.entrance.replace(Vec::new(), ids, &self.spec).is_some() {
            self.started = self.app.now();
            true
        } else {
            // Nothing to paint: settle at once through the same event path.
            let _ = self.proxy.send(crate::shell::runtime::RuntimeEvent::State((self.settle_event)(token)));
            self.exit_token = None;
            false
        }
    }

    /// Drop the transition and repaint every row at rest.
    pub(crate) fn clear(&mut self) {
        self.entrance.cancel();
        self.document.clear();
        self.exit_token = None;
        self.ticker = None;
        for row in &self.rows {
            row.opacity(1.0).translate(0.0, 0.0);
        }
        self.rows.clear();
    }
}

/// The travel for one half of the transition.
///
/// `Auto` keeps the surface's own default: the overlay enters from the right
/// edge, where the anchored panels usually sit.
fn slide_offset(direction: SlideDir, travel: f64, leaving: bool) -> (f64, f64) {
    let travel = if leaving { -travel } else { travel };
    match direction {
        SlideDir::Auto | SlideDir::Left => (travel, 0.0),
        SlideDir::Right => (-travel, 0.0),
        SlideDir::Up => (0.0, travel),
        SlideDir::Down => (0.0, -travel),
    }
}

/// Paint one frame onto the mounted row roots.
fn paint_rows(rows: &[View], frame: &Frame, direction: SlideDir) {
    for (row, paint) in rows.iter().zip(frame.entering()) {
        row.opacity(f32::from(paint.opacity()) / 100.0);
        let (x, y) = slide_offset(direction, f64::from(paint.translate()), false);
        row.translate(x, y);
    }
    for (row, paint) in rows.iter().zip(frame.leaving()) {
        row.opacity(f32::from(paint.opacity()) / 100.0);
        let (x, y) = slide_offset(direction, f64::from(paint.translate()), true);
        row.translate(x, y);
    }
}

/// Drive one overlay's entrance or exit for a sync pass.
#[allow(clippy::too_many_arguments, reason = "one sync pass carries the slot, sink, surface, phase, and rows")]
pub(crate) fn drive(
    slot: &mut Option<Rc<RefCell<OverlayEntrance>>>,
    app: &App,
    proxy: &AppProxy,
    spec: AnimationSpec,
    settle: fn(u64) -> ShellEvent,
    phase: crate::shell::state::OverlayPhase,
    rows: Vec<View>,
    document: String,
) {
    let shared = slot.get_or_insert_with(|| Rc::new(RefCell::new(OverlayEntrance::new(app, proxy, spec, settle))));
    shared.borrow_mut().set_spec(spec);
    let arm = {
        let mut animation = shared.borrow_mut();
        match phase {
            crate::shell::state::OverlayPhase::Closing { token } => animation.exit(token, rows),
            crate::shell::state::OverlayPhase::Open => animation.enter(rows, document),
        }
    };
    if arm {
        arm_ticker(shared);
    }
}

/// Keep exactly one ticker while the transition runs.
pub(crate) fn arm_ticker(shared: &Rc<RefCell<OverlayEntrance>>) {
    {
        let mut animation = shared.borrow_mut();
        animation.ticker = None;
        if !animation.entrance.is_running() {
            return;
        }
    }
    let inside = Rc::clone(shared);
    let handle = shared.borrow().app.on_animation_tick(60.0, move |_cx, _tick| {
        let mut animation = inside.borrow_mut();
        let Some(token) = animation.entrance.token() else {
            animation.ticker = None;
            return;
        };
        let elapsed = u32::try_from(animation.app.now().saturating_duration_since(animation.started).as_millis())
            .unwrap_or(u32::MAX);
        let ease = animation.spec.ease();
        let Some(frame) = animation.entrance.frame(token, elapsed, |progress| ease::milli(ease, progress)) else {
            animation.ticker = None;
            return;
        };
        paint_rows(&animation.rows, &frame, animation.spec.slide_dir());
        if !frame.running() {
            if let Some(token) = animation.exit_token.take() {
                let event = (animation.settle_event)(token);
                let _ = animation.proxy.send(crate::shell::runtime::RuntimeEvent::State(event));
                // The closed overlay keeps no row handles alive.
                animation.rows.clear();
            }
            animation.ticker = None;
        }
    });
    shared.borrow_mut().ticker = Some(handle);
}

#[cfg(test)]
mod tests {
    use super::{OverlayEntrance, arm_ticker};
    use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};
    use crate::shell::state::ShellEvent;
    use opentui::prelude::View;
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn enabled() -> crate::config::AnimationSpec {
        let surface = AnimationSurface::Menu;
        let mut settings = AnimationSettings::default();
        settings.set(surface, AnimationValue::Enabled(true));
        settings.set(surface, AnimationValue::Exit(true));
        settings.set(surface, AnimationValue::Ms(100));
        settings.set(surface, AnimationValue::ExitMs(100));
        settings.spec(surface)
    }

    #[test]
    fn a_menu_document_replacement_enters_and_exits_but_a_cursor_move_does_not() {
        let app = TestApp::new(80, 24);
        let proxy = app.proxy();
        let shared = Rc::new(RefCell::new(OverlayEntrance::new(&app, &proxy, enabled(), |token| {
            ShellEvent::MenuExitSettled { token }
        })));
        let rows = vec![View::new(&app), View::new(&app)];

        {
            let mut animation = shared.borrow_mut();
            assert!(animation.enter(rows.clone(), "menu:root".to_owned()), "the first document enters");
            assert!(!animation.enter(rows.clone(), "menu:root".to_owned()), "a cursor move keeps the document");
            assert!(animation.enter(rows.clone(), "menu:settings".to_owned()), "a replacement enters again");
            assert!(animation.exit(1, rows.clone()), "closing runs the exit");
            assert!(!animation.exit(1, rows), "one exit per token");
        }

        arm_ticker(&shared);
        assert!(shared.borrow().ticker.is_some(), "one ticker while it runs");
    }
}
