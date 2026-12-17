//! Region bounds and the pointer press that claims one.
//!
//! A press claims the region under the pointer here. The release, the drag
//! machine, and the row handlers do their own work; this module only answers
//! "which region owns this cell" so a press that hit no widget can still move
//! the keyboard. Every claim carries the region, never a row: a navigation may
//! replace the listing under a press.

use super::ShellView;
use crate::shell::layout::point_inside;
use crate::shell::runtime::RuntimeEvent;
use crate::shell::state::{ShellEvent, WorkspaceRegion};
use opentui::prelude::{AppProxy, MouseButton, MouseEventKind, View, Widget};

impl ShellView {
    /// Whether one cell sits inside the open terminal drawer.
    pub(crate) fn terminal_contains_point(&self, column: u16, row: u16) -> bool {
        self.terminal.is_visible() && point_inside(self.terminal.rect(), column, row)
    }

    /// Whether one cell sits inside the status bar.
    pub(crate) fn status_contains_point(&self, column: u16, row: u16) -> bool {
        self.status.enabled() && self.files.status.is_visible() && point_inside(self.files.status.rect(), column, row)
    }

    /// Whether one cell sits inside the Places sidebar.
    pub(crate) fn sidebar_contains_point(&self, column: u16, row: u16) -> bool {
        self.sidebar.root.is_visible() && point_inside(self.sidebar.root.rect(), column, row)
    }

    /// Whether one cell sits inside the file region, bars included.
    pub(crate) fn files_contains_point(&self, column: u16, row: u16) -> bool {
        self.files.root.is_visible() && point_inside(self.files.root.rect(), column, row)
    }

    /// Whether one cell sits inside the preview pane.
    pub(crate) fn preview_contains_point(&self, column: u16, row: u16) -> bool {
        self.preview.root().is_visible() && point_inside(self.preview.root().rect(), column, row)
    }
}

/// Attach the per-region press and click claims.
///
/// A press claims the region so focus moves even when it lands on a surface
/// with no handler of its own (the empty-state message, the directory bar, the
/// padding). A row press stops propagation before reaching here and claims the
/// region in the gesture instead.
pub(super) fn attach_click_handlers(sidebar: &View, files: &View, preview: &View, terminal: &View, proxy: &AppProxy) {
    let sidebar_proxy = proxy.clone();
    sidebar.on_click(move |_, _| {
        let _ = sidebar_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar)));
    });
    let files_press_proxy = proxy.clone();
    files.on_mouse(move |_, event| {
        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            let _ = files_press_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Files)));
        }
    });
    let files_proxy = proxy.clone();
    files.on_click(move |_, _| {
        let _ = files_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Files)));
    });
    let preview_proxy = proxy.clone();
    preview.on_click(move |_, _| {
        let _ = preview_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Preview)));
    });
    // The drawer can be a child of the file region, so a press inside it must
    // not also claim file focus on the way up.
    let terminal_press_proxy = proxy.clone();
    terminal.on_mouse(move |cx, event| {
        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            cx.stop_propagation();
            let _ = terminal_press_proxy.send(RuntimeEvent::State(ShellEvent::FocusTerminal));
        }
    });
    let terminal_proxy = proxy.clone();
    terminal.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = terminal_proxy.send(RuntimeEvent::State(ShellEvent::FocusTerminal));
    });
}
