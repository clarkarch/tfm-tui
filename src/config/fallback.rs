//! Human-readable values and fallbacks for invalid config diagnostics.

use super::schema::ConfigKey;
use toml::Value;

pub(crate) fn fallback_for(key: ConfigKey, error: &super::schema::ValidationError) -> String {
    use super::schema::{BehaviorKey, FileViewKey, StatusBarKey, TerminalKey};
    use crate::browser::geometry::BrowserLayout;
    match key {
        ConfigKey::FileView(key) => {
            let layout = BrowserLayout::default();
            match key {
                FileViewKey::TileWidth => layout.tile_width().to_string(),
                FileViewKey::TileHeight => layout.tile_height().to_string(),
                FileViewKey::Gap => layout.gap().to_string(),
                FileViewKey::IconSize => layout.icon_size().to_string(),
                FileViewKey::ListRowHeight => layout.list_row_height().to_string(),
                FileViewKey::Wrap => format!("'{}'", layout.wrap().as_str()),
                FileViewKey::TruncatePosition => format!("'{}'", layout.truncate().as_str()),
                FileViewKey::View
                | FileViewKey::ShowHidden
                | FileViewKey::Sort
                | FileViewKey::SortDirection
                | FileViewKey::Zoom
                | FileViewKey::TypeToSearch
                | FileViewKey::SearchArrowNavigation
                | FileViewKey::RecursiveSearch
                | FileViewKey::MatchHighlight
                | FileViewKey::HiddenMuted
                | FileViewKey::FolderIcons
                | FileViewKey::TabBar
                | FileViewKey::DualPane
                | FileViewKey::ThumbnailFit => error.fallback.to_owned(),
            }
        }
        ConfigKey::Terminal(key) => {
            let terminal = super::terminal::TerminalSettings::default();
            match key {
                TerminalKey::Enabled => terminal.enabled().to_string(),
                TerminalKey::Height => terminal.height().to_string(),
                TerminalKey::InsideFileView => terminal.inside_file_view().to_string(),
                TerminalKey::ScrollbackMb => terminal.scrollback_mb().to_string(),
                TerminalKey::ThemeSync => terminal.theme_sync().to_string(),
                TerminalKey::KeepOpenOnExit => terminal.keep_open_on_exit().to_string(),
                TerminalKey::PasteOnDrop => terminal.paste_on_drop().to_string(),
                TerminalKey::OpenAtHome => terminal.open_at_home().to_string(),
                TerminalKey::Shell => "'$SHELL'".to_owned(),
            }
        }
        ConfigKey::StatusBar(key) => {
            let status = super::status_bar::StatusBarSettings::default();
            match key {
                StatusBarKey::Enabled => status.enabled().to_string(),
                StatusBarKey::Align => format!("'{}'", status.align().as_str()),
                StatusBarKey::Padding => status.padding().to_string(),
                StatusBarKey::Surface => format!("'{}'", status.surface().as_str()),
                StatusBarKey::Count => format!("'{}'", status.count().as_str()),
                StatusBarKey::ShowSize => status.show_size().to_string(),
                StatusBarKey::SizeFormat => format!("'{}'", status.size_format().as_str()),
                StatusBarKey::ShowHidden => status.show_hidden().to_string(),
                StatusBarKey::ShowBreakdown => status.show_breakdown().to_string(),
                StatusBarKey::ShowSort => status.show_sort().to_string(),
                StatusBarKey::ShowView => status.show_view().to_string(),
                StatusBarKey::Click => format!("'{}'", status.click().as_str()),
                StatusBarKey::Position => format!("'{}'", status.position().as_str()),
                StatusBarKey::Transient => status.transient().to_string(),
                StatusBarKey::TransientMs => status.transient_ms().to_string(),
                StatusBarKey::TransientNavigation => status.transient_navigation().to_string(),
            }
        }
        ConfigKey::Behavior(key) => {
            let behavior = super::behavior::BehaviorSettings::default();
            match key {
                BehaviorKey::DoubleClickMs => behavior.double_click_ms().to_string(),
                BehaviorKey::DragThresholdCells => behavior.drag_threshold_cells().to_string(),
                BehaviorKey::LoadingDelayMs => behavior.loading_delay_ms().to_string(),
                BehaviorKey::WheelStep => format!(
                    "{} (range {}..={})",
                    behavior.wheel_step(),
                    crate::config::WHEEL_STEP_RANGE.0,
                    crate::config::WHEEL_STEP_RANGE.1
                ),
                BehaviorKey::SmoothScrolling => behavior.smooth_scrolling().to_string(),
                BehaviorKey::SmoothScrollMs => behavior.smooth_scroll_ms().to_string(),
                BehaviorKey::RestoreSession => behavior.restore_session().to_string(),
                BehaviorKey::ResizeEdges => behavior.resize_edges().to_string(),
                BehaviorKey::PersistUndo => behavior.persist_undo().to_string(),
            }
        }
        _ => error.fallback.to_owned(),
    }
}

pub(crate) fn display_value(value: &Value) -> String {
    match value {
        Value::String(text) => format!("'{}'", escape_display_text(text)),
        other => other.to_string(),
    }
}

pub(crate) fn escape_display_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\'' => escaped.push_str("\\'"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other if other.is_control() => {
                for escaped_character in other.escape_default() {
                    escaped.push(escaped_character);
                }
            }
            other => escaped.push(other),
        }
    }
    escaped
}
