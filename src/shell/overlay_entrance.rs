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

/// One overlay's row and container animation.
#[derive(Debug)]
pub(crate) struct OverlayEntrance {
    entrance: Entrance<usize>,
    /// The one-item container entrance, always run with stagger 0.
    container: Entrance<usize>,
    container_token: Option<u64>,
    started: Instant,
    document: String,
    exit_token: Option<u64>,
    rows: Vec<View>,
    panel: Option<View>,
    scrim: Option<View>,
    ticker: Option<AnimationTick>,
    spec: AnimationSpec,
    /// The one global item ceiling.
    max_items: u32,
    settle_event: fn(u64) -> ShellEvent,
    app: App,
    proxy: AppProxy,
}

impl OverlayEntrance {
    /// Build a stable animation for one surface.
    pub(crate) fn new(app: &App, proxy: &AppProxy, spec: AnimationSpec, settle_event: fn(u64) -> ShellEvent) -> Self {
        Self {
            entrance: Entrance::new(),
            container: Entrance::new(),
            container_token: None,
            started: app.now(),
            document: String::new(),
            exit_token: None,
            rows: Vec::new(),
            panel: None,
            scrim: None,
            ticker: None,
            spec,
            max_items: crate::config::performance::ANIMATION_MAX_ITEMS_DEFAULT,
            settle_event,
            app: app.clone(),
            proxy: proxy.clone(),
        }
    }

    /// Adopt the live spec for this surface.
    pub(crate) fn set_spec(&mut self, spec: AnimationSpec) {
        self.spec = spec;
    }

    /// Adopt the global item ceiling.
    pub(crate) fn set_max_items(&mut self, max_items: u32) {
        self.max_items = max_items;
    }

    /// Start an entrance for a replaced document. Returns whether to arm.
    pub(crate) fn enter(&mut self, rows: Vec<View>, document: String, container: ContainerPaint) -> bool {
        self.rows = rows;
        self.panel = container.panel;
        self.scrim = container.scrim;
        if self.document == document {
            let ids: Vec<usize> = (0..self.rows.len()).collect();
            self.entrance.sync(ids);
            return false;
        }
        self.document = document;
        self.exit_token = None;
        let ids: Vec<usize> = (0..self.rows.len()).collect();
        let rows_run = if self.spec.runs_for(ids.len(), self.max_items) {
            self.entrance.replace(ids, Vec::new(), &self.spec).is_some()
        } else {
            self.entrance.cancel();
            false
        };
        let container_run = self.start_container(true);
        if rows_run || container_run {
            self.started = self.app.now();
            true
        } else {
            false
        }
    }

    /// Start the exit for one closing token, once. Returns whether to arm.
    pub(crate) fn exit(&mut self, token: u64, rows: Vec<View>, container: ContainerPaint) -> bool {
        self.rows = rows;
        self.panel = container.panel;
        self.scrim = container.scrim;
        if self.exit_token == Some(token) {
            let ids: Vec<usize> = (0..self.rows.len()).collect();
            self.entrance.sync(ids);
            return false;
        }
        self.exit_token = Some(token);
        if !self.spec.exit() {
            // Exit off: the overlay closes at once instead of running the
            // reversed half.
            self.entrance.cancel();
            self.container.cancel();
            self.container_token = None;
            let _ = self.proxy.send(crate::shell::runtime::RuntimeEvent::State((self.settle_event)(token)));
            self.exit_token = None;
            return false;
        }
        let ids: Vec<usize> = (0..self.rows.len()).collect();
        let rows_run = if self.spec.runs_for(ids.len(), self.max_items) {
            self.entrance.replace(Vec::new(), ids, &self.spec).is_some()
        } else {
            self.entrance.cancel();
            false
        };
        let container_run = self.start_container(false);
        if rows_run || container_run {
            self.started = self.app.now();
            true
        } else {
            // Nothing to paint: settle at once through the same event path.
            let _ = self.proxy.send(crate::shell::runtime::RuntimeEvent::State((self.settle_event)(token)));
            self.exit_token = None;
            false
        }
    }

    /// Start the one-item container entrance with stagger 0.
    fn start_container(&mut self, entering: bool) -> bool {
        if !self.spec.container() || !self.spec.runs_for(1, self.max_items) {
            self.container.cancel();
            self.container_token = None;
            return false;
        }
        let spec = self.spec.with_stagger(0);
        let ids = vec![0usize];
        let token = if entering {
            self.container.replace(ids, Vec::new(), &spec)
        } else {
            self.container.replace(Vec::new(), ids, &spec)
        };
        self.container_token = token;
        token.is_some()
    }

    /// Drop the transition and repaint every row and container at rest.
    pub(crate) fn clear(&mut self) {
        self.entrance.cancel();
        self.container.cancel();
        self.container_token = None;
        self.document.clear();
        self.exit_token = None;
        self.ticker = None;
        for row in &self.rows {
            row.opacity(1.0).translate(0.0, 0.0);
        }
        if let Some(panel) = &self.panel {
            panel.opacity(1.0).translate(0.0, 0.0);
        }
        if let Some(scrim) = &self.scrim {
            scrim.opacity(1.0);
        }
        self.rows.clear();
        self.panel = None;
        self.scrim = None;
    }
}

/// The travel for one half of the transition.
///
/// `Auto` keeps the overlay's anchored-from-the-right feel by resolving to
/// `Left`, whose offset starts on the right edge. The half never flips the
/// side: an exit retraces the entrance.
fn slide_offset(direction: SlideDir, travel: f64, leaving: bool) -> (f64, f64) {
    let direction = match direction {
        SlideDir::Auto => SlideDir::Left,
        explicit => explicit,
    };
    let half = if leaving { crate::shell::motion::Half::Leaving } else { crate::shell::motion::Half::Entering };
    crate::shell::motion::travel_offset(direction, travel, half)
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

/// Drive one overlay's entrance or exit for a sync pass.
#[allow(clippy::too_many_arguments, reason = "one sync pass carries the slot, sink, surface, phase, and rows")]
pub(crate) fn drive(
    slot: &mut Option<Rc<RefCell<OverlayEntrance>>>,
    app: &App,
    proxy: &AppProxy,
    spec: AnimationSpec,
    max_items: u32,
    settle: fn(u64) -> ShellEvent,
    phase: crate::shell::state::OverlayPhase,
    rows: Vec<View>,
    document: String,
    container: ContainerPaint,
) {
    let shared = slot.get_or_insert_with(|| Rc::new(RefCell::new(OverlayEntrance::new(app, proxy, spec, settle))));
    shared.borrow_mut().set_spec(spec);
    shared.borrow_mut().set_max_items(max_items);
    let arm = {
        let mut animation = shared.borrow_mut();
        match phase {
            crate::shell::state::OverlayPhase::Closing { token } => animation.exit(token, rows, container),
            crate::shell::state::OverlayPhase::Open => animation.enter(rows, document, container),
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
        if !animation.entrance.is_running() && !animation.container.is_running() {
            return;
        }
    }
    let inside = Rc::clone(shared);
    let handle = shared.borrow().app.on_animation_tick(60.0, move |_cx, _tick| {
        let mut animation = inside.borrow_mut();
        let elapsed = u32::try_from(animation.app.now().saturating_duration_since(animation.started).as_millis())
            .unwrap_or(u32::MAX);
        let ease = animation.spec.ease();
        let direction = animation.spec.slide_dir();
        let mut running = false;

        if let Some(token) = animation.entrance.token()
            && let Some(frame) = animation.entrance.frame(token, elapsed, |progress| ease::milli(ease, progress))
        {
            paint_rows(&animation.rows, &frame, direction);
            running |= frame.running();
        }

        if let Some(token) = animation.container_token
            && let Some(frame) = animation.container.frame(token, elapsed, |progress| ease::milli(ease, progress))
        {
            paint_container(animation.panel.as_ref(), animation.scrim.as_ref(), &frame, direction);
            running |= frame.running();
            if !frame.running() {
                animation.container_token = None;
            }
        }

        if !running {
            if let Some(token) = animation.exit_token.take() {
                let event = (animation.settle_event)(token);
                let _ = animation.proxy.send(crate::shell::runtime::RuntimeEvent::State(event));
                // The closed overlay keeps no widget handles alive.
                animation.rows.clear();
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
    fn a_menu_document_replacement_enters_and_exits_but_a_cursor_move_does_not() {
        let app = TestApp::new(80, 24);
        let proxy = app.proxy();
        let shared = Rc::new(RefCell::new(OverlayEntrance::new(&app, &proxy, enabled(), |token| {
            ShellEvent::MenuExitSettled { token }
        })));
        let rows = vec![View::new(&app), View::new(&app)];

        {
            let mut animation = shared.borrow_mut();
            let paint = ContainerPaint::default();
            assert!(animation.enter(rows.clone(), "menu:root".to_owned(), paint.clone()), "the first document enters");
            assert!(
                !animation.enter(rows.clone(), "menu:root".to_owned(), paint.clone()),
                "a cursor move keeps the document"
            );
            assert!(
                animation.enter(rows.clone(), "menu:settings".to_owned(), paint.clone()),
                "a replacement enters again"
            );
            assert!(animation.exit(1, rows.clone(), paint.clone()), "closing runs the exit");
            assert!(!animation.exit(1, rows, paint), "one exit per token");
        }

        arm_ticker(&shared);
        assert!(shared.borrow().ticker.is_some(), "one ticker while it runs");
    }

    #[test]
    fn the_container_runs_only_when_the_spec_asks() {
        let app = TestApp::new(80, 24);
        let proxy = app.proxy();
        let shared = Rc::new(RefCell::new(OverlayEntrance::new(&app, &proxy, enabled(), |token| {
            ShellEvent::MenuExitSettled { token }
        })));
        let rows = vec![View::new(&app)];
        let paint = ContainerPaint::default();

        {
            let mut animation = shared.borrow_mut();
            animation.enter(rows.clone(), "menu:root".to_owned(), paint.clone());
            assert!(!animation.container.is_running(), "container defaults off");
        }

        let mut settings = AnimationSettings::default();
        let surface = AnimationSurface::Menu;
        settings.set(surface, AnimationValue::Enabled(true));
        settings.set(surface, AnimationValue::Container(true));
        {
            let mut animation = shared.borrow_mut();
            animation.set_spec(settings.spec(surface));
            animation.enter(rows, "menu:settings".to_owned(), paint);
            assert!(animation.container.is_running(), "the panel enters with the rows");
        }
    }
}
