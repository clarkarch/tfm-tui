//! Context-menu layer effects.

use super::super::ShellRuntime;
use opentui::prelude::App;

pub(crate) fn changed(runtime: &mut ShellRuntime, app: &App) {
    runtime.sync_context_menu(app);
}

pub(crate) fn closed(runtime: &mut ShellRuntime, _app: &App) {
    runtime.hide_context_menu();
}
