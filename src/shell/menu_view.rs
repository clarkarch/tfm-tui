//! The `OpenTUI` floating menu and Settings panel.

use super::runtime::RuntimeEvent;
use super::state::{MenuView as MenuState, RootMenuItem, SettingsPane};
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingsModel, SettingsRow, SettingsRowId};
use opentui::prelude::{
    App, AppProxy, BorderStyle, Color, Container, Edge, Input, Justify, Text, Theme as OpenTheme, View, Widget,
};
use std::cell::Cell;
use std::rc::Rc;

/// The fixed scrim opacity for the first floating-menu slice.
const SCRIM_ALPHA: u8 = 89;

/// Framework-owned input state for the floating menu.
///
/// Domain menu state remains in the tagged shell state. This adapter only
/// tells the global key router whether the floating layer currently owns
/// input.
#[derive(Debug, Clone)]
pub(crate) struct MenuInputAdapter {
    active: Rc<Cell<bool>>,
}

impl MenuInputAdapter {
    fn new() -> Self {
        Self { active: Rc::new(Cell::new(false)) }
    }

    /// Whether the floating menu currently owns input.
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    fn set_active(&self, active: bool) {
        self.active.set(active);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuPanelKind {
    Root,
    Settings,
    Help,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MenuLayout {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
}

impl MenuLayout {
    fn calculate(viewport: super::layout::ShellViewport, kind: MenuPanelKind) -> Self {
        let (preferred_width, preferred_height) = match kind {
            MenuPanelKind::Root => (34, 8),
            MenuPanelKind::Settings => (78, 18),
            MenuPanelKind::Help => (64, 15),
            MenuPanelKind::About => (64, 11),
        };
        let width = preferred_width.min(viewport.width);
        let height = preferred_height.min(viewport.height);
        Self {
            left: viewport.width.saturating_sub(width) / 2,
            top: viewport.height.saturating_sub(height) / 2,
            width,
            height,
        }
    }
}

#[derive(Debug)]
struct RootRowWidgets {
    root: View,
    text: Text,
}

#[derive(Debug)]
struct SettingsRowWidgets {
    id: SettingsRowId,
    root: View,
    label: Text,
    value_root: View,
    value: Text,
}

#[derive(Debug)]
struct HelpWidgets {
    root: View,
    title: Text,
    controls: [Text; 5],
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
    scrim: View,
    panel: View,
    root_content: View,
    root_rows: [RootRowWidgets; 4],
    settings_content: View,
    search_input: Input,
    search_label: Text,
    category_root: View,
    category_text: Text,
    settings_rows: [SettingsRowWidgets; 2],
    footer: Text,
    save_error: Text,
    help: HelpWidgets,
    about: AboutWidgets,
    theme: OpenTheme,
    input: MenuInputAdapter,
    viewport: super::layout::ShellViewport,
    panel_kind: MenuPanelKind,
}

impl MenuView {
    /// Build and mount the floating layer above the workspace.
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &OpenTheme, viewport: super::layout::ShellViewport) -> Self {
        let scrim = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .z_index(100)
            .bg(Color::rgba(0, 0, 0, SCRIM_ALPHA))
            .visible(false);
        attach_scrim_handler(&scrim, proxy);

        let root_content = View::new(app).column().visible(false);
        let root_rows = RootMenuItem::ALL.map(|item| build_root_row(app, proxy, theme, item));
        for row in &root_rows {
            root_content.child(&row.root);
        }

        let search_input = Input::new(app).placeholder("Search settings").grow(1.0);
        attach_search_handlers(&search_input, proxy);
        let search_label = Text::new(app, "Search").fg(theme.muted).selectable(false);
        let search_row = View::new(app).row().height(1).gap(1).child(&search_label).child(&search_input);

        let category_text = Text::new(app, SettingsCategory::Appearance.label()).fg(theme.foreground).selectable(false);
        let category_root =
            View::new(app).column().width(18).height(1).bg(theme.surface).padding_x(1).child(&category_text);
        attach_category_handler(&category_root, proxy);

        let settings_rows =
            [SettingsRowId::ThemeName, SettingsRowId::ThemeMode].map(|id| build_settings_row(app, proxy, theme, id));
        let rows_column = View::new(app).column().grow(1.0).gap(1);
        for row in &settings_rows {
            rows_column.child(&row.root);
        }
        let columns = View::new(app).row().grow(1.0).gap(2).child(&category_root).child(&rows_column);
        let footer = Text::new(app, "").fg(theme.muted).selectable(false).truncate(true);
        let save_error = Text::new(app, "").fg(theme.error).selectable(false).truncate(true).visible(false);
        let settings_content = View::new(app)
            .column()
            .grow(1.0)
            .gap(1)
            .visible(false)
            .child(&search_row)
            .child(&columns)
            .child(&footer)
            .child(&save_error);

        let help = build_help_content(app, theme);
        let about = build_about_content(app, theme);

        let panel = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .z_index(101)
            .column()
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .bg(theme.surface)
            .padding_x(1)
            .padding_y(1)
            .focusable(true)
            .visible(false)
            .child(&root_content)
            .child(&settings_content)
            .child(&help.root)
            .child(&about.root);
        attach_panel_handler(&panel);

        let root = app.root();
        root.add(&scrim);
        root.add(&panel);

        let mut view = Self {
            scrim,
            panel,
            root_content,
            root_rows,
            settings_content,
            search_input,
            search_label,
            category_root,
            category_text,
            settings_rows,
            footer,
            save_error,
            help,
            about,
            theme: *theme,
            input: MenuInputAdapter::new(),
            viewport,
            panel_kind: MenuPanelKind::Root,
        };
        view.apply_layout(viewport, MenuPanelKind::Root);
        view
    }

    /// The adapter used by the global key router.
    pub(crate) fn input_adapter(&self) -> MenuInputAdapter {
        self.input.clone()
    }

    /// Show or hide the complete floating layer.
    pub(crate) fn set_visible(&self, visible: bool) {
        self.input.set_active(visible);
        self.scrim.visible(visible);
        self.panel.visible(visible);
    }

    /// Synchronize the visible menu with the tagged shell state.
    pub(crate) fn sync(
        &mut self,
        state: Option<&MenuState>,
        settings: Option<&SettingsModel>,
        save_error: Option<&str>,
    ) {
        let Some(state) = state else {
            self.set_visible(false);
            return;
        };
        self.set_visible(true);
        match state {
            MenuState::Root { selected } => {
                self.set_view(MenuPanelKind::Root, "tfm menu");
                self.set_root_selection(*selected);
                self.set_search_focus(false);
            }
            MenuState::Settings { pane, query } => {
                self.set_view(MenuPanelKind::Settings, "Settings");
                self.set_search_value(query);
                let rows = settings.map(|model| model.rows(query)).unwrap_or_default();
                let selected = selected_settings_row(state);
                self.set_settings_rows(&rows, selected);
                self.set_category_focus(matches!(pane, SettingsPane::Category { .. }));
                self.set_search_focus(matches!(pane, SettingsPane::Search { .. }));
                self.set_footer(rows.iter().find(|row| Some(row.id) == selected));
            }
            MenuState::Help => {
                self.set_view(MenuPanelKind::Help, "Help");
                self.set_search_focus(false);
            }
            MenuState::About => {
                self.set_view(MenuPanelKind::About, "About");
                self.set_search_focus(false);
            }
        }
        self.set_save_error(save_error);
    }

    /// Apply the current `OpenTUI` theme to every menu widget.
    pub(crate) fn apply_theme(&mut self, theme: OpenTheme) {
        self.theme = theme;
        self.panel.bg(theme.surface).border_color(theme.border);
        self.root_content.bg(theme.surface);
        self.settings_content.bg(theme.surface);
        self.help.root.bg(theme.surface);
        self.help.title.fg(theme.accent);
        for control in &self.help.controls {
            control.fg(theme.foreground);
        }
        self.about.root.bg(theme.surface);
        self.about.title.fg(theme.accent);
        self.about.version.fg(theme.foreground);
        self.about.rewrite.fg(theme.muted);
        self.about.link.fg(theme.accent);
        self.search_label.fg(theme.muted);
        self.category_root.bg(theme.surface);
        self.category_text.fg(theme.foreground);
        self.footer.fg(theme.muted);
        self.save_error.fg(theme.error);
        self.search_input
            .colors(theme.foreground, theme.input_bg)
            .focused_colors(theme.foreground, theme.input_focused_bg)
            .placeholder_color(theme.muted)
            .cursor_color(theme.cursor);
        for row in &self.root_rows {
            row.root.bg(theme.surface);
            row.text.fg(theme.foreground);
        }
        for row in &self.settings_rows {
            row.root.bg(theme.surface);
            row.label.fg(theme.foreground);
            row.value_root.bg(theme.surface);
            row.value.fg(theme.accent);
        }
    }

    /// Apply responsive floating-panel geometry.
    pub(crate) fn apply_layout(&mut self, viewport: super::layout::ShellViewport, kind: MenuPanelKind) {
        self.viewport = viewport;
        self.panel_kind = kind;
        let layout = MenuLayout::calculate(viewport, kind);
        self.scrim.width(viewport.width).height(viewport.height);
        self.panel
            .width(layout.width)
            .height(layout.height)
            .position(Edge::Left, layout.left)
            .position(Edge::Top, layout.top);
    }

    fn set_view(&mut self, kind: MenuPanelKind, title: &str) {
        self.root_content.visible(kind == MenuPanelKind::Root);
        self.settings_content.visible(kind == MenuPanelKind::Settings);
        self.help.root.visible(kind == MenuPanelKind::Help);
        self.about.root.visible(kind == MenuPanelKind::About);
        self.panel.title(title);
        if self.panel_kind != kind {
            self.apply_layout(self.viewport, kind);
        }
    }

    fn set_root_selection(&self, selected: Option<RootMenuItem>) {
        for (item, row) in RootMenuItem::ALL.iter().zip(&self.root_rows) {
            let is_selected = selected == Some(*item);
            row.root.bg(if is_selected { self.theme.highlight_bg } else { self.theme.surface });
            row.text.fg(if is_selected { self.theme.highlight_fg } else { self.theme.foreground });
        }
    }

    fn set_settings_rows(&self, rows: &[SettingsRow], selected: Option<SettingsRowId>) {
        for widgets in &self.settings_rows {
            let row = rows.iter().find(|row| row.id == widgets.id);
            widgets.root.visible(row.is_some());
            if let Some(row) = row {
                widgets.label.set_text(row.label);
                widgets.value.set_text(row.value.clone());
                let is_selected = selected == Some(row.id);
                widgets.root.bg(if is_selected { self.theme.highlight_bg } else { self.theme.surface });
                widgets.label.fg(if is_selected { self.theme.highlight_fg } else { self.theme.foreground });
                widgets.value_root.bg(if is_selected { self.theme.highlight_bg } else { self.theme.surface });
                widgets.value.fg(if is_selected { self.theme.highlight_fg } else { self.theme.accent });
            }
        }
    }

    fn set_category_focus(&self, focused: bool) {
        self.category_root.bg(if focused { self.theme.highlight_bg } else { self.theme.surface });
        self.category_text.fg(if focused { self.theme.highlight_fg } else { self.theme.foreground });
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

    fn set_footer(&self, row: Option<&SettingsRow>) {
        let text = row.map_or_else(String::new, |row| {
            let mut text = row.help.to_owned();
            if let Some(tradeoff) = row.tradeoff {
                text.push_str("  ");
                text.push_str(tradeoff);
            }
            text
        });
        self.footer.set_text(text);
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

fn build_root_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, item: RootMenuItem) -> RootRowWidgets {
    let text = Text::new(app, item.label()).fg(theme.foreground).selectable(false);
    let root = View::new(app).row().height(1).bg(theme.surface).padding_x(1).child(&text);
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
    RootRowWidgets { root, text }
}

fn build_settings_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, id: SettingsRowId) -> SettingsRowWidgets {
    let label = Text::new(app, "").fg(theme.foreground).selectable(false);
    let value = Text::new(app, "").fg(theme.accent).selectable(false);
    let value_root =
        View::new(app).row().height(1).grow(1.0).justify(Justify::End).bg(theme.surface).padding_x(1).child(&value);
    let root = View::new(app).row().height(1).grow(1.0).bg(theme.surface).padding_x(1).child(&label).child(&value_root);

    let row_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = row_proxy.send(RuntimeEvent::State(super::state::ShellEvent::SelectRow(id)));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        if hovered {
            let _ = hover_proxy.send(RuntimeEvent::State(super::state::ShellEvent::HoverRow(id)));
        }
    });
    let value_proxy = proxy.clone();
    value_root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = value_proxy.send(RuntimeEvent::State(super::state::ShellEvent::AdjustSetting {
            row: id,
            direction: crate::config::settings::SettingDirection::Next,
        }));
    });
    SettingsRowWidgets { id, root, label, value_root, value }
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

fn attach_category_handler(category: &View, proxy: &AppProxy) {
    let category_proxy = proxy.clone();
    category.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = category_proxy
            .send(RuntimeEvent::State(super::state::ShellEvent::SelectCategory(SettingsCategory::Appearance)));
    });
}

fn build_help_content(app: &App, theme: &OpenTheme) -> HelpWidgets {
    let title = Text::new(app, "Controls").fg(theme.accent).bold().selectable(false);
    let control_text = [
        "Escape  Open or close this menu",
        "F1      Open Help",
        "F4      Open or close the terminal",
        "Tab     Move workspace focus",
        "Ctrl+Q  Quit tfm",
    ];
    let controls = control_text.map(|control| Text::new(app, control).fg(theme.foreground).selectable(false));
    let root = View::new(app).column().gap(1).child(&title);
    for control in &controls {
        root.child(control);
    }
    HelpWidgets { root: root.bg(theme.surface), title, controls }
}

fn build_about_content(app: &App, theme: &OpenTheme) -> AboutWidgets {
    let title = Text::new(app, "tfm").fg(theme.accent).bold().selectable(false);
    let version = Text::new(app, concat!("Version ", env!("CARGO_PKG_VERSION"))).fg(theme.foreground).selectable(false);
    let rewrite = Text::new(app, "A Rust rewrite of the tfm terminal file manager.").fg(theme.muted).selectable(false);
    let link = Text::new(app, "https://github.com/clarkarch/tfm-tui").fg(theme.accent).selectable(false);
    let root =
        View::new(app).column().gap(1).bg(theme.surface).child(&title).child(&version).child(&rewrite).child(&link);
    AboutWidgets { root, title, version, rewrite, link }
}

#[cfg(test)]
mod tests {
    use super::{MenuLayout, MenuPanelKind};
    use crate::shell::layout::ShellViewport;

    #[test]
    fn every_panel_stays_inside_the_viewport() {
        for kind in [MenuPanelKind::Root, MenuPanelKind::Settings, MenuPanelKind::Help, MenuPanelKind::About] {
            let viewport = ShellViewport { width: 31, height: 7 };
            let layout = MenuLayout::calculate(viewport, kind);

            assert!(layout.left + layout.width <= viewport.width);
            assert!(layout.top + layout.height <= viewport.height);
        }
    }

    #[test]
    fn a_narrow_viewport_clamps_the_panel() {
        let viewport = ShellViewport { width: 20, height: 5 };
        let layout = MenuLayout::calculate(viewport, MenuPanelKind::Settings);

        assert_eq!(layout.width, 20);
        assert_eq!(layout.height, 5);
        assert_eq!(layout.left, 0);
        assert_eq!(layout.top, 0);
    }
}
