//! Status transients and status-bar clicks.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::shell::status::{ProgressStage, StatusEffect, StatusEvent, StatusMessage};
use opentui::prelude::{App, Cx};
use std::time::Duration;

pub(crate) fn bar_click(runtime: &mut ShellRuntime, app: &App) {
    let event = match runtime.state.status_bar().click() {
        crate::config::StatusClick::None => return,
        crate::config::StatusClick::InvertSelection => BrowserEvent::InvertSelection,
        crate::config::StatusClick::ClearSelection => BrowserEvent::ClearSelection,
    };
    runtime.apply_browser_event(app, event);
}

pub(crate) fn bar_transient_expired(runtime: &mut ShellRuntime, app: &App, generation: u64) {
    apply_event(runtime, app, StatusEvent::TransientExpired(generation));
}

pub(crate) fn apply_event(runtime: &mut ShellRuntime, app: &App, event: StatusEvent) {
    let settings = runtime.state.status_bar();
    for effect in runtime.active_pane_mut().status.transition(event, settings) {
        match effect {
            StatusEffect::Repaint => runtime.sync_file_area(app),
            StatusEffect::Deadline(generation) => {
                cancel_timer(runtime, app);
                let proxy = runtime.proxy.clone();
                let ms = u64::from(runtime.state.status_bar().transient_ms());
                let side = runtime.active_side();
                runtime.active_pane_mut().status_timer = Some(app.set_timeout(Duration::from_millis(ms), move |_| {
                    let _ = proxy.send(super::super::RuntimeEvent::StatusBarTransientExpired { side, generation });
                }));
            }
        }
    }
}

/// Show one navigation transient, if navigation transients are enabled.
pub(crate) fn show_navigation_transient(runtime: &mut ShellRuntime, app: &App, target: String) {
    let settings = runtime.state.status_bar();
    if !settings.transient() || !settings.transient_navigation() {
        return;
    }
    apply_event(runtime, app, StatusEvent::TransientShown(StatusMessage::Navigation { target }));
}

/// Show the live drag count, keeping one message while the gesture lasts.
pub(crate) fn show_drag(runtime: &mut ShellRuntime, app: &App, count: u32) {
    let settings = runtime.state.status_bar();
    if !settings.transient() {
        return;
    }
    apply_event(runtime, app, StatusEvent::TransientShown(StatusMessage::Drag { count }));
}

/// Show or update the live progress line, if transients are enabled.
#[allow(dead_code, reason = "the progress wiring that calls this lands in a later stage")]
pub(crate) fn show_progress(runtime: &mut ShellRuntime, app: &App, stage: ProgressStage) {
    if !runtime.state.status_bar().transient() {
        return;
    }
    let message = StatusMessage::Progress { stage, frame: runtime.active_pane().spinner_frame };
    apply_event(runtime, app, StatusEvent::ProgressUpdated(message));
}

/// Advance the spinner frame of the live progress line, if transients are enabled.
#[allow(dead_code, reason = "the progress wiring that calls this lands in a later stage")]
pub(crate) fn tick_progress(runtime: &mut ShellRuntime, app: &App, frame: u8) {
    if !runtime.state.status_bar().transient() {
        return;
    }
    apply_event(runtime, app, StatusEvent::ProgressTick(frame));
}

/// Clear the live progress line; safe when nothing is live.
#[allow(dead_code, reason = "the progress wiring that calls this lands in a later stage")]
pub(crate) fn clear_progress(runtime: &mut ShellRuntime, app: &App) {
    apply_event(runtime, app, StatusEvent::ProgressFinished);
}

/// Return the bar to its summary after a gesture, if a drag owned it.
pub(crate) fn clear(runtime: &mut ShellRuntime, app: &App) {
    if !runtime.active_pane_mut().status.is_drag() {
        return;
    }
    apply_event(runtime, app, StatusEvent::TransientCleared);
}

/// Cancel the running status transient timer.
pub(crate) fn cancel_timer(runtime: &mut ShellRuntime, app: &App) {
    if let Some(timer) = runtime.active_pane_mut().status_timer.take() {
        app.cancel_timer(timer);
    }
}

/// One status event that only needs a `Cx` for the app.
pub(crate) fn click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    bar_click(runtime, cx.app());
}
