//! The `OpenTUI` floating menu and Settings panel.

use super::layout::floating_panel_layout;
use super::runtime::{MenuKey, RuntimeEvent};
use super::state::{HeaderButtonState, MenuView as MenuState, RootMenuItem, SettingsPane};
use crate::config::UiStyle;
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsContext, SettingsModel, SettingsRow, SettingsRowId};
use crate::icons::runtime::IconSlotSize;
use crate::icons::view::IconView;
use crate::keys::action::Action;
use crate::theme::Color as ThemeColor;
use opentui::prelude::{
    Align, App, AppProxy, BorderStyle, Color, Container, Edge, FlexDirection, Input, Justify, KeyEvent, MousePointer,
    ScrollBox, Sides, Text, Theme as OpenTheme, View, Widget, WrapMode,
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
    /// The pointer hover surface.
    pub(crate) hover_surface: ThemeColor,
    /// The readable text on the pointer hover surface.
    pub(crate) hover_text: ThemeColor,
    /// The Settings category under the pointer, if any.
    pub(crate) hovered_category: Option<SettingsCategory>,
    /// The save error shown above the footer.
    pub(crate) save_error: Option<&'a str>,
    /// The registration error per action, if any.
    pub(crate) binding_errors: &'a [(Action, String)],
    /// The close button's current state.
    pub(crate) close_button: HeaderButtonState,
    /// The header search button's current state.
    pub(crate) search_button: HeaderButtonState,
    /// The match tint on a resting surface.
    pub(crate) match_fg: ThemeColor,
    /// The match tint repaired against the selected surface.
    pub(crate) selected_match_fg: ThemeColor,
    /// The live key-capture state.
    pub(crate) capture: &'a crate::keys::capture::CaptureState,
    /// The published theme.
    pub(crate) resolved: &'a crate::theme::ResolvedTheme,
    /// The context Settings page, when the category is open.
    pub(crate) context_page: Option<&'a super::context_settings::ContextPage>,
    /// The live context-menu document.
    pub(crate) context_document: &'a crate::config::ContextMenuSettings,
    /// Whether the Settings page owns focus.
    pub(crate) settings_focused: bool,
}

/// The width of each Settings value chevron.
const SETTINGS_CHEVRON_WIDTH: usize = 2;
/// The width of the centered Settings value between the chevrons.
const SETTINGS_VALUE_WIDTH: usize = 16;
/// The Settings category column width in cells.
pub(crate) const CATEGORY_WIDTH: u16 = 20;
/// The expanded Settings search field width in cells.
const SETTINGS_SEARCH_WIDTH: u16 = 20;
/// The height reserved for the wrapped Settings description.
const SETTINGS_FOOTER_HEIGHT: u16 = 3;
/// The footer (three rows, plus one while the hint lives in it) and its gap.
/// The hint row and the save error reserve extra rows on top of this base.
const SETTINGS_BASE_CHROME: u16 = 4;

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
/// The expanded Settings search field's focus treatment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchField {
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
    const fn new(open: bool, search_pane: bool) -> Self {
        match (open, search_pane) {
            (false, _) => Self::Closed,
            (true, true) => Self::Typing,
            (true, false) => Self::Open,
        }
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
    search_focused: Rc<Cell<bool>>,
    app_keys: Rc<RefCell<Vec<(String, Action)>>>,
}

impl MenuInputAdapter {
    fn new() -> Self {
        Self {
            active: Rc::new(Cell::new(false)),
            search_focused: Rc::new(Cell::new(false)),
            app_keys: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Whether the floating menu currently owns input.
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    fn set_active(&self, active: bool) {
        self.active.set(active);
    }

    /// Whether the Settings search field currently owns typing.
    pub(crate) fn search_focused(&self) -> bool {
        self.search_focused.get()
    }

    fn set_search_focused(&self, focused: bool) {
        self.search_focused.set(focused);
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
    label_ranges: Vec<(usize, usize)>,
    label_match_fg: Color,
    value_source: String,
    value_ranges: Vec<(usize, usize)>,
    value_match_fg: Color,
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
    root_rows: [RootRowWidgets; 5],
    settings_content: View,
    search_input: Input,
    search_control: View,
    search_icon: IconView,
    category_rows: Vec<CategoryRowWidgets>,
    category_scroll: ScrollBox,
    category_wheel_stride: Rc<Cell<u16>>,
    settings_rows: Vec<SettingsRowWidgets>,
    settings_order: Vec<SettingsRowId>,
    settings_scroll: ScrollBox,
    settings_wheel_stride: Rc<Cell<u16>>,
    settings_columns: View,
    settings_context: super::context_settings_view::ContextSettingsView,
    settings_content_height: u16,
    chrome_base: u16,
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
    #[allow(clippy::too_many_lines, reason = "one startup mount keeps every child in order")]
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
            .bg(super::surfaces::scrim_fill(crate::config::ScrimSettings::default().plan().fill_alpha()))
            .fill_dims_images(true)
            .visible(false);
        attach_scrim_handler(&scrim, proxy);

        let root_content = View::new(app).column().visible(false);
        let root_rows = RootMenuItem::ALL.map(|item| build_root_row(app, proxy, theme, item));
        for row in &root_rows {
            root_content.child(&row.root);
        }

        let settings = build_settings_content(app, proxy, theme);
        let (category_rows, category_scroll) = (settings.category_rows, settings.category_scroll);
        let (settings_rows, settings_scroll) = (settings.rows, settings.scroll);
        let (settings_wheel_stride, category_wheel_stride) = (settings.wheel_stride, settings.category_wheel_stride);
        let (scroll_hint_row, scroll_hint) = (settings.hint_row, settings.hint);
        let (settings_columns, settings_content) = (settings.columns, settings.content);
        let settings_context = settings.context;
        let (footer, save_error) = (settings.footer, settings.save_error);

        let search_input = build_settings_search_field(app, proxy);
        let (search_control, search_icon) = build_settings_search_control(app, proxy);

        let help = build_help_content(app, theme);
        let about = build_about_content(app, theme);

        let panel_header = Text::new(app, "Menu").fg(theme.accent).bold().selectable(false);
        let close_button = build_close_button(app, proxy);
        let panel_header_row = View::new(app)
            .row()
            .height(1)
            .gap(1)
            .padding_edge(Edge::Right, 1)
            .child(&panel_header)
            .child(&View::new(app).grow(1.0))
            .child(&search_input)
            .child(&search_control)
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
            .child(settings_context.root())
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
            search_control,
            search_icon,
            category_rows,
            category_scroll,
            category_wheel_stride,
            settings_rows,
            settings_order: Vec::new(),
            settings_scroll,
            settings_wheel_stride,
            settings_columns,
            settings_context,
            settings_content_height: 0,
            chrome_base: SETTINGS_BASE_CHROME,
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

    /// Repaint the scrim fill without changing its mount or hit target.
    pub(crate) fn set_scrim(&self, color: Color) {
        self.scrim.bg(color);
    }

    /// The runtime image mounted in the Settings description footer.
    pub(super) fn footer_icon(&mut self) -> &mut IconView {
        &mut self.footer.icon
    }

    /// The runtime image mounted in the floating-panel close button.
    pub(super) fn close_icon(&mut self) -> &mut IconView {
        &mut self.close_button.icon
    }

    /// The runtime image mounted in the Settings header search button.
    pub(super) fn search_icon(&mut self) -> &mut IconView {
        &mut self.search_icon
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

    /// The current presentation in the header search-button slot.
    #[cfg(test)]
    pub(super) fn search_icon_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.search_icon.presentation()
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
    #[allow(clippy::too_many_lines, reason = "one state match owns every floating page")]
    pub(crate) fn sync(&mut self, state: Option<&MenuState>, settings: Option<&SettingsModel>, paint: &MenuPaint<'_>) {
        let Some(state) = state else {
            self.set_visible(false);
            return;
        };
        self.set_visible(true);
        self.settings_content.gap(1);
        self.chrome_base = SETTINGS_BASE_CHROME;
        self.settings_wheel_stride.set(paint.context.wheel_step());
        self.category_wheel_stride.set(paint.context.wheel_step());
        self.set_close_button_state(paint.close_button);
        self.set_search_button_state(paint.search_button);
        match state {
            MenuState::Root { selected } => {
                self.set_view(MenuPanelKind::Root, "Menu");
                self.set_root_selection(*selected);
                self.set_search_open(SearchField::Closed);
            }
            MenuState::Settings { pane, search, category } => {
                self.set_view(MenuPanelKind::Settings, "Settings");
                let context_active = *category == SettingsCategory::ContextMenu && paint.context_page.is_some();
                self.settings_scroll.visible(!context_active);
                self.settings_context.set_visible(context_active);
                if let (true, Some(page)) = (context_active, paint.context_page) {
                    let focused = matches!(pane, SettingsPane::Row { .. } | SettingsPane::Category { .. })
                        && paint.settings_focused;
                    let app = self.app.clone();
                    let proxy = self.proxy.clone();
                    let resolved = paint.resolved;
                    self.settings_context.sync(&app, page, paint.context_document, resolved, &proxy, focused);
                }
                // The Right-click page owns its own filter keys, so its
                // category hides the Settings search control.
                let search_disabled = *category == SettingsCategory::ContextMenu;
                self.search_control.visible(!search_disabled);
                let open = !search_disabled && search.is_open();
                let search_pane =
                    !search_disabled && matches!(pane, SettingsPane::Search { .. } | SettingsPane::NoResults);
                // Seed the field before it takes focus: a focused Input is
                // authoritative over its text, so the sync must come first.
                let query = search.query();
                self.set_search_value(query);
                self.set_search_open(SearchField::new(open, search_pane));
                self.search_input.selection_colors(super::theme_adapter::text_selection_colors(paint.resolved));
                let filter = if query.trim().is_empty() { Some(*category) } else { None };
                let rows = settings.map(|model| model.rows(query, paint.context, filter)).unwrap_or_default();
                if context_active {
                    // The page owns its own footer treatment and gives the
                    // gap row back to the list.
                    self.settings_content.gap(0);
                }
                let base = self
                    .settings_content_height
                    .saturating_sub(self.chrome_base + if paint.save_error.is_some() { 2 } else { 0 });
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
                if paint.context_page.is_some() && context_active {
                    // The page carries the instruction in its footer text, so
                    // the hint row gives its row back to the list.
                    self.chrome = SettingsChrome::Plain;
                    self.scroll_hint_row.visible(false);
                }
                self.footer.root.height(if context_active { 2 } else { self.chrome.footer_height() });
                self.apply_rows_height();
                self.settings_context.set_height(self.rows_height());
                let selected = selected_settings_row(state);
                let searching = !query.trim().is_empty();
                let highlight = paint.context.match_highlight() && searching;
                let match_fg = super::theme_adapter::to_open_color(paint.match_fg);
                let selected_match_fg = super::theme_adapter::to_open_color(paint.selected_match_fg);
                self.set_settings_rows(&rows, selected, query, highlight, match_fg, selected_match_fg);
                self.set_category_state(*category, paint.hovered_category, paint, searching);
                self.set_footer(
                    rows.iter().find(|row| Some(row.id) == selected),
                    paint.capture,
                    paint.binding_errors,
                    query,
                    highlight,
                    match_fg,
                );
                if context_active && let Some(page) = paint.context_page {
                    let footer = page.footer(paint.context_document);
                    let text = if page.tab() == super::context_settings::ContextTab::Layout {
                        format!("{}\n{}", footer.help, super::context_settings_view::instruction())
                    } else {
                        footer.help
                    };
                    self.set_footer_literal(&text, page.focus().is_some());
                }
            }
            MenuState::Help => {
                self.set_view(MenuPanelKind::Help, "Help");
                self.set_search_open(SearchField::Closed);
                let table = paint.context.keys().binding_table();
                for (control, action) in self.help.controls.iter().zip(HELP_ACTIONS) {
                    let shortcuts = table.get(action);
                    let keys = if shortcuts.is_empty() { "none".to_owned() } else { shortcuts.join(", ") };
                    control.set_text(format!("{:<14} {keys}", action.label()));
                }
            }
            MenuState::About => {
                self.set_view(MenuPanelKind::About, "About");
                self.set_search_open(SearchField::Closed);
            }
        }
        self.set_save_error(paint.save_error);
    }

    /// Apply the current `OpenTUI` theme to every menu widget.
    pub(crate) fn apply_theme(&mut self, theme: OpenTheme) {
        self.theme = theme;
        // The scroll boxes start with the app theme but the framework never
        // recolors an existing widget, so the Settings and context-page
        // scrollbars follow the palette here like the file views and sidebar.
        self.settings_scroll.scrollbar_colors(theme.thumb, theme.track);
        self.category_scroll.scrollbar_colors(theme.thumb, theme.track);
        self.settings_context.apply_theme(&theme);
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
        self.settings_context.apply_ui_style(ui_style);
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
        self.scroll_hint_row.width(layout.content_width.saturating_sub(CATEGORY_WIDTH + 2));
        self.panel
            .width(layout.width)
            .height(layout.height)
            .position(Edge::Left, layout.left)
            .position(Edge::Top, layout.top);
        self.settings_content_height = layout.content_height;
        // The page starts on the blank row under the panel header, where the
        // ordinary Settings rows begin, and carries its own three-row chrome.
        self.settings_context.apply_layout(
            CATEGORY_WIDTH + 2,
            2,
            layout.content_width.saturating_sub(CATEGORY_WIDTH + 2),
            self.rows_height(),
        );
        self.apply_rows_height();
    }

    /// The row viewport: content minus the base chrome and whatever extra
    /// chrome rows are live. One owner for sync, layout, and selection scroll.
    fn rows_height(&self) -> u16 {
        self.settings_content_height.saturating_sub(self.chrome_base + self.chrome.extra_rows())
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
        // The context page is a sibling of the Settings content, so it would
        // survive the Settings view going away and paint over the root menu.
        // The Settings branch turns it back on for its active category.
        self.settings_context.set_visible(false);
        self.search_control.visible(kind == MenuPanelKind::Settings);
        self.help.root.visible(kind == MenuPanelKind::Help);
        self.about.root.visible(kind == MenuPanelKind::About);
        self.panel_header.set_text(format!("  {title}"));
        if self.panel_kind != kind {
            self.apply_layout(self.viewport, kind);
        }
    }

    fn set_close_button_state(&self, state: HeaderButtonState) {
        let background = match state {
            HeaderButtonState::Resting => Color::TRANSPARENT,
            HeaderButtonState::Hovered => self.theme.highlight_bg,
        };
        self.close_button.root.bg(background);
    }

    fn set_search_button_state(&self, state: HeaderButtonState) {
        let background = match state {
            HeaderButtonState::Resting => Color::TRANSPARENT,
            HeaderButtonState::Hovered => self.theme.highlight_bg,
        };
        self.search_control.bg(background);
    }

    fn set_root_selection(&self, selected: Option<RootMenuItem>) {
        for (item, row) in RootMenuItem::ALL.iter().zip(&self.root_rows) {
            let is_selected = selected == Some(*item);
            row.root.bg(if is_selected { self.theme.selection_bg } else { self.resting_surface() });
            row.text.fg(if is_selected { self.theme.selection_fg } else { self.theme.foreground });
        }
    }

    fn set_settings_rows(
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
                    if highlight { crate::config::settings::match_ranges(row.label, query) } else { Vec::new() };
                let value_ranges =
                    if highlight { crate::config::settings::match_ranges(&row.value, query) } else { Vec::new() };
                let label_signature = signature(&label_ranges);
                let value_signature = signature(&value_ranges);

                if widgets.label_source != row.label
                    || widgets.label_ranges != label_signature
                    || widgets.label_match_fg != row_match_fg
                {
                    let content = if label_ranges.is_empty() {
                        row.label.into()
                    } else {
                        super::label::styled_content(row.label, &label_ranges, row_match_fg)
                    };
                    widgets.label.set_text(content);
                    widgets.label_source = row.label.to_owned();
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
    fn set_category_state(
        &self,
        active: SettingsCategory,
        hovered: Option<SettingsCategory>,
        paint: &MenuPaint<'_>,
        searching: bool,
    ) {
        if let Some(index) = self.category_rows.iter().position(|row| row.category == active) {
            super::surfaces::scroll_row_into_view(&self.category_scroll, index, 1, self.rows_height());
        }
        let selected_surface = super::theme_adapter::to_open_color(paint.selected_surface);
        let selected_text = super::theme_adapter::to_open_color(paint.selected_text);
        let hover_surface = super::theme_adapter::to_open_color(paint.hover_surface);
        let hover_text = super::theme_adapter::to_open_color(paint.hover_text);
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
        // While focused, the Input owns its text and undo history; the query
        // trails it by one runtime event. Rewriting it would clear undo.
        if !self.search_input.is_focused() && self.search_input.value() != value {
            self.search_input.set_value(value);
        }
    }

    /// Expand or collapse the header search field and follow its focus.
    fn set_search_open(&self, field: SearchField) {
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

    fn set_footer(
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
                self.footer.text.set_text(super::label::styled_content(&text, &ranges, match_fg));
            }
        } else {
            self.footer.text.set_text(text);
        }
        self.footer.icon_slot.visible(row.is_some() && matches!(capture, CaptureState::Idle));
    }

    fn set_footer_literal(&mut self, text: &str, with_icon: bool) {
        self.footer.text.set_text(text.to_owned());
        self.footer.icon_slot.visible(with_icon);
    }

    fn resting_surface(&self) -> Color {
        // A floating panel keeps its raised fill in Outline mode too: the
        // border defines it while the dimmed workspace stays outside. Only
        // workspace chrome goes transparent.
        self.theme.surface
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

fn binding_error(errors: &[(Action, String)], id: SettingsRowId) -> Option<&str> {
    let SettingsRowId::Binding(action) = id else {
        return None;
    };
    errors.iter().find(|(candidate, _)| *candidate == action).map(|(_, message)| message.as_str())
}

fn build_close_button(app: &App, proxy: &AppProxy) -> CloseButtonWidgets {
    let mut icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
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
        let _ = click_proxy.send(RuntimeEvent::State(super::state::ShellEvent::CloseHeader));
    });

    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let state = if hovered { HeaderButtonState::Hovered } else { HeaderButtonState::Resting };
        let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverClose(state)));
    });

    CloseButtonWidgets { root, icon }
}

fn build_root_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, item: RootMenuItem) -> RootRowWidgets {
    let mut icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let text = Text::new(app, item.label()).fg(theme.foreground).selectable(false);
    let root = View::new(app)
        .row()
        .height(1)
        .gap(1)
        .bg(theme.surface)
        .padding_x(1)
        .mouse_pointer(MousePointer::POINTER)
        .child(icon.slot())
        .child(&text);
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

/// The mounted Settings panel pieces, built apart from the shell menu.
struct SettingsWidgets {
    content: View,
    category_rows: Vec<CategoryRowWidgets>,
    category_scroll: ScrollBox,
    category_wheel_stride: Rc<Cell<u16>>,
    rows: Vec<SettingsRowWidgets>,
    scroll: ScrollBox,
    context: super::context_settings_view::ContextSettingsView,
    wheel_stride: Rc<Cell<u16>>,
    hint_row: View,
    hint: Text,
    columns: View,
    footer: SettingsFooterWidgets,
    save_error: Text,
}

fn build_settings_content(app: &App, proxy: &AppProxy, theme: &OpenTheme) -> SettingsWidgets {
    let category_rows = SettingsModel::categories()
        .into_iter()
        .map(|category| build_category_row(app, proxy, theme, category))
        .collect::<Vec<_>>();
    let category_scroll = ScrollBox::new(app).direction(FlexDirection::Column).width(CATEGORY_WIDTH).focusable(false);
    let category_wheel_stride = Rc::new(Cell::new(1));
    super::grid::attach_wheel_instant(&category_scroll, category_wheel_stride.clone());
    for row in &category_rows {
        category_scroll.add(&row.root);
    }

    let settings_rows = Vec::new();
    let settings_scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false).grow(1.0);
    let settings_wheel_stride = Rc::new(Cell::new(1));
    super::grid::attach_wheel_instant(&settings_scroll, settings_wheel_stride.clone());
    let context_view = super::context_settings_view::ContextSettingsView::new(app, proxy, theme);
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
        let _ = click_proxy.send(RuntimeEvent::State(super::state::ShellEvent::SelectCategory(category)));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverCategory { category, hovered }));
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
fn row_shows_chevrons(id: SettingsRowId) -> bool {
    !id.is_action()
}

/// Whether a Settings row paints its value cell.
fn row_shows_value(id: SettingsRowId) -> bool {
    !id.is_button()
}

/// The shell event a click anywhere on a Settings row sends.
fn row_click_event(id: SettingsRowId) -> super::state::ShellEvent {
    if id.is_button() { super::state::ShellEvent::ActivateRow(id) } else { super::state::ShellEvent::SelectRow(id) }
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
        let _ = previous_proxy.send(RuntimeEvent::State(super::state::ShellEvent::AdjustSetting {
            row: id,
            direction: SettingDirection::Previous,
        }));
    });
    let next_root = build_chevron(app, &next_chevron);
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
    let length = usize::try_from(super::label::width_of(app, value)).unwrap_or(usize::MAX);
    if length >= width {
        let text: String = value.chars().take(width).collect();
        return super::label::styled_content(&text, ranges, match_fg);
    }
    let padding = width - length;
    let left = padding / 2;
    let right = padding - left;
    let text = format!("{}{value}{}", " ".repeat(left), " ".repeat(right));
    let shifted: Vec<std::ops::Range<usize>> =
        ranges.iter().map(|range| range.start + left..range.end + left).collect();
    super::label::styled_content(&text, &shifted, match_fg)
}

fn signature(ranges: &[std::ops::Range<usize>]) -> Vec<(usize, usize)> {
    ranges.iter().map(|range| (range.start, range.end)).collect()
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

/// The collapsed header field, shown only while the search is open.
fn build_settings_search_field(app: &App, proxy: &AppProxy) -> Input {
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
fn build_settings_search_control(app: &App, proxy: &AppProxy) -> (View, IconView) {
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
        let _ = click_proxy.send(RuntimeEvent::State(super::state::ShellEvent::ToggleSettingsSearch));
    });

    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let state = if hovered { HeaderButtonState::Hovered } else { HeaderButtonState::Resting };
        let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverSearch(state)));
    });

    (root, icon)
}

/// The actions the Help cheat sheet lists, with their live bindings.
const HELP_ACTIONS: [Action; 9] = [
    Action::Quit,
    Action::Help,
    Action::ToggleTerminal,
    Action::DebugOverlay,
    Action::Parent,
    Action::Open,
    Action::MoveDown,
    Action::ToggleSelection,
    Action::SwitchView,
];

fn build_help_content(app: &App, theme: &OpenTheme) -> HelpWidgets {
    let title = Text::new(app, "Shortcuts").fg(theme.accent).bold().selectable(false);
    let structural =
        Text::new(app, "Esc opens the menu, Tab moves focus.").shrink(0.0).fg(theme.muted).selectable(false);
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

/// The menu key one pressed key carries, or none.
pub(crate) fn menu_key(key: &KeyEvent) -> Option<MenuKey> {
    if key.matches("shift+up") {
        Some(MenuKey::ShiftUp)
    } else if key.matches("shift+down") {
        Some(MenuKey::ShiftDown)
    } else if key.matches("up") {
        Some(MenuKey::Up)
    } else if key.matches("down") {
        Some(MenuKey::Down)
    } else if key.matches("left") {
        Some(MenuKey::Left)
    } else if key.matches("right") {
        Some(MenuKey::Right)
    } else if key.matches("enter") {
        Some(MenuKey::Enter)
    } else if key.matches("home") {
        Some(MenuKey::Home)
    } else if key.matches("end") {
        Some(MenuKey::End)
    } else if key.matches("insert") {
        Some(MenuKey::Insert)
    } else if key.matches("backspace") {
        Some(MenuKey::Backspace)
    } else if key.matches("delete") {
        Some(MenuKey::Delete)
    } else if key.matches("shift+tab") {
        Some(MenuKey::BackTab)
    } else if key.matches("tab") {
        Some(MenuKey::Tab)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::MenuView;
    use crate::config::UiStyle;
    use crate::shell::layout::{FloatingPanelKind, ShellViewport, floating_panel_layout};
    use opentui::prelude::Theme;
    use opentui::testing::TestApp;

    #[test]
    fn a_one_shot_row_hides_its_chevrons_and_value_and_activates() {
        use super::{row_click_event, row_shows_chevrons, row_shows_value};
        use crate::config::settings::SettingsRowId;
        use crate::shell::state::ShellEvent;

        for id in [SettingsRowId::ClearCache, SettingsRowId::ResetDefaults] {
            assert!(!row_shows_chevrons(id), "an action shows no chevrons");
            assert!(!row_shows_value(id), "a button shows no value cell");
            assert_eq!(row_click_event(id), ShellEvent::ActivateRow(id));
        }
        assert!(row_shows_chevrons(SettingsRowId::ThemeName));
        assert!(row_shows_value(SettingsRowId::ThemeName));
        assert_eq!(row_click_event(SettingsRowId::ThemeName), ShellEvent::SelectRow(SettingsRowId::ThemeName));
    }

    #[test]
    fn an_outline_menu_keeps_its_raised_fill_inside_the_border() {
        let app = TestApp::new(120, 32);
        let proxy = app.proxy();
        let theme = Theme::dark();
        let viewport = ShellViewport { width: 120, height: 32 };
        let menu = MenuView::new(&app, &proxy, &theme, viewport, UiStyle::Outline);
        menu.set_visible(true);

        let frame = app.render();
        let layout = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Outline);
        let corner = frame.cell(u32::from(layout.left), u32::from(layout.top)).expect("the panel corner");
        assert_eq!(corner.symbol.as_str(), "╭", "outline draws the rounded border");
        let inside = frame.cell(u32::from(layout.left + 2), u32::from(layout.top + 2)).expect("inside the panel");
        assert_eq!(inside.bg, theme.surface, "the floating panel keeps its raised fill");
    }
}
