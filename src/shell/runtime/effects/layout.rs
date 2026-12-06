//! Workspace layout and the terminal drawer.

use super::super::ShellRuntime;
use crate::shell::layout::ShellLayout;
use crate::shell::menu_view::MenuPanelKind;
use crate::shell::state::MenuView as MenuState;
use opentui::prelude::App;

pub(crate) fn apply(runtime: &mut ShellRuntime, app: &App) {
    let layout = ShellLayout::calculate(
        runtime.state.viewport(),
        runtime.state.sidebar_width(),
        runtime.state.preview_open(),
        runtime.state.preview_width(),
    );
    runtime.view.apply_layout(layout);
    runtime.menu.apply_layout(runtime.state.viewport(), menu_panel_kind(runtime.state.menu_view()));
    runtime.sync_sidebar(app);
}

pub(crate) fn terminal_visibility(runtime: &mut ShellRuntime, app: &App, visible: bool) {
    runtime.view.set_terminal_visible(visible);
    // The drawer changes the workspace height, so every scroll
    // viewport must re-derive its explicit height.
    runtime.sync_file_area(app);
}

fn menu_panel_kind(view: Option<&MenuState>) -> MenuPanelKind {
    match view {
        Some(MenuState::Root { .. }) | None => MenuPanelKind::Root,
        Some(MenuState::Settings { .. }) => MenuPanelKind::Settings,
        Some(MenuState::Help) => MenuPanelKind::Help,
        Some(MenuState::About) => MenuPanelKind::About,
    }
}
