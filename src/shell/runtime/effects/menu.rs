//! Floating menu layer effects.

use super::super::ShellRuntime;
use opentui::prelude::App;

pub(crate) fn page_changed(runtime: &mut ShellRuntime, _app: &App) {
    runtime.sync_menu();
}

pub(crate) fn changed(runtime: &mut ShellRuntime, app: &App) {
    if !super::scrim::sync(runtime, app) {
        runtime.sync_menu();
    }
}
