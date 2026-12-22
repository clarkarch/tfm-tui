//! The Settings panel: chrome, rows, search field, and paint passes.

use super::{
    Action, Align, App, AppProxy, CATEGORY_WIDTH, CategoryRowWidgets, Cell, Color, Container, Edge, FlexDirection,
    HeaderButtonState, IconView, Input, Justify, MENU_ICON_SLOT, MenuPaint, MenuState, MenuView, MousePointer,
    OpenTheme, Rc, RuntimeEvent, SETTINGS_FOOTER_GAP, SETTINGS_FOOTER_ICON_SLOT, SETTINGS_FOOTER_PADDING_X, ScrollBox,
    SettingDirection, SettingsCategory, SettingsFooterWidgets, SettingsModel, SettingsRow, SettingsRowId,
    SettingsRowWidgets, SettingsWidgets, Text, View, Widget, WrapMode,
};

/// The width of each Settings value chevron.
const SETTINGS_CHEVRON_WIDTH: usize = 2;

/// The width of the centered Settings value between the chevrons.
const SETTINGS_VALUE_WIDTH: usize = 16;

/// The expanded Settings search field width in cells.
const SETTINGS_SEARCH_WIDTH: u16 = 20;

/// The height reserved for the wrapped Settings description.
const SETTINGS_FOOTER_HEIGHT: u16 = 3;

/// Which extra chrome rows the Settings column reserves.
///
/// One fact, one owner: the sync pass derives it from the save error and the
/// row overflow; the height math and the footer height read only this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsChrome {
    /// Neither extra row.
    Plain,
    /// Only the save error row plus its gap.
    SaveError,
    /// Only the hint row inside the footer.
    Hint,
    /// Both.
    SaveErrorAndHint,
}

impl SettingsChrome {
    /// Whether the scroll hint is visible.
    pub(super) const fn hint(self) -> bool {
        matches!(self, Self::Hint | Self::SaveErrorAndHint)
    }

    /// Rows plus gaps reserved beyond the base chrome.
    pub(super) const fn extra_rows(self) -> u16 {
        match self {
            Self::Plain => 0,
            Self::Hint => 1,
            Self::SaveError => 2,
            Self::SaveErrorAndHint => 3,
        }
    }

    /// The footer grows one row while the hint lives in it.
    pub(super) const fn footer_height(self) -> u16 {
        SETTINGS_FOOTER_HEIGHT + if self.hint() { 1 } else { 0 }
    }
}

/// The expanded Settings search field's focus treatment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SearchField {
    /// The field is collapsed.
    Closed,
    /// The field is open with the caret elsewhere.
    Open,
    /// The field is open and owns typing.
    Typing,
}

impl SearchField {
    /// The field state for the open flag and the focused pane.
    #[allow(
        clippy::fn_params_excessive_bools,
        reason = "the two live facts are independent and a builder would hide one"
    )]
    pub(super) const fn new(open: bool, search_pane: bool) -> Self {
        match (open, search_pane) {
            (false, _) => Self::Closed,
            (true, true) => Self::Typing,
            (true, false) => Self::Open,
        }
    }
}

fn binding_error(errors: &[(Action, String)], id: SettingsRowId) -> Option<&str> {
    let SettingsRowId::Binding(action) = id else {
        return None;
    };
    errors.iter().find(|(candidate, _)| *candidate == action).map(|(_, message)| message.as_str())
}

fn build_settings_footer(app: &App, theme: &OpenTheme, hint_row: &View) -> SettingsFooterWidgets {
    let mut icon = IconView::new(app, SETTINGS_FOOTER_ICON_SLOT.width(), SETTINGS_FOOTER_ICON_SLOT.height());
    icon.exempt_from_dim();
    let icon_slot = View::new(app)
        .width(SETTINGS_FOOTER_ICON_SLOT.width())
        .height(SETTINGS_FOOTER_ICON_SLOT.height())
        .child(icon.slot());
    let text = Text::new(app, "")
        .fg(theme.muted)
        .selectable(false)
        .wrap(WrapMode::Word)
        .truncate(false)
        .max_height(SETTINGS_FOOTER_HEIGHT);
    let description =
        View::new(app).row().align_items(Align::Start).gap(SETTINGS_FOOTER_GAP).child(&icon_slot).child(&text);
    let root = View::new(app)
        .column()
        .height(SETTINGS_FOOTER_HEIGHT + 1)
        .justify(Justify::End)
        .padding_x(SETTINGS_FOOTER_PADDING_X)
        .child(hint_row)
        .child(&description);
    SettingsFooterWidgets { root, icon_slot, icon, text }
}

pub(super) fn build_settings_content(app: &App, proxy: &AppProxy, theme: &OpenTheme) -> SettingsWidgets {
    let category_rows = SettingsModel::categories()
        .into_iter()
        .map(|category| build_category_row(app, proxy, theme, category))
        .collect::<Vec<_>>();
    let category_scroll = ScrollBox::new(app).direction(FlexDirection::Column).width(CATEGORY_WIDTH).focusable(false);
    let category_wheel_stride = Rc::new(Cell::new(1));
    crate::shell::grid::attach_wheel_instant(&category_scroll, category_wheel_stride.clone());
    for row in &category_rows {
        category_scroll.add(&row.root);
    }

    let settings_rows = Vec::new();
    let settings_scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false).grow(1.0);
    let settings_wheel_stride = Rc::new(Cell::new(1));
    crate::shell::grid::attach_wheel_instant(&settings_scroll, settings_wheel_stride.clone());
    let context_view = crate::shell::context_settings_view::ContextSettingsView::new(app, proxy, theme);
    let columns = View::new(app).row().gap(2).child(&category_scroll).child(&settings_scroll);
    let scroll_hint = Text::new(app, "Scroll with ↑/↓ or the wheel").fg(theme.muted).truncate(true).selectable(false);
    let scroll_hint_row = View::new(app).row().height(1).shrink(0.0).justify(Justify::End).child(&scroll_hint);
    let footer = build_settings_footer(app, theme, &scroll_hint_row);
    let save_error = Text::new(app, "").fg(theme.error).selectable(false).truncate(true).visible(false);
    let content =
        View::new(app).column().grow(1.0).gap(1).visible(false).child(&columns).child(&footer.root).child(&save_error);

    SettingsWidgets {
        content,
        category_rows,
        category_scroll,
        category_wheel_stride,
        rows: settings_rows,
        scroll: settings_scroll,
        context: context_view,
        wheel_stride: settings_wheel_stride,
        hint_row: scroll_hint_row,
        hint: scroll_hint,
        columns,
        footer,
        save_error,
    }
}

fn build_category_row(
    app: &App,
    proxy: &AppProxy,
    theme: &OpenTheme,
    category: SettingsCategory,
) -> CategoryRowWidgets {
    let mut icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let text = Text::new(app, category.label()).fg(theme.foreground).selectable(false);
    let root = View::new(app)
        .row()
        .height(1)
        .shrink(0.0)
        .gap(1)
        .padding_x(1)
        .mouse_pointer(MousePointer::POINTER)
        .child(icon.slot())
        .child(&text);
    let click_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::SelectCategory(category)));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let _ =
            hover_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::HoverCategory { category, hovered }));
    });
    CategoryRowWidgets { category, root, icon, text }
}

/// One chevron cell: the pointer target for a single step in one direction.
fn build_chevron(app: &App, glyph: &Text) -> View {
    View::new(app)
        .row()
        .width(SETTINGS_CHEVRON_WIDTH)
        .height(1)
        .justify(Justify::Center)
        .mouse_pointer(MousePointer::POINTER)
        .child(glyph)
}

/// Whether a Settings row paints the previous and next chevrons.
pub(super) fn row_shows_chevrons(id: SettingsRowId) -> bool {
    !id.is_action()
}

/// Whether a Settings row paints its value cell.
pub(super) fn row_shows_value(id: SettingsRowId) -> bool {
    !id.is_button()
}

/// The shell event a click anywhere on a Settings row sends.
pub(super) fn row_click_event(id: SettingsRowId) -> crate::shell::state::ShellEvent {
    if id.is_button() {
        crate::shell::state::ShellEvent::ActivateRow(id)
    } else {
        crate::shell::state::ShellEvent::SelectRow(id)
    }
}

fn build_settings_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, id: SettingsRowId) -> SettingsRowWidgets {
    let label = Text::new(app, "").fg(theme.foreground).selectable(false);
    let previous_chevron = Text::new(app, "‹").fg(theme.muted).selectable(false);
    let next_chevron = Text::new(app, "›").fg(theme.muted).selectable(false);
    let value = Text::new(app, "").fg(theme.muted).selectable(false).truncate(true);

    let previous_root = build_chevron(app, &previous_chevron);
    let previous_proxy = proxy.clone();
    previous_root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = previous_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::AdjustSetting {
            row: id,
            direction: SettingDirection::Previous,
        }));
    });
    let next_root = build_chevron(app, &next_chevron);
    let next_proxy = proxy.clone();
    next_root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = next_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::AdjustSetting {
            row: id,
            direction: SettingDirection::Next,
        }));
    });

    let value_area = View::new(app)
        .row()
        .width(SETTINGS_VALUE_WIDTH)
        .height(1)
        .justify(Justify::Center)
        .child(&value)
        .mouse_pointer(MousePointer::POINTER);
    if !row_shows_chevrons(id) {
        previous_root.visible(false);
        next_root.visible(false);
    }
    let value_root = View::new(app)
        .row()
        .height(1)
        .grow(1.0)
        .justify(Justify::End)
        .bg(theme.surface)
        .padding_edge(Edge::Right, 1)
        .child(&previous_root)
        .child(&value_area)
        .child(&next_root);
    if !row_shows_value(id) {
        // The whole row is the button; a value cell would just be noise.
        value_root.visible(false);
    }
    let root = View::new(app)
        .row()
        .height(1)
        .shrink(0.0)
        .bg(theme.surface)
        .padding_x(1)
        .mouse_pointer(MousePointer::POINTER)
        .child(&label)
        .child(&value_root);

    let row_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let event = row_click_event(id);
        let _ = row_proxy.send(RuntimeEvent::State(event));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        if hovered {
            let _ = hover_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::HoverRow(id)));
        }
    });
    let value_proxy = proxy.clone();
    value_area.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = value_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::ActivateRow(id)));
    });
    SettingsRowWidgets {
        id,
        label_source: String::new(),
        label_ranges: Vec::new(),
        label_match_fg: Color::TRANSPARENT,
        value_source: String::new(),
        value_ranges: Vec::new(),
        value_match_fg: Color::TRANSPARENT,
        root,
        label,
        value_root,
        value_area,
        value,
        previous_chevron,
        next_chevron,
    }
}

/// The centered value with the matched characters tinted.
fn centered_value_content(
    app: &App,
    value: &str,
    width: usize,
    ranges: &[std::ops::Range<usize>],
    match_fg: Color,
) -> opentui::prelude::Content {
    let length = usize::try_from(crate::shell::label::width_of(app, value)).unwrap_or(usize::MAX);
    if length >= width {
        // `width` is display cells, so the cut must measure cells too: a
        // character count would let a wide glyph run past the value area.
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let text = crate::text::truncate(value, width, &measure);
        return crate::shell::label::styled_content(&text, ranges, match_fg);
    }
    let padding = width - length;
    let left = padding / 2;
    let right = padding - left;
    let text = format!("{}{value}{}", " ".repeat(left), " ".repeat(right));
    let shifted: Vec<std::ops::Range<usize>> =
        ranges.iter().map(|range| range.start + left..range.end + left).collect();
    crate::shell::label::styled_content(&text, &shifted, match_fg)
}

fn signature(ranges: &[std::ops::Range<usize>]) -> Vec<(usize, usize)> {
    ranges.iter().map(|range| (range.start, range.end)).collect()
}

pub(super) fn selected_settings_row(state: &MenuState) -> Option<SettingsRowId> {
    let MenuState::Settings { focus, .. } = state else {
        return None;
    };
    focus.selected()
}

fn attach_search_handlers(input: &Input, proxy: &AppProxy) {
    let input_proxy = proxy.clone();
    input.on_change(move |_, value| {
        let _ = input_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::ChangeSearch(value.to_owned())));
    });
    let focus_proxy = proxy.clone();
    let focus_input = input.clone();
    input.on_click(move |cx, _| {
        cx.stop_propagation();
        focus_input.focus();
        let _ = focus_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::FocusSearch));
    });
}

/// The collapsed header field, shown only while the search is open.
pub(super) fn build_settings_search_field(app: &App, proxy: &AppProxy) -> Input {
    let input = Input::new(app)
        .placeholder("Search settings")
        .height(1)
        .width(0)
        .visible(false)
        .set_keymap(Input::gui_keymap());
    attach_search_handlers(&input, proxy);
    input
}

/// The header search control: an icon that expands or collapses the field.
pub(super) fn build_settings_search_control(app: &App, proxy: &AppProxy) -> (View, IconView) {
    let mut icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let root = View::new(app)
        .row()
        .width(MENU_ICON_SLOT.width())
        .height(MENU_ICON_SLOT.height())
        .justify(Justify::Center)
        .bg(Color::TRANSPARENT)
        .child(icon.slot())
        .mouse_pointer(MousePointer::POINTER)
        .visible(false);

    let click_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::ToggleSettingsSearch));
    });

    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let state = if hovered { HeaderButtonState::Hovered } else { HeaderButtonState::Resting };
        let _ = hover_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::HoverSearch(state)));
    });

    (root, icon)
}

impl MenuView {
    pub(super) fn set_settings_rows(
        &mut self,
        rows: &[SettingsRow],
        selected: Option<SettingsRowId>,
        query: &str,
        highlight: bool,
        match_fg: Color,
        selected_match_fg: Color,
    ) {
        self.scroll_selected_row(rows, selected);
        for row in rows {
            if !self.settings_rows.iter().any(|widgets| widgets.id == row.id) {
                let widgets = build_settings_row(&self.app, &self.proxy, &self.theme, row.id);
                self.settings_rows.push(widgets);
            }
        }
        let order: Vec<SettingsRowId> = rows.iter().map(|row| row.id).collect();
        if order != self.settings_order {
            self.settings_scroll.clear();
            for row in rows {
                if let Some(widgets) = self.settings_rows.iter().find(|widgets| widgets.id == row.id) {
                    widgets.root.visible(true);
                    self.settings_scroll.add(&widgets.root);
                }
            }
            self.settings_order = order;
        }
        let resting = self.resting_surface();
        let app = &self.app;
        let theme = &self.theme;
        for widgets in &mut self.settings_rows {
            let row = rows.iter().find(|row| row.id == widgets.id);
            widgets.root.visible(row.is_some());
            if let Some(row) = row {
                let is_selected = selected == Some(row.id);
                let row_match_fg = if is_selected { selected_match_fg } else { match_fg };
                let label_ranges =
                    if highlight { crate::config::settings::match_ranges(&row.label, query) } else { Vec::new() };
                let value_ranges =
                    if highlight { crate::config::settings::match_ranges(&row.value, query) } else { Vec::new() };
                let label_signature = signature(&label_ranges);
                let value_signature = signature(&value_ranges);

                if widgets.label_source != row.label
                    || widgets.label_ranges != label_signature
                    || widgets.label_match_fg != row_match_fg
                {
                    let content = if label_ranges.is_empty() {
                        row.label.clone().into()
                    } else {
                        crate::shell::label::styled_content(&row.label, &label_ranges, row_match_fg)
                    };
                    widgets.label.set_text(content);
                    widgets.label_source = row.label.clone();
                    widgets.label_ranges = label_signature;
                    widgets.label_match_fg = row_match_fg;
                }
                if widgets.value_source != row.value
                    || widgets.value_ranges != value_signature
                    || widgets.value_match_fg != row_match_fg
                {
                    widgets.value.set_text(centered_value_content(
                        app,
                        &row.value,
                        SETTINGS_VALUE_WIDTH,
                        &value_ranges,
                        row_match_fg,
                    ));
                    widgets.value_source = row.value.clone();
                    widgets.value_ranges = value_signature;
                    widgets.value_match_fg = row_match_fg;
                }

                widgets.root.bg(if is_selected { theme.selection_bg } else { resting });
                widgets.label.fg(if is_selected { theme.selection_fg } else { theme.foreground });
                widgets.value_root.bg(if is_selected { theme.selection_bg } else { resting });
                widgets.value_area.bg(if is_selected { theme.selection_bg } else { resting });
                widgets.value.fg(if is_selected { theme.selection_fg } else { theme.muted });
                widgets.previous_chevron.fg(if is_selected { theme.selection_fg } else { theme.muted });
                widgets.next_chevron.fg(if is_selected { theme.selection_fg } else { theme.muted });
            }
        }
    }

    /// Paint the active category with the workspace selection treatment and
    /// the category under the pointer with the hover treatment.
    ///
    /// A running query spans every category, so the whole column mutes and
    /// drops the active surface until the query clears.
    pub(super) fn set_category_state(
        &self,
        active: SettingsCategory,
        hovered: Option<SettingsCategory>,
        paint: &MenuPaint<'_>,
        searching: bool,
    ) {
        if let Some(index) = self.category_rows.iter().position(|row| row.category == active) {
            crate::shell::surfaces::scroll_row_into_view(&self.category_scroll, index, 1, self.rows_height());
        }
        let selected_surface = crate::shell::theme_adapter::to_open_color(paint.selected_surface);
        let selected_text = crate::shell::theme_adapter::to_open_color(paint.selected_text);
        let hover_surface = crate::shell::theme_adapter::to_open_color(paint.hover_surface);
        let hover_text = crate::shell::theme_adapter::to_open_color(paint.hover_text);
        for row in &self.category_rows {
            let is_active = !searching && row.category == active;
            let is_hovered = hovered == Some(row.category);
            row.root.bg(if is_active {
                selected_surface
            } else if is_hovered {
                hover_surface
            } else {
                self.resting_surface()
            });
            row.text.fg(if is_active {
                selected_text
            } else if is_hovered {
                hover_text
            } else if searching {
                self.theme.muted
            } else {
                self.theme.foreground
            });
        }
    }

    /// Keep the selected row inside the scrolled row viewport.
    pub(super) fn scroll_selected_row(&self, rows: &[SettingsRow], selected: Option<SettingsRowId>) {
        let Some(index) = rows.iter().position(|row| Some(row.id) == selected) else {
            return;
        };
        let rows_viewport = self.rows_height();
        if rows_viewport == 0 {
            return;
        }
        let index = f64::from(u16::try_from(index).unwrap_or(u16::MAX));
        let viewport = f64::from(rows_viewport);
        let current = self.settings_scroll.scroll_position().1;
        let target = if index < current {
            index
        } else if index + 1.0 > current + viewport {
            index + 1.0 - viewport
        } else {
            current
        };
        self.settings_scroll.scroll_to(0.0, target.max(0.0));
    }

    pub(super) fn set_search_value(&self, value: &str) {
        // While focused, the Input owns its text and undo history; the query
        // trails it by one runtime event. Rewriting it would clear undo.
        if !self.search_input.is_focused() && self.search_input.value() != value {
            self.search_input.set_value(value);
        }
    }

    /// Expand or collapse the header search field and follow its focus.
    pub(super) fn set_search_open(&self, field: SearchField) {
        let open = field != SearchField::Closed;
        self.search_input.visible(open);
        self.search_input.width(if open { SETTINGS_SEARCH_WIDTH } else { 0 });
        let typing = field == SearchField::Typing;
        self.input.set_search_focused(typing);
        if typing {
            self.search_input.focus();
        } else {
            self.panel.focus();
        }
    }

    pub(super) fn set_footer(
        &mut self,
        row: Option<&SettingsRow>,
        capture: &crate::keys::capture::CaptureState,
        binding_errors: &[(Action, String)],
        query: &str,
        highlight: bool,
        match_fg: Color,
    ) {
        use crate::keys::capture::CaptureState;
        let text = match capture {
            CaptureState::Capturing { action } => {
                format!("Press a key for {}. Esc cancels.", action.label())
            }
            CaptureState::Rejected { action, message } => {
                format!("{message} Press another key for {}. Esc cancels.", action.label())
            }
            CaptureState::Conflict { action, shortcut, occupant } => format!(
                "{shortcut} belongs to {}. S swaps it to {}, K keeps both, Esc cancels.",
                occupant.label(),
                action.label()
            ),
            CaptureState::Idle => row.map_or_else(String::new, |row| {
                // A shortcut that cannot parse binds nothing, so the row's own
                // help would hide the reason. The diagnostic wins instead.
                let Some(message) = binding_error(binding_errors, row.id) else {
                    let mut text = row.help.to_owned();
                    if let Some(tradeoff) = row.tradeoff {
                        text.push_str("  ");
                        text.push_str(tradeoff);
                    }
                    return text;
                };
                message.to_owned()
            }),
        };
        if highlight {
            let ranges = crate::config::settings::match_ranges(&text, query);
            if ranges.is_empty() {
                self.footer.text.set_text(text);
            } else {
                self.footer.text.set_text(crate::shell::label::styled_content(&text, &ranges, match_fg));
            }
        } else {
            self.footer.text.set_text(text);
        }
        self.footer.icon_slot.visible(row.is_some() && matches!(capture, CaptureState::Idle));
    }

    pub(super) fn set_footer_literal(&mut self, text: &str, with_icon: bool) {
        self.footer.text.set_text(text.to_owned());
        self.footer.icon_slot.visible(with_icon);
    }
}

#[cfg(test)]
mod tests {
    use super::centered_value_content;
    use opentui::prelude::Color;
    use opentui::testing::TestApp;

    #[test]
    fn a_wide_value_is_cut_by_display_cells_not_characters() {
        let app = TestApp::new(40, 5);
        let content = centered_value_content(&app, "中文测试中文测试", 8, &[], Color::GREEN);
        let text = content.plain_text();
        assert!(crate::shell::label::width_of(&app, &text) <= 8, "{text:?} overflows the 8-cell value");
        assert!(text.chars().count() < 8, "the cut follows cells, not characters: {text:?}");
    }
}
