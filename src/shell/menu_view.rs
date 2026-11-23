//! The `OpenTUI` floating menu and Settings panel.

use super::layout::floating_panel_layout;
use super::runtime::RuntimeEvent;
use super::state::{CloseButtonState, MenuView as MenuState, RootMenuItem, SettingsPane};
use crate::config::UiStyle;
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsContext, SettingsModel, SettingsRow, SettingsRowId};
use crate::icons::runtime::IconSlotSize;
use crate::icons::view::IconView;
use crate::keys::action::Action;
use crate::theme::Color as ThemeColor;
use opentui::prelude::{
    Align, App, AppProxy, BorderStyle, Color, Container, Edge, FlexDirection, Input, Justify, MousePointer, ScrollBox,
    Sides, Text, Theme as OpenTheme, View, Widget, WrapMode,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The framework inputs for one menu sync pass.
pub(crate) struct MenuPaint<'a> {
    /// The live settings context.
    pub(crate) context: &'a SettingsContext,
    /// The accent-derived selected surface.
    pub(crate) selected_surface: ThemeColor,
    /// The readable accent text on the selected surface.
    pub(crate) selected_text: ThemeColor,
    /// The save error shown above the footer.
    pub(crate) save_error: Option<&'a str>,
    /// The close button's current state.
    pub(crate) close_button: CloseButtonState,
    /// The live key-capture state.
    pub(crate) capture: &'a crate::keys::capture::CaptureState,
}

/// The fixed opacity for the shared floating-panel scrim.
const SCRIM_ALPHA: u8 = 89;
/// The width of each Settings value chevron.
const SETTINGS_CHEVRON_WIDTH: usize = 2;
/// The width of the centered Settings value between the chevrons.
const SETTINGS_VALUE_WIDTH: usize = 16;
/// The Settings category column width in cells.
const CATEGORY_WIDTH: u16 = 20;
/// The height reserved for the wrapped Settings description.
const SETTINGS_FOOTER_HEIGHT: u16 = 3;
/// Search row, its gap, the footer (three rows, plus one while the hint lives
/// in it), and its gap. The hint row and
/// the save error reserve extra rows on top of this base.
const SETTINGS_BASE_CHROME: u16 = 6;

/// Which extra chrome rows the Settings column reserves.
///
/// One fact, one owner: the sync pass derives it from the save error and the
/// row overflow; the height math and the footer height read only this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsChrome {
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
    const fn hint(self) -> bool {
        matches!(self, Self::Hint | Self::SaveErrorAndHint)
    }

    /// Rows plus gaps reserved beyond the base chrome.
    const fn extra_rows(self) -> u16 {
        match self {
            Self::Plain => 0,
            Self::Hint => 1,
            Self::SaveError => 2,
            Self::SaveErrorAndHint => 3,
        }
    }

    /// The footer grows one row while the hint lives in it.
    const fn footer_height(self) -> u16 {
        SETTINGS_FOOTER_HEIGHT + if self.hint() { 1 } else { 0 }
    }
}
/// The horizontal padding on each side of the Settings description footer.
const SETTINGS_FOOTER_PADDING_X: u16 = 1;
/// The gap between the Settings description marker and text.
const SETTINGS_FOOTER_GAP: u16 = 1;
/// The compact raster slot used by menu icons.
pub(super) const MENU_ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The raster slot used by the Settings description marker.
pub(super) const SETTINGS_FOOTER_ICON_SLOT: IconSlotSize = MENU_ICON_SLOT;

/// Framework-owned input state for the floating menu.
///
/// Domain menu state remains in the tagged shell state. This adapter only
/// tells the global key router whether the floating layer currently owns
/// input.
#[derive(Debug, Clone)]
pub(crate) struct MenuInputAdapter {
    active: Rc<Cell<bool>>,
    app_keys: Rc<RefCell<Vec<(String, Action)>>>,
}

impl MenuInputAdapter {
    fn new() -> Self {
        Self { active: Rc::new(Cell::new(false)), app_keys: Rc::new(RefCell::new(Vec::new())) }
    }

    /// Whether the floating menu currently owns input.
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    fn set_active(&self, active: bool) {
        self.active.set(active);
    }

    /// Replace the live app-level shortcuts, as canonical stroke/action pairs.
    pub(crate) fn set_app_keys(&self, keys: Vec<(String, Action)>) {
        self.app_keys.replace(keys);
    }

    /// The app-level action one canonical stroke currently owns, if any.
    pub(crate) fn app_action(&self, stroke: &str) -> Option<Action> {
        self.app_keys.borrow().iter().find(|(candidate, _)| candidate == stroke).map(|(_, action)| *action)
    }
}

pub(crate) use super::layout::FloatingPanelKind as MenuPanelKind;

#[derive(Debug)]
struct RootRowWidgets {
    root: View,
    icon: IconView,
    text: Text,
}

#[derive(Debug)]
struct SettingsRowWidgets {
    id: SettingsRowId,
    label_source: String,
    value_source: String,
    root: View,
    label: Text,
    value_root: View,
    value_area: View,
    value: Text,
    previous_chevron: Text,
    next_chevron: Text,
}

#[derive(Debug)]
struct SettingsFooterWidgets {
    root: View,
    icon_slot: View,
    icon: IconView,
    text: Text,
}

#[derive(Debug)]
struct CloseButtonWidgets {
    root: View,
    icon: IconView,
}

#[derive(Debug)]
struct HelpWidgets {
    root: View,
    title: Text,
    structural: Text,
    controls: Vec<Text>,
}

#[derive(Debug)]
struct AboutWidgets {
    root: View,
    title: Text,
    version: Text,
    rewrite: Text,
    link: Text,
}

/// The mounted floating menu widgets.
#[derive(Debug)]
pub(crate) struct MenuView {
    app: App,
    proxy: AppProxy,
    scrim: View,
    panel: View,
    panel_header_row: View,
    panel_header: Text,
    close_button: CloseButtonWidgets,
    root_content: View,
    root_rows: [RootRowWidgets; 4],
    settings_content: View,
    search_input: Input,
    search_label: Text,
    category_rows: Vec<CategoryRowWidgets>,
    category_scroll: ScrollBox,
    category_wheel_stride: Rc<Cell<u16>>,
    settings_rows: Vec<SettingsRowWidgets>,
    settings_order: Vec<SettingsRowId>,
    settings_scroll: ScrollBox,
    settings_wheel_stride: Rc<Cell<u16>>,
    settings_columns: View,
    settings_content_height: u16,
    chrome: SettingsChrome,
    scroll_hint_row: View,
    scroll_hint: Text,
    footer: SettingsFooterWidgets,
    save_error: Text,
    help: HelpWidgets,
    about: AboutWidgets,
    theme: OpenTheme,
    ui_style: UiStyle,
    input: MenuInputAdapter,
    viewport: super::layout::ShellViewport,
    panel_kind: MenuPanelKind,
}

impl MenuView {
    /// Build and mount the floating layer above the workspace.
    pub(crate) fn new(
        app: &App,
        proxy: &AppProxy,
        theme: &OpenTheme,
        viewport: super::layout::ShellViewport,
        ui_style: UiStyle,
    ) -> Self {
        let scrim = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .z_index(100)
            .bg(Color::rgba(0, 0, 0, SCRIM_ALPHA))
            .fill_dims_images(true)
            .visible(false);
        attach_scrim_handler(&scrim, proxy);

        let root_content = View::new(app).column().visible(false);
        let root_rows = RootMenuItem::ALL.map(|item| build_root_row(app, proxy, theme, item));
        for row in &root_rows {
            root_content.child(&row.root);
        }

        let settings = build_settings_content(app, proxy, theme);
        let (search_input, search_label) = (settings.search_input, settings.search_label);
        let (category_rows, category_scroll) = (settings.category_rows, settings.category_scroll);
        let (settings_rows, settings_scroll) = (settings.rows, settings.scroll);
        let (settings_wheel_stride, category_wheel_stride) = (settings.wheel_stride, settings.category_wheel_stride);
        let (scroll_hint_row, scroll_hint) = (settings.hint_row, settings.hint);
        let (settings_columns, settings_content) = (settings.columns, settings.content);
        let (footer, save_error) = (settings.footer, settings.save_error);

        let help = build_help_content(app, theme);
        let about = build_about_content(app, theme);

        let panel_header = Text::new(app, "Menu").fg(theme.accent).bold().selectable(false);
        let close_button = build_close_button(app, proxy);
        let panel_header_row = View::new(app)
            .row()
            .height(1)
            .padding_edge(Edge::Right, 1)
            .child(&panel_header)
            .child(&View::new(app).grow(1.0))
            .child(&close_button.root);
        let panel = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .z_index(101)
            .column()
            .border(BorderStyle::Rounded)
            .border_sides(Sides::NONE)
            .border_color(theme.border)
            .bg(theme.surface)
            .padding_y(1)
            .focusable(true)
            .visible(false)
            .child(&panel_header_row)
            .child(&View::new(app).height(1))
            .child(&root_content)
            .child(&settings_content)
            .child(&help.root)
            .child(&about.root);
        attach_panel_handler(&panel);

        let root = app.root();
        root.add(&scrim);
        root.add(&panel);

        let mut view = Self {
            app: app.clone(),
            proxy: proxy.clone(),
            scrim,
            panel,
            panel_header_row,
            panel_header,
            close_button,
            root_content,
            root_rows,
            settings_content,
            search_input,
            search_label,
            category_rows,
            category_scroll,
            category_wheel_stride,
            settings_rows,
            settings_order: Vec::new(),
            settings_scroll,
            settings_wheel_stride,
            settings_columns,
            settings_content_height: 0,
            chrome: SettingsChrome::Plain,
            scroll_hint_row,
            scroll_hint,
            footer,
            save_error,
            help,
            about,
            theme: *theme,
            ui_style,
            input: MenuInputAdapter::new(),
            viewport,
            panel_kind: MenuPanelKind::Root,
        };
        view.apply_ui_style(ui_style);
        view.apply_layout(viewport, MenuPanelKind::Root);
        view
    }

    /// The adapter used by the global key router.
    pub(crate) fn input_adapter(&self) -> MenuInputAdapter {
        self.input.clone()
    }

    /// Publish the live app-level shortcuts to the key router.
    pub(crate) fn set_app_keys(&self, keys: Vec<(String, Action)>) {
        self.input.set_app_keys(keys);
    }

    /// Show or hide the complete floating layer.
    pub(crate) fn set_visible(&self, visible: bool) {
        self.input.set_active(visible);
        self.scrim.visible(visible);
        self.panel.visible(visible);
    }

    /// The runtime image mounted in the Settings description footer.
    pub(super) fn footer_icon(&mut self) -> &mut IconView {
        &mut self.footer.icon
    }

    /// The runtime image mounted in the floating-panel close button.
    pub(super) fn close_icon(&mut self) -> &mut IconView {
        &mut self.close_button.icon
    }

    /// The runtime image mounted beside one Escape-menu label.
    pub(super) fn root_icon(&mut self, item: RootMenuItem) -> Option<&mut IconView> {
        let index = RootMenuItem::ALL.iter().position(|candidate| *candidate == item)?;
        self.root_rows.get_mut(index).map(|row| &mut row.icon)
    }

    /// The Settings categories currently mounted in the category column.
    pub(super) fn categories(&self) -> impl Iterator<Item = SettingsCategory> + '_ {
        self.category_rows.iter().map(|row| row.category)
    }

    /// The runtime image mounted beside one Settings category label.
    pub(super) fn category_icon(&mut self, category: SettingsCategory) -> Option<&mut IconView> {
        self.category_rows.iter_mut().find(|row| row.category == category).map(|row| &mut row.icon)
    }

    /// Whether the Settings description footer currently contains a raster image.
    #[cfg(test)]
    pub(super) fn footer_icon_has_image(&self) -> bool {
        self.footer.icon.has_image()
    }

    /// The current presentation in the Settings description footer.
    #[cfg(test)]
    pub(super) fn footer_icon_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.footer.icon.presentation()
    }

    /// The mounted raster size in the Settings description footer.
    #[cfg(test)]
    pub(super) fn footer_icon_raster_size(&self) -> Option<(u32, u32)> {
        self.footer.icon.raster_size()
    }

    /// The current presentation in the close-button slot.
    #[cfg(test)]
    pub(super) fn close_icon_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.close_button.icon.presentation()
    }

    /// The current presentation beside one Escape-menu label.
    #[cfg(test)]
    pub(super) fn root_icon_presentation(
        &self,
        item: RootMenuItem,
    ) -> Option<crate::icons::view::IconSlotPresentation> {
        let index = RootMenuItem::ALL.iter().position(|candidate| *candidate == item)?;
        self.root_rows.get(index).map(|row| row.icon.presentation())
    }

    /// The current presentation beside one Settings category label.
    #[cfg(test)]
    pub(super) fn category_icon_presentation(
        &self,
        category: SettingsCategory,
    ) -> Option<crate::icons::view::IconSlotPresentation> {
        self.category_rows.iter().find(|row| row.category == category).map(|row| row.icon.presentation())
    }

    /// Synchronize the visible menu with the tagged shell state.
    pub(crate) fn sync(&mut self, state: Option<&MenuState>, settings: Option<&SettingsModel>, paint: &MenuPaint<'_>) {
        let Some(state) = state else {
            self.set_visible(false);
            return;
        };
        self.set_visible(true);
        self.settings_wheel_stride.set(paint.context.wheel_step());
        self.category_wheel_stride.set(paint.context.wheel_step());
        self.set_close_button_state(paint.close_button);
        match state {
            MenuState::Root { selected } => {
                self.set_view(MenuPanelKind::Root, "Menu");
                self.set_root_selection(*selected);
                self.set_search_focus(false);
            }
            MenuState::Settings { pane, query, category } => {
                self.set_view(MenuPanelKind::Settings, "Settings");
                self.set_search_value(query);
                let filter = if query.trim().is_empty() { Some(*category) } else { None };
                let rows = settings.map(|model| model.rows(query, paint.context, filter)).unwrap_or_default();
                let base = self
                    .settings_content_height
                    .saturating_sub(SETTINGS_BASE_CHROME + if paint.save_error.is_some() { 2 } else { 0 });
                let overflow = rows.len() > usize::from(base);
                // The hint only earns its row when at least one row survives it.
                let hint = overflow && base >= 2;
                self.chrome = match (paint.save_error.is_some(), hint) {
                    (false, false) => SettingsChrome::Plain,
                    (true, false) => SettingsChrome::SaveError,
                    (false, true) => SettingsChrome::Hint,
                    (true, true) => SettingsChrome::SaveErrorAndHint,
                };
                self.scroll_hint_row.visible(hint);
                self.footer.root.height(self.chrome.footer_height());
                self.apply_rows_height();
                let selected = selected_settings_row(state);
                self.set_settings_rows(&rows, selected);
                self.set_category_state(*category, paint);
                self.set_search_focus(matches!(pane, SettingsPane::Search { .. } | SettingsPane::NoResults));
                self.set_footer(rows.iter().find(|row| Some(row.id) == selected), paint.capture);
            }
            MenuState::Help => {
                self.set_view(MenuPanelKind::Help, "Help");
                self.set_search_focus(false);
                let table = paint.context.keys().binding_table();
                for (control, action) in self.help.controls.iter().zip(HELP_ACTIONS) {
                    let shortcuts = table.get(action);
                    let keys = if shortcuts.is_empty() { "unbound".to_owned() } else { shortcuts.join(", ") };
                    control.set_text(format!("{:<14}{keys}", action.label()));
                }
            }
            MenuState::About => {
                self.set_view(MenuPanelKind::About, "About");
                self.set_search_focus(false);
            }
        }
        self.set_save_error(paint.save_error);
    }

    /// Apply the current `OpenTUI` theme to every menu widget.
    pub(crate) fn apply_theme(&mut self, theme: OpenTheme) {
        self.theme = theme;
        self.panel_header.fg(theme.accent);
        self.help.title.fg(theme.accent);
        self.help.structural.fg(theme.muted);
        for control in &self.help.controls {
            control.fg(theme.foreground);
        }
        self.scroll_hint.fg(theme.muted);
        self.about.title.fg(theme.accent);
        self.about.version.fg(theme.foreground);
        self.about.rewrite.fg(theme.muted);
        self.about.link.fg(theme.accent);
        self.search_label.fg(theme.muted);
        for row in &self.category_rows {
            row.text.fg(theme.foreground);
        }
        self.footer.text.fg(theme.muted);
        self.save_error.fg(theme.error);
        self.search_input
            .colors(theme.foreground, theme.input_bg)
            .focused_colors(theme.foreground, theme.input_focused_bg)
            .placeholder_color(theme.muted)
            .cursor_color(theme.cursor);
        for row in &self.root_rows {
            row.text.fg(theme.foreground);
        }
        for row in &self.settings_rows {
            row.label.fg(theme.foreground);
            row.value.fg(theme.muted);
            row.previous_chevron.fg(theme.muted);
            row.next_chevron.fg(theme.muted);
        }
        self.apply_surface_style();
    }

    /// Apply the live interface style to every floating surface.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        self.apply_surface_style();
        self.apply_layout(self.viewport, self.panel_kind);
    }

    fn apply_surface_style(&self) {
        let surface = self.resting_surface();
        let border_sides = match self.ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        };
        self.panel.bg(surface).border_sides(border_sides).border_color(self.theme.border);
        self.close_button.root.bg(surface);
        self.root_content.bg(surface);
        self.settings_content.bg(surface);
        self.footer.root.bg(surface);
        self.help.root.bg(surface);
        self.about.root.bg(surface);
        for row in &self.category_rows {
            row.root.bg(surface);
        }
        for row in &self.root_rows {
            row.root.bg(surface);
        }
        for row in &self.settings_rows {
            row.root.bg(surface);
            row.value_root.bg(surface);
            row.value_area.bg(surface);
        }
    }

    /// Apply responsive floating-panel geometry.
    pub(crate) fn apply_layout(&mut self, viewport: super::layout::ShellViewport, kind: MenuPanelKind) {
        self.viewport = viewport;
        self.panel_kind = kind;
        let layout = floating_panel_layout(viewport, kind, self.ui_style);
        self.scrim.width(viewport.width).height(viewport.height);
        self.settings_content.width(layout.content_width);
        self.footer.root.width(layout.content_width);
        self.footer.text.width(
            layout
                .content_width
                .saturating_sub(SETTINGS_FOOTER_PADDING_X.saturating_mul(2))
                .saturating_sub(MENU_ICON_SLOT.width())
                .saturating_sub(SETTINGS_FOOTER_GAP),
        );
        self.panel_header_row.width(layout.content_width);
        self.panel
            .width(layout.width)
            .height(layout.height)
            .position(Edge::Left, layout.left)
            .position(Edge::Top, layout.top);
        self.settings_content_height = layout.content_height;
        self.apply_rows_height();
    }

    /// The row viewport: content minus the base chrome and whatever extra
    /// chrome rows are live. One owner for sync, layout, and selection scroll.
    fn rows_height(&self) -> u16 {
        self.settings_content_height.saturating_sub(SETTINGS_BASE_CHROME + self.chrome.extra_rows())
    }

    /// Push the shared row viewport into the column and the scroll box.
    fn apply_rows_height(&self) {
        let rows_height = self.rows_height();
        self.settings_columns.height(rows_height);
        self.settings_scroll.height(rows_height);
        self.category_scroll.height(rows_height);
    }

    fn set_view(&mut self, kind: MenuPanelKind, title: &str) {
        self.root_content.visible(kind == MenuPanelKind::Root);
        self.settings_content.visible(kind == MenuPanelKind::Settings);
        self.help.root.visible(kind == MenuPanelKind::Help);
        self.about.root.visible(kind == MenuPanelKind::About);
        self.panel_header.set_text(format!("  {title}"));
        if self.panel_kind != kind {
            self.apply_layout(self.viewport, kind);
        }
    }

    fn set_close_button_state(&self, state: CloseButtonState) {
        let background = match state {
            CloseButtonState::Resting => Color::TRANSPARENT,
            CloseButtonState::Hovered => self.theme.highlight_bg,
        };
        self.close_button.root.bg(background);
    }

    fn set_root_selection(&self, selected: Option<RootMenuItem>) {
        for (item, row) in RootMenuItem::ALL.iter().zip(&self.root_rows) {
            let is_selected = selected == Some(*item);
            row.root.bg(if is_selected { self.theme.selection_bg } else { self.resting_surface() });
            row.text.fg(if is_selected { self.theme.selection_fg } else { self.theme.foreground });
        }
    }

    fn set_settings_rows(&mut self, rows: &[SettingsRow], selected: Option<SettingsRowId>) {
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
                if widgets.label_source != row.label {
                    widgets.label.set_text(row.label);
                    widgets.label_source = row.label.to_owned();
                }
                if widgets.value_source != row.value {
                    widgets.value.set_text(centered_value(app, &row.value, SETTINGS_VALUE_WIDTH));
                    widgets.value_source = row.value.clone();
                }
                let is_selected = selected == Some(row.id);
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

    /// Paint the active category with the workspace selection treatment.
    fn set_category_state(&self, active: SettingsCategory, paint: &MenuPaint<'_>) {
        if let Some(index) = self.category_rows.iter().position(|row| row.category == active) {
            super::surfaces::scroll_row_into_view(&self.category_scroll, index, 1, self.rows_height());
        }
        let selected_surface = super::theme_adapter::to_open_color(paint.selected_surface);
        let selected_text = super::theme_adapter::to_open_color(paint.selected_text);
        for row in &self.category_rows {
            let is_active = row.category == active;
            row.root.bg(if is_active { selected_surface } else { self.resting_surface() });
            row.text.fg(if is_active { selected_text } else { self.theme.foreground });
        }
    }

    /// Keep the selected row inside the scrolled row viewport.
    fn scroll_selected_row(&self, rows: &[SettingsRow], selected: Option<SettingsRowId>) {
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

    fn set_search_value(&self, value: &str) {
        if self.search_input.value() != value {
            self.search_input.set_value(value);
        }
    }

    fn set_search_focus(&self, focused: bool) {
        if focused {
            self.search_input.focus();
        } else {
            self.panel.focus();
        }
    }

    fn set_footer(&mut self, row: Option<&SettingsRow>, capture: &crate::keys::capture::CaptureState) {
        use crate::keys::capture::CaptureState;
        let text = match capture {
            CaptureState::Capturing { action } => {
                format!("Press a key for {}. Esc cancels.", action.label())
            }
            CaptureState::Conflict { action, shortcut, occupant } => format!(
                "{shortcut} belongs to {}. S swaps it to {}, K keeps both, Esc cancels.",
                occupant.label(),
                action.label()
            ),
            CaptureState::Idle => row.map_or_else(String::new, |row| {
                let mut text = row.help.to_owned();
                if let Some(tradeoff) = row.tradeoff {
                    text.push_str("  ");
                    text.push_str(tradeoff);
                }
                text
            }),
        };
        self.footer.text.set_text(text);
        self.footer.icon_slot.visible(row.is_some() && matches!(capture, CaptureState::Idle));
    }

    fn resting_surface(&self) -> Color {
        match self.ui_style {
            UiStyle::Solid => self.theme.surface,
            UiStyle::Outline => Color::TRANSPARENT,
        }
    }

    fn set_save_error(&self, error: Option<&str>) {
        match error {
            Some(error) => {
                self.save_error.set_text(error);
                self.save_error.visible(true);
            }
            None => {
                self.save_error.visible(false);
            }
        }
    }
}

fn build_close_button(app: &App, proxy: &AppProxy) -> CloseButtonWidgets {
    let icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let root = View::new(app)
        .row()
        .width(MENU_ICON_SLOT.width())
        .height(MENU_ICON_SLOT.height())
        .justify(Justify::Center)
        .bg(Color::TRANSPARENT)
        .child(icon.slot())
        .mouse_pointer(MousePointer::POINTER);

    let click_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::State(super::state::ShellEvent::CloseMenu));
    });

    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let state = if hovered { CloseButtonState::Hovered } else { CloseButtonState::Resting };
        let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverClose(state)));
    });

    CloseButtonWidgets { root, icon }
}

fn build_root_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, item: RootMenuItem) -> RootRowWidgets {
    let icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let text = Text::new(app, item.label()).fg(theme.foreground).selectable(false);
    let root = View::new(app).row().height(1).gap(1).bg(theme.surface).padding_x(1).child(icon.slot()).child(&text);
    let item_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = item_proxy.send(RuntimeEvent::State(super::state::ShellEvent::ActivateRoot(item)));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        if hovered {
            let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverRoot(item)));
        }
    });
    RootRowWidgets { root, icon, text }
}

fn build_settings_footer(app: &App, theme: &OpenTheme, hint_row: &View) -> SettingsFooterWidgets {
    let icon = IconView::new(app, SETTINGS_FOOTER_ICON_SLOT.width(), SETTINGS_FOOTER_ICON_SLOT.height());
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

/// The mounted Settings panel pieces, built apart from the shell menu.
struct SettingsWidgets {
    content: View,
    search_input: Input,
    search_label: Text,
    category_rows: Vec<CategoryRowWidgets>,
    category_scroll: ScrollBox,
    category_wheel_stride: Rc<Cell<u16>>,
    rows: Vec<SettingsRowWidgets>,
    scroll: ScrollBox,
    wheel_stride: Rc<Cell<u16>>,
    hint_row: View,
    hint: Text,
    columns: View,
    footer: SettingsFooterWidgets,
    save_error: Text,
}

fn build_settings_content(app: &App, proxy: &AppProxy, theme: &OpenTheme) -> SettingsWidgets {
    let search_input = Input::new(app).placeholder("Search settings").grow(1.0);
    attach_search_handlers(&search_input, proxy);
    let search_label = Text::new(app, "Search").fg(theme.muted).selectable(false);
    let search_row = View::new(app).row().height(1).gap(1).padding_x(1).child(&search_label).child(&search_input);

    let category_rows = SettingsModel::categories()
        .into_iter()
        .map(|category| build_category_row(app, proxy, theme, category))
        .collect::<Vec<_>>();
    let category_scroll = ScrollBox::new(app).direction(FlexDirection::Column).width(CATEGORY_WIDTH).focusable(false);
    let category_wheel_stride = Rc::new(Cell::new(1));
    super::grid::attach_wheel(&category_scroll, category_wheel_stride.clone());
    for row in &category_rows {
        category_scroll.add(&row.root);
    }

    let settings_rows = Vec::new();
    let settings_scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false).grow(1.0);
    let settings_wheel_stride = Rc::new(Cell::new(1));
    super::grid::attach_wheel(&settings_scroll, settings_wheel_stride.clone());
    let columns = View::new(app).row().gap(2).child(&category_scroll).child(&settings_scroll);
    let scroll_hint = Text::new(app, "↑/↓ or wheel to scroll").fg(theme.muted).selectable(false);
    let scroll_hint_row = View::new(app).row().height(1).shrink(0.0).justify(Justify::End).child(&scroll_hint);
    let footer = build_settings_footer(app, theme, &scroll_hint_row);
    let save_error = Text::new(app, "").fg(theme.error).selectable(false).truncate(true).visible(false);
    let content = View::new(app)
        .column()
        .grow(1.0)
        .gap(1)
        .visible(false)
        .child(&search_row)
        .child(&columns)
        .child(&footer.root)
        .child(&save_error);

    SettingsWidgets {
        content,
        search_input,
        search_label,
        category_rows,
        category_scroll,
        category_wheel_stride,
        rows: settings_rows,
        scroll: settings_scroll,
        wheel_stride: settings_wheel_stride,
        hint_row: scroll_hint_row,
        hint: scroll_hint,
        columns,
        footer,
        save_error,
    }
}

/// One clickable category row in the Settings category column.
#[derive(Debug)]
struct CategoryRowWidgets {
    category: SettingsCategory,
    root: View,
    icon: IconView,
    text: Text,
}

fn build_category_row(
    app: &App,
    proxy: &AppProxy,
    theme: &OpenTheme,
    category: SettingsCategory,
) -> CategoryRowWidgets {
    let icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let text = Text::new(app, category.label()).fg(theme.foreground).selectable(false);
    let root = View::new(app).row().height(1).shrink(0.0).gap(1).padding_x(1).child(icon.slot()).child(&text);
    let click_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::State(super::state::ShellEvent::SelectCategory(category)));
    });
    CategoryRowWidgets { category, root, icon, text }
}

fn build_settings_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, id: SettingsRowId) -> SettingsRowWidgets {
    let label = Text::new(app, "").fg(theme.foreground).selectable(false);
    let previous_chevron = Text::new(app, "‹").fg(theme.muted).selectable(false);
    let next_chevron = Text::new(app, "›").fg(theme.muted).selectable(false);
    let value = Text::new(app, "").fg(theme.muted).selectable(false).truncate(true);

    let previous_root = View::new(app)
        .row()
        .width(SETTINGS_CHEVRON_WIDTH)
        .height(1)
        .justify(Justify::Center)
        .child(&previous_chevron)
        .mouse_pointer(MousePointer::POINTER);
    let previous_proxy = proxy.clone();
    previous_root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = previous_proxy.send(RuntimeEvent::State(super::state::ShellEvent::AdjustSetting {
            row: id,
            direction: SettingDirection::Previous,
        }));
    });
    let next_root = View::new(app)
        .row()
        .width(SETTINGS_CHEVRON_WIDTH)
        .height(1)
        .justify(Justify::Center)
        .child(&next_chevron)
        .mouse_pointer(MousePointer::POINTER);
    let next_proxy = proxy.clone();
    next_root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = next_proxy.send(RuntimeEvent::State(super::state::ShellEvent::AdjustSetting {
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
    if matches!(id, SettingsRowId::ResetDefaults | SettingsRowId::Binding(_)) {
        // These rows are single actions, not cycled values.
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
    if id == SettingsRowId::ResetDefaults {
        // The whole row is the button; a value cell would just be noise.
        value_root.visible(false);
    }
    let root =
        View::new(app).row().height(1).shrink(0.0).bg(theme.surface).padding_x(1).child(&label).child(&value_root);

    let row_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let event = if id == SettingsRowId::ResetDefaults {
            super::state::ShellEvent::ActivateRow(id)
        } else {
            super::state::ShellEvent::SelectRow(id)
        };
        let _ = row_proxy.send(RuntimeEvent::State(event));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        if hovered {
            let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverRow(id)));
        }
    });
    let value_proxy = proxy.clone();
    value_area.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = value_proxy.send(RuntimeEvent::State(super::state::ShellEvent::ActivateRow(id)));
    });
    SettingsRowWidgets {
        id,
        label_source: String::new(),
        value_source: String::new(),
        root,
        label,
        value_root,
        value_area,
        value,
        previous_chevron,
        next_chevron,
    }
}

fn centered_value(app: &App, value: &str, width: usize) -> String {
    let length = usize::try_from(super::label::width_of(app, value)).unwrap_or(usize::MAX);
    if length >= width {
        return value.chars().take(width).collect();
    }
    let padding = width - length;
    let left = padding / 2;
    let right = padding - left;
    format!("{}{value}{}", " ".repeat(left), " ".repeat(right))
}

fn selected_settings_row(state: &MenuState) -> Option<SettingsRowId> {
    let MenuState::Settings { pane, .. } = state else {
        return None;
    };
    match pane {
        SettingsPane::Search { selected }
        | SettingsPane::Category { selected, .. }
        | SettingsPane::Row { selected } => Some(*selected),
        SettingsPane::NoResults => None,
    }
}

fn attach_scrim_handler(scrim: &View, proxy: &AppProxy) {
    let scrim_proxy = proxy.clone();
    scrim.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = scrim_proxy.send(RuntimeEvent::State(super::state::ShellEvent::CloseMenu));
    });
}

fn attach_panel_handler(panel: &View) {
    panel.on_click(|cx, _| cx.stop_propagation());
}

fn attach_search_handlers(input: &Input, proxy: &AppProxy) {
    let input_proxy = proxy.clone();
    input.on_change(move |_, value| {
        let _ = input_proxy.send(RuntimeEvent::State(super::state::ShellEvent::ChangeSearch(value.to_owned())));
    });
    let focus_proxy = proxy.clone();
    let focus_input = input.clone();
    input.on_click(move |cx, _| {
        cx.stop_propagation();
        focus_input.focus();
        let _ = focus_proxy.send(RuntimeEvent::State(super::state::ShellEvent::FocusSearch));
    });
}

/// The actions the Help cheat sheet lists, with their live bindings.
const HELP_ACTIONS: [Action; 8] = [
    Action::Quit,
    Action::Help,
    Action::ToggleTerminal,
    Action::Parent,
    Action::Open,
    Action::MoveDown,
    Action::ToggleSelection,
    Action::SwitchView,
];

fn build_help_content(app: &App, theme: &OpenTheme) -> HelpWidgets {
    let title = Text::new(app, "Controls").fg(theme.accent).bold().selectable(false);
    let structural = Text::new(app, "Escape menu, Tab focus").shrink(0.0).fg(theme.muted).selectable(false);
    let table = crate::keys::config::KeyConfig::default().binding_table();
    let controls = HELP_ACTIONS.map(|action| {
        let keys = table.get(action).join(", ");
        Text::new(app, format!("{:<14}{keys}", action.label())).shrink(0.0).fg(theme.foreground).selectable(false)
    });
    let root = View::new(app).column().padding_x(2).child(&title).child(&structural);
    for control in &controls {
        root.child(control);
    }
    HelpWidgets { root: root.bg(theme.surface), title, structural, controls: controls.to_vec() }
}

fn build_about_content(app: &App, theme: &OpenTheme) -> AboutWidgets {
    let title = Text::new(app, "tfm").fg(theme.accent).bold().selectable(false);
    let version = Text::new(app, concat!("Version ", env!("CARGO_PKG_VERSION"))).fg(theme.foreground).selectable(false);
    let rewrite = Text::new(app, "A Rust rewrite of tfm.").fg(theme.muted).selectable(false);
    let link = Text::new(app, "https://github.com/clarkarch/tfm-tui").fg(theme.accent).truncate(true).selectable(false);
    let root = View::new(app)
        .column()
        .gap(1)
        .padding_x(1)
        .bg(theme.surface)
        .child(&title)
        .child(&version)
        .child(&rewrite)
        .child(&link);
    AboutWidgets { root, title, version, rewrite, link }
}
