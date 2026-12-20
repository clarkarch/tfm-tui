//! Workspace layout and the terminal drawer.

use super::super::ShellRuntime;
use crate::config::UiStyle;
use crate::panes::layout::{LayoutEffect, LayoutEvent, PaneSide};
use crate::shell::layout::{PaneColumns, ShellLayout};
use crate::shell::menu_view::MenuPanelKind;
use crate::shell::state::{FocusTarget, MenuView as MenuState, WorkspaceRegion};
use opentui::prelude::App;

pub(crate) fn apply(runtime: &mut ShellRuntime, app: &App) {
    let viewport = runtime.state.viewport();
    let layout = ShellLayout::calculate(
        viewport,
        runtime.state.sidebar_width(),
        runtime.state.preview_open(),
        runtime.state.preview_width(),
        runtime.state.terminal().height(),
    );
    // The viewport fact is part of the layout state: below the minimum pane
    // width the split collapses visually but is not destroyed.
    let wide_enough = matches!(layout.file_columns(viewport, true), PaneColumns::Split { .. });
    let was_split = runtime.layout.split_visible();
    let was_active = runtime.layout.resolved_active();
    let effect = runtime.layout.transition(LayoutEvent::Viewport { wide_enough });
    let active = runtime.layout.resolved_active();
    runtime.pane_stops_gate.sync(runtime.layout.stops());
    if effect == LayoutEffect::FocusRepaired {
        // Focus repairs to the first pane while the stored active side stays.
        runtime.publish_focus(FocusTarget::Workspace(WorkspaceRegion::Files));
        runtime.view.set_focus(FocusTarget::Workspace(WorkspaceRegion::Files), PaneSide::First);
    } else if was_active != active {
        // Widening brings the stored active pane back. The gate above already
        // moved to it, so the published and native focus must follow in the
        // same update instead of routing keys to a pane the user cannot see.
        let target = runtime.state.focus_target();
        runtime.publish_focus(target);
        runtime.view.set_focus(target, active);
    }
    let split = runtime.layout.split_visible();
    if !split {
        // The second pane is hidden: its watch must not keep firing.
        runtime.pane_mut(PaneSide::Second).watch.shutdown(app);
    } else if !was_split {
        // The pane is visible again, so its stood-down watch re-arms from the
        // browser's current location instead of waiting for the next event,
        // and a tab left mid-load (a restored pane hidden by a narrow
        // viewport) resumes its read.
        runtime.in_pane(app, PaneSide::Second, true, |this| {
            this.sync_watch(app);
            this.resume_active_tab(app);
        });
    }
    runtime.view.apply_layout(layout, viewport, split);
    runtime.menu.apply_layout(viewport, menu_panel_kind(runtime.state.menu_view()));
    // A layout moves the file area, so its geometry, the status width, the top
    // bar, and the sidebar all have to follow in the same update. A keyboard
    // preview toggle takes this path with no further sync of its own.
    runtime.sync_file_area(app);
    if split {
        // Both panes are visible, so both must re-derive their geometry before
        // the next paint, not only whichever one happens to be active.
        let other = runtime.active_side().other();
        runtime.in_pane(app, other, true, |this| this.sync_file_area(app));
    }
}

/// Apply one interface style to every surface whose geometry or fill it changes.
pub(crate) fn ui_style(runtime: &mut ShellRuntime, app: &App, style: UiStyle) {
    runtime.view.apply_ui_style(style);
    runtime.menu.apply_ui_style(style);
    runtime.context_view.apply_ui_style(style);
    runtime.dialog_view.apply_ui_style(style);
    runtime.apply_toast_ui_style(app, style);
    // The file-area resting icon backdrop and the file geometry both depend on
    // the style. sync_file_area also resyncs the sidebar.
    runtime.sync_file_area(app);
    runtime.sync_menu();
    runtime.sync_dialog(app);
}

pub(crate) fn terminal_visibility(runtime: &mut ShellRuntime, app: &App, visible: bool) {
    runtime.view.set_terminal_visible(visible);
    // The session follows the drawer, but only a real close hangs up the
    // process group. Hiding the drawer later must not end a session.
    runtime.terminal.set_visible(visible);
    let notices = if visible {
        let cwd = terminal_cwd(runtime);
        runtime.terminal.open(cwd)
    } else {
        Vec::new()
    };
    let title = "Couldn't open the terminal";
    for notice in notices {
        runtime.push_error(app, &format!("{title}: {}", super::super::notify_ops::ended(&notice.message)));
    }
    runtime.view.set_terminal_title(&runtime.terminal.title());
    // The drawer changes the workspace height, so every scroll
    // viewport must re-derive its explicit height.
    runtime.sync_file_area(app);
}

/// Hide the drawer and tear its session down, for an explicit close.
pub(crate) fn terminal_close(runtime: &mut ShellRuntime, app: &App) {
    runtime.view.set_terminal_visible(false);
    runtime.terminal.set_visible(false);
    let notices = runtime.terminal.close();
    for notice in notices {
        runtime.push_error(
            app,
            &format!("Couldn't close the terminal: {}", super::super::notify_ops::ended(&notice.message)),
        );
    }
    runtime.view.set_terminal_title(&runtime.terminal.title());
    runtime.sync_file_area(app);
}

/// The shell's starting directory: the browser's folder, or `$HOME` for a
/// virtual location.
fn terminal_cwd(runtime: &ShellRuntime) -> std::path::PathBuf {
    terminal_start(
        runtime.active_pane().tabs.browser().location().as_path(),
        runtime.state.terminal().open_at_home(),
        home_directory(runtime),
    )
}

/// Choose the shell's starting directory from the browser location.
fn terminal_start(
    location: Option<&std::path::Path>,
    open_at_home: bool,
    home: std::path::PathBuf,
) -> std::path::PathBuf {
    if open_at_home {
        return home;
    }
    location.map_or(home.clone(), std::path::Path::to_path_buf)
}

/// The home directory, from the injected places environment or the process.
fn home_directory(runtime: &ShellRuntime) -> std::path::PathBuf {
    runtime
        .places_environment
        .as_ref()
        .map(|environment| environment.home().to_path_buf())
        .or_else(|| std::env::var_os("HOME").map(std::path::PathBuf::from))
        .unwrap_or_else(|| std::path::PathBuf::from("/"))
}

fn menu_panel_kind(view: Option<&MenuState>) -> MenuPanelKind {
    match view {
        Some(MenuState::Root { .. }) | None => MenuPanelKind::Root,
        Some(MenuState::Settings { .. }) => MenuPanelKind::Settings,
        Some(MenuState::Help) => MenuPanelKind::Help,
        Some(MenuState::About) => MenuPanelKind::About,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{TempTree, thumbnail_runtime};
    use super::terminal_start;
    use crate::panes::layout::{LayoutEvent, PaneSide};
    use crate::shell::state::ShellEvent;
    use opentui::testing::TestApp;
    use std::path::{Path, PathBuf};

    #[test]
    fn the_terminal_starts_at_home_or_the_browser_folder() {
        let home = PathBuf::from("/home/u");
        assert_eq!(terminal_start(Some(Path::new("/tmp/x")), false, home.clone()), PathBuf::from("/tmp/x"));
        assert_eq!(terminal_start(Some(Path::new("/tmp/x")), true, home.clone()), home);
        assert_eq!(terminal_start(None, false, home.clone()), home, "a virtual location falls back home");
    }

    #[test]
    fn widening_republishes_the_restored_active_pane() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.set_dual_pane(&app, true);
            let _ = runtime.layout.transition(LayoutEvent::Activate(PaneSide::Second));
            let _ = runtime.state.transition(ShellEvent::ViewportResized { width: 40, height: 24 });
        }
        super::apply(&mut runtime.borrow_mut(), &app);
        assert_eq!(
            runtime.borrow().layout.resolved_active(),
            PaneSide::First,
            "a narrow viewport resolves to the first pane"
        );
        assert_eq!(runtime.borrow().view.focused_file_side(), Some(PaneSide::First));

        let _ = runtime.borrow_mut().state.transition(ShellEvent::ViewportResized { width: 120, height: 24 });
        super::apply(&mut runtime.borrow_mut(), &app);
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::Second, "the stored active side returns");
        assert_eq!(
            runtime.borrow().view.focused_file_side(),
            Some(PaneSide::Second),
            "native focus follows the restored active pane"
        );
    }
}
