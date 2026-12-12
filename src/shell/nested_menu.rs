//! The one nested menu panel.
//!
//! The right-click flyout and any popup nested inside a dialog share this
//! chrome, row shape, height, and paint so they cannot drift apart.
//!
//! ## Invariants
//!
//! - No top padding: the first row lines up with the row that opened it.
//! - One bottom padding row, plus a full border in outline mode.
//! - Rows are one cell high with a one-cell inset and a one-cell gap.
//! - The panel is absolute; the caller owns its position and viewport clamp.

use crate::config::UiStyle;
use crate::theme::ResolvedTheme;
use opentui::prelude::{Align, Alignment, App, BorderStyle, Container, Edge, Length, Sides, Text, View, Widget};

/// One nested row's mounted widgets.
pub(crate) struct NestedRow {
    /// The full-width hit area.
    pub(crate) root: View,
    /// The growing label.
    pub(crate) label: Text,
    /// The right-aligned hint.
    pub(crate) hint: Text,
}

/// An empty nested panel: absolute, rounded, with bottom padding only.
pub(crate) fn panel(app: &App) -> View {
    View::new(app).column().absolute().padding_edge(Edge::Bottom, 1).border(BorderStyle::Rounded)
}

/// One nested row with a growing label and a right-aligned hint.
pub(crate) fn row(app: &App) -> NestedRow {
    let root =
        View::new(app).row().width(Length::Percent(100.0)).height(1).padding_x(1).gap(1).align_items(Align::Center);
    let label = Text::new(app, "").height(1).grow(1.0).truncate(true).selectable(false);
    let hint = Text::new(app, "").height(1).align(Alignment::Right).selectable(false);
    root.add(&label);
    root.add(&hint);
    NestedRow { root, label, hint }
}

/// The panel height for a row count: rows, the bottom padding, and a border.
pub(crate) fn height(rows: usize, ui_style: UiStyle) -> u16 {
    let border = match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    };
    u16::try_from(rows).unwrap_or(u16::MAX).saturating_add(border + 1)
}

/// Paints the shared panel chrome.
pub(crate) fn paint(panel: &View, resolved: &ResolvedTheme, ui_style: UiStyle) {
    panel
        .bg(crate::shell::theme_adapter::to_open_color(resolved.surface_raised))
        .border_color(crate::shell::theme_adapter::to_open_color(resolved.border_normal))
        .border_sides(match ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        });
}
