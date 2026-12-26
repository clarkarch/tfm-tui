//! The `OpenTUI` floating menu and Settings panel.
//!
//! The panel container animates through one shared entrance: a document
//! replacement enters, the `Closing` phase exits, and a cursor move does
//! neither. The panel takes the full axes and the fill scrim fades only; the
//! inside rows never animate, and only `Closed` hides the layer.

use super::layout::floating_panel_layout;
use super::runtime::{MenuKey, RuntimeEvent};
use super::state::{
    HeaderButtonState, MenuView as MenuState, OverlayPhase, RootMenuItem, SettingsColumn, SettingsCursor, SettingsFocus,
};
use crate::config::UiStyle;
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsContext, SettingsModel, SettingsRow, SettingsRowId};
use crate::icons::runtime::IconSlotSize;
use crate::icons::view::IconView;
use crate::keys::action::Action;
use crate::keys::config::KeyConfig;
use crate::theme::Color as ThemeColor;
use opentui::prelude::{
    Align, App, AppProxy, BorderStyle, Color, Container, Edge, FlexDirection, Input, Justify, MousePointer, ScrollBox,
    Sides, Text, Theme as OpenTheme, View, Widget, WrapMode,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod about;
mod help;
mod keys;
mod paint;
mod rows;
mod settings;

use about::{AboutWidgets, build_about_content};
use help::{HelpWidgets, build_help_content};
pub(crate) use keys::{MenuInputAdapter, menu_key};
use rows::{attach_panel_handler, attach_scrim_handler, build_close_button, build_root_row};
use settings::{
    SearchField, SettingsChrome, build_settings_content, build_settings_search_control, build_settings_search_field,
    selected_settings_row,
};

/// The framework inputs for one menu sync pass.
#[allow(clippy::struct_excessive_bools, reason = "focus and scrim-fill are independent paint facts")]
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
    /// Whether the menu is open or finishing its exit.
    pub(crate) phase: OverlayPhase,
    /// The live menu animation spec.
    pub(crate) animation: crate::config::AnimationSpec,
    /// Whether the scrim fills, so only then does the container fade it.
    pub(crate) scrim_fades: bool,
}

/// The Settings category column width in cells.
pub(crate) const CATEGORY_WIDTH: u16 = 20;
/// The footer (three rows, plus one while the hint lives in it) and its gap.
/// The hint row and the save error reserve extra rows on top of this base.
const SETTINGS_BASE_CHROME: u16 = 4;

/// The horizontal padding on each side of the Settings description footer.
const SETTINGS_FOOTER_PADDING_X: u16 = 1;
/// The gap between the Settings description marker and text.
const SETTINGS_FOOTER_GAP: u16 = 1;
/// The compact raster slot used by menu icons.
pub(super) const MENU_ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The raster slot used by the Settings description marker.
pub(super) const SETTINGS_FOOTER_ICON_SLOT: IconSlotSize = MENU_ICON_SLOT;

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
    animation: Option<Rc<RefCell<super::overlay_entrance::OverlayEntrance>>>,
}

impl MenuView {
    /// Build and mount the floating layer above the workspace.
    #[allow(clippy::too_many_lines, reason = "one startup mount keeps every child in order")]
    pub(crate) fn new(
        app: &App,
        proxy: &AppProxy,
        theme: &OpenTheme,
        keys: &KeyConfig,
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

        let help = build_help_content(app, theme, keys);
        let about = build_about_content(app, proxy, theme);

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
            animation: None,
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
        if !visible {
            self.help.reset_scroll();
        }
    }

    /// Route one Help navigation key to the poster body.
    pub(crate) fn scroll_help(&self, key: MenuKey) {
        self.help.scroll_help(key);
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
    pub(crate) fn sync(
        &mut self,
        state: Option<&MenuState>,
        settings: Option<&SettingsModel>,
        update: &crate::update::UpdateStatus,
        paint: &MenuPaint<'_>,
    ) {
        let Some(state) = state else {
            self.set_visible(false);
            if let Some(animation) = &self.animation {
                animation.borrow_mut().clear();
            }
            return;
        };
        self.set_visible(true);
        self.settings_content.gap(1);
        self.chrome_base = SETTINGS_BASE_CHROME;
        self.settings_wheel_stride.set(paint.context.wheel_step());
        self.category_wheel_stride.set(paint.context.wheel_step());
        self.help.set_wheel_step(paint.context.wheel_step());
        self.about.set_wheel_step(paint.context.wheel_step());
        self.set_close_button_state(paint.close_button);
        self.set_search_button_state(paint.search_button);
        match state {
            MenuState::Root { selected } => {
                self.set_view(MenuPanelKind::Root, "Menu");
                self.set_root_selection(*selected);
                self.set_search_open(SearchField::Closed);
            }
            MenuState::Settings { focus, category } => {
                self.set_view(MenuPanelKind::Settings, "Settings");
                let context_active = *category == SettingsCategory::ContextMenu && paint.context_page.is_some();
                self.settings_scroll.visible(!context_active);
                self.settings_context.set_visible(context_active);
                if let (true, Some(page)) = (context_active, paint.context_page) {
                    let focused = matches!(
                        focus,
                        SettingsFocus::Collapsed(SettingsColumn::Category { .. } | SettingsColumn::Row { .. })
                            | SettingsFocus::Open {
                                cursor: SettingsCursor::Category { .. } | SettingsCursor::Row { .. },
                                ..
                            }
                    ) && paint.settings_focused;
                    let app = self.app.clone();
                    let proxy = self.proxy.clone();
                    let resolved = paint.resolved;
                    self.settings_context.sync(&app, page, paint.context_document, resolved, &proxy, focused);
                }
                // The Right-click page owns its own filter keys, so its
                // category hides the Settings search control.
                let search_disabled = *category == SettingsCategory::ContextMenu;
                self.search_control.visible(!search_disabled);
                let open = !search_disabled && focus.is_open();
                let search_pane = !search_disabled
                    && matches!(
                        focus,
                        SettingsFocus::Open { cursor: SettingsCursor::Search { .. } | SettingsCursor::NoResults, .. }
                    );
                // Seed the field before it takes focus: a focused Input is
                // authoritative over its text, so the sync must come first.
                let query = focus.query();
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
                let opened = self.panel_kind != MenuPanelKind::Help;
                self.set_view(MenuPanelKind::Help, "Help");
                self.set_search_open(SearchField::Closed);
                let app = self.app.clone();
                let table = paint.context.keys().binding_table();
                self.help.sync_keys(&app, &table);
                if opened {
                    self.help.reset_scroll();
                }
            }
            MenuState::About { view } => {
                self.set_view(MenuPanelKind::About, "About");
                self.set_search_open(SearchField::Closed);
                self.about.sync(*view, update, paint.resolved);
            }
        }
        self.set_save_error(paint.save_error);
        self.sync_animation(state, paint);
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
        self.help.apply_theme(&theme);
        self.scroll_hint.fg(theme.muted);
        self.about.apply_theme(&theme);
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

    fn apply_surface_style(&mut self) {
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
        self.about.apply_surface(surface);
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
        self.scroll_hint_row.width(layout.content_width.saturating_sub(SETTINGS_FOOTER_PADDING_X.saturating_mul(2)));
        self.panel
            .width(layout.width)
            .height(layout.height)
            .position(Edge::Left, layout.left)
            .position(Edge::Top, layout.top);
        if kind == MenuPanelKind::Help {
            self.help.apply_layout(&self.app, layout.content_width, layout.content_height);
        }
        if kind == MenuPanelKind::About {
            self.about.apply_layout(layout.content_width, layout.content_height);
        }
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

/// One clickable category row in the Settings category column.
#[derive(Debug)]
struct CategoryRowWidgets {
    category: SettingsCategory,
    root: View,
    icon: IconView,
    text: Text,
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
        use super::settings::{row_click_event, row_shows_chevrons, row_shows_value};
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
        let keys = crate::keys::config::KeyConfig::default();
        let menu = MenuView::new(&app, &proxy, &theme, &keys, viewport, UiStyle::Outline);
        menu.set_visible(true);

        let frame = app.render();
        let layout = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Outline);
        let corner = frame.cell(u32::from(layout.left), u32::from(layout.top)).expect("the panel corner");
        assert_eq!(corner.symbol.as_str(), "╭", "outline draws the rounded border");
        let inside = frame.cell(u32::from(layout.left + 2), u32::from(layout.top + 2)).expect("inside the panel");
        assert_eq!(inside.bg, theme.surface, "the floating panel keeps its raised fill");
    }
}
