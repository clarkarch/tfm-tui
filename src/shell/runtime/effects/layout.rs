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
    // A layout moves the file area, so its geometry, the status width, the top
    // bar, and the sidebar all have to follow in the same update. A keyboard
    // preview toggle takes this path with no further sync of its own.
    runtime.sync_file_area(app);
}

pub(crate) fn terminal_visibility(runtime: &mut ShellRuntime, app: &App, visible: bool) {
    runtime.view.set_terminal_visible(visible);
    // The host follows the drawer, so a closed drawer is never a drop target.
    runtime.terminal_host = Box::new(super::super::terminal::PlaceholderTerminal::new(visible));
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
