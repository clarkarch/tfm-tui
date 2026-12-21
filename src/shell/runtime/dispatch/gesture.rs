//! Pointer arms for the local drag gesture.

use super::super::ShellRuntime;
use opentui::prelude::{Cx, Modifiers};

pub(crate) fn press(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    index: usize,
    modifiers: Modifiers,
    column: u16,
    row: u16,
) {
    runtime.press(cx, index, modifiers, column, row);
}

pub(crate) fn drag(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.drag(cx, column, row);
}

pub(crate) fn release(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.release(cx, column, row);
}

/// One pane-edge auto-scroll tick.
pub(crate) fn edge_scroll(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.edge_scroll_tick(cx.app());
}

pub(crate) fn background_press(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.background_press(cx, column, row);
}

/// One uncovered left press: claim the region the pointer is over.
pub(crate) fn region_press(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.claim_region_press(cx, column, row);
}

pub(crate) fn background_drag(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.background_drag(cx, column, row);
}

pub(crate) fn background_release(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, column: u16, row: u16) {
    runtime.background_release(cx, column, row);
}

/// Escape, or another mode taking over: drop the gesture and its paint.
///
/// A live cancel already syncs the file area through its effects, so the
/// file area is only synced again for a non-live cancel.
pub(crate) fn cancel(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    let resized = runtime.resize_cancel(cx);
    let app = cx.app();
    let dragged = runtime.cancel_dnd(app);
    if !resized && !dragged {
        runtime.sync_file_area(app);
    }
}
