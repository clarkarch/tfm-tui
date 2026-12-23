//! Live readers over one Settings context.
//!
//! Split out of the parent so the snapshot declaration stays small.

use super::SettingsContext;
use crate::config::TerminalSettings;
use crate::keys::config::KeyConfig;

impl SettingsContext {
    /// The current file view, for gates and view-dependent row text.
    #[must_use]
    pub(crate) const fn view(&self) -> crate::config::BrowserView {
        self.preferences.view
    }

    /// The embedded-terminal settings.
    pub(crate) fn terminal(&self) -> &TerminalSettings {
        &self.terminal
    }

    /// The running keybinding configuration.
    pub(crate) fn keys(&self) -> &KeyConfig {
        &self.keys
    }

    /// The live context menu document.
    pub(crate) fn context_menu(&self) -> &crate::config::ContextMenuSettings {
        &self.context_menu
    }

    /// The places sidebar width in cells.
    #[must_use]
    pub(crate) const fn sidebar_width(&self) -> u16 {
        self.sidebar.width()
    }
}
