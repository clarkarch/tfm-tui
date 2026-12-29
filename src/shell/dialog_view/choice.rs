//! The shared choice body: filter field, status line, mounted rows, and an
//! optional cursor-following description footer.
//!
//! ## Invariants
//!
//! - Rows mount once per visible window and repaint on cursor moves, so a
//!   hover or arrow press never replaces the widget under the pointer.
//! - The hint column is muted in every state.
//! - The description footer mounts only when the model carries one, so a
//!   chooser without a description reserves no rows.

use super::super::option::{self, OptionState};
use super::super::runtime::RuntimeEvent;
use super::super::state::ShellEvent;
use crate::icons::IconSettings;
use crate::shell::choice::window_start;

use crate::icons::catalog::INFORMATION_ROLE;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Alignment, App, AppProxy, Color as OpenColor, Container, Edge, Input, Length, MouseEventKind, Text, View, Widget,
    WrapMode,
};

/// The row inset on the left.
const ROW_LEFT: u16 = 2;
/// The row inset on the right.
const ROW_RIGHT: u16 = 1;
/// The widest hint column.
const HINT_MAX: u16 = 20;
/// The information icon slot.
const INFO_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The gap between the footer icon and its text.
const FOOTER_GAP: u16 = 1;

/// One row the body paints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChoiceRow {
    /// The main label.
    pub label: String,
    /// The muted right column.
    pub hint: String,
    /// The footer text when this row is selected.
    pub description: Option<String>,
}

/// The status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChoiceStatus {
    /// Ordinary muted text.
    Message(String),
    /// Error text.
    Error(String),
}

/// Everything one choice body paints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChoiceModel {
    /// The filter value.
    pub filter: String,
    /// The status line.
    pub status: ChoiceStatus,
    /// Every visible row, before windowing.
    pub rows: Vec<ChoiceRow>,
    /// The selected visible index.
    pub selected: Option<usize>,
    /// Whether a Retry row is mounted.
    pub retry: bool,
}

impl ChoiceStatus {
    /// The painted text, empty when there is nothing to show.
    fn text(&self) -> &str {
        match self {
            Self::Message(text) | Self::Error(text) => text,
        }
    }
}

/// The footer text for the selected row.
fn selected_description(model: &ChoiceModel) -> Option<String> {
    model.rows.get(model.selected?)?.description.clone()
}

/// The hint column width for one body width.
///
/// The row spends its two insets and one gap on chrome and keeps at least one
/// cell for the label, so a narrow dialog shrinks the hint instead of pushing
/// it past the row.
fn hint_width(model: &ChoiceModel, width: u16) -> u16 {
    let longest =
        model.rows.iter().map(|row| u16::try_from(row.hint.chars().count()).unwrap_or(u16::MAX)).max().unwrap_or(0);
    let room = width.saturating_sub(ROW_LEFT + ROW_RIGHT + 1 + 1);
    longest.min(HINT_MAX).min(room)
}

/// One mounted choice row.
struct MountedRow {
    index: usize,
    root: View,
    label: Text,
    hint: Text,
}

/// The mounted choice body.
pub(crate) struct ChoiceBody {
    root: View,
    filter: Input,
    status_gap: View,
    status: Text,
    rows: View,
    mounted: Vec<MountedRow>,
    retry: Option<Text>,
    footer_gap: View,
    footer: View,
    footer_icon: IconView,
    footer_text: Text,
    signature: Vec<String>,
}

/// The body rows one model needs at one width.
pub(crate) fn height(app: &App, model: &ChoiceModel, rows_budget: usize, width: u16) -> u16 {
    let shown = model.rows.len().min(rows_budget);
    let retry = u16::from(model.retry);
    let status = u16::from(!model.status.text().is_empty());
    let footer = selected_description(model).as_deref().map_or(0, |text| {
        // One blank row above the footer, then the wrapped description.
        1_u16.saturating_add(super::prose_rows(app, text, width.saturating_sub(INFO_SLOT.width() + FOOTER_GAP + 2)))
    });
    2_u16
        .saturating_add(status)
        .saturating_add(u16::try_from(shown).unwrap_or(u16::MAX))
        .saturating_add(retry)
        .saturating_add(footer)
}

impl ChoiceBody {
    /// Builds the hidden body.
    pub(crate) fn new(app: &App, proxy: &AppProxy, placeholder: &str) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let filter_row =
            View::new(app).row().height(1).padding_edge(Edge::Left, ROW_LEFT).padding_edge(Edge::Right, ROW_RIGHT);
        let filter = Input::new(app)
            .height(1)
            .grow(1.0)
            .max_length(120)
            .focusable(true)
            .placeholder(placeholder)
            .set_keymap(Input::gui_keymap());
        let query = proxy.clone();
        filter.on_change(move |_, value| {
            let _ = query.send(RuntimeEvent::ChoiceQuery(value.to_owned()));
        });
        let submit = proxy.clone();
        filter.on_submit(move |_, _| {
            let _ = submit.send(RuntimeEvent::DialogActivate(usize::MAX));
        });
        filter.on_click(|cx, _| cx.stop_propagation());
        filter_row.add(&filter);
        let status_gap = View::new(app).width(Length::Percent(100.0)).height(1).visible(false);
        let status = Text::new(app, "").height(1).align(Alignment::Center).truncate(true).selectable(false);
        let rows = View::new(app).column().width(Length::Percent(100.0));
        let mut footer_icon = IconView::new(app, INFO_SLOT.width(), INFO_SLOT.height());
        footer_icon.exempt_from_dim();
        let icon_slot = View::new(app).width(INFO_SLOT.width()).height(INFO_SLOT.height()).child(footer_icon.slot());
        let footer_text =
            Text::new(app, "").grow(1.0).selectable(false).wrap(WrapMode::Word).truncate(false).max_height(4);
        let footer_gap = View::new(app).width(Length::Percent(100.0)).height(1).visible(false);
        let footer = View::new(app)
            .row()
            .width(Length::Percent(100.0))
            .padding_x(1)
            .gap(FOOTER_GAP)
            .child(&icon_slot)
            .child(&footer_text)
            .visible(false);
        root.add(&filter_row);
        root.add(&status_gap);
        root.add(&status);
        root.add(&rows);
        root.add(&footer_gap);
        root.add(&footer);
        let wheel = proxy.clone();
        root.on_mouse(move |cx, event| {
            let direction = match event.kind {
                MouseEventKind::ScrollUp => crate::shell::dialog::Move::Up,
                MouseEventKind::ScrollDown => crate::shell::dialog::Move::Down,
                _ => return,
            };
            cx.stop_propagation();
            let _ = wheel.send(RuntimeEvent::DialogMove(direction));
        });
        Self {
            root,
            filter,
            status_gap,
            status,
            rows,
            mounted: Vec::new(),
            retry: None,
            footer_gap,
            footer,
            footer_icon,
            footer_text,
            signature: Vec::new(),
        }
    }

    /// The mounted root.
    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    /// Shows or hides the body.
    pub(crate) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    /// Clears the shared filter field.
    ///
    /// One body serves every chooser, and a focused Input is authoritative
    /// over its text, so a filter left by a previous chooser must not survive
    /// into the next one.
    pub(crate) fn reset_filter(&self) {
        if !self.filter.value().is_empty() {
            self.filter.set_value("");
        }
    }

    /// Whether the shared filter field owns the keyboard.
    #[cfg(test)]
    pub(crate) fn filter_focused(&self) -> bool {
        self.filter.is_focused()
    }

    /// The filter field's current text.
    #[cfg(test)]
    pub(crate) fn filter_value(&self) -> String {
        self.filter.value().clone()
    }

    /// Paints the body surface and widget colors.
    pub(crate) fn color(&self, resolved: &ResolvedTheme, surface: OpenColor) {
        self.root.bg(surface);
        let text = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let selection = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        self.filter
            .colors(text, surface)
            .focused_colors(text, selection)
            .selection_colors(crate::shell::theme_adapter::text_selection_colors(resolved));
        self.status.fg(crate::shell::theme_adapter::to_open_color(resolved.text_muted));
        self.footer_text.fg(crate::shell::theme_adapter::to_open_color(resolved.text_muted));
    }

    /// Paints one model.
    #[allow(
        clippy::too_many_arguments,
        reason = "one paint carries the model, window budget, theme, icon sink, and click sink"
    )]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        model: &ChoiceModel,
        resolved: &ResolvedTheme,
        surface: OpenColor,
        proxy: &AppProxy,
        rows_budget: usize,
        width: u16,
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
    ) {
        if self.filter.value() != model.filter {
            self.filter.set_value(&model.filter);
        }
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let error = crate::shell::theme_adapter::to_open_color(resolved.feedback_error);
        let (status, color) = match &model.status {
            ChoiceStatus::Message(message) => (message.clone(), muted),
            ChoiceStatus::Error(message) => (message.clone(), error),
        };
        self.status_gap.visible(!status.is_empty());
        self.status.set_text(status);
        self.status.fg(color);

        let hint_width = hint_width(model, width);
        let start = window_start(model.selected, model.rows.len(), rows_budget);
        let signature: Vec<String> = model
            .rows
            .iter()
            .skip(start)
            .take(rows_budget)
            .map(|row| format!("{}:{}", row.label, row.hint))
            .chain([
                format!("filter:{}", model.filter),
                format!("start:{start}"),
                format!("hint:{hint_width}"),
                format!("retry:{}", model.retry),
            ])
            .collect();
        if signature != self.signature {
            self.signature = signature;
            self.mount(app, model, start, rows_budget, hint_width, proxy);
        }
        let selected = model.selected;
        let surface_bg = surface;
        for row in &self.mounted {
            let state = if selected == Some(row.index) { OptionState::Selected } else { OptionState::Resting };
            let paint = option::paint(state, resolved, surface_bg);
            row.root.bg(paint.background);
            row.label.bg(paint.background).fg(paint.foreground);
            row.hint.bg(paint.background).fg(muted);
        }
        if let Some(retry) = &self.retry {
            let paint = option::paint(OptionState::Resting, resolved, surface_bg);
            retry.fg(paint.foreground).bg(paint.background).mouse_pointer(paint.pointer);
        }

        let description = selected_description(model);
        self.footer_gap.visible(description.is_some());
        self.footer.visible(description.is_some());
        if let Some(description) = description {
            self.footer_text.set_text(description.clone());
            let rows = super::prose_rows(app, &description, width.saturating_sub(INFO_SLOT.width() + FOOTER_GAP + 2));
            self.footer_text.height(rows.max(1));
            let _ = icons.present_semantic(
                &mut self.footer_icon,
                IconSemanticRequest::new(
                    INFORMATION_ROLE,
                    INFO_SLOT,
                    icon_settings,
                    resolved.text_muted,
                    crate::shell::theme_adapter::from_open_color(surface),
                    true,
                ),
            );
        }
        self.filter.focus();
    }

    fn mount(
        &mut self,
        app: &App,
        model: &ChoiceModel,
        start: usize,
        rows_budget: usize,
        hint_width: u16,
        proxy: &AppProxy,
    ) {
        self.rows.clear();
        self.mounted.clear();
        self.retry = None;
        for (offset, choice) in model.rows.iter().enumerate().skip(start).take(rows_budget) {
            let row = View::new(app)
                .row()
                .width(Length::Percent(100.0))
                .height(1)
                .padding_edge(Edge::Left, ROW_LEFT)
                .padding_edge(Edge::Right, ROW_RIGHT)
                .gap(1);
            let label = Text::new(app, choice.label.clone()).height(1).grow(1.0).truncate(true).selectable(false);
            let hint = Text::new(app, choice.hint.clone())
                .height(1)
                .width(hint_width)
                .align(Alignment::Right)
                .truncate(true)
                .selectable(false);
            row.add(&label);
            row.add(&hint);
            let click = proxy.clone();
            row.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::DialogActivate(offset));
            });
            let hover = proxy.clone();
            row.on_hover(move |_, hovered| {
                if hovered {
                    let _ = hover.send(RuntimeEvent::State(ShellEvent::ChoiceHover(offset)));
                }
            });
            self.rows.add(&row);
            self.mounted.push(MountedRow { index: offset, root: row, label, hint });
        }
        if model.retry {
            let retry = Text::new(app, "Retry").height(1).padding_x(1).selectable(false);
            let click = proxy.clone();
            retry.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::ChoiceRetry);
            });
            self.rows.add(&retry);
            self.retry = Some(retry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ChoiceModel, ChoiceRow, ChoiceStatus, HINT_MAX, height, hint_width, window_start};
    use opentui::testing::TestApp;

    fn model(rows: usize, description: Option<&str>) -> ChoiceModel {
        ChoiceModel {
            filter: String::new(),
            status: ChoiceStatus::Message(String::new()),
            rows: (0..rows)
                .map(|index| ChoiceRow {
                    label: format!("Row {index}"),
                    hint: format!("h{index}"),
                    description: description.map(ToOwned::to_owned),
                })
                .collect(),
            selected: Some(0),
            retry: false,
        }
    }

    #[test]
    fn the_height_counts_the_filter_status_and_window() {
        let app = TestApp::new(80, 24);
        let model = model(20, None);
        // Filter, status, and a full window.
        assert_eq!(height(app.app(), &model, 12, 58), 14);
        assert_eq!(height(app.app(), &model, 3, 58), 5);
    }

    #[test]
    fn a_status_line_reserves_its_gap_only_when_shown() {
        let app = TestApp::new(80, 24);
        let mut model = model(1, None);
        let without = height(app.app(), &model, 12, 58);
        model.status = ChoiceStatus::Message("No matches".to_owned());
        let with = height(app.app(), &model, 12, 58);
        assert_eq!(with, without + 1, "one blank row separates the input and the status");
    }

    #[test]
    fn a_description_reserves_its_wrapped_rows() {
        let app = TestApp::new(80, 24);
        let short = model(1, Some("short"));
        let long = model(1, Some("a much longer description that has to wrap over several rows in a narrow panel"));
        // Filter, status, one list row, the blank row, and one text row.
        assert_eq!(height(app.app(), &short, 12, 58), 5);
        assert!(height(app.app(), &long, 12, 20) > height(app.app(), &long, 12, 58));
    }

    #[test]
    fn a_description_adds_one_blank_row_plus_its_wrapped_text() {
        let app = TestApp::new(80, 24);
        let panel_width = 20_u16;
        let text = "a description long enough to wrap over a few rows";
        let without = height(app.app(), &model(1, None), 12, panel_width);
        let with = height(app.app(), &model(1, Some(text)), 12, panel_width);
        let text_width = usize::from(panel_width.saturating_sub(2 + 1 + 2));
        let wrapped = crate::text::wrap(text, text_width, &crate::text::char_width).len();
        assert_eq!(usize::from(with - without), 1 + wrapped, "one gap plus {wrapped} text rows");
    }

    #[test]
    fn the_window_follows_the_cursor() {
        assert_eq!(window_start(Some(0), 20, 5), 0);
        assert_eq!(window_start(Some(7), 20, 5), 3);
        assert_eq!(window_start(Some(19), 20, 5), 15);
        assert_eq!(window_start(None, 3, 5), 0);
    }

    #[test]
    fn a_narrow_dialog_shrinks_the_hint_below_its_maximum() {
        let mut model = model(2, None);
        for row in &mut model.rows {
            row.hint = "a very long hint indeed".to_owned();
        }
        assert_eq!(hint_width(&model, 60), HINT_MAX, "a wide body keeps the maximum");
        assert_eq!(hint_width(&model, 12), 7, "insets, the gap, and one label cell come first");
        assert_eq!(hint_width(&model, 4), 0, "no room is left for a hint");
    }
}
