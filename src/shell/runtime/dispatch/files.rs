//! File-area pointer events and view scrolls.

use super::super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::shell::state::{ShellEvent, WorkspaceRegion};
use opentui::prelude::Cx;

pub(crate) fn hover(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: Option<usize>) {
    // Motion inside one row, or a redundant enter, repaints nothing.
    if runtime.active_pane_mut().hovered == index {
        return;
    }
    runtime.active_pane_mut().hovered = index;
    runtime.sync_file_area(cx.app());
}

pub(crate) fn view_scrolled(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, view: crate::browser::ViewMode) {
    if runtime.active_pane_mut().tabs.browser().preferences().view == view {
        runtime.sync_file_view(cx.app());
        runtime.edge_scrolled(cx.app());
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
    // A background press is already a live band when this click lands, and the
    // band's own release decides between a clear and a marquee commit. Clearing
    // here as well would wipe the selection the band just made.
    //
    // A terminal drag has left the local gesture (the offer cleared it) while
    // its session payload and the drop still read the selection, so the same
    // click must not wipe that either.
    if runtime.gesture_live() || runtime.dnd.session_payload().is_some() {
        return;
    }
    runtime.apply_browser_event(cx.app(), BrowserEvent::EmptyAreaClick);
}
