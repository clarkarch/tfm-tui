//! The `OpenTUI` runtime that owns and updates the app shell.

use super::layout::{ShellLayout, ShellViewport};
use super::menu_view::{MenuPanelKind, MenuView};
use super::state::{
    FocusTarget, MenuDirection, MenuOpenSource, MenuView as MenuState, SettingsPane, ShellEffect, ShellEvent,
    ShellNotice, ShellNoticeKind, ShellState,
};
use super::theme_adapter;
use super::view::ShellView;
use crate::config::ConfigLocation;
use crate::config::UiStyle;
use crate::config::settings::{SettingDirection, SettingsRowId};
use crate::config::writer::{ConfigChange, ConfigWriter};
use crate::launch::Target;
use crate::theme::{ResolvedMode, ThemeController, ThemeEffect, ThemeEvent, ThemeSettings};
use opentui::app::ProxyError;
use opentui::prelude::{App, AppProxy, Cx, MouseButton, MouseEventKind, ThemeMode as OpenThemeMode};

/// A menu key handled by the floating menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Tab,
    BackTab,
}

/// A message sent to the shell runtime.
#[derive(Debug, Clone)]
pub(super) enum RuntimeEvent {
    /// A pure shell state event.
    State(ShellEvent),
    /// A theme state event.
    Theme(ThemeEvent),
    /// Open the floating menu with the current theme settings.
    OpenMenu(MenuOpenSource),
    /// Route one key through the floating menu.
    MenuKey(MenuKey),
}

/// A handle for changing the running shell from outside its event loop.
#[derive(Clone, Debug)]
pub struct ShellHandle {
    proxy: AppProxy,
    startup_warnings: Vec<String>,
}

impl ShellHandle {
    /// The complete warning list captured at startup.
    #[must_use]
    pub fn startup_warnings(&self) -> &[String] {
        &self.startup_warnings
    }

    /// Apply validated theme settings to the mounted shell.
    ///
    /// The change is queued on the app's event loop, so existing widgets are
    /// recolored without restarting tfm.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_theme(&self, settings: &ThemeSettings) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::Theme(ThemeEvent::SettingsChanged(settings.clone())))
    }

    /// Show a non-blocking startup notice.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_notice(&self, message: impl Into<String>) -> Result<(), ProxyError> {
        let notice = ShellNotice { message: message.into(), kind: ShellNoticeKind::Startup };
        self.proxy.send(RuntimeEvent::State(ShellEvent::NoticeChanged(Some(notice))))
    }

    /// Clear the startup notice.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn clear_notice(&self) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::State(ShellEvent::NoticeChanged(None)))
    }
}

/// The state and mounted widgets owned by one shell runtime.
struct ShellRuntime {
    state: ShellState,
    view: ShellView,
    menu: MenuView,
    theme: ThemeController,
    writer: Option<ConfigWriter>,
}

impl ShellRuntime {
    fn new(
        app: &App,
        target: &Target,
        proxy: &AppProxy,
        settings: &ThemeSettings,
        ui_style: UiStyle,
        startup_notice: Option<&str>,
        config_location: Option<ConfigLocation>,
    ) -> Self {
        let state = ShellState::new_with_style(ShellViewport { width: app.size().0, height: app.size().1 }, ui_style);
        let palette = app.palette();
        let terminal = theme_adapter::terminal_input(palette.as_ref(), app.theme_mode());
        let theme = ThemeController::new(settings, terminal);
        let resolution = theme.theme();
        let resolved = *resolution.theme();
        let open_theme = theme_adapter::to_opentui(&resolved);
        app.set_theme(open_theme);

        let mut view = ShellView::new(app, target, proxy, &resolved, ui_style);
        view.apply_theme(open_theme, &resolved);
        view.apply_layout(ShellLayout::calculate(state.viewport()));
        view.set_terminal_visible(state.terminal_open());
        view.set_notice(state.notice());
        view.set_focus(state.focus_target());

        let mut menu = MenuView::new(app, proxy, &open_theme, state.viewport(), ui_style);
        menu.apply_theme(open_theme);
        menu.set_visible(false);

        let writer = config_location.map(ConfigWriter::new);
        let mut runtime = Self { state, view, menu, theme, writer };
        if let Some(message) = startup_notice {
            let notice = ShellNotice { message: message.to_owned(), kind: ShellNoticeKind::Startup };
            for effect in runtime.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
                runtime.apply_effect(effect);
            }
        }
        runtime
    }

    fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::Theme(event) => self.handle_theme(cx, event),
            RuntimeEvent::State(event) => self.apply_state_event(cx, event.clone()),
            RuntimeEvent::OpenMenu(source) => {
                let settings = self.theme.request().settings();
                self.apply_state_event(cx, ShellEvent::OpenMenu { source: *source, settings });
            }
            RuntimeEvent::MenuKey(key) => self.handle_menu_key(cx, *key),
        }
    }

    fn apply_state_event(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        for effect in self.state.transition(event) {
            match effect {
                ShellEffect::Quit => cx.quit(),
                ShellEffect::SettingChanged { settings, change } => {
                    self.apply_setting_change(cx, settings, &change);
                }
                other => self.apply_effect(other),
            }
        }
    }

    fn handle_theme(&mut self, cx: &mut Cx<'_>, event: &ThemeEvent) {
        for effect in self.theme.transition_and_resolve(event.clone()) {
            if let ThemeEffect::Publish { resolution } = effect {
                self.publish_theme(cx, resolution.theme());
            }
        }
        let settings = self.theme.request().settings();
        for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(settings)) {
            self.apply_effect(effect);
        }
    }

    fn apply_setting_change(&mut self, cx: &mut Cx<'_>, settings: ThemeSettings, change: &ConfigChange) {
        match change {
            ConfigChange::ThemeName(_) | ConfigChange::ThemeMode(_) => {
                for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(settings)) {
                    if let ThemeEffect::Publish { resolution } = effect {
                        self.publish_theme(cx, resolution.theme());
                    }
                }
            }
            ConfigChange::UiStyle(style) => {
                self.view.apply_ui_style(*style);
                self.menu.apply_ui_style(*style);
                self.menu.sync(
                    self.state.menu_view(),
                    self.state.menu_settings(),
                    self.state.ui_style(),
                    self.state.save_error(),
                );
            }
        }

        let result = match &self.writer {
            Some(writer) => writer.save(change).map_err(|error| error.to_string()),
            None => Err("no config path was selected".to_owned()),
        };
        let event = match result {
            Ok(()) => ShellEvent::SaveSucceeded,
            Err(error) => ShellEvent::SaveFailed(format!("config not saved: {error}")),
        };
        for effect in self.state.transition(event) {
            match effect {
                ShellEffect::Quit => cx.quit(),
                ShellEffect::SettingChanged { .. } => {}
                other => self.apply_effect(other),
            }
        }
    }

    fn publish_theme(&mut self, cx: &mut Cx<'_>, resolved: &crate::theme::ResolvedTheme) {
        let open_theme = theme_adapter::to_opentui(resolved);
        cx.app().set_theme(open_theme);
        self.view.apply_theme(open_theme, resolved);
        self.menu.apply_theme(open_theme);
        self.menu.sync(
            self.state.menu_view(),
            self.state.menu_settings(),
            self.state.ui_style(),
            self.state.save_error(),
        );
    }

    fn handle_menu_key(&mut self, cx: &mut Cx<'_>, key: MenuKey) {
        let Some(view) = self.state.menu_view() else {
            return;
        };
        let event = match view {
            MenuState::Root { selected } => match key {
                MenuKey::Up => Some(ShellEvent::MoveRoot(MenuDirection::Previous)),
                MenuKey::Down => Some(ShellEvent::MoveRoot(MenuDirection::Next)),
                MenuKey::Enter => selected.map(ShellEvent::ActivateRoot),
                MenuKey::Left | MenuKey::Right | MenuKey::Tab | MenuKey::BackTab => None,
            },
            MenuState::Settings { pane, .. } => match key {
                MenuKey::Up => Some(ShellEvent::MoveSettingsRow(SettingDirection::Previous)),
                MenuKey::Down => Some(ShellEvent::MoveSettingsRow(SettingDirection::Next)),
                MenuKey::Left => selected_settings_row(view)
                    .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Previous }),
                MenuKey::Right => selected_settings_row(view)
                    .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Next }),
                MenuKey::Enter => match pane {
                    SettingsPane::Search { .. } => Some(ShellEvent::FocusCategory),
                    SettingsPane::Category { .. } => Some(ShellEvent::FocusRow),
                    SettingsPane::Row { .. } | SettingsPane::NoResults => None,
                },
                MenuKey::Tab => Some(match pane {
                    SettingsPane::Search { .. } => ShellEvent::FocusCategory,
                    SettingsPane::Category { .. } => ShellEvent::FocusRow,
                    SettingsPane::Row { .. } | SettingsPane::NoResults => ShellEvent::FocusSearch,
                }),
                MenuKey::BackTab => Some(match pane {
                    SettingsPane::Search { .. } => ShellEvent::FocusRow,
                    SettingsPane::Category { .. } => ShellEvent::FocusSearch,
                    SettingsPane::Row { .. } | SettingsPane::NoResults => ShellEvent::FocusCategory,
                }),
            },
            MenuState::Help | MenuState::About => None,
        };
        if let Some(event) = event {
            self.apply_state_event(cx, event);
        }
    }

    fn apply_effect(&mut self, effect: ShellEffect) {
        match effect {
            ShellEffect::Focus(target) => {
                self.view.set_focus(target);
                if target == FocusTarget::Menu {
                    self.menu.sync(
                        self.state.menu_view(),
                        self.state.menu_settings(),
                        self.state.ui_style(),
                        self.state.save_error(),
                    );
                }
            }
            ShellEffect::Layout => {
                let layout = ShellLayout::calculate(self.state.viewport());
                self.view.apply_layout(layout);
                self.menu.apply_layout(self.state.viewport(), menu_panel_kind(self.state.menu_view()));
            }
            ShellEffect::TerminalVisibility(visible) => {
                self.view.set_terminal_visible(visible);
            }
            ShellEffect::Notice(notice) => self.view.set_notice(notice.as_ref()),
            ShellEffect::MenuChanged => {
                self.menu.sync(
                    self.state.menu_view(),
                    self.state.menu_settings(),
                    self.state.ui_style(),
                    self.state.save_error(),
                );
            }
            ShellEffect::SettingChanged { .. } | ShellEffect::Quit => {}
        }
    }
}

fn selected_settings_row(view: &MenuState) -> Option<SettingsRowId> {
    let MenuState::Settings { pane, .. } = view else {
        return None;
    };
    match pane {
        SettingsPane::Search { selected }
        | SettingsPane::Category { selected, .. }
        | SettingsPane::Row { selected } => Some(*selected),
        SettingsPane::NoResults => None,
    }
}

fn menu_panel_kind(view: Option<&MenuState>) -> MenuPanelKind {
    match view {
        Some(MenuState::Root { .. }) | None => MenuPanelKind::Root,
        Some(MenuState::Settings { .. }) => MenuPanelKind::Settings,
        Some(MenuState::Help) => MenuPanelKind::Help,
        Some(MenuState::About) => MenuPanelKind::About,
    }
}

/// Install the app shell and return a handle for later runtime changes.
pub(super) fn install(
    app: &App,
    target: &Target,
    settings: &ThemeSettings,
    ui_style: UiStyle,
    startup_warnings: Vec<String>,
    config_location: Option<ConfigLocation>,
) -> ShellHandle {
    let proxy = app.proxy();
    let startup_notice = startup_warnings.first().map(String::as_str);
    let mut runtime = ShellRuntime::new(app, target, &proxy, settings, ui_style, startup_notice, config_location);
    let menu_input = runtime.menu.input_adapter();
    let focus = runtime.view.focus_adapter();

    let key_proxy = proxy.clone();
    let key_menu_input = menu_input.clone();
    app.on_key_capture(move |cx, key| {
        if key.matches("ctrl+q") {
            cx.prevent_default();
            cx.quit();
            return;
        }

        if key_menu_input.is_active() {
            if key.matches("escape") {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::State(ShellEvent::CloseMenu));
            } else if let Some(menu_key) = menu_key(key) {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::MenuKey(menu_key));
            }
            return;
        }

        if key.matches("escape") {
            if focus.target() != FocusTarget::Terminal {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::OpenMenu(MenuOpenSource::Escape));
            }
            return;
        }

        if key.matches("f1") {
            cx.prevent_default();
            let _ = key_proxy.send(RuntimeEvent::OpenMenu(MenuOpenSource::Help));
            return;
        }

        let event = if key.matches("f4") {
            Some(ShellEvent::ToggleTerminal)
        } else if key.matches("shift+tab") {
            Some(ShellEvent::FocusPrevious)
        } else if key.matches("tab") {
            Some(ShellEvent::FocusNext)
        } else {
            None
        };

        if let Some(event) = event {
            cx.prevent_default();
            let _ = key_proxy.send(RuntimeEvent::State(event));
        }
    });

    let mouse_proxy = proxy.clone();
    app.on_mouse(move |_, event| {
        if menu_input.is_active() && event.kind == MouseEventKind::Up(MouseButton::Left) {
            let _ = mouse_proxy.send(RuntimeEvent::State(ShellEvent::CloseMenu));
        }
    });

    let resize_proxy = proxy.clone();
    app.on_resize(move |_, width, height| {
        let _ = resize_proxy.send(RuntimeEvent::State(ShellEvent::ViewportResized { width, height }));
    });

    let mode_proxy = proxy.clone();
    app.on_theme_mode(move |_, mode| {
        let mode = match mode {
            OpenThemeMode::Dark => ResolvedMode::Dark,
            OpenThemeMode::Light => ResolvedMode::Light,
        };
        let _ = mode_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalModeObserved(mode)));
    });

    let palette_proxy = proxy.clone();
    app.on_palette(move |_, palette| {
        let terminal = theme_adapter::terminal_input(Some(palette), None);
        let _ = palette_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)));
    });

    app.on_color_scheme(|cx| cx.app().refresh_palette());

    app.on_message(move |cx, event: &RuntimeEvent| runtime.handle(cx, event));

    ShellHandle { proxy, startup_warnings }
}

fn menu_key(key: &opentui::prelude::KeyEvent) -> Option<MenuKey> {
    if key.matches("up") {
        Some(MenuKey::Up)
    } else if key.matches("down") {
        Some(MenuKey::Down)
    } else if key.matches("left") {
        Some(MenuKey::Left)
    } else if key.matches("right") {
        Some(MenuKey::Right)
    } else if key.matches("enter") {
        Some(MenuKey::Enter)
    } else if key.matches("shift+tab") {
        Some(MenuKey::BackTab)
    } else if key.matches("tab") {
        Some(MenuKey::Tab)
    } else {
        None
    }
}
