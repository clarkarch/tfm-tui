//! Dialog layer and command-editor effects.

use super::super::ShellRuntime;
use crate::config::CustomCommandId;
use crate::shell::dialog::Dialog;
use crate::shell::state::ShellEvent;
use opentui::prelude::App;

pub(crate) fn changed(runtime: &mut ShellRuntime, app: &App) {
    if !super::scrim::sync(runtime, app) {
        runtime.sync_dialog(app);
        // A dialog opened from a menu replaces that layer on screen.
        runtime.sync_menu();
    }
}

pub(crate) fn closed(runtime: &mut ShellRuntime, app: &App) {
    runtime.hide_dialog();
    if !super::scrim::sync(runtime, app) {
        runtime.sync_menu();
    }
}

pub(crate) fn open_command_editor(runtime: &mut ShellRuntime, app: &App, id: Option<CustomCommandId>) {
    let command = id.and_then(|id| runtime.state.context_settings().command(id).cloned());
    runtime.open_command_editor(app, command);
}

pub(crate) fn open(runtime: &mut ShellRuntime, app: &App, dialog: Dialog) {
    for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
        runtime.apply_effect(app, effect);
    }
}
