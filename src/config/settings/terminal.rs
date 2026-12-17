//! Embedded terminal row adjustments.

use super::{SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, step_size};
use crate::config::schema::TerminalKey;
use crate::config::writer::ConfigChange;

impl SettingsModel {
    #[allow(clippy::too_many_lines, reason = "one exhaustive row map keeps every key in one place")]
    pub(super) fn adjust_terminal(
        &self,
        key: TerminalKey,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let current = context.terminal();
        let change = match key {
            TerminalKey::Height => ConfigChange::TerminalHeight(step_size(
                current.height(),
                crate::config::TERMINAL_HEIGHT_RANGE,
                1,
                direction,
            )),
            TerminalKey::InsideFileView => ConfigChange::TerminalInsideFileView(!current.inside_file_view()),
            TerminalKey::ScrollbackMb => ConfigChange::TerminalScrollbackMb(step_size(
                current.scrollback_mb(),
                crate::config::TERMINAL_SCROLLBACK_MB_RANGE,
                1,
                direction,
            )),
            TerminalKey::ThemeSync => ConfigChange::TerminalThemeSync(!current.theme_sync()),
            TerminalKey::KeepOpenOnExit => ConfigChange::TerminalKeepOpenOnExit(!current.keep_open_on_exit()),
            TerminalKey::PasteOnDrop => ConfigChange::TerminalPasteOnDrop(!current.paste_on_drop()),
            TerminalKey::OpenAtHome => ConfigChange::TerminalOpenAtHome(!current.open_at_home()),
            TerminalKey::Shell => return None,
        };
        Some(SettingsAdjustment { settings: self.settings.clone(), change })
    }
}
