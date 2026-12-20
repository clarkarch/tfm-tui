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
    runtime.open_command_editor_by_id(app, id);
}

pub(crate) fn open(runtime: &mut ShellRuntime, app: &App, dialog: Dialog) {
    for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
        runtime.apply_effect(app, effect);
    }
}
