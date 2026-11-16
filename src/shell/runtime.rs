//! The `OpenTUI` runtime that owns and updates the app shell.

use super::layout::ShellLayout;
use super::state::{ShellEffect, ShellEvent, ShellNotice, ShellState};
use super::theme_adapter;
use super::view::ShellView;
use crate::launch::Target;
use crate::theme::{ResolvedMode, ThemeController, ThemeEffect, ThemeEvent, ThemeSettings};
use opentui::app::ProxyError;
use opentui::prelude::{App, AppProxy, Cx, ThemeMode as OpenThemeMode};

/// A message sent to the shell runtime.
#[derive(Debug, Clone)]
pub(super) enum RuntimeEvent {
    /// A pure shell state event.
    State(ShellEvent),
    /// A theme state event.
    Theme(ThemeEvent),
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
        let notice = ShellNotice { message: message.into() };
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
    theme: ThemeController,
}

impl ShellRuntime {
    fn new(
        app: &App,
        target: &Target,
        proxy: &AppProxy,
        settings: &ThemeSettings,
        startup_notice: Option<&str>,
    ) -> Self {
        let state = ShellState::new(super::layout::ShellViewport { width: app.size().0, height: app.size().1 });
        let palette = app.palette();
        let terminal = theme_adapter::terminal_input(palette.as_ref(), app.theme_mode());
        let theme = ThemeController::new(settings, terminal);
        let resolution = theme.theme();
        let resolved = *resolution.theme();
        let open_theme = theme_adapter::to_opentui(&resolved);
        app.set_theme(open_theme);

        let mut view = ShellView::new(app, target, proxy, &resolved);
        view.apply_theme(open_theme, &resolved);
        view.apply_layout(ShellLayout::calculate(state.viewport()));
        view.set_terminal_visible(state.terminal_open());
        view.set_notice(state.notice());
        view.set_focus(state.focus_target());
        let mut runtime = Self { state, view, theme };
        if let Some(message) = startup_notice {
            let notice = ShellNotice { message: message.to_owned() };
            for effect in runtime.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
                runtime.apply_effect(effect);
            }
        }
        runtime
    }

    fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::Theme(event) => self.handle_theme(cx, event),
            RuntimeEvent::State(event) => {
                for effect in self.state.transition(event.clone()) {
                    self.apply_effect(effect);
                }
            }
        }
    }

    fn handle_theme(&mut self, cx: &mut Cx<'_>, event: &ThemeEvent) {
        for effect in self.theme.transition_and_resolve(event.clone()) {
            match effect {
                ThemeEffect::Publish { resolution } => {
                    let resolved = resolution.theme();
                    let open_theme = theme_adapter::to_opentui(resolved);
                    cx.app().set_theme(open_theme);
                    self.view.apply_theme(open_theme, resolved);
                }
                ThemeEffect::Resolve { .. } | ThemeEffect::Failed { .. } => {}
            }
        }
    }

    fn apply_effect(&mut self, effect: ShellEffect) {
        match effect {
            ShellEffect::Focus(target) => self.view.set_focus(target),
            ShellEffect::Layout => {
                let layout = ShellLayout::calculate(self.state.viewport());
                self.view.apply_layout(layout);
            }
            ShellEffect::TerminalVisibility(visible) => {
                self.view.set_terminal_visible(visible);
            }
            ShellEffect::Notice(notice) => self.view.set_notice(notice.as_ref()),
        }
    }
}

/// Install the app shell and return a handle for later runtime changes.
pub(super) fn install(
    app: &App,
    target: &Target,
    settings: &ThemeSettings,
    startup_warnings: Vec<String>,
) -> ShellHandle {
    let proxy = app.proxy();
    let startup_notice = startup_warnings.first().map(String::as_str);
    let mut runtime = ShellRuntime::new(app, target, &proxy, settings, startup_notice);

    let key_proxy = proxy.clone();
    app.on_key_capture(move |cx, key| {
        if key.matches("ctrl+q") {
            cx.prevent_default();
            cx.quit();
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
