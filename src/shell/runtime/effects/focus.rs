//! Focus changes and the layers that follow them.

use super::super::ShellRuntime;
use crate::panes::layout::{LayoutEvent, PaneSide};
use crate::shell::state::{FocusTarget, WorkspaceRegion};
use opentui::prelude::App;

/// Move the keyboard to one side of a visible split.
///
/// The layout owns the active side; this keeps the key-closure gate in sync
/// and repaints the pane that just became active, because a hidden pane does
/// not keep its widgets current.
pub(crate) fn activate_pane(runtime: &mut ShellRuntime, app: &App, side: PaneSide) {
    // Idempotent: even a request the layout already satisfies must leave the
    // presentation layer on the requested side, because a pointer event may
    // have changed the layout without a Focus effect following it.
    let _ = runtime.layout.transition(LayoutEvent::Activate(side));
    runtime.pane_stops_gate.sync(runtime.layout.stops());
    runtime.present_active(app);
    runtime.sync_watch(app);
    // A pane can be activated while its tab is still loading, especially after
    // it was hidden and its worker events were dropped.
    runtime.resume_active_tab(app);
}

pub(crate) fn focus(runtime: &mut ShellRuntime, app: &App, target: FocusTarget) {
    runtime.publish_focus(target);
    let previous = runtime.view.focus_adapter().target();
    let active = runtime.active_side();
    runtime.view.set_focus(target, active);
    let sidebar = FocusTarget::Workspace(WorkspaceRegion::Sidebar);
    if target == sidebar && previous != sidebar {
        let current_location = runtime.active_pane_mut().tabs.browser().location().clone();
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
        let mode = runtime.state.toolbar_mode().cloned();
        runtime.active_pane_mut().top_bar.focus_toolbar(mode.as_ref());
    } else {
        runtime.active_pane_mut().top_bar.focus_toolbar(None);
    }
}
