//! Key capture, action routing, and plain shell state events.

use super::super::ShellRuntime;
use crate::config::writer::ConfigChange;
use crate::keys::action::Action;
use crate::keys::capture::CaptureEvent;
use crate::shell::state::ShellEvent;
use opentui::prelude::Cx;

pub(crate) fn state(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, event: &ShellEvent) {
    runtime.apply_state_event(cx, event.clone());
}

pub(crate) fn action(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, action: Action) {
    runtime.dispatch_action(cx, action);
}

pub(crate) fn key_change(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, change: &ConfigChange) {
    let effects = runtime.state.apply_config_change(change.clone());
    runtime.apply_shell_effects(cx, effects);
}

pub(crate) fn capture_press(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, shortcut: &str) {
    let effects = runtime.state.capture_press(shortcut.to_owned());
    runtime.apply_shell_effects(cx, effects);
}

pub(crate) fn capture(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, event: &CaptureEvent) {
    let effects = runtime.state.capture_resolve(event.clone());
    runtime.apply_shell_effects(cx, effects);
}
