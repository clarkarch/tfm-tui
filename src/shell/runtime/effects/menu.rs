//! Floating menu layer effects.

use super::super::ShellRuntime;
use opentui::prelude::App;

pub(crate) fn page_changed(runtime: &mut ShellRuntime, _app: &App) {
    runtime.sync_menu();
}

pub(crate) fn changed(runtime: &mut ShellRuntime, app: &App) {
    let scrim = runtime.state.menu_view().is_some().then_some(crate::shell::menu_view::SCRIM_ALPHA);
    if runtime.icon_runtime.set_scrim_dim(scrim) {
        runtime.repaint_icon_surfaces(app);
    } else {
        runtime.sync_menu();
    }
}
