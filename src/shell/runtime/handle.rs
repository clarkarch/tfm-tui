//! The public handle for changing the running shell from outside its loop.
//!
//! The handle only sends [`RuntimeEvent`] values on the app proxy, so every
//! change still lands on the runtime's single event loop.

use super::{
    AppProxy, Arc, ConfigChange, Location, ProxyError, RuntimeEvent, ShellEvent, ShellNotice, ShellNoticeKind,
    TerminalThemeInput, ThemeEvent, ToastDraft, ToastId,
};

/// A handle for changing the running shell from outside its event loop.
#[derive(Clone, Debug)]
pub struct ShellHandle {
    pub(super) proxy: AppProxy,
    pub(super) startup_warnings: Vec<String>,
    pub(super) settled: Arc<std::sync::atomic::AtomicU64>,
    pub(super) icons_pending: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) desktop_sent: Arc<std::sync::Mutex<Vec<String>>>,
    pub(super) focus: Arc<std::sync::atomic::AtomicU8>,
}

impl ShellHandle {
    /// The layer that owns the keyboard: `files`, `sidebar`, `preview`,
    /// `terminal`, `menu`, `toolbar`, `context-menu`, `dialog`, or `inline`.
    #[must_use]
    pub fn focus_label(&self) -> &'static str {
        match self.focus.load(std::sync::atomic::Ordering::Relaxed) {
            1 => "sidebar",
            2 => "preview",
            3 => "terminal",
            4 => "menu",
            5 => "toolbar",
            6 => "context-menu",
            7 => "dialog",
            8 => "inline",
            _ => "files",
        }
    }

    /// The complete warning list captured at startup.
    #[must_use]
    pub fn startup_warnings(&self) -> &[String] {
        &self.startup_warnings
    }

    /// How many listing settles this shell has applied.
    ///
    /// Tests poll this to know the first listing landed.
    #[must_use]
    pub fn settled_count(&self) -> u64 {
        self.settled.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How many icon rasters are still queued or rendering.
    ///
    /// Tests poll this to know a repaint finished rather than assert on a
    /// pending placeholder.
    #[must_use]
    pub fn icons_pending(&self) -> usize {
        self.icons_pending.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Navigate to one location, as the UI does.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn navigate(&self, location: Location) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::State(ShellEvent::NavigatePath(location)))
    }

    /// Apply validated theme settings to the mounted shell.
    ///
    /// The change is queued on the app's event loop, so existing widgets are
    /// recolored without restarting tfm.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_theme(&self, settings: &crate::theme::ThemeSettings) -> Result<(), ProxyError> {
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

    /// Rebind one action and save the change atomically.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_binding(&self, action: crate::keys::action::Action, shortcuts: Vec<String>) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::KeyChange(ConfigChange::Binding { action, shortcuts }))
    }

    /// Record a terminal palette observation, as an OSC reply would.
    ///
    /// Tests use this because a headless app has no terminal to answer
    /// palette queries. The observation is queued on the app's event loop.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn observe_terminal_palette(&self, terminal: TerminalThemeInput) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)))
    }

    /// Push a plain toast without a desktop outcome.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify(&self, level: crate::notify::Level, title: &str, message: &str) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastPush(ToastDraft::new(level, title, message)))
    }

    /// Push a sticky toast.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify_sticky(&self, level: crate::notify::Level, title: &str, message: &str) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastPush(ToastDraft::new(level, title, message).sticky()))
    }

    /// Dismiss one toast.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn dismiss_notification(&self, id: ToastId) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastDismiss(id))
    }

    /// Start one progress toast with caller-owned controls.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify_progress(
        &self,
        verb: &str,
        unit: crate::notify::ProgressUnit,
        total: Option<u64>,
        control: Arc<dyn crate::notify::ProgressControl>,
    ) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastProgressStart { verb: verb.to_owned(), unit, total, control })
    }

    /// Dismiss every toast.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn dismiss_all_notifications(&self) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastDismissAll)
    }

    /// Send one desktop notice through the policy, focus state, and cooldown.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify_desktop(
        &self,
        outcome: crate::notify::DesktopOutcome,
        title: &str,
        message: &str,
    ) -> Result<(), ProxyError> {
        self.push_desktop(outcome, title, message)
    }

    /// Apply a terminal focus change, as the focus handler would.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_terminal_focus(&self, focused: bool) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::TerminalFocus(focused))
    }

    /// The desktop notice bodies sent in this session.
    #[must_use]
    pub fn desktop_sent(&self) -> Vec<String> {
        self.desktop_sent.lock().map(|sent| sent.clone()).unwrap_or_default()
    }

    fn push_desktop(
        &self,
        outcome: crate::notify::DesktopOutcome,
        title: &str,
        message: &str,
    ) -> Result<(), ProxyError> {
        let level = match outcome {
            crate::notify::DesktopOutcome::Done => crate::notify::Level::Success,
            crate::notify::DesktopOutcome::Failed => crate::notify::Level::Error,
            crate::notify::DesktopOutcome::Cancelled => crate::notify::Level::Info,
        };
        self.proxy.send(RuntimeEvent::ToastPush(ToastDraft::new(level, title, message).with_outcome(outcome)))
    }
}
