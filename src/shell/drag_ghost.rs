//! The floating label that follows a drag.
//!
//! ## States
//!
//! One node, hidden until a drag passes its threshold, then positioned one cell
//! past the pointer and clamped inside the shell. It hides on every ending.
//!
//! ## Invariants
//!
//! - The label is derived from the drag count alone, so the widget never keeps
//!   a second copy of the gesture's state.
//! - The clamped position always leaves the whole label on screen.
//! - The label fill is the theme accent, with readable text on it.

use crate::shell::layout;
use crate::shell::theme_adapter::{from_open_color, to_open_color};
use opentui::prelude::{App, Color as OpenColor, Container, Edge, Text, Theme, View, Widget};

/// One drag label node.
pub(crate) struct DragGhost {
    view: View,
    text: Text,
}

impl DragGhost {
    /// Build the hidden node and its label.
    pub(crate) fn new(app: &App, theme: &Theme) -> Self {
        let (background, foreground) = ghost_colors(theme);
        let text = Text::new(app, "").selectable(false).fg(foreground);
        let view = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .size(1u32, 1u32)
            .bg(background)
            .padding_x(1)
            .z_index(30)
            .visible(false)
            .child(&text);
        Self { view, text }
    }

    /// The node to mount.
    pub(crate) fn widget(&self) -> &View {
        &self.view
    }

    /// Re-apply the theme colors.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        let (background, foreground) = ghost_colors(theme);
        self.view.bg(background);
        self.text.fg(foreground);
    }

    /// Paint the label one cell past `(column, row)`, or hide it for `None`.
    pub(crate) fn set(&self, ghost: Option<((u16, u16), u32)>, shell: &View) {
        let Some(((column, row), count)) = ghost else {
            self.view.visible(false);
            return;
        };
        let label = if count == 1 { "Moving 1 item".to_owned() } else { format!("Moving {count} items") };
        let rect = shell.rect();
        let screen_width = layout::screen_cell(f64::from(rect.width)).max(1);
        let screen_height = layout::screen_cell(f64::from(rect.height)).max(1);
        let label_width = u32::try_from(label.len()).unwrap_or(u32::MAX);
        let (width, left) = ghost_cells(column, label_width, screen_width);
        let top = u32::from(row).saturating_add(1).min(u32::from(screen_height).saturating_sub(1));
        self.text.set_text(label);
        self.view.position(Edge::Left, left).position(Edge::Top, top).size(width, 1u32).visible(true);
    }
}

/// The accent fill and its readable text color.
fn ghost_colors(theme: &Theme) -> (OpenColor, OpenColor) {
    let background = theme.accent;
    let foreground = from_open_color(theme.foreground).readable_on(from_open_color(background));
    (background, to_open_color(foreground))
}

/// The label width and left cell for one pointer column.
///
/// Two cells of padding and one past the pointer keep the label off the cell
/// it points at. A narrow shell caps the width to the shell, so the label can
/// never paint past the right edge.
fn ghost_cells(column: u16, label_width: u32, screen_width: u16) -> (u32, u32) {
    let screen_width = u32::from(screen_width.max(1));
    let width = label_width.saturating_add(2).min(screen_width);
    let max_left = screen_width.saturating_sub(width).saturating_sub(1);
    (width, u32::from(column).saturating_add(1).min(max_left))
}

#[cfg(test)]
mod tests {
    use super::{ghost_cells, ghost_colors};
    use crate::shell::theme_adapter::from_open_color;
    use opentui::prelude::Theme;

    #[test]
    fn the_ghost_uses_the_accent_fill_with_readable_text() {
        let theme = Theme::default();
        let (background, foreground) = ghost_colors(&theme);
        assert_eq!(background, theme.accent);
        assert!(
            from_open_color(foreground).contrast_ratio(from_open_color(background)) >= 4.5,
            "the label text stays readable on the accent"
        );
    }

    #[test]
    fn a_narrow_shell_caps_the_label_instead_of_overflowing() {
        let (width, left) = ghost_cells(5, 15, 6);
        assert!(width <= 6, "the label never exceeds the shell");
        assert!(left.saturating_add(width) <= 6, "the label ends inside the shell");
    }

    #[test]
    fn a_roomy_shell_places_the_label_one_cell_past_the_pointer() {
        assert_eq!(ghost_cells(0, 13, 80), (15, 1));
        assert_eq!(ghost_cells(40, 13, 80), (15, 41));
    }
}
