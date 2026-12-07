//! File-area pointer events and view scrolls.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::shell::state::{ShellEvent, WorkspaceRegion};
use opentui::prelude::{Cx, Modifiers};

pub(crate) fn click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: usize, modifiers: Modifiers) {
    // Tile and row clicks stop propagation, so the outside-click
    // fallback never sees them. Close a path editor or sort popup
    // here, but keep an open search box so result clicks and
    // typing can carry on.
    if runtime.state.toolbar_mode() != Some(&crate::shell::state::ToolbarMode::Search) {
        runtime.apply_state_event(cx, ShellEvent::CloseToolbar);
    }
    runtime.handle_file_click(cx, index, modifiers);
}

pub(crate) fn hover(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: Option<usize>) {
    // Motion inside one row, or a redundant enter, repaints nothing.
    if runtime.hovered == index {
        return;
    }
    runtime.hovered = index;
    runtime.sync_file_area(cx.app());
}

pub(crate) fn view_scrolled(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, view: crate::browser::ViewMode) {
    if runtime.browser.preferences().view == view {
        runtime.sync_file_view(cx.app());
    }
}

pub(crate) fn empty_click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    // The editor is a separate layer: leaving the mode alone would
    // keep it painted and inert. Cancel it (and drop a create
    // placeholder) before the empty click clears the selection.
    if runtime.state.inline_edit().is_some() {
        for effect in runtime.state.transition(ShellEvent::CancelInline) {
            runtime.apply_effect(cx.app(), effect);
        }
    }
    runtime.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
    runtime.apply_browser_event(cx.app(), BrowserEvent::EmptyAreaClick);
}
