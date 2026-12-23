//! Shared container entrance and exit paint for the overlay views.
//!
//! The menu, context menu, and dialog animate only their container: the panel
//! root with the full axes and the fill scrim with fade only. Their inside rows
//! never animate, so there is no per-row span and no stagger. This adapter owns
//! the widget-facing half: it keeps the container roots, arms one animation
//! ticker, paints each frame, and reports the settling exit token back to the
//! shell state.
//!
//! `stagger` is ignored on these surfaces: the container is one item and always
//! runs with stagger 0.
//!
//! ## States
//!
//! - `Stable`: no transition. The container paints at rest.
//! - `Running`: one [`Entrance`](crate::shell::entrance::Entrance) transition
//!   under a token, either an entrance for a replaced document or an exit for a
//!   closing overlay.
//!
//! ## Events
//!
//! - `enter(document, container)`: the document changed or a running exit was
//!   cancelled, so start an entrance.
//! - `exit(token, container)`: the shell entered `Closing`, so start the exit
//!   once.
//! - `tick`: one 60 Hz frame. It settles the state and drops the ticker.
//!
//! ## Invariants
//!
//! - At most one ticker runs, and it is dropped on the tick that settles.
//! - A cursor move keeps the document key, so it never starts a transition.
//! - Only the panel and the fill scrim are painted. The panel keeps every
//!   axis; the scrim fades and never slides.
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

/// The container roots one overlay pass can paint.
///
/// `scrim` is present only when the scrim style fills, because a dim or absent
/// scrim never fades.
#[derive(Debug, Clone, Default)]
pub(crate) struct ContainerPaint {
    /// The panel root, painted with the full axes.
    pub(crate) panel: Option<View>,
    /// The fill scrim, painted with fade only.
    pub(crate) scrim: Option<View>,
}

/// One overlay container's animation.
#[derive(Debug)]
pub(crate) struct OverlayEntrance {
    entrance: Entrance<usize>,
    started: Instant,
    document: String,
    exit_token: Option<u64>,
    panel: Option<View>,
    scrim: Option<View>,
    ticker: Option<AnimationTick>,
    spec: AnimationSpec,
    settle_event: fn(u64) -> ShellEvent,
    app: App,
    proxy: AppProxy,
}

impl OverlayEntrance {
    /// Build a stable container animation for one surface.
    pub(crate) fn new(app: &App, proxy: &AppProxy, spec: AnimationSpec, settle_event: fn(u64) -> ShellEvent) -> Self {
        Self {
            entrance: Entrance::new(),
            started: app.now(),
            document: String::new(),
            exit_token: None,
            panel: None,
            scrim: None,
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
    ///
    /// A running exit is cancelled first: the overlay is open again, so its
    /// old exit ticker must not paint it away or clear its container.
    pub(crate) fn enter(&mut self, document: String, container: ContainerPaint) -> bool {
        self.panel = container.panel;
        self.scrim = container.scrim;
        if self.document == document && self.exit_token.is_none() {
            return false;
        }
        self.document = document;
        self.exit_token = None;
        self.start(true)
    }

    /// Start the exit for one closing token, once. Returns whether to arm.
    pub(crate) fn exit(&mut self, token: u64, container: ContainerPaint) -> bool {
        self.panel = container.panel;
        self.scrim = container.scrim;
        if self.exit_token == Some(token) {
            return false;
        }
        self.exit_token = Some(token);
        if !self.spec.exit() {
            // Exit off: the overlay closes at once instead of running the
            // reversed half.
            self.settle_now(token);
            return false;
        }
        let armed = self.start(false);
        if !armed {
            self.settle_now(token);
        }
        armed
    }

    /// Start the one-item span with stagger 0. Returns whether it runs.
    fn start(&mut self, entering: bool) -> bool {
        let spec = self.spec.with_stagger(0);
        if !spec.enabled() {
            self.entrance.cancel();
            return false;
        }
        let ids = vec![0usize];
        let token = if entering {
            self.entrance.replace(ids, Vec::new(), &spec)
        } else {
            self.entrance.replace(Vec::new(), ids, &spec)
        };
        if token.is_some() {
            self.started = self.app.now();
        }
        token.is_some()
    }

    /// Finish one closing run through the shell event path.
    fn settle_now(&mut self, token: u64) {
        self.entrance.cancel();
        let _ = self.proxy.send(crate::shell::runtime::RuntimeEvent::State((self.settle_event)(token)));
        self.exit_token = None;
    }

    /// Drop the transition and repaint the container at rest.
    pub(crate) fn clear(&mut self) {
        self.entrance.cancel();
        self.document.clear();
        self.exit_token = None;
        self.ticker = None;
        if let Some(panel) = &self.panel {
            panel.opacity(1.0).translate(0.0, 0.0);
        }
        if let Some(scrim) = &self.scrim {
            scrim.opacity(1.0);
        }
        self.panel = None;
        self.scrim = None;
    }
}

/// The travel for one half of the transition.
///
/// The half never flips the side: an exit retraces the entrance.
fn slide_offset(direction: SlideDir, travel: f64, leaving: bool) -> (f64, f64) {
    let half = if leaving { crate::shell::motion::Half::Leaving } else { crate::shell::motion::Half::Entering };
    crate::shell::motion::travel_offset(direction, travel, half)
}

/// Paint one container frame: the panel keeps every axis, the fill scrim only
/// fades.
fn paint_container(panel: Option<&View>, scrim: Option<&View>, frame: &Frame, direction: SlideDir) {
    let entering = frame.entering().first();
    let leaving = frame.leaving().first();
    if let Some(panel) = panel {
        if let Some(paint) = entering {
            panel.opacity(f32::from(paint.opacity()) / 100.0);
            let (x, y) = slide_offset(direction, f64::from(paint.translate()), false);
            panel.translate(x, y);
        } else if let Some(paint) = leaving {
            panel.opacity(f32::from(paint.opacity()) / 100.0);
            let (x, y) = slide_offset(direction, f64::from(paint.translate()), true);
            panel.translate(x, y);
        }
    }
    if let Some(scrim) = scrim
        && let Some(paint) = entering.or(leaving)
    {
        scrim.opacity(f32::from(paint.opacity()) / 100.0);
    }
}

/// Drive one overlay's container entrance or exit for a sync pass.
#[allow(clippy::too_many_arguments, reason = "one sync pass carries the slot, sink, surface, phase, and container")]
pub(crate) fn drive(
    slot: &mut Option<Rc<RefCell<OverlayEntrance>>>,
    app: &App,
    proxy: &AppProxy,
    spec: AnimationSpec,
    settle: fn(u64) -> ShellEvent,
    phase: crate::shell::state::OverlayPhase,
    document: String,
    container: ContainerPaint,
) {
    let shared = slot.get_or_insert_with(|| Rc::new(RefCell::new(OverlayEntrance::new(app, proxy, spec, settle))));
    shared.borrow_mut().set_spec(spec);
    let arm = {
        let mut animation = shared.borrow_mut();
        match phase {
            crate::shell::state::OverlayPhase::Closing { token } => animation.exit(token, container),
            crate::shell::state::OverlayPhase::Open => animation.enter(document, container),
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
        let direction = animation.spec.slide_dir();
        let Some(frame) = animation.entrance.frame(token, elapsed, |progress| ease::milli(ease, progress)) else {
            animation.ticker = None;
            return;
        };
        paint_container(animation.panel.as_ref(), animation.scrim.as_ref(), &frame, direction);
        if !frame.running() {
            if let Some(token) = animation.exit_token.take() {
                let event = (animation.settle_event)(token);
                let _ = animation.proxy.send(crate::shell::runtime::RuntimeEvent::State(event));
                // The closed overlay keeps no widget handles alive.
                animation.panel = None;
                animation.scrim = None;
            }
            animation.ticker = None;
        }
    });
    shared.borrow_mut().ticker = Some(handle);
}

#[cfg(test)]
mod tests {
    use super::{ContainerPaint, OverlayEntrance, arm_ticker};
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
        settings.set(surface, AnimationValue::Ms(100));
        settings.spec(surface)
    }

    #[test]
    fn a_document_replacement_enters_and_exits_but_a_cursor_move_does_not() {
        let app = TestApp::new(80, 24);
        let proxy = app.proxy();
        let shared = Rc::new(RefCell::new(OverlayEntrance::new(&app, &proxy, enabled(), |token| {
            ShellEvent::MenuExitSettled { token }
        })));
        let paint = ContainerPaint { panel: Some(View::new(&app)), scrim: None };

        {
            let mut animation = shared.borrow_mut();
            assert!(animation.enter("menu:root".to_owned(), paint.clone()), "the first document enters");
            assert!(!animation.enter("menu:root".to_owned(), paint.clone()), "a cursor move keeps the document");
            assert!(animation.enter("menu:settings".to_owned(), paint.clone()), "a replacement enters again");
            assert!(animation.exit(1, paint.clone()), "closing runs the exit");
            assert!(!animation.exit(1, paint), "one exit per token");
        }

        arm_ticker(&shared);
        assert!(shared.borrow().ticker.is_some(), "one ticker while it runs");
    }

    #[test]
    fn a_reenter_with_the_same_document_cancels_a_running_exit() {
        let app = TestApp::new(80, 24);
        let proxy = app.proxy();
        let shared = Rc::new(RefCell::new(OverlayEntrance::new(&app, &proxy, enabled(), |token| {
            ShellEvent::MenuExitSettled { token }
        })));
        let paint = ContainerPaint { panel: None, scrim: None };

        let mut animation = shared.borrow_mut();
        assert!(animation.enter("menu:root".to_owned(), paint.clone()), "the first document enters");
        assert!(animation.exit(7, paint.clone()), "closing starts the exit");
        assert_eq!(animation.exit_token, Some(7));
        assert!(animation.enter("menu:root".to_owned(), paint), "the same document re-enters after an exit");
        assert_eq!(animation.exit_token, None, "the stale exit token is cleared");

        let token = animation.entrance.token().expect("the entrance runs");
        let frame = animation.entrance.frame(token, 0, |progress| progress).expect("a frame");
        assert!(frame.leaving().is_empty(), "the exit was cancelled, not continued");
        assert!(!frame.entering().is_empty(), "the entrance is the running half");
    }
}
