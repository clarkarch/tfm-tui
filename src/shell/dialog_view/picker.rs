//! The picker body: filter field and application rows.
//!
//! Rows mount once per visible list and repaint on cursor moves, so a hover or
//! arrow press never replaces the widget under the pointer. Hover moves the
//! same cursor the arrows move, so exactly one row carries the selection
//! treatment.

use super::super::runtime::RuntimeEvent;
use super::super::state::ShellEvent;
use crate::shell::picker::{Picker, PickerPhase};
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Alignment, App, AppProxy, Color as OpenColor, Container, Edge, Input, Length, MousePointer, Text, View, Widget,
};

/// The widest row count the body paints.
pub(crate) const PICKER_ROWS: usize = 12;
/// The desktop-id hint width.
const HINT_WIDTH: u16 = 20;
/// The row inset that matches the old picker.
const ROW_LEFT: u16 = 2;
/// The row inset on the right.
const ROW_RIGHT: u16 = 1;

/// One mounted application row.
#[derive(Debug)]
struct PickerRow {
    /// The visible choice index this row paints.
    index: usize,
    root: View,
    label: Text,
    hint: Text,
}

/// The mounted picker body.
pub(crate) struct PickerBody {
    root: View,
    filter: Input,
    status: Text,
    rows: View,
    mounted: Vec<PickerRow>,
    retry: Option<Text>,
    signature: Vec<String>,
}

/// The body rows one picker needs: the filter, the status line, and the list.
pub(crate) fn body_height(picker: &Picker) -> u16 {
    let shown = picker.choices().len().min(PICKER_ROWS);
    let retry = usize::from(matches!(picker.phase(), PickerPhase::Failed(_)));
    2_u16.saturating_add(u16::try_from(shown.saturating_add(retry)).unwrap_or(u16::MAX))
}

/// The first visible choice, so the cursor never scrolls out of the list.
fn window_start(picker: &Picker, total: usize) -> usize {
    if total <= PICKER_ROWS {
        return 0;
    }
    let selected = picker.selected_visible().unwrap_or(0);
    selected.saturating_sub(PICKER_ROWS - 1).min(total - PICKER_ROWS)
}

impl PickerBody {
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let filter_row =
            View::new(app).row().height(1).padding_edge(Edge::Left, ROW_LEFT).padding_edge(Edge::Right, ROW_LEFT);
        let filter = Input::new(app)
            .height(1)
            .grow(1.0)
            .max_length(120)
            .focusable(true)
            .placeholder("Filter applications…")
            .set_keymap(Input::gui_keymap());
        let query = proxy.clone();
        filter.on_change(move |_, value| {
            let _ = query.send(RuntimeEvent::PickerQuery(value.to_owned()));
        });
        let submit = proxy.clone();
        filter.on_submit(move |_, _| {
            let _ = submit.send(RuntimeEvent::DialogActivate(usize::MAX));
        });
        filter.on_click(|cx, _| cx.stop_propagation());
        filter_row.add(&filter);
        let status = Text::new(app, "").height(1).padding_edge(Edge::Left, ROW_LEFT).truncate(true).selectable(false);
        let rows = View::new(app).column().width(Length::Percent(100.0));
        root.add(&filter_row);
        root.add(&status);
        root.add(&rows);
        Self { root, filter, status, rows, mounted: Vec::new(), retry: None, signature: Vec::new() }
    }

    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    pub(crate) fn color(&self, resolved: &ResolvedTheme, surface: OpenColor) {
        let text = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let selection = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let selection_colors = crate::shell::theme_adapter::text_selection_colors(resolved);
        self.filter.colors(text, surface).focused_colors(text, selection).selection_colors(selection_colors);
        self.status.fg(crate::shell::theme_adapter::to_open_color(resolved.text_muted));
    }

    /// Paints one picker state over the panel surface.
    pub(crate) fn sync(
        &mut self,
        app: &App,
        picker: &Picker,
        resolved: &ResolvedTheme,
        _surface: OpenColor,
        proxy: &AppProxy,
    ) {
        if !self.filter.is_focused() && self.filter.value() != picker.filter() {
            self.filter.set_value(picker.filter());
        }
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let error = crate::shell::theme_adapter::to_open_color(resolved.feedback_error);
        let (status, color) = match picker.phase() {
            PickerPhase::Searching => ("Searching…".to_owned(), muted),
            PickerPhase::Empty => ("No applications registered".to_owned(), muted),
            PickerPhase::Failed(reason) => (format!("Couldn't list applications · {reason}"), error),
            PickerPhase::Ready => {
                let text = if picker.choices().is_empty() { "No matches" } else { "" };
                (text.to_owned(), muted)
            }
        };
        self.status.set_text(status);
        self.status.fg(color);

        let choices = picker.choices();
        let start = window_start(picker, choices.len());
        let signature: Vec<String> = choices
            .iter()
            .skip(start)
            .take(PICKER_ROWS)
            .map(|choice| format!("{}:{}", choice.id, choice.name))
            .chain([format!("start:{start}"), format!("retry:{}", matches!(picker.phase(), PickerPhase::Failed(_)))])
            .collect();
        if signature != self.signature {
            self.signature = signature;
            self.mount(app, &choices, start, picker, proxy);
        }
        self.paint(picker, resolved);
        self.filter.focus();
    }

    fn mount(
        &mut self,
        app: &App,
        choices: &[&crate::desktop::apps::AppChoice],
        start: usize,
        picker: &Picker,
        proxy: &AppProxy,
    ) {
        self.rows.clear();
        self.mounted.clear();
        self.retry = None;
        for (index, choice) in choices.iter().enumerate().skip(start).take(PICKER_ROWS) {
            let row = View::new(app)
                .row()
                .width(Length::Percent(100.0))
                .height(1)
                .padding_edge(Edge::Left, ROW_LEFT)
                .padding_edge(Edge::Right, ROW_RIGHT)
                .gap(1)
                .mouse_pointer(MousePointer::POINTER);
            let label = Text::new(app, choice.name.clone()).height(1).grow(1.0).truncate(true).selectable(false);
            let hint = Text::new(app, choice.id.stem().to_owned())
                .height(1)
                .width(HINT_WIDTH)
                .align(Alignment::Right)
                .truncate(true)
                .selectable(false);
            row.add(&label);
            row.add(&hint);
            let click = proxy.clone();
            row.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::DialogActivate(index));
            });
            let hover = proxy.clone();
            row.on_hover(move |_, hovered| {
                if hovered {
                    let _ = hover.send(RuntimeEvent::State(ShellEvent::PickerHover(index)));
                }
            });
            self.rows.add(&row);
            self.mounted.push(PickerRow { index, root: row, label, hint });
        }
        if matches!(picker.phase(), PickerPhase::Failed(_)) {
            let retry = Text::new(app, "Retry").height(1).padding_x(1).selectable(false);
            let click = proxy.clone();
            retry.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::PickerRetry);
            });
            self.rows.add(&retry);
            self.retry = Some(retry);
        }
    }

    fn paint(&self, picker: &Picker, resolved: &ResolvedTheme) {
        let selected = picker.selected_visible();
        let selected_bg = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let selected_text = crate::shell::theme_adapter::to_open_color(resolved.text_selected);
        for row in &self.mounted {
            let active = selected == Some(row.index);
            let bg = if active { selected_bg } else { OpenColor::TRANSPARENT };
            row.root.bg(bg);
            row.label.bg(bg).fg(if active { selected_text } else { base });
            row.hint.bg(bg).fg(if active { selected_text } else { muted });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PickerBody, body_height};
    use crate::desktop::apps::{AppChoice, AppId};
    use crate::shell::picker::{Picker, PickerOutcome};
    use crate::theme::{TerminalThemeInput, ThemeSettings};
    use opentui::prelude::{Color as OpenColor, Container};
    use opentui::testing::TestApp;
    use std::path::PathBuf;

    fn choice(id: &str, name: &str, default: bool) -> AppChoice {
        AppChoice { id: AppId::new(id), name: name.to_owned(), file: PathBuf::from(format!("/apps/{id}")), default }
    }

    fn settled() -> Picker {
        let mut picker = Picker::new(PathBuf::from("/tmp/a.txt"), 1);
        picker.settle(
            1,
            PickerOutcome::Apps(vec![choice("a.desktop", "Alpha", true), choice("b.desktop", "Beta", false)]),
        );
        picker
    }

    #[test]
    fn the_body_is_exactly_as_tall_as_its_rows() {
        let picker = settled();
        // Filter, status, and one row per choice.
        assert_eq!(body_height(&picker), 4);
    }

    #[test]
    fn the_default_choice_has_no_marker_and_the_cursor_is_the_only_highlight() {
        let app = TestApp::new(80, 24);
        let proxy = app.proxy();
        let mut body = PickerBody::new(app.app(), &proxy);
        app.app().root().add(body.root());
        let mut picker = settled();
        picker.select(0);
        let resolution =
            crate::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::default()).expect("theme");
        let resolved = *resolution.theme();
        body.sync(app.app(), &picker, &resolved, OpenColor::TRANSPARENT, &proxy);

        let frame = app.render();
        let text = frame.text();
        assert!(text.contains("Alpha") && text.contains("Beta"), "{text}");
        assert!(!text.contains('●'), "no default marker: {text}");

        let background = |needle: &str| {
            let line = text.lines().position(|line| line.contains(needle)).expect(needle);
            let source = text.lines().nth(line).expect(needle);
            let column = source[..source.find(needle).expect(needle)].chars().count();
            let cell = frame.cell(u32::try_from(column).expect("column"), u32::try_from(line).expect("row"));
            cell.expect(needle).bg
        };
        let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        assert_eq!(background("Alpha"), selected, "the cursor row spans the selection surface");
        assert_ne!(background("Beta"), selected, "the resting row keeps the panel surface");
    }
}
