//! Preview config diffs for a reloaded document.

use super::super::ShellState;
use crate::config::writer::ConfigChange;

/// The preview settings that differ between the running state and one loaded config.
///
/// `previous` is the config loaded last, so a runtime toggle the file never
/// changed survives an unrelated edit.
pub(crate) fn config_changes(
    state: &ShellState,
    previous: Option<&crate::config::Config>,
    config: &crate::config::Config,
) -> Vec<ConfigChange> {
    let mut changes = Vec::new();
    if state.preview_width() != config.preview.width() {
        changes.push(ConfigChange::PreviewWidth(config.preview.width()));
    }
    let previous_enabled = previous.map(|previous| previous.preview.enabled());
    if let Some(enabled) = super::super::reload::merged_toggle(
        super::super::reload::Toggle { live: state.preview_open(), wanted: config.preview.enabled() },
        previous_enabled,
    ) {
        changes.push(ConfigChange::PreviewEnabled(enabled));
    }
    if state.preview_wrap() != config.preview.wrap() {
        changes.push(ConfigChange::PreviewWrap(config.preview.wrap()));
    }
    if state.preview_line_numbers() != config.preview.line_numbers() {
        changes.push(ConfigChange::PreviewLineNumbers(config.preview.line_numbers()));
    }
    if state.preview_markdown_style() != config.preview.markdown_style() {
        changes.push(ConfigChange::PreviewMarkdownStyle(config.preview.markdown_style()));
    }
    if state.preview_info() != config.preview.info() {
        changes.push(ConfigChange::PreviewInfo(config.preview.info()));
    }
    if state.preview_info_details() != config.preview.info_details() {
        changes.push(ConfigChange::PreviewInfoDetails(config.preview.info_details()));
    }
    if state.preview_divider() != config.preview.divider() {
        changes.push(ConfigChange::PreviewDivider(config.preview.divider()));
    }
    if state.preview_entry_style() != config.preview.entry_style() {
        changes.push(ConfigChange::PreviewEntryStyle(config.preview.entry_style()));
    }
    if state.preview_folder_summary() != config.preview.folder_summary() {
        changes.push(ConfigChange::PreviewFolderSummary(config.preview.folder_summary()));
    }
    if state.preview_tree_style() != config.preview.tree_style() {
        changes.push(ConfigChange::PreviewTreeStyle(config.preview.tree_style()));
    }
    if state.preview_tree_connector_color() != config.preview.tree_connector_color() {
        changes.push(ConfigChange::PreviewTreeConnectorColor(config.preview.tree_connector_color()));
    }
    if state.preview_folder_icons() != config.preview.folder_icons() {
        changes.push(ConfigChange::PreviewFolderIcons(config.preview.folder_icons()));
    }
    changes
}
