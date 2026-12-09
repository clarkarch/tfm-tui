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

use crate::shell::layout;
use opentui::prelude::{App, Container, Edge, Text, Theme, View, Widget};

/// One drag label node.
pub(crate) struct DragGhost {
    view: View,
    text: Text,
}

impl DragGhost {
    /// Build the hidden node and its label.
    pub(crate) fn new(app: &App, theme: &Theme) -> Self {
        let text = Text::new(app, "").selectable(false).fg(theme.foreground);
        let view = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .size(1u32, 1u32)
            .bg(theme.surface)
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
        self.view.bg(theme.surface);
        self.text.fg(theme.foreground);
    }

    /// Paint the label one cell past `(column, row)`, or hide it for `None`.
    pub(crate) fn set(&self, ghost: Option<((u16, u16), u32)>, shell: &View) {
        let Some(((column, row), count)) = ghost else {
            self.view.visible(false);
            return;
        };
        let label = if count == 1 { "moving 1 item".to_owned() } else { format!("moving {count} items") };
        // Two cells of padding and one past the pointer, so the label never
        // covers the cell it points at.
        let width = u32::try_from(label.len()).unwrap_or(u32::MAX).saturating_add(2);
        let rect = shell.rect();
        let screen_width = layout::screen_cell(f64::from(rect.width)).max(1);
        let screen_height = layout::screen_cell(f64::from(rect.height)).max(1);
        let max_left = u32::from(screen_width).saturating_sub(width).saturating_sub(1).max(1);
        let left = u32::from(column).saturating_add(1).min(max_left);
        let top = u32::from(row).saturating_add(1).min(u32::from(screen_height).saturating_sub(1));
        self.text.set_text(label);
        self.view.position(Edge::Left, left).position(Edge::Top, top).size(width, 1u32).visible(true);
    }
}
