//! The `[preview]` schema rows and their validation.

use super::{ConfigKey, SettingGate, SettingKind, SettingSpec, SettingValue, SettingsCategory, ValidationError};
use crate::browser::geometry::WrapMode;
use crate::config::{EntryStyle, InfoMode, MarkdownStyle, PREVIEW_WIDTH_RANGE, TreeStyle};
use toml::Value;

/// One preview pane setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKey {
    /// The preview width in cells.
    Width,
    /// Whether the preview starts open.
    Enabled,
    /// How code and Markdown fences wrap.
    Wrap,
    /// Whether the code gutter is shown.
    LineNumbers,
    /// How a Markdown preview is mounted.
    MarkdownStyle,
    /// What the header shows.
    Info,
    /// Whether the muted details line is shown.
    InfoDetails,
    /// Whether the rule under the header is shown.
    Divider,
    /// How a multi-entry preview shows its entries.
    EntryStyle,
    /// Whether the counts above a folder tree are shown.
    FolderSummary,
    /// The branch connector style of a folder tree.
    TreeStyle,
    /// Whether folder tree branch connectors take their entry's color.
    TreeConnectorColor,
    /// Whether folder preview entries show their icon.
    FolderIcons,
}

pub(super) const WIDTH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::Width),
    section: "preview",
    toml_key: "preview-width",
    kind: SettingKind::Integer,
    label: "Preview width",
    category: SettingsCategory::Preview,
    default_text: "40",
    help: "Preview pane width in cells, from 20 to 80.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

pub(super) const ENABLED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::Enabled),
    section: "preview",
    toml_key: "preview-enabled",
    kind: SettingKind::Boolean,
    label: "Preview",
    category: SettingsCategory::Preview,
    default_text: "false",
    help: "Start with the preview pane open. Alt+P toggles it any time.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: None,
};

pub(super) const WRAP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::Wrap),
    section: "preview",
    toml_key: "wrap",
    kind: SettingKind::WrapMode,
    label: "Preview wrap",
    category: SettingsCategory::Preview,
    default_text: "none",
    help: "Wrap preview code and Markdown fences by character or word, or keep one line.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

pub(super) const LINE_NUMBERS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::LineNumbers),
    section: "preview",
    toml_key: "line-numbers",
    kind: SettingKind::Boolean,
    label: "Line numbers",
    category: SettingsCategory::Preview,
    default_text: "false",
    help: "Show the line-number gutter beside code.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

pub(super) const MARKDOWN_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::MarkdownStyle),
    section: "preview",
    toml_key: "markdown-style",
    kind: SettingKind::MarkdownStyle,
    label: "Markdown style",
    category: SettingsCategory::Preview,
    default_text: "rendered",
    help: "Show Markdown rendered, or as its source text.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

pub(super) const INFO_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::Info),
    section: "preview",
    toml_key: "info",
    kind: SettingKind::InfoMode,
    label: "Header",
    category: SettingsCategory::Preview,
    default_text: "none",
    help: "Show the name, the path, both, or no header at all.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

pub(super) const INFO_DETAILS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::InfoDetails),
    section: "preview",
    toml_key: "info-details",
    kind: SettingKind::Boolean,
    label: "Header details",
    category: SettingsCategory::Preview,
    default_text: "false",
    help: "Add a muted kind, size, and modified line under the header.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Info), allowed: &["name", "path", "both"] }),
};

pub(super) const DIVIDER_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::Divider),
    section: "preview",
    toml_key: "divider",
    kind: SettingKind::Boolean,
    label: "Header divider",
    category: SettingsCategory::Preview,
    default_text: "false",
    help: "Draw a rule under the header. Ignored when the header is off.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Info), allowed: &["name", "path", "both"] }),
};

pub(super) const ENTRY_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::EntryStyle),
    section: "preview",
    toml_key: "entry-style",
    kind: SettingKind::EntryStyle,
    label: "Entry style",
    category: SettingsCategory::Preview,
    default_text: "tree",
    help: "Show a preview's entries as a tree with counts or as a flat list.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

pub(super) const FOLDER_SUMMARY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::FolderSummary),
    section: "preview",
    toml_key: "folder-summary",
    kind: SettingKind::Boolean,
    label: "Folder summary",
    category: SettingsCategory::Preview,
    default_text: "false",
    help: "Show the counts above a folder tree.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::EntryStyle), allowed: &["tree"] }),
};

pub(super) const TREE_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::TreeStyle),
    section: "preview",
    toml_key: "tree-style",
    kind: SettingKind::TreeStyle,
    label: "Tree style",
    category: SettingsCategory::Preview,
    default_text: "line",
    help: "Choose the branch connectors of a folder tree.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::EntryStyle), allowed: &["tree"] }),
};

pub(super) const TREE_CONNECTOR_COLOR_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::TreeConnectorColor),
    section: "preview",
    toml_key: "tree-connector-color",
    kind: SettingKind::Boolean,
    label: "Tree connector color",
    category: SettingsCategory::Preview,
    default_text: "false",
    help: "Color a folder tree's branch connectors like their entry. Off keeps them muted.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::EntryStyle), allowed: &["tree"] }),
};

pub(super) const FOLDER_ICONS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Preview(PreviewKey::FolderIcons),
    section: "preview",
    toml_key: "folder-icons",
    kind: SettingKind::Boolean,
    label: "Folder icons",
    category: SettingsCategory::Preview,
    default_text: "true",
    help: "Show an icon beside each folder preview entry.",
    tradeoff: None,
    presentation: super::SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Preview(PreviewKey::Enabled), allowed: &["true"] }),
};

/// Validate one `[preview]` value.
pub(super) fn validate(key: PreviewKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        PreviewKey::Width => super::validate_size(value, PREVIEW_WIDTH_RANGE, ValidationError::preview_width),
        PreviewKey::Enabled | PreviewKey::InfoDetails | PreviewKey::LineNumbers | PreviewKey::Divider => {
            preview_flag(value, false)
        }
        PreviewKey::FolderSummary | PreviewKey::TreeConnectorColor => preview_flag(value, false),
        PreviewKey::FolderIcons => preview_flag(value, true),
        PreviewKey::TreeStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::preview_tree_style());
            };
            TreeStyle::parse(text).map(SettingValue::TreeStyle).ok_or_else(ValidationError::preview_tree_style)
        }
        PreviewKey::Wrap => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_wrap());
            };
            WrapMode::parse(text).map(SettingValue::Wrap).ok_or_else(ValidationError::browser_wrap)
        }
        PreviewKey::Info => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::preview_info());
            };
            InfoMode::parse(text).map(SettingValue::InfoMode).ok_or_else(ValidationError::preview_info)
        }
        PreviewKey::EntryStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::preview_entry_style());
            };
            EntryStyle::parse(text).map(SettingValue::EntryStyle).ok_or_else(ValidationError::preview_entry_style)
        }
        PreviewKey::MarkdownStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::preview_markdown_style());
            };
            MarkdownStyle::parse(text)
                .map(SettingValue::MarkdownStyle)
                .ok_or_else(ValidationError::preview_markdown_style)
        }
    }
}

/// Validate one preview boolean against its documented fallback.
fn preview_flag(value: &Value, fallback: bool) -> Result<SettingValue, ValidationError> {
    let Some(enabled) = value.as_bool() else {
        return Err(ValidationError::preview_flag(if fallback { "true" } else { "false" }));
    };
    Ok(SettingValue::Boolean(enabled))
}

impl ValidationError {
    fn preview_width() -> Self {
        Self { expected: "an integer from 20 to 80", fallback: "40" }
    }

    fn preview_flag(fallback: &'static str) -> Self {
        Self { expected: "true or false", fallback }
    }

    fn preview_info() -> Self {
        Self { expected: "one of name, path, both, none", fallback: "'none'" }
    }

    fn preview_entry_style() -> Self {
        Self { expected: "one of tree, list", fallback: "'tree'" }
    }

    fn preview_markdown_style() -> Self {
        Self { expected: "one of rendered, source", fallback: "'rendered'" }
    }

    fn preview_tree_style() -> Self {
        Self { expected: "one of line, rounded, hybrid, ascii", fallback: "'line'" }
    }
}
