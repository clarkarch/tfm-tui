//! Validated embedded-terminal settings from the `[terminal]` section.

/// The default drawer height in rows.
pub const TERMINAL_HEIGHT_DEFAULT: u16 = 12;
/// The inclusive drawer height range.
pub const TERMINAL_HEIGHT_RANGE: (u16, u16) = (4, 30);
/// The default scrollback size in MiB.
pub const TERMINAL_SCROLLBACK_MB_DEFAULT: u16 = 10;
/// The inclusive scrollback range in MiB.
pub const TERMINAL_SCROLLBACK_MB_RANGE: (u16, u16) = (1, 64);

/// The validated embedded-terminal presentation and behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each flag is an independent terminal behavior")]
pub struct TerminalSettings {
    enabled: bool,
    height: u16,
    inside_file_view: bool,
    scrollback_mb: u16,
    theme_sync: bool,
    keep_open_on_exit: bool,
    paste_on_drop: bool,
    open_at_home: bool,
    shell: String,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            height: TERMINAL_HEIGHT_DEFAULT,
            inside_file_view: true,
            scrollback_mb: TERMINAL_SCROLLBACK_MB_DEFAULT,
            theme_sync: true,
            keep_open_on_exit: false,
            paste_on_drop: true,
            open_at_home: false,
            shell: String::new(),
        }
    }
}

impl TerminalSettings {
    /// Build one validated snapshot, clamping the numeric fields into range.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "one constructor keeps every terminal setting explicit")]
    #[allow(clippy::fn_params_excessive_bools, reason = "the flags are independent terminal behaviors")]
    pub fn new(
        height: u16,
        scrollback_mb: u16,
        theme_sync: bool,
        keep_open_on_exit: bool,
        paste_on_drop: bool,
        open_at_home: bool,
        shell: String,
        inside_file_view: bool,
        enabled: bool,
    ) -> Self {
        Self {
            enabled,
            height: height.clamp(TERMINAL_HEIGHT_RANGE.0, TERMINAL_HEIGHT_RANGE.1),
            inside_file_view,
            scrollback_mb: scrollback_mb.clamp(TERMINAL_SCROLLBACK_MB_RANGE.0, TERMINAL_SCROLLBACK_MB_RANGE.1),
            theme_sync,
            keep_open_on_exit,
            paste_on_drop,
            open_at_home,
            shell,
        }
    }

    /// Whether the terminal drawer can open.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// The drawer height in rows.
    #[must_use]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Whether the drawer sits inside the file view instead of the workspace.
    #[must_use]
    pub const fn inside_file_view(&self) -> bool {
        self.inside_file_view
    }

    /// The scrollback size in MiB.
    #[must_use]
    pub const fn scrollback_mb(&self) -> u16 {
        self.scrollback_mb
    }

    /// The scrollback budget in bytes for the native terminal.
    #[must_use]
    pub fn scrollback_bytes(&self) -> u32 {
        u32::from(self.scrollback_mb) * 1024 * 1024
    }

    /// Whether a theme publish also writes the shell palette.
    #[must_use]
    pub const fn theme_sync(&self) -> bool {
        self.theme_sync
    }

    /// Whether the final screen stays after the shell exits.
    #[must_use]
    pub const fn keep_open_on_exit(&self) -> bool {
        self.keep_open_on_exit
    }

    /// Whether a drawer drop pastes quoted paths.
    #[must_use]
    pub const fn paste_on_drop(&self) -> bool {
        self.paste_on_drop
    }

    /// Whether the shell starts in `$HOME` instead of the current folder.
    #[must_use]
    pub const fn open_at_home(&self) -> bool {
        self.open_at_home
    }

    /// The shell override, empty for `$SHELL`.
    #[must_use]
    pub fn shell(&self) -> &str {
        &self.shell
    }

    /// Apply one writer change, keeping every other field.
    #[must_use]
    pub fn apply(&self, change: &crate::config::writer::ConfigChange) -> Self {
        use crate::config::writer::ConfigChange;
        let mut next = self.clone();
        match change {
            ConfigChange::TerminalEnabled(enabled) => next.enabled = *enabled,
            ConfigChange::TerminalHeight(value) => {
                next.height = (*value).clamp(TERMINAL_HEIGHT_RANGE.0, TERMINAL_HEIGHT_RANGE.1);
            }
            ConfigChange::TerminalInsideFileView(inside) => next.inside_file_view = *inside,
            ConfigChange::TerminalScrollbackMb(value) => {
                next.scrollback_mb = (*value).clamp(TERMINAL_SCROLLBACK_MB_RANGE.0, TERMINAL_SCROLLBACK_MB_RANGE.1);
            }
            ConfigChange::TerminalThemeSync(enabled) => next.theme_sync = *enabled,
            ConfigChange::TerminalKeepOpenOnExit(enabled) => next.keep_open_on_exit = *enabled,
            ConfigChange::TerminalPasteOnDrop(enabled) => next.paste_on_drop = *enabled,
            ConfigChange::TerminalOpenAtHome(enabled) => next.open_at_home = *enabled,
            ConfigChange::TerminalShell(shell) => next.shell.clone_from(shell),
            _ => {}
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::{TERMINAL_HEIGHT_DEFAULT, TERMINAL_HEIGHT_RANGE, TERMINAL_SCROLLBACK_MB_RANGE, TerminalSettings};

    #[test]
    fn defaults_match_the_plan() {
        let settings = TerminalSettings::default();
        assert!(settings.enabled(), "the drawer starts enabled");
        assert_eq!(settings.height(), TERMINAL_HEIGHT_DEFAULT);
        assert_eq!(settings.height(), 12);
        assert!(settings.inside_file_view(), "the drawer starts inside the file view");
        assert_eq!(settings.scrollback_mb(), 10);
        assert!(settings.theme_sync());
        assert!(!settings.keep_open_on_exit());
        assert!(settings.paste_on_drop());
        assert!(!settings.open_at_home());
        assert_eq!(settings.shell(), "");
    }

    #[test]
    fn the_numbers_clamp_into_range() {
        let settings = TerminalSettings::new(1, 999, true, true, true, false, String::new(), false, true);
        assert_eq!(settings.height(), TERMINAL_HEIGHT_RANGE.0);
        assert_eq!(settings.scrollback_mb(), TERMINAL_SCROLLBACK_MB_RANGE.1);
    }

    #[test]
    fn one_change_leaves_every_other_field_alone() {
        use crate::config::writer::ConfigChange;

        let settings = TerminalSettings::default();
        let taller = settings.apply(&ConfigChange::TerminalHeight(20));
        assert_eq!(taller.height(), 20);
        assert_eq!(taller.scrollback_mb(), settings.scrollback_mb());
        let quiet = taller.apply(&ConfigChange::TerminalThemeSync(false));
        assert!(!quiet.theme_sync());
        assert_eq!(quiet.height(), 20, "the earlier change survives");
        let shelled = quiet.apply(&ConfigChange::TerminalShell("/bin/fish".to_owned()));
        assert_eq!(shelled.shell(), "/bin/fish");
        assert!(!shelled.theme_sync());
    }

    #[test]
    fn the_scrollback_budget_is_mebibytes() {
        assert_eq!(TerminalSettings::default().scrollback_bytes(), 10 * 1024 * 1024);
    }
}
