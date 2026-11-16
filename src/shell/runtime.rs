//! The `OpenTUI` runtime that owns and updates the app shell.

use super::layout::ShellLayout;
use super::state::{ShellEffect, ShellEvent, ShellNotice, ShellState};
use super::view::ShellView;
use crate::launch::Target;
use opentui::app::ProxyError;
use opentui::prelude::{App, AppProxy, Cx, Theme};

/// A message sent to the shell runtime.
#[derive(Debug, Clone)]
pub(super) enum RuntimeEvent {
    /// A pure shell state event.
    State(ShellEvent),
    /// A new `OpenTUI` theme.
    ThemeChanged(Theme),
}

/// A handle for changing the running shell from outside its event loop.
#[derive(Clone, Debug)]
pub struct ShellHandle {
    proxy: AppProxy,
}

impl ShellHandle {
    /// Apply a new theme to the mounted shell.
    ///
    /// The change is queued on the app's event loop, so existing widgets are
    /// recolored without restarting tfm.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_theme(&self, theme: Theme) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ThemeChanged(theme))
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
}

impl ShellRuntime {
    fn new(app: &App, target: &Target, proxy: &AppProxy) -> Self {
        let state = ShellState::new(super::layout::ShellViewport { width: app.size().0, height: app.size().1 });
        let mut view = ShellView::new(app, target, proxy);
        view.apply_theme(app.theme());
        view.apply_layout(ShellLayout::calculate(state.viewport()));
        view.set_terminal_visible(state.terminal_open());
        view.set_notice(state.notice());
        view.set_focus(state.focus_target());
        Self { state, view }
    }

    fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::ThemeChanged(theme) => {
                cx.app().set_theme(*theme);
                self.view.apply_theme(*theme);
            }
            RuntimeEvent::State(event) => {
                for effect in self.state.transition(event.clone()) {
                    self.apply_effect(effect);
                }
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
pub(super) fn install(app: &App, target: &Target) -> ShellHandle {
    let proxy = app.proxy();
    let mut runtime = ShellRuntime::new(app, target, &proxy);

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

    app.on_message(move |cx, event: &RuntimeEvent| runtime.handle(cx, event));

    ShellHandle { proxy }
}
