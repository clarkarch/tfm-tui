//! Pure anchor and hit-test geometry for the context-menu panel.
//!
//! No widgets live here: the view asks these helpers where the panel and its
//! submenu sit, and the outside-click handler asks whether a cell is inside.

use crate::config::{ContextMenuSettings, UiStyle};
use crate::shell::context_menu::ContextMenu;

/// The panel bounds inside the viewport.
#[must_use]
pub(crate) fn panel_bounds(
    menu: &ContextMenu,
    settings: &ContextMenuSettings,
    ui_style: UiStyle,
    viewport: (u16, u16),
) -> (u16, u16, u16, u16) {
    let width = ContextMenu::width().min(viewport.0);
    let rows = u16::try_from(menu.rows().len()).unwrap_or(u16::MAX);
    let height = rows.saturating_add(panel_chrome(menu, settings, ui_style)).min(viewport.1);
    let (column, row) = clamp_anchor(menu.anchor().0, menu.anchor().1, width, height, viewport);
    (column, row, width, height)
}

pub(super) fn panel_chrome(menu: &ContextMenu, settings: &ContextMenuSettings, ui_style: UiStyle) -> u16 {
    let border: u16 = if ui_style == UiStyle::Outline { 2 } else { 0 };
    let header: u16 = if settings.show_header() && !menu.title().is_empty() { 2 } else { 0 };
    border + 2 + header
}

/// The rows painted above the first menu row: the top border, the panel's top
/// padding, and the title block when it shows.
fn content_offset(menu: &ContextMenu, settings: &ContextMenuSettings, ui_style: UiStyle) -> u16 {
    let border = u16::from(ui_style == UiStyle::Outline);
    let header: u16 = if settings.show_header() && !menu.title().is_empty() { 2 } else { 0 };
    border + 1 + header
}

/// The painted window of main-panel rows: the content offset, the first
/// visible row, and how many rows fit.
pub(super) fn content_window(
    menu: &ContextMenu,
    settings: &ContextMenuSettings,
    ui_style: UiStyle,
    panel_height: u16,
) -> (u16, usize, usize) {
    let visible = usize::from(panel_height.saturating_sub(panel_chrome(menu, settings, ui_style)));
    let start = crate::shell::choice::window_start(menu.selected(), menu.rows().len(), visible);
    (content_offset(menu, settings, ui_style), start, visible)
}

/// The painted row of one full row index inside the window, clamped to it.
pub(super) fn painted_row(index: usize, start: usize, visible: usize) -> u16 {
    u16::try_from(index.saturating_sub(start).min(visible.saturating_sub(1))).unwrap_or(0)
}

/// The rows a nested flyout can show inside a clamped height: bottom padding
/// plus an outline border take the rest.
pub(super) fn flyout_window(selected: Option<usize>, rows: usize, height: u16, ui_style: UiStyle) -> (usize, usize) {
    let chrome: u16 = match ui_style {
        UiStyle::Solid => 1,
        UiStyle::Outline => 3,
    };
    let visible = usize::from(height.saturating_sub(chrome));
    (crate::shell::choice::window_start(selected, rows, visible), visible)
}

/// Whether a cell sits on the main panel or its submenu.
#[must_use]
pub(crate) fn menu_contains(
    menu: &ContextMenu,
    settings: &ContextMenuSettings,
    ui_style: UiStyle,
    viewport: (u16, u16),
    column: u16,
    row: u16,
) -> bool {
    let (panel_left, panel_top, width, panel_height) = panel_bounds(menu, settings, ui_style, viewport);
    if inside(panel_left, panel_top, width, panel_height, column, row) {
        return true;
    }
    let Some(submenu) = menu.submenu() else {
        return false;
    };
    let height = crate::shell::nested_menu::height(submenu.rows().len(), ui_style).min(viewport.1);
    let width = ContextMenu::submenu_width().min(viewport.0);
    let (offset, start, visible) = content_window(menu, settings, ui_style, panel_height);
    let parent = painted_row(submenu.parent(), start, visible);
    // Anchor from the clamped panel, not the raw pointer, so hit testing
    // follows the painted submenu near the right or bottom edge.
    let (left, top) = submenu_anchor(panel_left, panel_top.saturating_add(offset), parent, width, height, viewport);
    inside(left, top, width, height, column, row)
}

fn inside(left: u16, top: u16, width: u16, height: u16, column: u16, row: u16) -> bool {
    column >= left && column < left.saturating_add(width) && row >= top && row < top.saturating_add(height)
}

/// Clamps a menu anchor inside the viewport with a known panel size.
#[must_use]
pub(crate) fn clamp_anchor(column: u16, row: u16, width: u16, height: u16, viewport: (u16, u16)) -> (u16, u16) {
    let width = width.min(viewport.0);
    let column = column.min(viewport.0.saturating_sub(width));
    let row = row.min(viewport.1.saturating_sub(height));
    (column, row)
}

/// Places a sibling submenu next to its parent row and flips when needed.
/// `parent` is the parent row's painted offset inside the panel.
#[must_use]
pub(crate) fn submenu_anchor(
    column: u16,
    row: u16,
    parent: u16,
    width: u16,
    height: u16,
    viewport: (u16, u16),
) -> (u16, u16) {
    let width = width.min(viewport.0);
    // The flyout sticks to the parent panel: no gap column between them.
    let right = column.saturating_add(width);
    let column = if right.saturating_add(width) > viewport.0 { column.saturating_sub(width) } else { right };
    let row = row.saturating_add(parent);
    (column, row.min(viewport.1.saturating_sub(height)))
}
