//! Focus changes and the layers that follow them.

use super::super::ShellRuntime;
use crate::shell::state::{FocusTarget, WorkspaceRegion};
use opentui::prelude::App;

pub(crate) fn focus(runtime: &mut ShellRuntime, app: &App, target: FocusTarget) {
    runtime.publish_focus(target);
    let previous = runtime.view.focus_adapter().target();
    runtime.view.set_focus(target);
    let sidebar = FocusTarget::Workspace(WorkspaceRegion::Sidebar);
    if target == sidebar && previous != sidebar {
        let current_location = runtime.browser.location().clone();
        let effects = runtime.places.transition(crate::places::Event::FocusTaken { current_location });
        runtime.apply_places_effects(app, effects);
    } else if previous == sidebar && target != sidebar {
        let effects = runtime.places.transition(crate::places::Event::FocusLeft);
        runtime.apply_places_effects(app, effects);
    }
    if target == FocusTarget::Menu {
        runtime.sync_menu();
    }
    if target == FocusTarget::ContextMenu {
        runtime.sync_context_menu(app);
    }
    if target == FocusTarget::InlineEdit {
        runtime.focus_inline();
    }
    if target == FocusTarget::Terminal {
        runtime.terminal.focus();
    }
    if target == FocusTarget::Toolbar {
        runtime.top_bar.focus_toolbar(runtime.state.toolbar_mode());
    } else {
        runtime.top_bar.focus_toolbar(None);
    }
}
