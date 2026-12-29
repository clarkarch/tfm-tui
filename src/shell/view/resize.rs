//! The one-cell handles that resize the shell regions.
//!
//! ## States
//!
//! Each handle is either shown at its edge cell or hidden. The master gate is
//! the `[behavior] resize-edges` setting; a sidebar or preview handle is also
//! hidden when the viewport cannot show that region at all.
//!
//! ## Events
//!
//! A left press on a handle sends `ResizePress`, motion sends `ResizeDrag`, and
//! the release sends `ResizeRelease`. The framework captures the pressed handle,
//! so drag and release keep reaching it after the pointer leaves the cell, and
//! hover stops updating until the release re-targets it.
//!
//! ## Invariants
//!
//! - The handles are siblings of the regions, so an edge stays draggable when
//!   its region is hidden.
//! - The side handles are mounted last in the workspace and the terminal
//!   handle above the drawer, so each paints and hits before its region.
//! - A press never reaches the region below, moves focus, or clears selection.
//! - The terminal handle leaves the close slot uncovered while the drawer is
//!   open.

use super::ShellView;
use crate::panes::layout::PaneSide;
use crate::shell::layout::{PaneColumns, ShellLayout, ShellViewport};
use crate::shell::resize::ResizeEdge;
use crate::shell::runtime::RuntimeEvent;
use opentui::prelude::{
    App, AppProxy, Color, Container, Edge, MouseButton, MouseEventKind, MousePointer, View, Widget,
};
use std::cell::Cell;
use std::rc::Rc;

/// The three mounted edge handles.
pub(super) struct ResizeHandles {
    proxy: AppProxy,
    sidebar: View,
    preview: View,
    terminal: View,
    /// The master `resize-edges` gate.
    enabled: Cell<bool>,
    /// Whether the viewport can show the sidebar at all.
    sidebar_allowed: Cell<bool>,
    /// Whether the viewport can show the preview at all.
    preview_allowed: Cell<bool>,
    /// The edge under the pointer, for repainting the tint on a theme change.
    hovered: Rc<Cell<Option<ResizeEdge>>>,
    /// The faint accent fill an active handle paints.
    tint: Rc<Cell<Color>>,
    /// The close-slot underlay the terminal edge tints too, so the close glyph
    /// highlights with the rest of its row.
    terminal_tint: View,
    /// Whether the terminal edge is active, so its close glyph re-rasters with
    /// the tinted fill.
    terminal_tinted: Rc<Cell<bool>>,
}

impl ResizeHandles {
    pub(super) fn new(app: &App, proxy: &AppProxy, terminal_tint: &View) -> Self {
        let hovered = Rc::new(Cell::new(None));
        let tint = Rc::new(Cell::new(app.theme().accent.with_alpha(64)));
        let terminal_tinted = Rc::new(Cell::new(false));
        let sidebar = build_handle(
            app,
            proxy,
            ResizeEdge::Sidebar,
            Rc::clone(&hovered),
            Rc::clone(&tint),
            None,
            Rc::clone(&terminal_tinted),
        );
        let preview = build_handle(
            app,
            proxy,
            ResizeEdge::Preview,
            Rc::clone(&hovered),
            Rc::clone(&tint),
            None,
            Rc::clone(&terminal_tinted),
        );
        let terminal = build_handle(
            app,
            proxy,
            ResizeEdge::Terminal,
            Rc::clone(&hovered),
            Rc::clone(&tint),
            Some(terminal_tint.clone()),
            Rc::clone(&terminal_tinted),
        );
        Self {
            proxy: proxy.clone(),
            sidebar,
            preview,
            terminal,
            enabled: Cell::new(true),
            sidebar_allowed: Cell::new(true),
            preview_allowed: Cell::new(true),
            hovered,
            tint,
            terminal_tint: terminal_tint.clone(),
            terminal_tinted,
        }
    }

    /// Whether the terminal edge is active right now.
    pub(super) fn terminal_tinted(&self) -> bool {
        self.terminal_tinted.get()
    }

    /// Mount the side handles after every workspace region.
    pub(super) fn attach_workspace(&self, workspace: &View) {
        workspace.add(&self.sidebar);
        workspace.add(&self.preview);
    }

    /// Mount the terminal handle above the drawer, wherever the drawer sits.
    pub(super) fn attach_root(&self, root: &View) {
        root.add(&self.terminal);
    }

    /// One mounted handle.
    pub(super) fn handle(&self, edge: ResizeEdge) -> &View {
        match edge {
            ResizeEdge::Sidebar => &self.sidebar,
            ResizeEdge::Preview => &self.preview,
            ResizeEdge::Terminal => &self.terminal,
        }
    }

    /// Move and size one handle, remembering whether the layout allows it.
    fn place(&self, edge: ResizeEdge, column: u16, row: u16, width: u16, height: u16, allowed: bool) {
        match edge {
            ResizeEdge::Sidebar => self.sidebar_allowed.set(allowed),
            ResizeEdge::Preview => self.preview_allowed.set(allowed),
            ResizeEdge::Terminal => {}
        }
        let handle = self.handle(edge);
        handle
            .position(Edge::Left, u32::from(column))
            .position(Edge::Top, u32::from(row))
            .size(u32::from(width), u32::from(height));
    }

    /// Apply the master gate and every layout allowance to the three handles.
    fn sync_visibility(&self) {
        let enabled = self.enabled.get();
        let sidebar_visible = enabled && self.sidebar_allowed.get();
        let preview_visible = enabled && self.preview_allowed.get();
        self.sidebar.visible(sidebar_visible);
        self.preview.visible(preview_visible);
        self.terminal.visible(enabled);
        if !sidebar_visible {
            self.unhover(ResizeEdge::Sidebar);
        }
        if !preview_visible {
            self.unhover(ResizeEdge::Preview);
        }
        if !enabled {
            self.unhover(ResizeEdge::Terminal);
        }
    }

    /// The edge currently painted as hovered, for a mounted test.
    #[cfg(test)]
    pub(crate) fn hovered_edge(&self) -> Option<ResizeEdge> {
        self.hovered.get()
    }

    /// Apply the master `resize-edges` gate.
    pub(super) fn set_enabled(&self, enabled: bool) {
        self.enabled.set(enabled);
        self.sync_visibility();
    }

    /// Clear one edge's hover paint when its handle becomes hidden.
    fn unhover(&self, edge: ResizeEdge) {
        if self.hovered.get() != Some(edge) {
            return;
        }
        self.hovered.set(None);
        self.handle(edge).bg(Color::TRANSPARENT);
        if edge == ResizeEdge::Terminal {
            self.terminal_tint.bg(Color::TRANSPARENT);
            self.terminal_tinted.set(false);
            let _ = self.proxy.send(RuntimeEvent::TerminalGripHover);
        }
    }

    /// Recolor the active tint and repaint a hovered handle.
    pub(super) fn apply_theme(&self, resolved: &crate::theme::ResolvedTheme) {
        let tint = crate::shell::theme_adapter::to_open_color(resolved.accent).with_alpha(64);
        self.tint.set(tint);
        if let Some(edge) = self.hovered.get() {
            self.handle(edge).bg(tint);
            if edge == ResizeEdge::Terminal {
                self.terminal_tint.bg(tint);
            }
        }
    }
}

fn build_handle(
    app: &App,
    proxy: &AppProxy,
    edge: ResizeEdge,
    hovered: Rc<Cell<Option<ResizeEdge>>>,
    tint: Rc<Cell<Color>>,
    tint_target: Option<View>,
    terminal_tinted: Rc<Cell<bool>>,
) -> View {
    let pointer = match edge {
        ResizeEdge::Sidebar | ResizeEdge::Preview => MousePointer::EW_RESIZE,
        ResizeEdge::Terminal => MousePointer::NS_RESIZE,
    };
    let view = View::new(app).absolute().width(1).height(1).bg(Color::TRANSPARENT).mouse_pointer(pointer);
    let mouse_proxy = proxy.clone();
    view.on_mouse(move |cx, event| match event.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            cx.stop_propagation();
            cx.prevent_default();
            let _ = mouse_proxy.send(RuntimeEvent::ResizePress { edge, column: event.x, row: event.y });
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            cx.stop_propagation();
            let _ = mouse_proxy.send(RuntimeEvent::ResizeDrag { column: event.x, row: event.y });
        }
        MouseEventKind::Up(MouseButton::Left) => {
            cx.stop_propagation();
            let _ = mouse_proxy.send(RuntimeEvent::ResizeRelease { column: event.x, row: event.y });
        }
        _ => {}
    });
    // The terminal edge also tints the close slot's underlay, so the X
    // highlights with the row. Every other edge tints only itself.
    let paints_underlay = tint_target.is_some();
    let underlay = tint_target.unwrap_or_else(|| view.clone());
    let hover_view = view.clone();
    let hover_proxy = proxy.clone();
    view.on_hover(move |_, is_hovered| {
        let color = if is_hovered {
            hovered.set(Some(edge));
            tint.get()
        } else {
            if hovered.get() == Some(edge) {
                hovered.set(None);
            }
            Color::TRANSPARENT
        };
        hover_view.bg(color);
        if paints_underlay {
            underlay.bg(color);
        }
        // The close glyph is a flattened raster, so its fill must be re-baked
        // instead of showing the underlay through it.
        if edge == ResizeEdge::Terminal {
            terminal_tinted.set(is_hovered);
            let _ = hover_proxy.send(RuntimeEvent::TerminalGripHover);
        }
    });
    view
}

impl ShellView {
    /// Apply the master `resize-edges` gate without moving any handle.
    pub(crate) fn set_resize_enabled(&self, enabled: bool) {
        self.resize.set_enabled(enabled);
    }

    /// Place every handle on its region edge.
    pub(super) fn apply_resize_layout(&self, layout: ShellLayout, viewport: ShellViewport, split: bool) {
        self.last_layout.set(Some((layout, viewport, split)));
        let notice = u16::from(self.notice.is_shown());
        let terminal_open = self.terminal.is_visible();
        let drawer_rows = if terminal_open && !self.terminal_inside { layout.terminal_height() } else { 0 };
        let workspace_height = viewport.height.saturating_sub(notice).saturating_sub(drawer_rows);

        let sidebar_allowed = ShellLayout::sidebar_fits(viewport);
        if sidebar_allowed {
            let column = if layout.shows_sidebar() { layout.sidebar_width().saturating_sub(1) } else { 0 };
            self.resize.place(ResizeEdge::Sidebar, column, 0, 1, workspace_height, true);
        } else {
            self.resize.place(ResizeEdge::Sidebar, 0, 0, 0, 0, false);
        }

        let preview_allowed = ShellLayout::preview_fits(viewport);
        if preview_allowed {
            let column = if layout.shows_preview() {
                viewport.width.saturating_sub(layout.preview_width())
            } else {
                viewport.width.saturating_sub(1)
            };
            self.resize.place(ResizeEdge::Preview, column, 0, 1, workspace_height, true);
        } else {
            self.resize.place(ResizeEdge::Preview, 0, 0, 0, 0, false);
        }

        // A closed drawer keeps one grab cell so the status bar stays clickable.
        let (left, width) = if terminal_open { self.terminal_extent(layout, viewport, split) } else { (0, 1) };
        // The terminal handle is a root child, so its row is a screen row.
        let row = viewport.height.saturating_sub(if terminal_open { layout.terminal_height() } else { 1 });
        let close = if terminal_open { self.terminal_grip_inset() } else { 0 };
        self.resize.place(ResizeEdge::Terminal, left, row, width.saturating_sub(close), 1, true);
        self.resize.sync_visibility();
    }

    /// The cells the terminal grip leaves for the close button.
    ///
    /// The header sits inside the drawer's border and horizontal padding, so
    /// the close slot is not flush with the drawer's right edge.
    fn terminal_grip_inset(&self) -> u16 {
        let border = u16::from(matches!(self.ui_style, crate::config::UiStyle::Outline));
        super::TERMINAL_CLOSE_SLOT.width().saturating_add(1).saturating_add(border)
    }

    /// The left cell and width of the mounted terminal drawer.
    fn terminal_extent(&self, layout: ShellLayout, viewport: ShellViewport, split: bool) -> (u16, u16) {
        if !self.terminal_inside {
            return (0, viewport.width);
        }
        let columns = layout.file_columns(viewport, split);
        let sidebar = if layout.shows_sidebar() { layout.sidebar_width() } else { 0 };
        let (left, width) = match columns {
            PaneColumns::Single { width } => (sidebar, width),
            PaneColumns::Split { left, right } => match self.terminal_side {
                PaneSide::First => (sidebar, left),
                PaneSide::Second => {
                    (sidebar.saturating_add(left).saturating_add(super::super::layout::PANE_GUTTER), right)
                }
            },
        };
        // An Outline drawer paints a one-cell border on each side. The grip is
        // a child of the drawer, so it starts inside the left border and gives
        // that cell back instead of overhanging it.
        let border = u16::from(matches!(self.ui_style, crate::config::UiStyle::Outline));
        grip_extent(left, width, border)
    }
}

/// The grip extent inside one drawer region, inset by the Outline border.
fn grip_extent(left: u16, width: u16, border: u16) -> (u16, u16) {
    (left.saturating_add(border), width.saturating_sub(border))
}

#[cfg(test)]
mod tests {
    use super::{ResizeHandles, grip_extent};
    use crate::shell::resize::ResizeEdge;
    use opentui::prelude::{AppProxy, Container, Edge, MouseEventKind, View, Widget};
    use opentui::testing::TestApp;

    #[test]
    fn the_grip_stays_inside_an_outline_border() {
        assert_eq!(grip_extent(10, 40, 0), (10, 40), "Solid has no border to clear");
        assert_eq!(grip_extent(10, 40, 1), (11, 39), "Outline moves the grip one cell right");
    }

    #[test]
    fn hiding_the_handles_clears_their_hover_paint() {
        let app = TestApp::new(40, 10);
        let proxy: AppProxy = app.proxy();
        let close_tint = View::new(&app).absolute().position(Edge::Left, 0u32).position(Edge::Top, 0u32).size(4, 1);
        let root = app.root();
        root.add(&close_tint);
        let handles = ResizeHandles::new(&app, &proxy, &close_tint);
        handles.attach_workspace(&root);
        root.add(&handles.terminal);
        handles.place(ResizeEdge::Terminal, 0, 0, 4, 1, true);
        handles.sync_visibility();
        let _ = app.render();

        app.mouse(MouseEventKind::Moved, 1, 0);
        let _ = app.render();
        assert_eq!(handles.hovered_edge(), Some(ResizeEdge::Terminal));
        assert!(handles.terminal_tinted());

        handles.set_enabled(false);
        assert_eq!(handles.hovered_edge(), None, "the hidden handle drops its hover");
        assert!(!handles.terminal_tinted(), "the close underlay loses the tint");
        handles.set_enabled(true);
        assert_eq!(handles.hovered_edge(), None, "showing it again does not restore a stale hover");
        handles.place(ResizeEdge::Terminal, 0, 0, 4, 1, true);
        handles.sync_visibility();
        assert_eq!(handles.hovered_edge(), None);
        handles.set_enabled(false);
        assert!(!handles.terminal.is_visible());
    }
}
