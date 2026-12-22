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
    let (panel_left, panel_top, width, height) = panel_bounds(menu, settings, ui_style, viewport);
    if inside(panel_left, panel_top, width, height, column, row) {
        return true;
    }
    let Some(submenu) = menu.submenu() else {
        return false;
    };
    let height = crate::shell::nested_menu::height(submenu.rows().len(), ui_style);
    let width = ContextMenu::submenu_width().min(viewport.0);
    // Anchor from the clamped panel, not the raw pointer, so hit testing
    // follows the painted submenu near the right or bottom edge.
    let (left, top) = submenu_anchor(panel_left, panel_top, submenu.parent(), width, height, viewport);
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
#[must_use]
pub(crate) fn submenu_anchor(
    column: u16,
    row: u16,
    parent: usize,
    width: u16,
    height: u16,
    viewport: (u16, u16),
) -> (u16, u16) {
    let width = width.min(viewport.0);
    // The flyout sticks to the parent panel: no gap column between them.
    let right = column.saturating_add(width);
    let column = if right.saturating_add(width) > viewport.0 { column.saturating_sub(width) } else { right };
    let row = row.saturating_add(u16::try_from(parent).unwrap_or(0));
    (column, row.min(viewport.1.saturating_sub(height)))
}
