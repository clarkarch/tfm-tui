//! File-view setting specs.
//!
//! One table row per file-view setting: the TOML key, its kind, the GUI label,
//! and the default text the example file renders.

use super::{
    ConfigKey, FileViewKey, PerformanceKey, SettingGate, SettingKind, SettingSpec, SettingsCategory,
    SettingsPresentation,
};

pub(super) const FILE_VIEW_VIEW_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::View),
    section: "file-view",
    toml_key: "view",
    kind: SettingKind::BrowserView,
    label: "View",
    category: SettingsCategory::FileView,
    default_text: "grid",
    help: "Choose the startup file view.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_VIEW_SHOW_HIDDEN_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::ShowHidden),
    section: "file-view",
    toml_key: "show-hidden",
    kind: SettingKind::Boolean,
    label: "Show hidden",
    category: SettingsCategory::FileView,
    default_text: "false",
    help: "Show dotfiles in the file area.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_VIEW_SORT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::Sort),
    section: "file-view",
    toml_key: "sort",
    kind: SettingKind::SortMode,
    label: "Sort",
    category: SettingsCategory::FileView,
    default_text: "name",
    help: "Choose the file sort mode.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_VIEW_SORT_DIRECTION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::SortDirection),
    section: "file-view",
    toml_key: "sort-direction",
    kind: SettingKind::SortDirection,
    label: "Sort direction",
    category: SettingsCategory::FileView,
    default_text: "ascending",
    help: "Flip the sort order.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_VIEW_ZOOM_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::Zoom),
    section: "file-view",
    toml_key: "zoom",
    kind: SettingKind::Integer,
    label: "Zoom",
    category: SettingsCategory::FileView,
    default_text: "0",
    help: "Scale grid tiles from -2 to 4.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["grid"] }),
};

pub(super) const FILE_VIEW_WRAP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::Wrap),
    section: "file-view",
    toml_key: "wrap",
    kind: SettingKind::WrapMode,
    label: "Name wrap",
    category: SettingsCategory::FileView,
    default_text: "none",
    help: "Wrap file names by character or word, or keep one line.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_VIEW_TRUNCATE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::TruncatePosition),
    section: "file-view",
    toml_key: "truncate-position",
    kind: SettingKind::TruncatePosition,
    label: "Ellipsis position",
    category: SettingsCategory::FileView,
    default_text: "right",
    help: "Where the ellipsis sits when a name is cut: left, middle, or right.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::Wrap), allowed: &["none"] }),
};

pub(super) const FILE_VIEW_TILE_WIDTH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::TileWidth),
    section: "file-view",
    toml_key: "tile-width",
    kind: SettingKind::Integer,
    label: "Tile width",
    category: SettingsCategory::FileView,
    default_text: "20",
    help: "Grid tile width in cells, from 8 to 32. Zoom scales it.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["grid"] }),
};

pub(super) const FILE_VIEW_TILE_HEIGHT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::TileHeight),
    section: "file-view",
    toml_key: "tile-height",
    kind: SettingKind::Integer,
    label: "Tile height",
    category: SettingsCategory::FileView,
    default_text: "5",
    help: "Grid tile height in cells, from 3 to 16. Zoom scales it.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["grid"] }),
};

pub(super) const FILE_VIEW_GAP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::Gap),
    section: "file-view",
    toml_key: "tile-gap",
    kind: SettingKind::Integer,
    label: "Tile gap",
    category: SettingsCategory::FileView,
    default_text: "0",
    help: "Space between grid tiles in cells, from 0 to 4.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["grid"] }),
};

pub(super) const FILE_VIEW_ICON_SIZE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::IconSize),
    section: "file-view",
    toml_key: "icon-size",
    kind: SettingKind::Integer,
    label: "Icon size",
    category: SettingsCategory::FileView,
    default_text: "3",
    help: "Grid icon height in cells, from 1 to 8. The slot is twice as wide.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["grid"] }),
};

pub(super) const FILE_VIEW_THUMBNAIL_FIT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::ThumbnailFit),
    section: "file-view",
    toml_key: "thumbnail-fit",
    kind: SettingKind::ThumbnailFit,
    label: "Thumbnail fit",
    category: SettingsCategory::FileView,
    default_text: "fit",
    help: "Fit shows it all, crop fills the box, stretch distorts.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Performance(PerformanceKey::Thumbnails), allowed: &["true"] }),
};

pub(super) const FILE_VIEW_LIST_ROW_HEIGHT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::ListRowHeight),
    section: "file-view",
    toml_key: "list-row-height",
    kind: SettingKind::Integer,
    label: "List row height",
    category: SettingsCategory::FileView,
    default_text: "1",
    help: "List row height in cells, from 1 to 4.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["list"] }),
};

pub(super) const FILE_TYPE_TO_SEARCH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::TypeToSearch),
    section: "file-view",
    toml_key: "type-to-search",
    kind: SettingKind::Boolean,
    label: "Type to search",
    category: SettingsCategory::FileView,
    default_text: "true",
    help: "Start a search by typing a printable key in the file area.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_SEARCH_ARROW_NAVIGATION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::SearchArrowNavigation),
    section: "file-view",
    toml_key: "navigate-during-search",
    kind: SettingKind::Boolean,
    label: "Navigate during search",
    category: SettingsCategory::FileView,
    default_text: "true",
    help: "Arrow keys move the highlight while the search box is open, not the text cursor.",
    tradeoff: Some("Off keeps the arrows in the query."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::TypeToSearch), allowed: &["true"] }),
};

pub(super) const FILE_RECURSIVE_SEARCH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::RecursiveSearch),
    section: "file-view",
    toml_key: "recursive-search",
    kind: SettingKind::Boolean,
    label: "Recursive search",
    category: SettingsCategory::FileView,
    default_text: "false",
    help: "Search every folder inside this one, not just the open folder.",
    tradeoff: Some("A big folder tree takes longer."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_MATCH_HIGHLIGHT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::MatchHighlight),
    section: "file-view",
    toml_key: "match-highlight",
    kind: SettingKind::Boolean,
    label: "Match highlight",
    category: SettingsCategory::FileView,
    default_text: "true",
    help: "Tint the matched characters in search results.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_HIDDEN_FOLDER_MUTED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::HiddenMuted),
    section: "file-view",
    toml_key: "hidden-muted",
    kind: SettingKind::Boolean,
    label: "Muted hidden items",
    category: SettingsCategory::FileView,
    default_text: "true",
    help: "Dim dotfiles and their icons.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::FileView(FileViewKey::ShowHidden), allowed: &["true"] }),
};

pub(super) const FILE_FOLDER_ICONS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::FolderIcons),
    section: "file-view",
    toml_key: "folder-icons",
    kind: SettingKind::Boolean,
    label: "Folder icons",
    category: SettingsCategory::FileView,
    default_text: "true",
    help: "Show identity, lock, and link artwork on folder tiles.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_TAB_BAR_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::TabBar),
    section: "file-view",
    toml_key: "tab-bar",
    kind: SettingKind::Boolean,
    label: "Tab bar",
    category: SettingsCategory::FileView,
    default_text: "false",
    help: "Always show the tab strip, even with one tab.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FILE_DUAL_PANE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::DualPane),
    section: "file-view",
    toml_key: "dual-pane",
    kind: SettingKind::Boolean,
    label: "Dual pane",
    category: SettingsCategory::FileView,
    default_text: "false",
    help: "Show two file panes side by side.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};
