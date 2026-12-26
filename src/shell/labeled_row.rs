//! Shared label/value row builder for the Properties dialog and About pages.
//!
//! ## States
//!
//! One row is built once with a [`RowWidth`]: either a fixed centered column
//! block or a full-width filling row. An optional trailing marker slot is
//! reserved after the value.
//!
//! ## Events
//!
//! - [`LabeledRowSpec`] supplies the initial label, value, widths, colors,
//!   pointer, and optional marker slot.
//! - [`LabeledRow::update`] replaces the truncated label, value, and marker
//!   text without rebuilding the mounted widgets.
//! - [`LabeledRow::paint`] repaints the option palette, pointer, and surface.
//! - [`LabeledRow::on_click`] registers one clickable-row treatment that stops
//!   propagation before forwarding the click.
//!
//! ## Invariants
//!
//! - The label column is fixed to `label_width` cells.
//! - The value uses the shared character truncation helper with its own cell
//!   budget, leaving any marker slot intact.
//! - A clickable row paints the option palette background on the row, its
//!   label, its value, and its marker.

use crate::text::truncate_chars;
use opentui::prelude::{
    App, Color as OpenColor, Container, Cx, Justify, Length, MouseEvent, MousePointer, Text, View, Widget,
};

/// How one row occupies its container width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowWidth {
    /// A fixed-width inner row centered in the full row.
    FixedCenter(u16),
    /// An inner row that fills the available width.
    Fill,
}

/// The initial content and palette for one label/value row.
#[derive(Debug, Clone)]
pub(crate) struct LabeledRowSpec<'a> {
    /// The label text.
    pub label: &'a str,
    /// The value text.
    pub value: &'a str,
    /// The fixed label cell width.
    pub label_width: u16,
    /// The value's truncation cell budget.
    pub value_budget: u16,
    /// The row width behavior.
    pub width: RowWidth,
    /// The optional trailing marker text and slot width.
    pub marker: Option<(&'a str, u16)>,
    /// The label foreground.
    pub label_fg: OpenColor,
    /// The value foreground.
    pub value_fg: OpenColor,
    /// The marker foreground.
    pub marker_fg: OpenColor,
    /// The row background.
    pub background: OpenColor,
    /// The pointer shape.
    pub pointer: MousePointer,
    /// Whether the row is painted dim.
    pub dim: bool,
}

/// One mounted label/value row.
#[derive(Debug)]
pub(crate) struct LabeledRow {
    /// The outer full-width row.
    pub(crate) root: View,
    /// The inner fixed or filling row.
    pub(crate) inner: View,
    /// The label text.
    pub(crate) label: Text,
    /// The value text.
    pub(crate) value: Text,
    /// The trailing marker text, when the row has a marker slot.
    pub(crate) marker: Option<Text>,
}

/// Build one shared label/value row.
pub(crate) fn build_labeled_row(app: &App, spec: &LabeledRowSpec<'_>) -> LabeledRow {
    let root = View::new(app).row().height(1).width(Length::Percent(100.0)).shrink(0.0);
    if matches!(spec.width, RowWidth::FixedCenter(_)) {
        root.justify(Justify::Center);
    }
    let inner = View::new(app).row().height(1).shrink(0.0).bg(spec.background).mouse_pointer(spec.pointer);
    match spec.width {
        RowWidth::FixedCenter(width) => inner.width(width),
        RowWidth::Fill => inner.width(Length::Percent(100.0)),
    };
    let label = Text::new(app, truncate_chars(spec.label, usize::from(spec.label_width)))
        .height(1)
        .width(spec.label_width)
        .selectable(false)
        .bg(spec.background)
        .fg(spec.label_fg);
    let value = Text::new(app, truncate_chars(spec.value, usize::from(spec.value_budget)))
        .height(1)
        .grow(1.0)
        .truncate(true)
        .selectable(false)
        .bg(spec.background)
        .fg(spec.value_fg);
    if spec.dim {
        label.dim();
        value.dim();
    }
    inner.add(&label);
    inner.add(&value);
    let marker = spec.marker.map(|(text, width)| {
        let marker = Text::new(app, text)
            .height(1)
            .width(width)
            .align(opentui::prelude::Alignment::Right)
            .selectable(false)
            .bg(spec.background)
            .fg(spec.marker_fg);
        if spec.dim {
            marker.dim();
        }
        inner.add(&marker);
        marker
    });
    root.add(&inner);
    LabeledRow { root, inner, label, value, marker }
}

impl LabeledRow {
    /// Replace the row text using the shared truncation budgets.
    pub(crate) fn update(&self, label: &str, label_width: u16, value: &str, value_budget: u16, marker: Option<&str>) {
        self.label.set_text(truncate_chars(label, usize::from(label_width)));
        self.value.set_text(truncate_chars(value, usize::from(value_budget)));
        if let (Some(widget), Some(text)) = (&self.marker, marker) {
            widget.set_text(text);
        }
    }

    /// Repaint the row colors, pointer, and background.
    pub(crate) fn paint(
        &self,
        label_fg: OpenColor,
        value_fg: OpenColor,
        marker_fg: OpenColor,
        background: OpenColor,
        pointer: MousePointer,
    ) {
        self.inner.bg(background).mouse_pointer(pointer);
        self.label.bg(background).fg(label_fg);
        self.value.bg(background).fg(value_fg);
        if let Some(marker) = &self.marker {
            marker.bg(background).fg(marker_fg);
        }
    }

    /// Register one click handler that stops propagation.
    pub(crate) fn on_click(&self, mut handler: impl FnMut(&mut Cx<'_>, &MouseEvent) + 'static) {
        self.inner.on_click(move |cx, event| {
            cx.stop_propagation();
            handler(cx, event);
        });
    }

    /// Register one hover handler.
    pub(crate) fn on_hover(&self, handler: impl FnMut(&mut Cx<'_>, bool) + 'static) {
        self.inner.on_hover(handler);
    }
}

#[cfg(test)]
mod tests {
    use super::{LabeledRowSpec, RowWidth, build_labeled_row};
    use crate::shell::option::{OptionState, paint};
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings};
    use opentui::prelude::{Color as OpenColor, Container, MousePointer, Theme};
    use opentui::testing::TestApp;
    use std::cell::Cell;
    use std::rc::Rc;

    fn resolved() -> ResolvedTheme {
        *crate::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::default()).expect("theme").theme()
    }

    fn columns(frame: &opentui::testing::Capture, needle: &str) -> (usize, usize) {
        let text = frame.text();
        let (row, line) = text
            .lines()
            .enumerate()
            .find_map(|(row, line)| line.find(needle).map(|_| (row, line)))
            .unwrap_or_else(|| panic!("{needle} paints:\n{text}"));
        (line[..line.find(needle).expect("found")].chars().count(), row)
    }

    #[test]
    fn properties_geometry_stays_centered_10_and_28_while_about_fills_its_row() {
        let app = TestApp::new(60, 2);
        let theme = Theme::dark();
        let props = build_labeled_row(
            &app,
            &LabeledRowSpec {
                label: "L",
                value: "V",
                label_width: 10,
                value_budget: 28,
                width: RowWidth::FixedCenter(39),
                marker: None,
                label_fg: theme.foreground,
                value_fg: theme.muted,
                marker_fg: theme.muted,
                background: OpenColor::TRANSPARENT,
                pointer: MousePointer::DEFAULT,
                dim: false,
            },
        );
        assert!(props.marker.is_none());
        app.root().add(&props.root);
        let frame = app.render();
        let (label_column, _) = columns(&frame, "L");
        let (value_column, _) = columns(&frame, "V");
        assert_eq!(label_column, 11, "the 39-cell block centers in 60 columns");
        assert_eq!(value_column, label_column + 10, "the label column is 10 cells");

        let about_app = TestApp::new(40, 2);
        let about = build_labeled_row(
            &about_app,
            &LabeledRowSpec {
                label: "Label",
                value: "Value",
                label_width: 14,
                value_budget: 24,
                width: RowWidth::Fill,
                marker: Some(("↗", 2)),
                label_fg: theme.muted,
                value_fg: theme.accent,
                marker_fg: theme.accent,
                background: theme.surface,
                pointer: MousePointer::POINTER,
                dim: false,
            },
        );
        let marker = about.marker.as_ref().expect("a marker slot");
        assert_eq!(marker.text(), "↗");
        about_app.root().add(&about.root);
        let about_frame = about_app.render();
        let (about_label, _) = columns(&about_frame, "Label");
        let (about_value, _) = columns(&about_frame, "Value");
        let (about_marker, _) = columns(&about_frame, "↗");
        assert_eq!(about_label, 0, "About fills the row from the left edge");
        assert_eq!(about_value, 14, "the About label column is 14 cells");
        assert_eq!(about_marker, 39, "the marker sits in the rightmost two-cell slot");

        let credits_app = TestApp::new(40, 2);
        let credits = build_labeled_row(
            &credits_app,
            &LabeledRowSpec {
                label: "tree-sitter-toml-ng",
                value: "crates.io",
                label_width: 20,
                value_budget: 18,
                width: RowWidth::Fill,
                marker: Some(("↗", 2)),
                label_fg: theme.muted,
                value_fg: theme.accent,
                marker_fg: theme.accent,
                background: theme.surface,
                pointer: MousePointer::POINTER,
                dim: false,
            },
        );
        credits_app.root().add(&credits.root);
        let credits_frame = credits_app.render();
        let (credits_label, _) = columns(&credits_frame, "tree-sitter-toml-ng");
        let (credits_value, _) = columns(&credits_frame, "crates.io");
        assert_eq!(credits_label, 0, "the longest crate label fits its 20-cell column");
        assert_eq!(credits_value, 20, "the Credits value column starts after 20 label cells");
    }

    #[test]
    fn the_shared_clickable_row_stops_propagation_and_activates() {
        let app = TestApp::new(40, 2);
        let theme = Theme::dark();
        let row = build_labeled_row(
            &app,
            &LabeledRowSpec {
                label: " Owner",
                value: "tfm",
                label_width: 14,
                value_budget: 24,
                width: RowWidth::Fill,
                marker: Some(("↗", 2)),
                label_fg: theme.muted,
                value_fg: theme.accent,
                marker_fg: theme.accent,
                background: theme.surface,
                pointer: MousePointer::POINTER,
                dim: false,
            },
        );
        let clicks = Rc::new(Cell::new(0_u32));
        let counter = Rc::clone(&clicks);
        row.on_click(move |_, _| counter.set(counter.get().saturating_add(1)));
        app.root().add(&row.root);
        let frame = app.render();
        let (x, y) = columns(&frame, "tfm");
        assert_eq!(x, 14);
        assert_eq!(y, 0);
        app.click(u16::try_from(x).expect("column"), u16::try_from(y).expect("row"));
        assert_eq!(clicks.get(), 1, "one click activates one row");

        let props_app = TestApp::new(60, 2);
        let props = build_labeled_row(
            &props_app,
            &LabeledRowSpec {
                label: "perm",
                value: "rwx",
                label_width: 10,
                value_budget: 28,
                width: RowWidth::FixedCenter(39),
                marker: None,
                label_fg: theme.foreground,
                value_fg: theme.muted,
                marker_fg: theme.muted,
                background: theme.surface,
                pointer: MousePointer::POINTER,
                dim: false,
            },
        );
        let props_clicks = Rc::new(Cell::new(0_u32));
        let props_counter = Rc::clone(&props_clicks);
        props.on_click(move |_, _| props_counter.set(props_counter.get().saturating_add(1)));
        props_app.root().add(&props.root);
        let props_frame = props_app.render();
        let (props_x, props_y) = columns(&props_frame, "rwx");
        props_app.click(u16::try_from(props_x).expect("column"), u16::try_from(props_y).expect("row"));
        assert_eq!(props_clicks.get(), 1, "the properties-shaped row shares the click treatment");
    }

    #[test]
    fn painting_with_the_option_palette_uses_selected_and_resting_colors() {
        let app = TestApp::new(40, 2);
        let theme = Theme::dark();
        let resolved = resolved();
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        let row = build_labeled_row(
            &app,
            &LabeledRowSpec {
                label: " Credits",
                value: "OpenTUI",
                label_width: 14,
                value_budget: 24,
                width: RowWidth::Fill,
                marker: Some(("›", 2)),
                label_fg: theme.muted,
                value_fg: theme.accent,
                marker_fg: theme.accent,
                background: surface,
                pointer: MousePointer::POINTER,
                dim: false,
            },
        );
        app.root().add(&row.root);
        let selected = paint(OptionState::Selected, &resolved, surface);
        row.paint(selected.foreground, selected.foreground, selected.foreground, selected.background, selected.pointer);
        let frame = app.render();
        let (x, y) = columns(&frame, "OpenTUI");
        let cell = frame.cell(u32::try_from(x).expect("column"), u32::try_from(y).expect("row")).expect("cell");
        assert_eq!(cell.bg, selected.background);
        assert_eq!(cell.fg, selected.foreground);
        let resting = paint(OptionState::Resting, &resolved, surface);
        row.paint(resting.foreground, resting.foreground, resting.foreground, resting.background, resting.pointer);
        let frame = app.render();
        let (x, y) = columns(&frame, "OpenTUI");
        let cell = frame.cell(u32::try_from(x).expect("column"), u32::try_from(y).expect("row")).expect("cell");
        assert_eq!(cell.bg, resting.background);
        assert_eq!(cell.fg, resting.foreground);
    }
}
