//! Region bounds and the pointer press that claims one.
//!
//! A press claims the region under the pointer here. The release, the drag
//! machine, and the row handlers do their own work; this module only answers
//! "which region owns this cell" so a press that hit no widget can still move
//! the keyboard. Every claim carries the region, never a row: a navigation may
//! replace the listing under a press. The file region is two panes, so a press
//! resolves the pane by its own rectangle before anything resolves a row.

use super::ShellView;
use crate::panes::layout::PaneSide;
use crate::shell::layout::point_inside;
use crate::shell::runtime::RuntimeEvent;
use crate::shell::state::{ShellEvent, WorkspaceRegion};
use opentui::prelude::{AppProxy, MouseButton, MouseEventKind, View, Widget};

/// Both sides in paint order.
const SIDES: [PaneSide; 2] = [PaneSide::First, PaneSide::Second];

impl ShellView {
    /// Whether one cell sits inside the open terminal drawer.
    pub(crate) fn terminal_contains_point(&self, column: u16, row: u16) -> bool {
        self.terminal.is_visible() && point_inside(self.terminal.rect(), column, row)
    }

    /// The pane whose status bar holds one cell.
    pub(crate) fn status_contains_point(&self, column: u16, row: u16) -> Option<PaneSide> {
        if !self.status.enabled() {
            return None;
        }
        SIDES.into_iter().find(|side| {
            let files = self.file_area(*side);
            files.root.is_visible() && files.status.is_visible() && point_inside(files.status.rect(), column, row)
        })
    }

    /// Whether one cell sits inside the Places sidebar.
    pub(crate) fn sidebar_contains_point(&self, column: u16, row: u16) -> bool {
        self.sidebar.root.is_visible() && point_inside(self.sidebar.root.rect(), column, row)
    }

    /// The pane whose file region holds one cell, bars included.
    pub(crate) fn files_contains_point(&self, column: u16, row: u16) -> Option<PaneSide> {
        SIDES.into_iter().find(|side| {
            let files = self.file_area(*side);
            files.root.is_visible() && point_inside(files.root.rect(), column, row)
        })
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
/// region in the gesture instead. Each file pane claims itself, so a click in
/// the second pane also makes it the active one.
pub(super) fn attach_click_handlers(
    sidebar: &View,
    files: [&super::FileWidgets; 2],
    preview: &View,
    terminal: &View,
    proxy: &AppProxy,
) {
    let sidebar_proxy = proxy.clone();
    sidebar.on_click(move |_, _| {
        let _ = sidebar_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar)));
    });
    for files in files {
        // The widgets move between slots when a split closes, so the handler
        // reads the shared cell at event time instead of a captured side.
        let press_side = std::rc::Rc::clone(&files.side);
        let press_proxy = proxy.clone();
        files.root.on_mouse(move |_, event| {
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                let _ = press_proxy.send(RuntimeEvent::State(ShellEvent::FocusPane(press_side.get())));
            }
        });
        let click_side = std::rc::Rc::clone(&files.side);
        let click_proxy = proxy.clone();
        files.root.on_click(move |_, _| {
            let _ = click_proxy.send(RuntimeEvent::State(ShellEvent::FocusPane(click_side.get())));
        });
    }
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
