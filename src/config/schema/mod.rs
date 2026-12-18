//! The single schema for supported config settings.

use super::advanced::OverlayCorner;
use super::browser::BrowserView;
use super::notification::{
    BarStyle, DesktopNoticePolicy, NOTIFICATION_DURATION_RANGE, NotificationVerbosity, ToastPosition,
};
use super::status_bar::{Alignment, BarPosition, CountStyle, SizeFormat, StatusClick, StatusSurface};
use super::ui::{TransparentBg, UiStyle};
use crate::browser::geometry::{
    ICON_SIZE_RANGE, LIST_ROW_HEIGHT_RANGE, TILE_GAP_RANGE, TILE_HEIGHT_RANGE, TILE_WIDTH_RANGE, TruncatePosition,
    WrapMode,
};
use crate::browser::{SortDirection, SortMode};
use crate::config::{
    DOUBLE_CLICK_MS_RANGE, FolderStyle, InfoMode, SIDEBAR_WIDTH_RANGE, STATUS_PADDING_RANGE, TRANSIENT_MS_RANGE,
    TreeStyle, WHEEL_STEP_RANGE,
};
use crate::icons::{IconMode, IconStyle, IconTransparency};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::theme::{Color, ThemeMode, ThemeName, ThemeOverrides};
use toml::Value;

mod performance;
mod preview;

pub use performance::PerformanceKey;
use performance::{
    ARCHIVE_INDEX_CACHE_SPEC, ICON_CACHE_SPEC, STREAMED_LOADING_SPEC, THUMBNAIL_CACHE_SPEC, THUMBNAIL_FILE_CAP_SPEC,
    THUMBNAILS_SPEC, WINDOWED_RENDERING_SPEC, validate_performance,
};
pub use preview::PreviewKey;

/// One supported config setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKey {
    /// The selected built-in theme name.
    ThemeName,
    /// The requested theme mode.
    ThemeMode,
    /// The selected interface style.
    UiStyle,
    /// The selected workspace background treatment.
    TransparentBg,
    /// The selected icon artwork variant.
    IconStyle,
    /// The selected icon transparency behavior.
    IconTransparency,
    /// The selected thumbnail fit.
    ThumbnailFit,
    /// The selected icon presentation mode.
    IconMode,
    /// One flat theme color override.
    ThemeOverride(&'static str),
    /// One places sidebar setting from `[sidebar]`.
    Sidebar(SidebarKey),
    /// One file-view preference from `[file-view]`.
    FileView(FileViewKey),
    /// One interaction threshold from `[behavior]`.
    Behavior(BehaviorKey),
    /// One embedded-terminal setting from `[terminal]`.
    Terminal(TerminalKey),
    /// One preview pane setting from `[preview]`.
    Preview(PreviewKey),
    /// One status bar setting from `[status-bar]`.
    StatusBar(StatusBarKey),
    /// One diagnostics setting from `[advanced]`.
    Advanced(AdvancedKey),
    /// One performance setting from `[performance]`.
    Performance(PerformanceKey),
    /// One notification setting from `[notifications]`.
    Notification(NotificationKey),
    /// One right-click menu behavior from `[context-menu]`.
    ContextMenu(ContextMenuKey),
    /// The selected keymap preset.
    KeymapPreset,
    /// One action binding from `[keys]`.
    Binding(Action),
}

/// One file-view preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileViewKey {
    /// The startup view.
    View,
    /// Whether dotfiles are visible.
    ShowHidden,
    /// The sort mode.
    Sort,
    /// The sort direction.
    SortDirection,
    /// The grid zoom level.
    Zoom,
    /// The label wrap mode.
    Wrap,
    /// The grid tile width in cells.
    TileWidth,
    /// The gap between grid tiles.
    Gap,
    /// The grid tile height in cells.
    TileHeight,
    /// The grid icon slot height in cells.
    IconSize,
    /// The list row height in cells.
    ListRowHeight,
    /// The ellipsis position for truncated names.
    TruncatePosition,
    /// Whether a bare printable key starts a search.
    TypeToSearch,
    /// Whether arrows steer the file cursor while the search box owns input.
    SearchArrowNavigation,
    /// Whether a search walks the subtree.
    RecursiveSearch,
    /// Whether matched characters are highlighted.
    MatchHighlight,
    /// Whether dot-prefixed folders use the muted text color.
    HiddenMuted,
    /// Whether folder identity, lock, and link artwork is shown.
    FolderIcons,
}

/// One places sidebar setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarKey {
    /// The sidebar width in cells.
    Width,
    /// What sits above the places sidebar.
    Title,
    /// Whether groups are named instead of divided.
    SectionTitles,
    /// Whether the XDG user folder identity icons are shown.
    FolderIcons,
    /// Where named section titles sit.
    TitlePosition,
    /// Whether the Recent place is shown.
    ShowRecent,
    /// Whether the Starred place is shown.
    ShowStarred,
    /// Whether the Trash place is shown.
    ShowTrash,
    /// Whether XDG user folders are shown.
    ShowUserDirs,
    /// Whether GTK bookmarks are shown.
    ShowBookmarks,
    /// Whether devices are shown.
    ShowDevices,
}

/// One embedded-terminal setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalKey {
    /// The drawer height in rows.
    Height,
    /// Whether the drawer sits inside the file view instead of the workspace.
    InsideFileView,
    /// The scrollback size in MiB.
    ScrollbackMb,
    /// Whether a theme publish also writes the shell palette.
    ThemeSync,
    /// Whether the final screen stays after the shell exits.
    KeepOpenOnExit,
    /// Whether a drawer drop pastes quoted paths.
    PasteOnDrop,
    /// Whether the shell starts in the home directory.
    OpenAtHome,
    /// The shell program override, empty for `$SHELL`.
    Shell,
}

/// One cross-surface interaction threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BehaviorKey {
    /// The double-click window in milliseconds.
    DoubleClickMs,
    /// The movement in cells before a press becomes a drag.
    DragThresholdCells,
    /// The delay before the loading placeholder paints.
    LoadingDelayMs,
    /// The wheel step per notch.
    WheelStep,
    /// Whether wheel and focus scrolls glide.
    SmoothScrolling,
    /// The drain budget for one scroll burst in milliseconds.
    SmoothScrollMs,
}

/// One status bar setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarKey {
    /// Whether the bar is visible.
    Enabled,
    /// Where the line sits across the bar.
    Align,
    /// The horizontal padding in cells.
    Padding,
    /// The resting fill.
    Surface,
    /// How the selected count is printed.
    Count,
    /// Whether the selected size is printed.
    ShowSize,
    /// How the selected size is printed.
    SizeFormat,
    /// Whether hidden entries are counted.
    ShowHidden,
    /// Whether a folder and file breakdown is printed.
    ShowBreakdown,
    /// Whether the sort mode is printed.
    ShowSort,
    /// Whether the file view is printed.
    ShowView,
    /// What a bar click does.
    Click,
    /// The edge the bar sits on.
    Position,
    /// Whether transient messages are enabled.
    Transient,
    /// The transient timeout in milliseconds.
    TransientMs,
    /// Whether navigation opens a transient message.
    TransientNavigation,
}

/// One diagnostics setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvancedKey {
    /// Whether the native debug overlay is shown.
    DebugOverlay,
    /// Where the debug overlay panel sits.
    DebugOverlayCorner,
}

/// One notification setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKey {
    /// How long a toast stays on screen in milliseconds.
    DurationMs,
    /// Which plain-toast levels are shown.
    Verbosity,
    /// When a desktop notice is sent.
    Desktop,
    /// The corner the toast stack is anchored to.
    Position,
    /// The progress bar glyph pair.
    BarStyle,
    /// Whether the level icon column is shown.
    ShowIcons,
    /// Whether toast slide and fade motion runs.
    Animation,
}

/// One right-click menu behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuKey {
    /// Whether right-click menus open.
    Enabled,
    /// Whether rows show icons.
    ShowIcons,
    /// Whether shortcut hints show.
    ShowShortcuts,
    /// Whether labels carry the item count.
    LabelCounts,
    /// Whether the target header shows.
    ShowHeader,
    /// Whether the customize row shows.
    ShowCustomizeRow,
    /// Whether type-ahead filters.
    TypeAhead,
    /// Whether reordering animates.
    AnimateReorder,
    /// The reorder duration in milliseconds.
    ReorderMs,
}

/// A category shown in the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    /// Palette and appearance choices.
    Appearance,
    /// Sizes and spacing of the file views.
    FileView,
    /// The places sidebar.
    Sidebar,
    /// The preview pane.
    Preview,
    /// The embedded terminal drawer.
    Terminal,
    /// Status bar content and layout.
    StatusBar,
    /// Interaction thresholds and behavior.
    Behavior,
    /// Toast and desktop-notice presentation.
    Notifications,
    /// Keybindings and presets.
    Keys,
    /// The right-click menu layout and commands.
    ContextMenu,
    /// Caches and work skipping.
    Performance,
    /// App-level maintenance and diagnostics actions.
    Advanced,
}

impl SettingsCategory {
    /// The category label shown in the Settings panel.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::FileView => "File view",
            Self::Sidebar => "Sidebar",
            Self::Preview => "Preview",
            Self::Terminal => "Terminal",
            Self::StatusBar => "Status bar",
            Self::Behavior => "Behavior",
            Self::Notifications => "Notifications",
            Self::Keys => "Keys",
            Self::ContextMenu => "Right-click",
            Self::Performance => "Optimization",
            Self::Advanced => "Advanced",
        }
    }

    /// The stable semantic role used for this category's runtime icon.
    #[must_use]
    pub const fn icon_role(self) -> &'static str {
        match self {
            Self::Appearance => crate::icons::catalog::CATEGORY_APPEARANCE_ROLE,
            Self::FileView => crate::icons::catalog::CATEGORY_FILE_VIEW_ROLE,
            Self::Sidebar => crate::icons::catalog::CATEGORY_SIDEBAR_ROLE,
            Self::Preview => crate::icons::catalog::CATEGORY_PREVIEW_ROLE,
            Self::Terminal => crate::icons::catalog::TERMINAL_ROLE,
            Self::StatusBar => crate::icons::catalog::CATEGORY_STATUS_BAR_ROLE,
            Self::Behavior => crate::icons::catalog::CATEGORY_BEHAVIOR_ROLE,
            Self::Notifications => crate::icons::catalog::CATEGORY_NOTIFICATIONS_ROLE,
            Self::Keys => crate::icons::catalog::CATEGORY_KEYS_ROLE,
            Self::ContextMenu => crate::icons::catalog::CATEGORY_CONTEXT_MENU_ROLE,
            Self::Performance => crate::icons::catalog::CATEGORY_OPTIMIZATION_ROLE,
            Self::Advanced => crate::icons::catalog::CATEGORY_ADVANCED_ROLE,
        }
    }
}

/// The kind of value a setting accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A theme name.
    ThemeName,
    /// A theme mode.
    ThemeMode,
    /// An interface style.
    UiStyle,
    /// A workspace background treatment.
    TransparentBg,
    /// An icon artwork variant.
    IconStyle,
    /// An icon transparency behavior.
    IconTransparency,
    /// An icon presentation mode.
    IconMode,
    /// A thumbnail fit.
    ThumbnailFit,
    /// A thumbnail cache mode.
    CacheMode,
    /// A boolean setting.
    Boolean,
    /// An opaque color.
    Color,
    /// A signed integer setting.
    Integer,
    /// A browser view.
    BrowserView,
    /// A sort mode.
    SortMode,
    /// A sort direction.
    SortDirection,
    /// A label wrap mode.
    WrapMode,
    /// An ellipsis position.
    TruncatePosition,
    /// A sidebar section title position.
    TitlePosition,
    /// A sidebar title mode.
    SidebarTitle,
    /// A status bar alignment.
    Alignment,
    /// A status bar resting surface.
    StatusSurface,
    /// A selected-size format.
    SizeFormat,
    /// A status bar click action.
    StatusClick,
    /// A status bar count style.
    CountStyle,
    /// A status bar position.
    BarPosition,
    /// A desktop-notice policy.
    DesktopNoticePolicy,
    /// Which plain-toast levels are shown.
    NotificationVerbosity,
    /// The corner the toast stack is anchored to.
    ToastPosition,
    /// The progress bar glyph pair.
    BarStyle,
    /// A debug overlay corner.
    OverlayCorner,
    /// What the preview header shows.
    InfoMode,
    /// How a folder preview shows its entries.
    FolderStyle,
    /// The branch connector style of a folder tree.
    TreeStyle,
    /// A named keymap preset.
    KeymapPreset,
    /// A list of shortcut strings.
    ShortcutList,
    /// Free text.
    Text,
}

/// How the Settings GUI should present a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPresentation {
    /// A purpose-built interface choice.
    Choice,
    /// A supported config value that stays hidden from the GUI.
    Hidden,
}

/// Metadata for one schema row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingSpec {
    /// The setting identity.
    pub key: ConfigKey,
    /// The TOML section.
    pub section: &'static str,
    /// The TOML key.
    pub toml_key: &'static str,
    /// The accepted value kind.
    pub kind: SettingKind,
    /// The human-readable row label.
    pub label: &'static str,
    /// The category that owns the row.
    pub category: SettingsCategory,
    /// The default shown to users.
    pub default_text: &'static str,
    /// Short help text.
    pub help: &'static str,
    /// The user-visible tradeoff, when the setting has one.
    pub tradeoff: Option<&'static str>,
    /// The GUI presentation.
    pub presentation: SettingsPresentation,
    /// The dependent gate: the row shows only when this key holds this value.
    pub gate: Option<SettingGate>,
}

/// A schema-declared visibility gate for a dependent setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingGate {
    /// The setting the row depends on.
    pub key: ConfigKey,
    /// The config names of the accepted values.
    pub allowed: &'static [&'static str],
}

const THEME_NAME_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeName,
    section: "appearance",
    toml_key: "name",
    kind: SettingKind::ThemeName,
    label: "Theme",
    category: SettingsCategory::Appearance,
    default_text: "tokyonight",
    help: "Pick a theme, or System to match your terminal.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const THEME_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeMode,
    section: "appearance",
    toml_key: "mode",
    kind: SettingKind::ThemeMode,
    label: "Theme mode",
    category: SettingsCategory::Appearance,
    default_text: "dark",
    help: "Choose dark or light, or let the terminal decide.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const UI_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::UiStyle,
    section: "appearance",
    toml_key: "ui-style",
    kind: SettingKind::UiStyle,
    label: "UI style",
    category: SettingsCategory::Appearance,
    default_text: "solid",
    help: "Choose solid or outlined surfaces.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TRANSPARENT_BG_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::TransparentBg,
    section: "appearance",
    toml_key: "transparent-bg",
    kind: SettingKind::TransparentBg,
    label: "Transparent background",
    category: SettingsCategory::Appearance,
    default_text: "off",
    help: "Show your terminal background behind the app; off keeps the set color.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const ICON_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconStyle,
    section: "appearance",
    toml_key: "icon-style",
    kind: SettingKind::IconStyle,
    label: "Icon style",
    category: SettingsCategory::Appearance,
    default_text: "filled",
    help: "Choose filled or outline icon artwork.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const ICON_TRANSPARENCY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconTransparency,
    section: "appearance",
    toml_key: "icon-transparency",
    kind: SettingKind::IconTransparency,
    label: "Icon transparency",
    category: SettingsCategory::Appearance,
    default_text: "flatten",
    help: "Choose how transparent icons look.",
    tradeoff: Some("Flat icons look the same in every terminal."),
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

#[rustfmt::skip]
const ICON_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconMode, section: "appearance", toml_key: "icon-mode", kind: SettingKind::IconMode,
    label: "Icon mode", category: SettingsCategory::Appearance, default_text: "raster",
    help: "Choose pictures, half blocks, or text symbols.",
    tradeoff: Some("Symbols need a font that has them."),
    presentation: SettingsPresentation::Choice, gate: None,
};

const THUMBNAIL_FIT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThumbnailFit,
    section: "appearance",
    toml_key: "thumbnail-fit",
    kind: SettingKind::ThumbnailFit,
    label: "Thumbnail fit",
    category: SettingsCategory::Appearance,
    default_text: "fit",
    help: "Fit shows it all, crop fills the box, stretch distorts.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const FILE_VIEW_VIEW_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::View),
    section: "file-view",
    toml_key: "view",
    kind: SettingKind::BrowserView,
    label: "View",
    category: SettingsCategory::FileView,
    default_text: "grid",
    help: "Choose the startup file view.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

const FILE_VIEW_SHOW_HIDDEN_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::ShowHidden),
    section: "file-view",
    toml_key: "show-hidden",
    kind: SettingKind::Boolean,
    label: "Show hidden",
    category: SettingsCategory::FileView,
    default_text: "false",
    help: "Show dotfiles in the file area.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

const FILE_VIEW_SORT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::Sort),
    section: "file-view",
    toml_key: "sort",
    kind: SettingKind::SortMode,
    label: "Sort",
    category: SettingsCategory::FileView,
    default_text: "name",
    help: "Choose the file sort mode.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

const FILE_VIEW_SORT_DIRECTION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::SortDirection),
    section: "file-view",
    toml_key: "sort-direction",
    kind: SettingKind::SortDirection,
    label: "Sort direction",
    category: SettingsCategory::FileView,
    default_text: "ascending",
    help: "Flip the sort order.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

const FILE_VIEW_ZOOM_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::FileView(FileViewKey::Zoom),
    section: "file-view",
    toml_key: "zoom",
    kind: SettingKind::Integer,
    label: "Zoom",
    category: SettingsCategory::FileView,
    default_text: "0",
    help: "Scale grid tiles from -2 to 4.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

const FILE_VIEW_WRAP_SPEC: SettingSpec = SettingSpec {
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

const FILE_VIEW_TRUNCATE_SPEC: SettingSpec = SettingSpec {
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

const FILE_VIEW_TILE_WIDTH_SPEC: SettingSpec = SettingSpec {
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

const FILE_VIEW_TILE_HEIGHT_SPEC: SettingSpec = SettingSpec {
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

const FILE_VIEW_GAP_SPEC: SettingSpec = SettingSpec {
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

const FILE_VIEW_ICON_SIZE_SPEC: SettingSpec = SettingSpec {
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

const FILE_VIEW_LIST_ROW_HEIGHT_SPEC: SettingSpec = SettingSpec {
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

const FILE_TYPE_TO_SEARCH_SPEC: SettingSpec = SettingSpec {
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

const FILE_SEARCH_ARROW_NAVIGATION_SPEC: SettingSpec = SettingSpec {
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

const FILE_RECURSIVE_SEARCH_SPEC: SettingSpec = SettingSpec {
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

const FILE_MATCH_HIGHLIGHT_SPEC: SettingSpec = SettingSpec {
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

const FILE_HIDDEN_FOLDER_MUTED_SPEC: SettingSpec = SettingSpec {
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
    gate: None,
};

const FILE_FOLDER_ICONS_SPEC: SettingSpec = SettingSpec {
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

const SIDEBAR_WIDTH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::Width),
    section: "sidebar",
    toml_key: "sidebar-width",
    kind: SettingKind::Integer,
    label: "Sidebar width",
    category: SettingsCategory::Sidebar,
    default_text: "24",
    help: "Places sidebar width in cells, from 12 to 48.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_SECTION_TITLES_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::SectionTitles),
    section: "sidebar",
    toml_key: "section-titles",
    kind: SettingKind::Boolean,
    label: "Section titles",
    category: SettingsCategory::Sidebar,
    default_text: "false",
    help: "Name each sidebar group instead of using dividers.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_TITLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::Title),
    section: "sidebar",
    toml_key: "title",
    kind: SettingKind::SidebarTitle,
    label: "Title",
    category: SettingsCategory::Sidebar,
    default_text: "tfm",
    help: "Show the tfm wordmark, the Files wordmark, or nothing above the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_FOLDER_ICONS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::FolderIcons),
    section: "sidebar",
    toml_key: "folder-icons",
    kind: SettingKind::Boolean,
    label: "Folder icons",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the icon for each user folder.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_TITLE_POSITION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::TitlePosition),
    section: "sidebar",
    toml_key: "section-title-position",
    kind: SettingKind::TitlePosition,
    label: "Title position",
    category: SettingsCategory::Sidebar,
    default_text: "left",
    help: "Place section titles left, middle, or right.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::SectionTitles), allowed: &["true"] }),
};

const SIDEBAR_SHOW_RECENT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowRecent),
    section: "sidebar",
    toml_key: "show-recent",
    kind: SettingKind::Boolean,
    label: "Recent",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the Recent place in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_SHOW_STARRED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowStarred),
    section: "sidebar",
    toml_key: "show-starred",
    kind: SettingKind::Boolean,
    label: "Starred",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the Starred place in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_SHOW_TRASH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowTrash),
    section: "sidebar",
    toml_key: "show-trash",
    kind: SettingKind::Boolean,
    label: "Trash",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show Trash in the sidebar when it exists.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_SHOW_USER_DIRS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowUserDirs),
    section: "sidebar",
    toml_key: "show-user-dirs",
    kind: SettingKind::Boolean,
    label: "User folders",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show folders like Documents and Downloads.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_SHOW_BOOKMARKS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowBookmarks),
    section: "sidebar",
    toml_key: "show-bookmarks",
    kind: SettingKind::Boolean,
    label: "Bookmarks",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show your saved bookmarks.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SIDEBAR_SHOW_DEVICES_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowDevices),
    section: "sidebar",
    toml_key: "show-devices",
    kind: SettingKind::Boolean,
    label: "Devices",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show drives in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_HEIGHT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::Height),
    section: "terminal",
    toml_key: "height",
    kind: SettingKind::Integer,
    label: "Height",
    category: SettingsCategory::Terminal,
    default_text: "12",
    help: "Drawer height in rows, from 4 to 30.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_INSIDE_FILE_VIEW_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::InsideFileView),
    section: "terminal",
    toml_key: "inside-file-view",
    kind: SettingKind::Boolean,
    label: "Inside file view",
    category: SettingsCategory::Terminal,
    default_text: "true",
    help: "Place the drawer inside the file area instead of below the workspace.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_SCROLLBACK_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::ScrollbackMb),
    section: "terminal",
    toml_key: "scrollback-mb",
    kind: SettingKind::Integer,
    label: "Scrollback",
    category: SettingsCategory::Terminal,
    default_text: "10",
    help: "Scrollback size in MiB, from 1 to 64.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_THEME_SYNC_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::ThemeSync),
    section: "terminal",
    toml_key: "theme-sync",
    kind: SettingKind::Boolean,
    label: "Theme sync",
    category: SettingsCategory::Terminal,
    default_text: "true",
    help: "Recolor the shell when the theme changes.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_KEEP_ON_EXIT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::KeepOpenOnExit),
    section: "terminal",
    toml_key: "keep-open-on-exit",
    kind: SettingKind::Boolean,
    label: "Keep on exit",
    category: SettingsCategory::Terminal,
    default_text: "false",
    help: "Keep the final screen after the shell exits.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_PASTE_ON_DROP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::PasteOnDrop),
    section: "terminal",
    toml_key: "paste-on-drop",
    kind: SettingKind::Boolean,
    label: "Paste on drop",
    category: SettingsCategory::Terminal,
    default_text: "true",
    help: "Paste dropped paths into the shell.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_OPEN_AT_HOME_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::OpenAtHome),
    section: "terminal",
    toml_key: "open-at-home",
    kind: SettingKind::Boolean,
    label: "Open at home",
    category: SettingsCategory::Terminal,
    default_text: "false",
    help: "Start the shell in your home folder.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_SHELL_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::Shell),
    section: "terminal",
    toml_key: "shell",
    kind: SettingKind::Text,
    label: "Shell",
    category: SettingsCategory::Terminal,
    default_text: "",
    help: "The shell to run. Empty uses your login shell.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
    gate: None,
};

const STATUS_BAR_ENABLED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Enabled),
    section: "status-bar",
    toml_key: "enabled",
    kind: SettingKind::Boolean,
    label: "Status bar",
    category: SettingsCategory::StatusBar,
    default_text: "true",
    help: "Show the selection bar in the file area.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_ALIGN_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Align),
    section: "status-bar",
    toml_key: "align",
    kind: SettingKind::Alignment,
    label: "Alignment",
    category: SettingsCategory::StatusBar,
    default_text: "right",
    help: "Place the bar text left, center, or right.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_PADDING_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Padding),
    section: "status-bar",
    toml_key: "padding",
    kind: SettingKind::Integer,
    label: "Padding",
    category: SettingsCategory::StatusBar,
    default_text: "1",
    help: "Horizontal padding in cells, from 0 to 4.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_SURFACE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Surface),
    section: "status-bar",
    toml_key: "surface",
    kind: SettingKind::StatusSurface,
    label: "Surface",
    category: SettingsCategory::StatusBar,
    default_text: "transparent",
    help: "Follow the file surface, use the raised surface, or stay transparent.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_COUNT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Count),
    section: "status-bar",
    toml_key: "count",
    kind: SettingKind::CountStyle,
    label: "Count",
    category: SettingsCategory::StatusBar,
    default_text: "selected",
    help: "Show no count, the selected count, or the selected count with the visible total.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_SHOW_SIZE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::ShowSize),
    section: "status-bar",
    toml_key: "show-size",
    kind: SettingKind::Boolean,
    label: "Show size",
    category: SettingsCategory::StatusBar,
    default_text: "true",
    help: "Show the total size of the selection.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_SIZE_FORMAT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::SizeFormat),
    section: "status-bar",
    toml_key: "size-format",
    kind: SettingKind::SizeFormat,
    label: "Size format",
    category: SettingsCategory::StatusBar,
    default_text: "human",
    help: "Show short units or the exact byte count.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::ShowSize), allowed: &["true"] }),
};

const STATUS_BAR_SHOW_HIDDEN_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::ShowHidden),
    section: "status-bar",
    toml_key: "show-hidden",
    kind: SettingKind::Boolean,
    label: "Show hidden count",
    category: SettingsCategory::StatusBar,
    default_text: "false",
    help: "Count hidden items in the open folder.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_SHOW_BREAKDOWN_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::ShowBreakdown),
    section: "status-bar",
    toml_key: "show-breakdown",
    kind: SettingKind::Boolean,
    label: "Show breakdown",
    category: SettingsCategory::StatusBar,
    default_text: "false",
    help: "Split the count into folders and files.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Count), allowed: CountStyle::SHOWN }),
};

const STATUS_BAR_SHOW_SORT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::ShowSort),
    section: "status-bar",
    toml_key: "show-sort",
    kind: SettingKind::Boolean,
    label: "Show sort",
    category: SettingsCategory::StatusBar,
    default_text: "false",
    help: "Show the live sort mode and direction.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_SHOW_VIEW_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::ShowView),
    section: "status-bar",
    toml_key: "show-view",
    kind: SettingKind::Boolean,
    label: "Show view",
    category: SettingsCategory::StatusBar,
    default_text: "false",
    help: "Show the live grid or list view.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_CLICK_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Click),
    section: "status-bar",
    toml_key: "click-action",
    kind: SettingKind::StatusClick,
    label: "Click action",
    category: SettingsCategory::StatusBar,
    default_text: "none",
    help: "Run nothing, invert the selection, or clear it when the bar is clicked.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_POSITION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Position),
    section: "status-bar",
    toml_key: "position",
    kind: SettingKind::BarPosition,
    label: "Position",
    category: SettingsCategory::StatusBar,
    default_text: "bottom",
    help: "Place the bar at the bottom or above the path bar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_TRANSIENT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::Transient),
    section: "status-bar",
    toml_key: "transient",
    kind: SettingKind::Boolean,
    label: "Transient messages",
    category: SettingsCategory::StatusBar,
    default_text: "true",
    help: "Briefly replace the summary with a navigation message.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const STATUS_BAR_TRANSIENT_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::TransientMs),
    section: "status-bar",
    toml_key: "transient-ms",
    kind: SettingKind::Integer,
    label: "Transient duration",
    category: SettingsCategory::StatusBar,
    default_text: "2500",
    help: "Milliseconds a transient message stays, from 500 to 10000.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Transient), allowed: &["true"] }),
};

const STATUS_BAR_TRANSIENT_NAVIGATION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::StatusBar(StatusBarKey::TransientNavigation),
    section: "status-bar",
    toml_key: "transient-navigation",
    kind: SettingKind::Boolean,
    label: "Navigation messages",
    category: SettingsCategory::StatusBar,
    default_text: "true",
    help: "Name the target folder after navigation.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Transient), allowed: &["true"] }),
};

const DOUBLE_CLICK_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::DoubleClickMs),
    section: "behavior",
    toml_key: "double-click-ms",
    kind: SettingKind::Integer,
    label: "Double-click window",
    category: SettingsCategory::Behavior,
    default_text: "300",
    help: "Milliseconds between two clicks that open an item, from 100 to 2000.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const DRAG_THRESHOLD_CELLS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::DragThresholdCells),
    section: "behavior",
    toml_key: "drag-threshold-cells",
    kind: SettingKind::Integer,
    label: "Drag threshold",
    category: SettingsCategory::Behavior,
    default_text: "1",
    help: "Cells of movement before a press becomes a drag, from 1 to 5.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const LOADING_DELAY_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::LoadingDelayMs),
    section: "behavior",
    toml_key: "loading-delay-ms",
    kind: SettingKind::Integer,
    label: "Loading delay",
    category: SettingsCategory::Behavior,
    default_text: "150",
    help: "Delay before the loading screen appears, from 0 to 5000; 0 shows it at once and a large value keeps the old listing.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const WHEEL_STEP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::WheelStep),
    section: "behavior",
    toml_key: "wheel-step",
    kind: SettingKind::Integer,
    label: "Wheel step",
    category: SettingsCategory::Behavior,
    default_text: "1",
    help: "Wheel notch step, from 1 to 20: rows in list view, cells in grid view.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SMOOTH_SCROLLING_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::SmoothScrolling),
    section: "behavior",
    toml_key: "smooth-scrolling",
    kind: SettingKind::Boolean,
    label: "Smooth scrolling",
    category: SettingsCategory::Behavior,
    default_text: "false",
    help: "Glide wheel notches and focus reveals instead of jumping.",
    tradeoff: Some("Needs a wheel step of two or more to read as motion; a one-cell notch still jumps."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SMOOTH_SCROLL_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Behavior(BehaviorKey::SmoothScrollMs),
    section: "behavior",
    toml_key: "smooth-scroll-ms",
    kind: SettingKind::Integer,
    label: "Smooth scroll duration",
    category: SettingsCategory::Behavior,
    default_text: "160",
    help: "How long a scroll takes to settle, from 0 to 800; 0 is instant.",
    tradeoff: Some("A longer time spreads the scroll and feels softer."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Behavior(BehaviorKey::SmoothScrolling), allowed: &["true"] }),
};

const NOTIFICATION_DURATION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::DurationMs),
    section: "notifications",
    toml_key: "duration-ms",
    kind: SettingKind::Integer,
    label: "Toast duration",
    category: SettingsCategory::Notifications,
    default_text: "3000",
    help: "Milliseconds a toast stays, from 1000 to 10000.",
    tradeoff: Some("A held toast resumes with the time it had left."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const NOTIFICATION_VERBOSITY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::Verbosity),
    section: "notifications",
    toml_key: "verbosity",
    kind: SettingKind::NotificationVerbosity,
    label: "Verbosity",
    category: SettingsCategory::Notifications,
    default_text: "all",
    help: "Show every toast, results only, or errors only. Errors always show.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const NOTIFICATION_DESKTOP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::Desktop),
    section: "notifications",
    toml_key: "desktop",
    kind: SettingKind::DesktopNoticePolicy,
    label: "Desktop notices",
    category: SettingsCategory::Notifications,
    default_text: "auto",
    help: "Send a desktop notice when the terminal is unfocused: auto, always, or off.",
    tradeoff: Some("Toasts always show; only the desktop notice follows this setting."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const NOTIFICATION_POSITION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::Position),
    section: "notifications",
    toml_key: "position",
    kind: SettingKind::ToastPosition,
    label: "Toast position",
    category: SettingsCategory::Notifications,
    default_text: "top-right",
    help: "Anchor the toast stack in a corner: top or bottom, left or right.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const NOTIFICATION_BAR_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::BarStyle),
    section: "notifications",
    toml_key: "bar-style",
    kind: SettingKind::BarStyle,
    label: "Progress bar",
    category: SettingsCategory::Notifications,
    default_text: "blocks",
    help: "Pick the progress bar glyphs; the percent shows whenever the total is known.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const NOTIFICATION_SHOW_ICONS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::ShowIcons),
    section: "notifications",
    toml_key: "show-icons",
    kind: SettingKind::Boolean,
    label: "Show icons",
    category: SettingsCategory::Notifications,
    default_text: "false",
    help: "Show a level icon on each toast; off colors the sentence by level.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const NOTIFICATION_ANIMATION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Notification(NotificationKey::Animation),
    section: "notifications",
    toml_key: "animation",
    kind: SettingKind::Boolean,
    label: "Toast animation",
    category: SettingsCategory::Notifications,
    default_text: "true",
    help: "Slide and fade toasts, and reflow the stack with motion.",
    tradeoff: Some("Off applies every final position in one frame."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const KEYMAP_PRESET_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::KeymapPreset,
    section: "keys",
    toml_key: "preset",
    kind: SettingKind::KeymapPreset,
    label: "Keymap preset",
    category: SettingsCategory::Keys,
    default_text: "tfm",
    help: "Choose the TfM or Yazi shortcuts.",
    tradeoff: Some("Switching presets replaces every shortcut you did not set yourself."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const DEBUG_OVERLAY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Advanced(AdvancedKey::DebugOverlay),
    section: "advanced",
    toml_key: "debug-overlay",
    kind: SettingKind::Boolean,
    label: "Debug overlay",
    category: SettingsCategory::Advanced,
    default_text: "false",
    help: "Show frame statistics. Redraws once a second while idle.",
    tradeoff: Some("The panel covers 40x11 cells and needs at least a 42x13 terminal."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const DEBUG_OVERLAY_CORNER_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Advanced(AdvancedKey::DebugOverlayCorner),
    section: "advanced",
    toml_key: "debug-overlay-corner",
    kind: SettingKind::OverlayCorner,
    label: "Corner",
    category: SettingsCategory::Advanced,
    default_text: "top-right",
    help: "Choose where the panel sits.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Advanced(AdvancedKey::DebugOverlay), allowed: &["true"] }),
};

const CONTEXT_ENABLED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::Enabled),
    section: "context-menu",
    toml_key: "enabled",
    kind: SettingKind::Boolean,
    label: "Right-click menus",
    category: SettingsCategory::ContextMenu,
    default_text: "true",
    help: "Open the menu on right click.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_SHOW_ICONS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::ShowIcons),
    section: "context-menu",
    toml_key: "show-icons",
    kind: SettingKind::Boolean,
    label: "Show icons",
    category: SettingsCategory::ContextMenu,
    default_text: "true",
    help: "Show an icon on every command row.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_SHOW_SHORTCUTS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::ShowShortcuts),
    section: "context-menu",
    toml_key: "show-shortcuts",
    kind: SettingKind::Boolean,
    label: "Show shortcut hints",
    category: SettingsCategory::ContextMenu,
    default_text: "false",
    help: "Show each command's shortcut on the right.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_LABEL_COUNTS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::LabelCounts),
    section: "context-menu",
    toml_key: "label-counts",
    kind: SettingKind::Boolean,
    label: "Count items in labels",
    category: SettingsCategory::ContextMenu,
    default_text: "true",
    help: "Add the item amount to Copy, Trash, Paste, and other labels.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_SHOW_HEADER_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::ShowHeader),
    section: "context-menu",
    toml_key: "show-header",
    kind: SettingKind::Boolean,
    label: "Show target header",
    category: SettingsCategory::ContextMenu,
    default_text: "false",
    help: "Name the clicked target above the rows.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_SHOW_CUSTOMIZE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::ShowCustomizeRow),
    section: "context-menu",
    toml_key: "show-customize-row",
    kind: SettingKind::Boolean,
    label: "Show Customize row",
    category: SettingsCategory::ContextMenu,
    default_text: "false",
    help: "Put the editor shortcut at the bottom of every menu.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_TYPE_AHEAD_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::TypeAhead),
    section: "context-menu",
    toml_key: "type-ahead",
    kind: SettingKind::Boolean,
    label: "Type-ahead",
    category: SettingsCategory::ContextMenu,
    default_text: "true",
    help: "Filter rows by typed label text.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_ANIMATE_REORDER_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::AnimateReorder),
    section: "context-menu",
    toml_key: "animate-reorder",
    kind: SettingKind::Boolean,
    label: "Animate reordering",
    category: SettingsCategory::ContextMenu,
    default_text: "true",
    help: "Slide rows when the layout editor reorders them.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const CONTEXT_REORDER_MS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ContextMenu(ContextMenuKey::ReorderMs),
    section: "context-menu",
    toml_key: "reorder-ms",
    kind: SettingKind::Integer,
    label: "Reorder length",
    category: SettingsCategory::ContextMenu,
    default_text: "120",
    help: "Reorder animation in milliseconds, from 0 to 400.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::AnimateReorder), allowed: &["true"] }),
};

fn binding_spec(action: Action) -> SettingSpec {
    SettingSpec {
        key: ConfigKey::Binding(action),
        section: "keys",
        toml_key: action.command_name(),
        kind: SettingKind::ShortcutList,
        label: action.label(),
        category: SettingsCategory::Keys,
        default_text: "the selected preset",
        help: action.help(),
        tradeoff: None,
        presentation: SettingsPresentation::Hidden,
        gate: None,
    }
}

/// The fixed schema table, kept in static memory instead of a stack array.
static BASE_SPECS: &[SettingSpec] = &[
    THEME_NAME_SPEC,
    THEME_MODE_SPEC,
    UI_STYLE_SPEC,
    TRANSPARENT_BG_SPEC,
    ICON_STYLE_SPEC,
    ICON_TRANSPARENCY_SPEC,
    ICON_MODE_SPEC,
    THUMBNAIL_FIT_SPEC,
    FILE_VIEW_VIEW_SPEC,
    FILE_VIEW_SHOW_HIDDEN_SPEC,
    FILE_VIEW_SORT_SPEC,
    FILE_VIEW_SORT_DIRECTION_SPEC,
    FILE_VIEW_ZOOM_SPEC,
    FILE_VIEW_WRAP_SPEC,
    FILE_VIEW_TRUNCATE_SPEC,
    FILE_VIEW_TILE_WIDTH_SPEC,
    FILE_VIEW_TILE_HEIGHT_SPEC,
    FILE_VIEW_GAP_SPEC,
    FILE_VIEW_ICON_SIZE_SPEC,
    FILE_VIEW_LIST_ROW_HEIGHT_SPEC,
    FILE_TYPE_TO_SEARCH_SPEC,
    FILE_SEARCH_ARROW_NAVIGATION_SPEC,
    FILE_RECURSIVE_SEARCH_SPEC,
    FILE_MATCH_HIGHLIGHT_SPEC,
    FILE_HIDDEN_FOLDER_MUTED_SPEC,
    FILE_FOLDER_ICONS_SPEC,
    SIDEBAR_WIDTH_SPEC,
    SIDEBAR_SECTION_TITLES_SPEC,
    SIDEBAR_TITLE_SPEC,
    SIDEBAR_FOLDER_ICONS_SPEC,
    SIDEBAR_TITLE_POSITION_SPEC,
    SIDEBAR_SHOW_RECENT_SPEC,
    SIDEBAR_SHOW_STARRED_SPEC,
    SIDEBAR_SHOW_TRASH_SPEC,
    SIDEBAR_SHOW_USER_DIRS_SPEC,
    SIDEBAR_SHOW_BOOKMARKS_SPEC,
    SIDEBAR_SHOW_DEVICES_SPEC,
    preview::WIDTH_SPEC,
    preview::ENABLED_SPEC,
    preview::WRAP_SPEC,
    preview::LINE_NUMBERS_SPEC,
    preview::INFO_SPEC,
    preview::INFO_DETAILS_SPEC,
    preview::DIVIDER_SPEC,
    preview::FOLDER_STYLE_SPEC,
    preview::FOLDER_SUMMARY_SPEC,
    preview::TREE_STYLE_SPEC,
    preview::TREE_CONNECTOR_COLOR_SPEC,
    preview::FOLDER_ICONS_SPEC,
    TERMINAL_HEIGHT_SPEC,
    TERMINAL_INSIDE_FILE_VIEW_SPEC,
    TERMINAL_SCROLLBACK_SPEC,
    TERMINAL_THEME_SYNC_SPEC,
    TERMINAL_KEEP_ON_EXIT_SPEC,
    TERMINAL_PASTE_ON_DROP_SPEC,
    TERMINAL_OPEN_AT_HOME_SPEC,
    TERMINAL_SHELL_SPEC,
    STATUS_BAR_ENABLED_SPEC,
    STATUS_BAR_ALIGN_SPEC,
    STATUS_BAR_PADDING_SPEC,
    STATUS_BAR_SURFACE_SPEC,
    STATUS_BAR_COUNT_SPEC,
    STATUS_BAR_SHOW_SIZE_SPEC,
    STATUS_BAR_SIZE_FORMAT_SPEC,
    STATUS_BAR_SHOW_HIDDEN_SPEC,
    STATUS_BAR_SHOW_BREAKDOWN_SPEC,
    STATUS_BAR_SHOW_SORT_SPEC,
    STATUS_BAR_SHOW_VIEW_SPEC,
    STATUS_BAR_CLICK_SPEC,
    STATUS_BAR_POSITION_SPEC,
    STATUS_BAR_TRANSIENT_SPEC,
    STATUS_BAR_TRANSIENT_MS_SPEC,
    STATUS_BAR_TRANSIENT_NAVIGATION_SPEC,
    DOUBLE_CLICK_MS_SPEC,
    DRAG_THRESHOLD_CELLS_SPEC,
    LOADING_DELAY_MS_SPEC,
    WHEEL_STEP_SPEC,
    SMOOTH_SCROLLING_SPEC,
    SMOOTH_SCROLL_MS_SPEC,
    NOTIFICATION_DURATION_SPEC,
    NOTIFICATION_VERBOSITY_SPEC,
    NOTIFICATION_DESKTOP_SPEC,
    NOTIFICATION_POSITION_SPEC,
    NOTIFICATION_BAR_STYLE_SPEC,
    NOTIFICATION_SHOW_ICONS_SPEC,
    NOTIFICATION_ANIMATION_SPEC,
    KEYMAP_PRESET_SPEC,
    CONTEXT_ENABLED_SPEC,
    CONTEXT_SHOW_ICONS_SPEC,
    CONTEXT_SHOW_SHORTCUTS_SPEC,
    CONTEXT_LABEL_COUNTS_SPEC,
    CONTEXT_SHOW_HEADER_SPEC,
    CONTEXT_SHOW_CUSTOMIZE_SPEC,
    CONTEXT_TYPE_AHEAD_SPEC,
    CONTEXT_ANIMATE_REORDER_SPEC,
    CONTEXT_REORDER_MS_SPEC,
    WINDOWED_RENDERING_SPEC,
    STREAMED_LOADING_SPEC,
    THUMBNAILS_SPEC,
    THUMBNAIL_FILE_CAP_SPEC,
    THUMBNAIL_CACHE_SPEC,
    ICON_CACHE_SPEC,
    ARCHIVE_INDEX_CACHE_SPEC,
    DEBUG_OVERLAY_SPEC,
    DEBUG_OVERLAY_CORNER_SPEC,
];

/// Visit every supported setting in schema order.
#[allow(clippy::too_many_lines, reason = "one ordered table is the schema's single source of truth")]
pub fn specs() -> impl Iterator<Item = SettingSpec> + Clone {
    BASE_SPECS.iter().copied().chain(ThemeOverrides::keys().map(override_spec)).chain(Action::all().map(binding_spec))
}

/// Visit every setting that the Settings panel can show.
pub fn visible_specs() -> impl Iterator<Item = SettingSpec> + Clone {
    specs().filter(|spec| spec.presentation == SettingsPresentation::Choice)
}

/// Find the schema key for a section and TOML key.
#[must_use]
pub fn key(section: &str, toml_key: &str) -> Option<ConfigKey> {
    specs().find(|spec| spec.section == section && spec.toml_key == toml_key).map(|spec| spec.key)
}

/// The current section that owns one schema key.
#[must_use]
pub(crate) fn section_of(config_key: ConfigKey) -> &'static str {
    // specs() covers every ConfigKey variant; the fallback keeps the fn total
    // if a future key forgets its spec, instead of panicking.
    specs().find(|spec| spec.key == config_key).map_or("appearance", |spec| spec.section)
}

/// The current TOML key name for one schema key.
#[must_use]
pub(crate) fn toml_key_of(config_key: ConfigKey) -> &'static str {
    specs().find(|spec| spec.key == config_key).map_or("", |spec| spec.toml_key)
}

/// Resolve a legacy section/key pair onto the current schema.
///
/// Old tfm and early Rust configs wrote `[theme]`, `[ui]`, and `[browser]`.
/// Those names keep loading, with a moved-key warning, until the file is
/// saved again and normalized into the surface sections.
#[must_use]
pub(crate) fn legacy_key(section: &str, toml_key: &str) -> Option<ConfigKey> {
    let current = match (section, toml_key) {
        ("ui", "sidebar-width") => "sidebar",
        // The legacy spellings carry a sidebar- prefix the section drops.
        ("ui", "sidebar-title") => return key("sidebar", "title"),
        ("ui", "sidebar-section-titles") => return key("sidebar", "section-titles"),
        ("ui", "sidebar-show-recent") => return key("sidebar", "show-recent"),
        ("ui", "sidebar-show-starred") => return key("sidebar", "show-starred"),
        ("ui", "sidebar-show-trash") => return key("sidebar", "show-trash"),
        ("ui", "sidebar-show-user-dirs") => return key("sidebar", "show-user-dirs"),
        ("ui", "sidebar-show-bookmarks") => return key("sidebar", "show-bookmarks"),
        ("ui", "sidebar-show-devices") => return key("sidebar", "show-devices"),
        ("ui", "type-to-search") => return key("file-view", "type-to-search"),
        ("ui", "recursive-search") => return key("file-view", "recursive-search"),
        ("ui", "toast-duration-ms") => return key("notifications", "duration-ms"),
        ("ui", "terminal-height") => return key("terminal", "height"),
        ("theme" | "ui" | "appearance", "forced-glyphs") => return key("appearance", "icon-mode"),
        ("browser", "double-click-ms") => "behavior",
        ("theme" | "ui", _) => "appearance",
        ("browser", _) => "file-view",
        _ => return None,
    };
    key(current, toml_key)
}

/// Validate one TOML value against its schema key.
///
/// # Errors
///
/// Return [`ValidationError`] when the value has the wrong type or does not
/// match the setting's accepted form.
pub fn validate(key: ConfigKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        ConfigKey::ThemeName => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::name());
            };
            ThemeName::parse(text).map(SettingValue::ThemeName).map_err(|_| ValidationError::name())
        }
        ConfigKey::ThemeMode => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::mode());
            };
            ThemeMode::parse(text).map(SettingValue::ThemeMode).map_err(|_| ValidationError::mode())
        }
        ConfigKey::UiStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::ui_style());
            };
            UiStyle::parse(text).map(SettingValue::UiStyle).map_err(|_| ValidationError::ui_style())
        }
        ConfigKey::TransparentBg => validate_transparent_bg(value),
        ConfigKey::IconStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::icon_style());
            };
            IconStyle::parse(text).map(SettingValue::IconStyle).ok_or_else(ValidationError::icon_style)
        }
        ConfigKey::IconTransparency => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::icon_transparency());
            };
            IconTransparency::parse(text)
                .map(SettingValue::IconTransparency)
                .ok_or_else(ValidationError::icon_transparency)
        }
        ConfigKey::ThumbnailFit => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::thumbnail_fit());
            };
            super::ui::ThumbnailFit::parse(text)
                .map(SettingValue::ThumbnailFit)
                .map_err(|_| ValidationError::thumbnail_fit())
        }
        #[rustfmt::skip]
        ConfigKey::IconMode => match value {
            Value::Boolean(enabled) => Ok(SettingValue::IconMode(if *enabled { IconMode::Glyph } else { IconMode::Raster })),
            Value::String(text) => IconMode::parse(text).map(SettingValue::IconMode).ok_or_else(ValidationError::icon_mode),
            _ => Err(ValidationError::icon_mode()),
        },
        ConfigKey::ThemeOverride(_) => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::color());
            };
            Color::parse(text).map(SettingValue::Color).map_err(|_| ValidationError::color())
        }
        ConfigKey::Sidebar(sidebar_key) => validate_sidebar(sidebar_key, value),
        ConfigKey::FileView(browser_key) => validate_browser(browser_key, value),
        ConfigKey::Behavior(behavior_key) => validate_behavior(behavior_key, value),
        ConfigKey::Terminal(terminal_key) => validate_terminal(terminal_key, value),
        ConfigKey::Preview(preview_key) => preview::validate(preview_key, value),
        ConfigKey::StatusBar(status_key) => validate_status_bar(status_key, value),
        ConfigKey::Advanced(advanced_key) => validate_advanced(advanced_key, value),
        ConfigKey::Performance(performance_key) => validate_performance(performance_key, value),
        ConfigKey::Notification(notification_key) => validate_notification(notification_key, value),
        ConfigKey::ContextMenu(context_key) => validate_context_menu(context_key, value),
        ConfigKey::KeymapPreset => validate_keymap_preset(value),
        ConfigKey::Binding(_) => validate_shortcut_list(value),
    }
}

/// Validate the background mode, migrating old tfm's spellings silently.
///
/// `opaque` and `false` mean Off; `on`, `transparent`, and `true` mean Force,
/// the only surviving transparent mode. Anything else is invalid.
fn validate_transparent_bg(value: &Value) -> Result<SettingValue, ValidationError> {
    let mode = match value {
        Value::Boolean(enabled) => Some(if *enabled { TransparentBg::Force } else { TransparentBg::Off }),
        Value::String(text) => match text.as_str() {
            "opaque" => Some(TransparentBg::Off),
            "on" | "transparent" => Some(TransparentBg::Force),
            _ => TransparentBg::parse(text).ok(),
        },
        _ => None,
    };
    mode.map(SettingValue::TransparentBg).ok_or_else(ValidationError::transparent_bg)
}

fn validate_sidebar(key: SidebarKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        SidebarKey::Width => validate_size(value, SIDEBAR_WIDTH_RANGE, ValidationError::sidebar_width),
        SidebarKey::Title => {
            // The old boolean spelling migrates: true kept the wordmark, false hid it.
            if let Some(enabled) = value.as_bool() {
                let title =
                    if enabled { super::sidebar::SidebarTitle::Tfm } else { super::sidebar::SidebarTitle::None };
                return Ok(SettingValue::SidebarTitle(title));
            }
            let Some(text) = value.as_str() else {
                return Err(ValidationError::sidebar_title());
            };
            super::sidebar::SidebarTitle::parse(text)
                .map(SettingValue::SidebarTitle)
                .ok_or_else(ValidationError::sidebar_title)
        }
        SidebarKey::SectionTitles => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_section_titles());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::FolderIcons => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_folder_icons());
            };
            Ok(SettingValue::FolderIcons(enabled))
        }
        SidebarKey::TitlePosition => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::sidebar_title_position());
            };
            super::sidebar::TitlePosition::parse(text)
                .map(SettingValue::TitlePosition)
                .ok_or_else(ValidationError::sidebar_title_position)
        }
        SidebarKey::ShowRecent => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_recent());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowStarred => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_starred());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowTrash => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_trash());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowUserDirs => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_user_dirs());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowBookmarks => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_bookmarks());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowDevices => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_devices());
            };
            Ok(SettingValue::Boolean(enabled))
        }
    }
}

fn validate_behavior(key: BehaviorKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        BehaviorKey::DoubleClickMs => validate_size(value, DOUBLE_CLICK_MS_RANGE, ValidationError::double_click_ms),
        BehaviorKey::DragThresholdCells => {
            validate_size(value, crate::config::DRAG_THRESHOLD_CELLS_RANGE, ValidationError::drag_threshold_cells)
        }
        BehaviorKey::LoadingDelayMs => {
            validate_size(value, crate::config::LOADING_DELAY_MS_RANGE, ValidationError::loading_delay_ms)
        }
        BehaviorKey::WheelStep => validate_size(value, WHEEL_STEP_RANGE, ValidationError::wheel_step),
        BehaviorKey::SmoothScrolling => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::behavior_smooth_scrolling()),
        },
        BehaviorKey::SmoothScrollMs => {
            validate_size(value, crate::config::SMOOTH_SCROLL_MS_RANGE, ValidationError::behavior_smooth_scroll_ms)
        }
    }
}

fn validate_status_bar(key: StatusBarKey, value: &Value) -> Result<SettingValue, ValidationError> {
    let boolean = |error: fn() -> ValidationError| match value.as_bool() {
        Some(enabled) => Ok(SettingValue::Boolean(enabled)),
        None => Err(error()),
    };
    match key {
        StatusBarKey::Enabled => boolean(ValidationError::status_enabled),
        StatusBarKey::ShowSize => boolean(ValidationError::status_show_size),
        StatusBarKey::ShowHidden => boolean(ValidationError::status_show_hidden),
        StatusBarKey::ShowBreakdown => boolean(ValidationError::status_show_breakdown),
        StatusBarKey::ShowSort => boolean(ValidationError::status_show_sort),
        StatusBarKey::ShowView => boolean(ValidationError::status_show_view),
        StatusBarKey::Transient => boolean(ValidationError::status_transient),
        StatusBarKey::TransientNavigation => boolean(ValidationError::status_transient_navigation),
        StatusBarKey::Padding => validate_size(value, STATUS_PADDING_RANGE, ValidationError::status_padding),
        StatusBarKey::TransientMs => validate_size(value, TRANSIENT_MS_RANGE, ValidationError::status_transient_ms),
        StatusBarKey::Align => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::status_align());
            };
            Alignment::parse(text).map(SettingValue::StatusAlign).ok_or_else(ValidationError::status_align)
        }
        StatusBarKey::Surface => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::status_surface());
            };
            StatusSurface::parse(text).map(SettingValue::StatusSurface).ok_or_else(ValidationError::status_surface)
        }
        StatusBarKey::SizeFormat => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::status_size_format());
            };
            SizeFormat::parse(text).map(SettingValue::StatusSizeFormat).ok_or_else(ValidationError::status_size_format)
        }
        StatusBarKey::Count => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::status_count());
            };
            CountStyle::parse(text).map(SettingValue::CountStyle).ok_or_else(ValidationError::status_count)
        }
        StatusBarKey::Click => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::status_click());
            };
            StatusClick::parse(text).map(SettingValue::StatusClick).ok_or_else(ValidationError::status_click)
        }
        StatusBarKey::Position => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::status_position());
            };
            BarPosition::parse(text).map(SettingValue::StatusPosition).ok_or_else(ValidationError::status_position)
        }
    }
}

fn validate_advanced(key: AdvancedKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        AdvancedKey::DebugOverlay => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::advanced_debug_overlay()),
        },
        AdvancedKey::DebugOverlayCorner => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::advanced_debug_overlay_corner());
            };
            OverlayCorner::parse(text)
                .map(SettingValue::OverlayCorner)
                .ok_or_else(ValidationError::advanced_debug_overlay_corner)
        }
    }
}

fn validate_notification(key: NotificationKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        NotificationKey::DurationMs => {
            validate_size(value, NOTIFICATION_DURATION_RANGE, ValidationError::notification_duration)
        }
        NotificationKey::Verbosity => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::notification_verbosity());
            };
            NotificationVerbosity::parse(text)
                .map(SettingValue::NotificationVerbosity)
                .ok_or_else(ValidationError::notification_verbosity)
        }
        NotificationKey::Desktop => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::notification_desktop());
            };
            DesktopNoticePolicy::parse(text)
                .map(SettingValue::DesktopNoticePolicy)
                .ok_or_else(ValidationError::notification_desktop)
        }
        NotificationKey::Position => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::notification_position());
            };
            ToastPosition::parse(text)
                .map(SettingValue::ToastPosition)
                .ok_or_else(ValidationError::notification_position)
        }
        NotificationKey::BarStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::notification_bar_style());
            };
            BarStyle::parse(text).map(SettingValue::BarStyle).ok_or_else(ValidationError::notification_bar_style)
        }
        NotificationKey::ShowIcons => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::notification_show_icons()),
        },
        NotificationKey::Animation => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::notification_animation()),
        },
    }
}

fn validate_terminal_flag(value: &Value, error: fn() -> ValidationError) -> Result<SettingValue, ValidationError> {
    match value.as_bool() {
        Some(enabled) => Ok(SettingValue::Boolean(enabled)),
        None => Err(error()),
    }
}

fn validate_terminal(key: TerminalKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        TerminalKey::Height => {
            validate_size(value, crate::config::TERMINAL_HEIGHT_RANGE, ValidationError::terminal_height)
        }
        TerminalKey::InsideFileView => validate_terminal_flag(value, ValidationError::terminal_inside_file_view),
        TerminalKey::ScrollbackMb => {
            validate_size(value, crate::config::TERMINAL_SCROLLBACK_MB_RANGE, ValidationError::terminal_scrollback)
        }
        TerminalKey::ThemeSync => validate_terminal_flag(value, ValidationError::terminal_theme_sync),
        TerminalKey::KeepOpenOnExit => validate_terminal_flag(value, ValidationError::terminal_keep_on_exit),
        TerminalKey::PasteOnDrop => validate_terminal_flag(value, ValidationError::terminal_paste_on_drop),
        TerminalKey::OpenAtHome => validate_terminal_flag(value, ValidationError::terminal_open_at_home),
        TerminalKey::Shell => match value.as_str() {
            Some(text) => Ok(SettingValue::TerminalShell(text.to_owned())),
            None => Err(ValidationError::terminal_shell()),
        },
    }
}

fn validate_browser(key: FileViewKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        FileViewKey::View => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_view());
            };
            BrowserView::parse(text).map(SettingValue::View).ok_or_else(ValidationError::browser_view)
        }
        FileViewKey::ShowHidden => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::browser_show_hidden());
            };
            Ok(SettingValue::ShowHidden(enabled))
        }
        FileViewKey::Sort => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_sort());
            };
            SortMode::parse(text).map(SettingValue::Sort).ok_or_else(ValidationError::browser_sort)
        }
        FileViewKey::SortDirection => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_sort_direction());
            };
            SortDirection::parse(text)
                .map(SettingValue::SortDirection)
                .ok_or_else(ValidationError::browser_sort_direction)
        }
        FileViewKey::Zoom => {
            let Some(number) = value.as_integer() else {
                return Err(ValidationError::browser_zoom());
            };
            match i8::try_from(number) {
                Ok(level) if (-2..=4).contains(&level) => Ok(SettingValue::Zoom(level)),
                _ => Err(ValidationError::browser_zoom()),
            }
        }
        FileViewKey::Wrap => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_wrap());
            };
            WrapMode::parse(text).map(SettingValue::Wrap).ok_or_else(ValidationError::browser_wrap)
        }
        FileViewKey::TruncatePosition => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_truncate_position());
            };
            TruncatePosition::parse(text)
                .map(SettingValue::TruncatePosition)
                .ok_or_else(ValidationError::browser_truncate_position)
        }
        FileViewKey::TileWidth => validate_size(value, TILE_WIDTH_RANGE, ValidationError::browser_tile_width),
        FileViewKey::TileHeight => validate_size(value, TILE_HEIGHT_RANGE, ValidationError::browser_tile_height),
        FileViewKey::Gap => validate_size(value, TILE_GAP_RANGE, ValidationError::browser_gap),
        FileViewKey::IconSize => validate_size(value, ICON_SIZE_RANGE, ValidationError::browser_icon_size),
        FileViewKey::ListRowHeight => {
            validate_size(value, LIST_ROW_HEIGHT_RANGE, ValidationError::browser_list_row_height)
        }
        FileViewKey::TypeToSearch => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::type_to_search());
            };
            Ok(SettingValue::TypeToSearch(enabled))
        }
        FileViewKey::SearchArrowNavigation => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::search_arrow_navigation());
            };
            Ok(SettingValue::SearchArrowNavigation(enabled))
        }
        FileViewKey::RecursiveSearch => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::recursive_search());
            };
            Ok(SettingValue::RecursiveSearch(enabled))
        }
        FileViewKey::MatchHighlight => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::match_highlight());
            };
            Ok(SettingValue::MatchHighlight(enabled))
        }
        FileViewKey::HiddenMuted => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::hidden_muted());
            };
            Ok(SettingValue::HiddenMuted(enabled))
        }
        FileViewKey::FolderIcons => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::folder_icons());
            };
            Ok(SettingValue::FolderIcons(enabled))
        }
    }
}

/// Validate one integer size against its inclusive range.
fn validate_size(
    value: &Value,
    range: (u16, u16),
    error: fn() -> ValidationError,
) -> Result<SettingValue, ValidationError> {
    let Some(number) = value.as_integer() else {
        return Err(error());
    };
    match u16::try_from(number) {
        Ok(size) if (range.0..=range.1).contains(&size) => Ok(SettingValue::Integer(number)),
        _ => Err(error()),
    }
}

fn validate_context_menu(key: ContextMenuKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        ContextMenuKey::ReorderMs => {
            validate_size(value, (0, super::context_menu::REORDER_MS_MAX), ValidationError::context_reorder_ms)
        }
        ContextMenuKey::Enabled
        | ContextMenuKey::ShowIcons
        | ContextMenuKey::ShowShortcuts
        | ContextMenuKey::LabelCounts
        | ContextMenuKey::ShowHeader
        | ContextMenuKey::ShowCustomizeRow
        | ContextMenuKey::TypeAhead
        | ContextMenuKey::AnimateReorder => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::context_flag(key.default_text()));
            };
            Ok(SettingValue::Boolean(enabled))
        }
    }
}

fn validate_keymap_preset(value: &Value) -> Result<SettingValue, ValidationError> {
    let Some(text) = value.as_str() else {
        return Err(ValidationError::keymap_preset());
    };
    KeymapPreset::parse(text).map(SettingValue::KeymapPreset).ok_or_else(ValidationError::keymap_preset)
}

fn validate_shortcut_list(value: &Value) -> Result<SettingValue, ValidationError> {
    let Some(array) = value.as_array() else {
        return Err(ValidationError::shortcut_list());
    };
    let mut shortcuts = Vec::with_capacity(array.len());
    for item in array {
        let Some(text) = item.as_str() else {
            return Err(ValidationError::shortcut_list());
        };
        // A comma list is one config item but several keys, so it flattens
        // into one canonical stroke each, exactly as the layer binds it.
        let Ok(strokes) = crate::keys::presets::parse_shortcut(text) else {
            return Err(ValidationError::shortcut_list());
        };
        shortcuts.extend(strokes);
    }
    Ok(SettingValue::ShortcutList(shortcuts))
}

/// A validated setting value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    /// A validated theme name.
    ThemeName(ThemeName),
    /// A validated theme mode.
    ThemeMode(ThemeMode),
    /// A validated interface style.
    UiStyle(UiStyle),
    /// A validated workspace background treatment.
    TransparentBg(TransparentBg),
    /// A validated icon artwork variant.
    IconStyle(IconStyle),
    /// A validated icon transparency behavior.
    IconTransparency(IconTransparency),
    /// A validated thumbnail fit.
    ThumbnailFit(super::ui::ThumbnailFit),
    /// A validated thumbnail cache mode.
    CacheMode(crate::thumbs::CacheMode),
    /// A validated icon presentation mode.
    IconMode(IconMode),
    /// A validated opaque color.
    Color(Color),
    /// A validated startup view.
    View(BrowserView),
    /// Whether dotfiles are visible.
    ShowHidden(bool),
    /// A validated sort mode.
    Sort(SortMode),
    /// A validated sort direction.
    SortDirection(SortDirection),
    /// A validated zoom level.
    Zoom(i8),
    /// A validated wrap mode.
    Wrap(WrapMode),
    /// A validated ellipsis position.
    TruncatePosition(TruncatePosition),
    /// Whether a bare printable key starts a search.
    TypeToSearch(bool),
    /// Whether arrows steer the file cursor while the search box owns input.
    SearchArrowNavigation(bool),
    /// Whether a search walks the subtree.
    RecursiveSearch(bool),
    /// Whether matched characters are highlighted.
    MatchHighlight(bool),
    /// Whether dot-prefixed folders use the muted text color.
    HiddenMuted(bool),
    /// Whether folder identity, lock, and link artwork is shown.
    FolderIcons(bool),
    /// A validated sidebar title position.
    TitlePosition(super::sidebar::TitlePosition),
    /// A validated sidebar title mode.
    SidebarTitle(super::sidebar::SidebarTitle),
    /// A validated status bar alignment.
    StatusAlign(Alignment),
    /// A validated status bar surface.
    StatusSurface(StatusSurface),
    /// A validated selected-size format.
    StatusSizeFormat(SizeFormat),
    /// A validated status bar click action.
    StatusClick(StatusClick),
    /// A validated status bar count style.
    CountStyle(CountStyle),
    /// A validated status bar position.
    StatusPosition(BarPosition),
    /// A validated desktop-notice policy.
    DesktopNoticePolicy(DesktopNoticePolicy),
    /// A validated plain-toast verbosity.
    NotificationVerbosity(NotificationVerbosity),
    /// A validated toast stack corner.
    ToastPosition(ToastPosition),
    /// A validated progress bar glyph pair.
    BarStyle(BarStyle),
    /// A validated debug overlay corner.
    OverlayCorner(OverlayCorner),
    /// A validated preview header mode.
    InfoMode(InfoMode),
    /// A validated folder preview style.
    FolderStyle(FolderStyle),
    /// A validated folder tree connector style.
    TreeStyle(TreeStyle),
    /// A validated boolean.
    Boolean(bool),
    /// A validated integer size.
    Integer(i64),
    /// A validated keymap preset.
    KeymapPreset(KeymapPreset),
    /// A validated list of shortcut strings.
    ShortcutList(Vec<String>),
    /// Free text for the shell override.
    TerminalShell(String),
}

/// Explain why a value did not match its schema row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidationError {
    /// The expected value form.
    pub expected: &'static str,
    /// The fallback used for this setting.
    pub fallback: &'static str,
}

impl ValidationError {
    fn name() -> Self {
        Self { expected: "a built-in theme name or 'system'", fallback: "'tokyonight'" }
    }

    fn mode() -> Self {
        Self { expected: "one of dark, light, system", fallback: "'dark'" }
    }

    fn ui_style() -> Self {
        Self { expected: "one of solid, outline", fallback: "'solid'" }
    }

    fn transparent_bg() -> Self {
        Self { expected: "one of off, force", fallback: "'off'" }
    }

    fn icon_style() -> Self {
        Self { expected: "one of filled, outline", fallback: "'filled'" }
    }

    fn icon_transparency() -> Self {
        Self { expected: "one of flatten, alpha, alpha-except-floating", fallback: "'flatten'" }
    }

    fn icon_mode() -> Self {
        Self { expected: "one of raster, blocks, glyph", fallback: "'raster'" }
    }

    fn context_flag(fallback: &'static str) -> Self {
        Self { expected: "true or false", fallback }
    }

    fn context_reorder_ms() -> Self {
        Self { expected: "an integer from 0 to 400", fallback: "120" }
    }

    fn terminal_height() -> Self {
        Self { expected: "an integer from 4 to 30", fallback: "12" }
    }

    fn terminal_inside_file_view() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn terminal_scrollback() -> Self {
        Self { expected: "an integer from 1 to 64", fallback: "10" }
    }

    fn terminal_theme_sync() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn terminal_keep_on_exit() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn terminal_paste_on_drop() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn terminal_open_at_home() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn terminal_shell() -> Self {
        Self { expected: "a shell program path or name", fallback: "your login shell" }
    }

    fn color() -> Self {
        Self { expected: "#RRGGBB or #RGB", fallback: "the selected preset value" }
    }

    fn browser_view() -> Self {
        Self { expected: "grid or list", fallback: "'grid'" }
    }

    fn browser_show_hidden() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn browser_sort() -> Self {
        Self { expected: "one of name, size, modified, type", fallback: "'name'" }
    }

    fn browser_sort_direction() -> Self {
        Self { expected: "one of ascending, descending", fallback: "'ascending'" }
    }

    fn browser_zoom() -> Self {
        Self { expected: "an integer from -2 to 4", fallback: "0" }
    }

    fn browser_wrap() -> Self {
        Self { expected: "one of none, char, word", fallback: "'none'" }
    }

    fn browser_truncate_position() -> Self {
        Self { expected: "one of left, middle, right", fallback: "'right'" }
    }

    fn browser_tile_width() -> Self {
        Self { expected: "an integer from 8 to 32", fallback: "20" }
    }

    fn browser_tile_height() -> Self {
        Self { expected: "an integer from 3 to 16", fallback: "5" }
    }

    fn browser_gap() -> Self {
        Self { expected: "an integer from 0 to 4", fallback: "0" }
    }

    fn browser_icon_size() -> Self {
        Self { expected: "an integer from 1 to 8", fallback: "3" }
    }

    fn wheel_step() -> Self {
        Self { expected: "an integer from 1 to 20", fallback: "1" }
    }

    fn browser_list_row_height() -> Self {
        Self { expected: "an integer from 1 to 4", fallback: "1" }
    }

    fn type_to_search() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn search_arrow_navigation() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn recursive_search() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn match_highlight() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn hidden_muted() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn folder_icons() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_width() -> Self {
        Self { expected: "an integer from 12 to 48", fallback: "24" }
    }

    fn sidebar_section_titles() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn sidebar_folder_icons() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_title_position() -> Self {
        Self { expected: "one of left, middle, right", fallback: "'left'" }
    }

    fn sidebar_title() -> Self {
        Self { expected: "one of tfm, files, none", fallback: "'tfm'" }
    }

    fn sidebar_show_recent() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_show_starred() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_show_trash() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_show_user_dirs() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_show_bookmarks() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn sidebar_show_devices() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn double_click_ms() -> Self {
        Self { expected: "an integer from 100 to 2000", fallback: "300" }
    }

    fn drag_threshold_cells() -> Self {
        Self { expected: "an integer from 1 to 5", fallback: "1" }
    }

    fn loading_delay_ms() -> Self {
        Self { expected: "an integer from 0 to 5000", fallback: "150" }
    }

    fn status_enabled() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn status_count() -> Self {
        Self { expected: "one of none, selected, selected-of-total", fallback: "'selected'" }
    }

    fn status_show_size() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn status_show_hidden() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn status_show_breakdown() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn status_show_sort() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn status_show_view() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn status_transient() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn status_transient_navigation() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn status_padding() -> Self {
        Self { expected: "an integer from 0 to 4", fallback: "1" }
    }

    fn status_transient_ms() -> Self {
        Self { expected: "an integer from 500 to 10000", fallback: "2500" }
    }

    fn status_align() -> Self {
        Self { expected: "one of left, center, right", fallback: "'right'" }
    }

    fn status_surface() -> Self {
        Self { expected: "one of file, raised, transparent", fallback: "'transparent'" }
    }

    fn status_size_format() -> Self {
        Self { expected: "one of human, bytes", fallback: "'human'" }
    }

    fn status_click() -> Self {
        Self { expected: "one of none, invert-selection, clear-selection", fallback: "'none'" }
    }

    fn status_position() -> Self {
        Self { expected: "one of bottom, top", fallback: "'bottom'" }
    }

    fn notification_duration() -> Self {
        Self { expected: "an integer from 1000 to 10000", fallback: "3000" }
    }

    fn notification_desktop() -> Self {
        Self { expected: "one of auto, always, off", fallback: "'auto'" }
    }

    fn notification_verbosity() -> Self {
        Self { expected: "one of all, results, errors", fallback: "'all'" }
    }

    fn notification_position() -> Self {
        Self { expected: "one of top-right, top-left, bottom-right, bottom-left", fallback: "'top-right'" }
    }

    fn notification_bar_style() -> Self {
        Self { expected: "one of blocks, brackets, pipes, diamonds, chevrons", fallback: "'blocks'" }
    }

    fn notification_show_icons() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn notification_animation() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    fn keymap_preset() -> Self {
        Self { expected: "one of tfm, yazi", fallback: "'tfm'" }
    }

    fn advanced_debug_overlay() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn behavior_smooth_scrolling() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn behavior_smooth_scroll_ms() -> Self {
        Self { expected: "an integer from 0 to 800", fallback: "160" }
    }

    fn thumbnail_fit() -> Self {
        Self { expected: "one of fit, crop, stretch", fallback: "'fit'" }
    }

    fn advanced_debug_overlay_corner() -> Self {
        Self { expected: "one of top-left, top-right, bottom-left, bottom-right", fallback: "'top-right'" }
    }

    fn shortcut_list() -> Self {
        Self { expected: "an array of shortcut strings", fallback: "the preset shortcut" }
    }
}

fn override_spec(key: &'static str) -> SettingSpec {
    SettingSpec {
        key: ConfigKey::ThemeOverride(key),
        section: "appearance",
        toml_key: key,
        kind: SettingKind::Color,
        label: key,
        category: SettingsCategory::Appearance,
        default_text: "the selected preset value",
        help: "Overrides one color in the resolved appearance.",
        tradeoff: None,
        presentation: SettingsPresentation::Hidden,
        gate: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ConfigKey, FileViewKey, SettingGate, SettingKind, SettingsCategory, SettingsPresentation, SidebarKey, key,
        specs, validate, visible_specs,
    };
    use crate::config::ui::UiStyle;
    use crate::icons::{IconMode, IconStyle, IconTransparency};
    use crate::theme::{ThemeMode, ThemeName};
    use toml::Value;

    #[test]
    fn the_schema_contains_every_supported_setting_and_flat_override() {
        let rows: Vec<_> = specs().collect();
        assert_eq!(rows.len(), 210);
        assert_eq!(rows[0].key, ConfigKey::ThemeName);
        assert_eq!(rows[1].key, ConfigKey::ThemeMode);
        assert_eq!(rows[2].key, ConfigKey::UiStyle);
        assert_eq!(rows[3].key, ConfigKey::TransparentBg);
        assert_eq!(rows[4].key, ConfigKey::IconStyle);
        assert_eq!(rows[5].key, ConfigKey::IconTransparency);
        assert_eq!(rows[6].key, ConfigKey::IconMode);
        assert_eq!(rows[1].kind, SettingKind::ThemeMode);
        assert_eq!(rows[1].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[2].kind, SettingKind::UiStyle);
        assert_eq!(rows[2].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[3].kind, SettingKind::TransparentBg);
        assert_eq!(rows[3].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[5].presentation, SettingsPresentation::Hidden);
        assert_eq!(rows[6].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[7].kind, SettingKind::ThumbnailFit);
        assert_eq!(rows[7].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[8].presentation, SettingsPresentation::Hidden);
        assert_eq!(rows.iter().filter(|row| row.kind == SettingKind::Color).count(), 35);
    }

    #[test]
    fn the_performance_category_labels_as_optimization_but_keeps_its_section() {
        assert_eq!(SettingsCategory::Performance.label(), "Optimization");
        let config_key = key("performance", "windowed-rendering").expect("the performance section still loads");
        assert_eq!(config_key, ConfigKey::Performance(super::PerformanceKey::WindowedRendering));
        let spec = specs().find(|spec| spec.key == config_key).expect("the setting is in the schema");
        assert_eq!(spec.section, "performance");
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one test pins every visible row's metadata")]
    fn visible_settings_have_stable_gui_metadata() {
        let rows: Vec<_> = visible_specs().collect();

        assert_eq!(rows.len(), 98);
        assert_eq!(rows[0].label, "Theme");
        assert_eq!(rows[1].label, "Theme mode");
        assert_eq!(rows[2].label, "UI style");
        assert_eq!(rows[3].label, "Transparent background");
        assert_eq!(rows[4].label, "Icon style");
        assert_eq!(rows[5].label, "Icon mode");
        assert_eq!(rows[6].label, "Thumbnail fit");
        assert_eq!(rows[7].label, "Name wrap");
        assert_eq!(rows[8].label, "Ellipsis position");
        assert_eq!(rows[9].label, "Tile width");
        assert_eq!(rows[10].label, "Tile height");
        assert_eq!(rows[11].label, "Tile gap");
        assert_eq!(rows[12].label, "Icon size");
        assert_eq!(rows[13].label, "List row height");
        assert_eq!(rows[14].label, "Type to search");
        assert_eq!(rows[15].label, "Navigate during search");
        assert_eq!(rows[16].label, "Recursive search");
        assert_eq!(rows[17].label, "Match highlight");
        assert_eq!(rows[18].label, "Muted hidden items");
        assert_eq!(rows[19].label, "Folder icons");
        assert_eq!(rows[20].label, "Sidebar width");
        assert_eq!(rows[21].label, "Section titles");
        assert_eq!(rows[22].label, "Title");
        assert_eq!(rows[23].label, "Folder icons");
        assert_eq!(rows[24].label, "Title position");
        assert_eq!(rows[25].label, "Recent");
        assert_eq!(rows[26].label, "Starred");
        assert_eq!(rows[27].label, "Trash");
        assert_eq!(rows[28].label, "User folders");
        assert_eq!(rows[29].label, "Bookmarks");
        assert_eq!(rows[30].label, "Devices");

        assert_eq!(rows[31].label, "Preview width");
        assert_eq!(rows[32].label, "Preview on by default");
        assert_eq!(rows[33].label, "Preview wrap");
        assert_eq!(rows[34].label, "Line numbers");
        assert_eq!(rows[35].label, "Header");
        assert_eq!(rows[36].label, "Header details");
        assert_eq!(rows[37].label, "Header divider");
        assert_eq!(rows[38].label, "Folder style");
        assert_eq!(rows[39].label, "Folder summary");
        assert_eq!(rows[40].label, "Tree style");
        assert_eq!(rows[41].label, "Tree connector color");
        assert_eq!(rows[42].label, "Folder icons");
        assert_eq!(rows[43].label, "Height");
        assert_eq!(rows[44].label, "Inside file view");
        assert_eq!(rows[45].label, "Scrollback");
        assert_eq!(rows[46].label, "Theme sync");
        assert_eq!(rows[47].label, "Keep on exit");
        assert_eq!(rows[48].label, "Paste on drop");
        assert_eq!(rows[49].label, "Open at home");
        assert_eq!(rows[50].label, "Status bar");
        assert_eq!(rows[51].label, "Alignment");
        assert_eq!(rows[52].label, "Padding");
        assert_eq!(rows[53].label, "Surface");
        assert_eq!(rows[54].label, "Count");
        assert_eq!(rows[55].label, "Show size");
        assert_eq!(rows[56].label, "Size format");
        assert_eq!(rows[57].label, "Show hidden count");
        assert_eq!(rows[58].label, "Show breakdown");
        assert_eq!(rows[59].label, "Show sort");
        assert_eq!(rows[60].label, "Show view");
        assert_eq!(rows[61].label, "Click action");
        assert_eq!(rows[62].label, "Position");
        assert_eq!(rows[63].label, "Transient messages");
        assert_eq!(rows[64].label, "Transient duration");
        assert_eq!(rows[65].label, "Navigation messages");
        assert_eq!(rows[66].label, "Double-click window");
        assert_eq!(rows[67].label, "Drag threshold");
        assert_eq!(rows[68].label, "Loading delay");
        assert_eq!(rows[69].label, "Wheel step");
        assert_eq!(rows[70].label, "Smooth scrolling");
        assert_eq!(rows[71].label, "Smooth scroll duration");
        assert_eq!(rows[72].label, "Toast duration");
        assert_eq!(rows[73].label, "Verbosity");
        assert_eq!(rows[74].label, "Desktop notices");
        assert_eq!(rows[75].label, "Toast position");
        assert_eq!(rows[76].label, "Progress bar");
        assert_eq!(rows[77].label, "Show icons");
        assert_eq!(rows[78].label, "Toast animation");
        assert_eq!(rows[79].label, "Keymap preset");
        assert_eq!(rows[80].label, "Right-click menus");
        assert_eq!(rows[81].label, "Show icons");
        assert_eq!(rows[82].label, "Show shortcut hints");
        assert_eq!(rows[83].label, "Count items in labels");
        assert_eq!(rows[84].label, "Show target header");
        assert_eq!(rows[85].label, "Show Customize row");
        assert_eq!(rows[86].label, "Type-ahead");
        assert_eq!(rows[87].label, "Animate reordering");
        assert_eq!(rows[88].label, "Reorder length");
        assert_eq!(rows[89].label, "Windowed rendering");
        assert_eq!(rows[90].label, "Streamed loading");
        assert_eq!(rows[91].label, "Thumbnails");
        assert_eq!(rows[92].label, "Thumbnail file cap");
        assert_eq!(rows[93].label, "Thumbnail cache");
        assert_eq!(rows[94].label, "Icon cache");
        assert_eq!(rows[95].label, "Archive index cache");
        assert_eq!(rows[96].label, "Debug overlay");
        assert_eq!(rows[97].label, "Corner");
        assert!(rows[..7].iter().all(|row| row.category == SettingsCategory::Appearance));
        assert!(rows[7..20].iter().all(|row| row.category == SettingsCategory::FileView));
        assert!(rows[20..31].iter().all(|row| row.category == SettingsCategory::Sidebar));
        assert!(rows[31..43].iter().all(|row| row.category == SettingsCategory::Preview));
        assert!(rows[43..50].iter().all(|row| row.category == SettingsCategory::Terminal));
        assert!(rows[50..66].iter().all(|row| row.category == SettingsCategory::StatusBar));
        assert!(rows[66..72].iter().all(|row| row.category == SettingsCategory::Behavior));
        assert!(rows[72..79].iter().all(|row| row.category == SettingsCategory::Notifications));
        assert_eq!(rows[79].category, SettingsCategory::Keys);
        assert!(rows[80..89].iter().all(|row| row.category == SettingsCategory::ContextMenu));
        assert!(rows[89..96].iter().all(|row| row.category == SettingsCategory::Performance));
        assert!(rows[96..98].iter().all(|row| row.category == SettingsCategory::Advanced));
        assert_eq!(
            rows.iter().filter(|row| row.category == SettingsCategory::Performance).count(),
            7,
            "the performance category carries windowing, streaming, three thumbnail keys, the icon cache, and the archive index cache"
        );
        assert_eq!(rows[0].help, "Pick a theme, or System to match your terminal.");
        assert_eq!(rows[1].help, "Choose dark or light, or let the terminal decide.");
        assert_eq!(rows[2].help, "Choose solid or outlined surfaces.");
        assert_eq!(rows[3].help, "Show your terminal background behind the app; off keeps the set color.");
        assert_eq!(rows[4].help, "Choose filled or outline icon artwork.");
        assert_eq!(rows[5].help, "Choose pictures, half blocks, or text symbols.");
        assert_eq!(rows[6].help, "Fit shows it all, crop fills the box, stretch distorts.");
        assert_eq!(rows[15].help, "Arrow keys move the highlight while the search box is open, not the text cursor.");
        assert_eq!(rows[18].help, "Dim dotfiles and their icons.");
        assert_eq!(rows[19].help, "Show identity, lock, and link artwork on folder tiles.");
        assert_eq!(rows[23].help, "Show the icon for each user folder.");
        assert_eq!(rows[72].help, "Milliseconds a toast stays, from 1000 to 10000.");
        assert_eq!(rows[73].help, "Show every toast, results only, or errors only. Errors always show.");
        assert_eq!(rows[74].help, "Send a desktop notice when the terminal is unfocused: auto, always, or off.");
        assert_eq!(rows[75].help, "Anchor the toast stack in a corner: top or bottom, left or right.");
        assert_eq!(rows[76].help, "Pick the progress bar glyphs; the percent shows whenever the total is known.");
        assert_eq!(rows[77].help, "Show a level icon on each toast; off colors the sentence by level.");
        assert_eq!(rows[78].help, "Slide and fade toasts, and reflow the stack with motion.");
        assert_eq!(rows[80].help, "Open the menu on right click.");
        assert_eq!(rows[89].help, "Draw only the visible rows plus a few more.");
        assert_eq!(rows[90].help, "Show files and search results page by page as they arrive.");
        assert_eq!(
            rows[68].help,
            "Delay before the loading screen appears, from 0 to 5000; 0 shows it at once and a large value keeps the old listing."
        );
        assert_eq!(rows[70].help, "Glide wheel notches and focus reveals instead of jumping.");
        assert_eq!(rows[71].help, "How long a scroll takes to settle, from 0 to 800; 0 is instant.");
        assert_eq!(rows[91].help, "Show image and video thumbnails instead of icons.");
        assert_eq!(rows[92].help, "Largest file in MiB that still gets a thumbnail, from 1 to 256.");
        assert_eq!(rows[93].help, "Keep ready thumbnails off, in memory, or on disk across restarts.");
        assert_eq!(rows[94].help, "Keep drawn icons off, in memory, or on disk across restarts.");
        assert_eq!(rows[95].help, "Keep a browsed archive's file list off or in memory.");
        assert_eq!(rows[96].help, "Show frame statistics. Redraws once a second while idle.");
        assert_eq!(rows[97].help, "Choose where the panel sits.");
        assert!(rows[70].tradeoff.is_some());
        assert!(rows[71].tradeoff.is_some());
        assert!(rows[72].tradeoff.is_some());
        assert!(rows[73].tradeoff.is_none());
        assert!(rows[74].tradeoff.is_some());
        assert!(rows[75].tradeoff.is_none());
        assert!(rows[76].tradeoff.is_none());
        assert!(rows[77].tradeoff.is_none());
        assert!(rows[78].tradeoff.is_some());
        assert!(rows[79].tradeoff.is_some());
        assert!(rows[89].tradeoff.is_some());
        assert!(rows[90].tradeoff.is_some());
        assert!(rows[91].tradeoff.is_some());
        assert!(rows[92].tradeoff.is_some());
        assert!(rows[93].tradeoff.is_some());
        assert!(rows[94].tradeoff.is_some());
        assert!(rows[95].tradeoff.is_some());
        assert!(rows[96].tradeoff.is_some());
        assert!(rows[97].tradeoff.is_none());
        assert!(rows[..5].iter().all(|row| row.tradeoff.is_none()));
        assert!(rows[5].tradeoff.is_some());
        assert!(rows[6].tradeoff.is_none());
        assert!(rows[15].tradeoff.is_some());
        let gate = |key: ConfigKey| rows.iter().find(|row| row.key == key).expect("the key has a visible row").gate;
        assert_eq!(
            gate(ConfigKey::FileView(FileViewKey::TruncatePosition)),
            Some(SettingGate { key: ConfigKey::FileView(FileViewKey::Wrap), allowed: &["none"] })
        );
        assert_eq!(
            gate(ConfigKey::FileView(FileViewKey::SearchArrowNavigation)),
            Some(SettingGate { key: ConfigKey::FileView(FileViewKey::TypeToSearch), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::FileView(FileViewKey::FolderIcons)), None);
        assert_eq!(
            gate(ConfigKey::Sidebar(SidebarKey::TitlePosition)),
            Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::SectionTitles), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::Sidebar(SidebarKey::FolderIcons)), None);
        assert_eq!(
            gate(ConfigKey::StatusBar(super::StatusBarKey::SizeFormat)),
            Some(SettingGate { key: ConfigKey::StatusBar(super::StatusBarKey::ShowSize), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::StatusBar(super::StatusBarKey::ShowBreakdown)),
            Some(SettingGate {
                key: ConfigKey::StatusBar(super::StatusBarKey::Count),
                allowed: &["selected", "selected-of-total"]
            })
        );
        assert_eq!(
            gate(ConfigKey::StatusBar(super::StatusBarKey::TransientMs)),
            Some(SettingGate { key: ConfigKey::StatusBar(super::StatusBarKey::Transient), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::Behavior(super::BehaviorKey::WheelStep)), None);
        assert_eq!(gate(ConfigKey::Behavior(super::BehaviorKey::SmoothScrolling)), None);
        assert_eq!(
            gate(ConfigKey::Behavior(super::BehaviorKey::SmoothScrollMs)),
            Some(SettingGate { key: ConfigKey::Behavior(super::BehaviorKey::SmoothScrolling), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::DurationMs)), None);
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::Verbosity)), None);
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::Desktop)), None);
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::Position)), None);
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::BarStyle)), None);
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::ShowIcons)), None);
        assert_eq!(gate(ConfigKey::Notification(super::NotificationKey::Animation)), None);
        assert_eq!(gate(ConfigKey::KeymapPreset), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::Enabled)), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::ShowShortcuts)), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::LabelCounts)), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::ShowHeader)), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::ShowCustomizeRow)), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::TypeAhead)), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::AnimateReorder)), None);
        assert_eq!(
            gate(ConfigKey::ContextMenu(super::ContextMenuKey::ReorderMs)),
            Some(SettingGate {
                key: ConfigKey::ContextMenu(super::ContextMenuKey::AnimateReorder),
                allowed: &["true"]
            })
        );
        assert_eq!(gate(ConfigKey::Performance(super::PerformanceKey::WindowedRendering)), None);
        assert_eq!(gate(ConfigKey::Performance(super::PerformanceKey::StreamedLoading)), None);
        assert_eq!(gate(ConfigKey::Performance(super::PerformanceKey::Thumbnails)), None);
        assert_eq!(
            gate(ConfigKey::Performance(super::PerformanceKey::ThumbnailFileCap)),
            Some(SettingGate { key: ConfigKey::Performance(super::PerformanceKey::Thumbnails), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::Performance(super::PerformanceKey::ThumbnailCache)),
            Some(SettingGate { key: ConfigKey::Performance(super::PerformanceKey::Thumbnails), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::Performance(super::PerformanceKey::IconCache)),
            Some(SettingGate { key: ConfigKey::IconMode, allowed: &["raster", "blocks"] })
        );
        assert_eq!(gate(ConfigKey::Advanced(super::AdvancedKey::DebugOverlay)), None);
        assert_eq!(
            gate(ConfigKey::Advanced(super::AdvancedKey::DebugOverlayCorner)),
            Some(SettingGate { key: ConfigKey::Advanced(super::AdvancedKey::DebugOverlay), allowed: &["true"] })
        );
    }

    #[test]
    fn every_validation_fallback_names_the_real_default() {
        let invalid = Value::Datetime("1979-05-27T07:32:00Z".parse().expect("a TOML datetime"));
        for spec in specs() {
            match spec.key {
                // These describe a whole document or a preset-owned list.
                ConfigKey::Binding(_) | ConfigKey::Terminal(super::TerminalKey::Shell) => {
                    continue;
                }
                _ => {}
            }
            let error = validate(spec.key, &invalid).expect_err("a datetime is never a setting value");
            let fallback = error.fallback.trim_matches('\'');
            let default = spec.default_text.trim_matches('\'');
            assert!(
                fallback == default,
                "{:?}: fallback {:?} disagrees with the schema default {:?}",
                spec.key,
                error.fallback,
                spec.default_text
            );
        }
    }

    #[test]
    fn every_range_text_matches_its_range_constant() {
        fn range_text(range: (u16, u16)) -> String {
            format!("an integer from {} to {}", range.0, range.1)
        }

        use super::ValidationError;
        use crate::browser::geometry::{ICON_SIZE_RANGE, TILE_HEIGHT_RANGE, TILE_WIDTH_RANGE};
        use crate::config::WHEEL_STEP_RANGE;

        assert_eq!(ValidationError::wheel_step().expected, range_text(WHEEL_STEP_RANGE));
        assert_eq!(ValidationError::browser_tile_width().expected, range_text(TILE_WIDTH_RANGE));
        assert_eq!(ValidationError::browser_tile_height().expected, range_text(TILE_HEIGHT_RANGE));
        assert_eq!(ValidationError::browser_icon_size().expected, range_text(ICON_SIZE_RANGE));
    }

    #[test]
    fn status_bar_values_validate_and_fall_back() {
        use super::{SettingValue, StatusBarKey};

        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Align), &Value::String("center".to_owned())),
            Ok(SettingValue::StatusAlign(crate::config::Alignment::Center))
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Padding), &Value::Integer(4)),
            Ok(SettingValue::Integer(4))
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Padding), &Value::Integer(5)),
            Err(super::ValidationError::status_padding())
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::TransientMs), &Value::Integer(500)),
            Ok(SettingValue::Integer(500))
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Count), &Value::String("selected".to_owned())),
            Ok(SettingValue::CountStyle(crate::config::CountStyle::Selected))
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Position), &Value::String("top".to_owned())),
            Ok(SettingValue::StatusPosition(crate::config::BarPosition::Top))
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Click), &Value::String("clear-selection".to_owned())),
            Ok(SettingValue::StatusClick(crate::config::StatusClick::ClearSelection))
        );
        assert_eq!(
            validate(ConfigKey::StatusBar(StatusBarKey::Surface), &Value::String("raised".to_owned())),
            Ok(SettingValue::StatusSurface(crate::config::StatusSurface::Raised))
        );
        assert!(validate(ConfigKey::StatusBar(StatusBarKey::Align), &Value::Boolean(true)).is_err());
        assert!(validate(ConfigKey::StatusBar(StatusBarKey::Enabled), &Value::String("yes".to_owned())).is_err());
        assert_eq!(super::legacy_key("status-bar", "enabled"), None, "the new section needs no legacy alias");
    }

    #[test]
    fn advanced_values_validate_and_fall_back() {
        use super::{AdvancedKey, SettingValue};

        for enabled in [true, false] {
            assert_eq!(
                validate(ConfigKey::Advanced(AdvancedKey::DebugOverlay), &Value::Boolean(enabled)),
                Ok(SettingValue::Boolean(enabled))
            );
        }
        for (text, corner) in [
            ("top-left", crate::config::OverlayCorner::TopLeft),
            ("top-right", crate::config::OverlayCorner::TopRight),
            ("bottom-left", crate::config::OverlayCorner::BottomLeft),
            ("bottom-right", crate::config::OverlayCorner::BottomRight),
        ] {
            assert_eq!(
                validate(ConfigKey::Advanced(AdvancedKey::DebugOverlayCorner), &Value::String(text.to_owned())),
                Ok(SettingValue::OverlayCorner(corner))
            );
        }
        assert_eq!(
            validate(ConfigKey::Advanced(AdvancedKey::DebugOverlayCorner), &Value::String("middle".to_owned())),
            Err(super::ValidationError::advanced_debug_overlay_corner())
        );
        assert_eq!(
            validate(ConfigKey::Advanced(AdvancedKey::DebugOverlay), &Value::String("yes".to_owned())),
            Err(super::ValidationError::advanced_debug_overlay())
        );
        assert_eq!(super::ValidationError::advanced_debug_overlay_corner().fallback, "'top-right'");
        assert_eq!(super::ValidationError::advanced_debug_overlay().fallback, "false");
    }

    #[test]
    fn the_streamed_loading_spec_is_a_live_performance_choice() {
        use super::{PerformanceKey, SettingValue};

        let spec = specs()
            .find(|spec| spec.key == ConfigKey::Performance(PerformanceKey::StreamedLoading))
            .expect("the streamed-loading spec exists");
        assert_eq!(spec.section, "performance");
        assert_eq!(spec.toml_key, "streamed-loading");
        assert_eq!(spec.default_text, "true");
        assert_eq!(spec.category, SettingsCategory::Performance);
        assert_eq!(spec.kind, SettingKind::Boolean);
        assert_eq!(spec.gate, None);
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::StreamedLoading), &Value::String("yes".to_owned())),
            Err(super::ValidationError::performance_streamed_loading())
        );
        assert_eq!(super::ValidationError::performance_streamed_loading().fallback, "true");
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::StreamedLoading), &Value::Boolean(false)),
            Ok(SettingValue::Boolean(false))
        );
    }

    #[test]
    fn the_windowed_rendering_default_and_fallback_are_on() {
        use super::{BehaviorKey, PerformanceKey, SettingValue};

        let spec = specs()
            .find(|spec| spec.key == ConfigKey::Performance(PerformanceKey::WindowedRendering))
            .expect("the windowed-rendering spec exists");
        assert_eq!(spec.section, "performance");
        assert_eq!(spec.toml_key, "windowed-rendering");
        assert_eq!(spec.default_text, "true");
        assert_eq!(spec.category, SettingsCategory::Performance);
        assert_eq!(spec.kind, SettingKind::Boolean);
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::WindowedRendering), &Value::String("yes".to_owned())),
            Err(super::ValidationError::performance_windowed_rendering())
        );
        assert_eq!(super::ValidationError::performance_windowed_rendering().fallback, "true");
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::WindowedRendering), &Value::Boolean(false)),
            Ok(SettingValue::Boolean(false))
        );

        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::Thumbnails), &Value::String("yes".to_owned())),
            Err(super::ValidationError::performance_thumbnails())
        );
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::ThumbnailFileCap), &Value::Integer(0)),
            Err(super::ValidationError::performance_thumbnail_file_cap())
        );
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::ThumbnailFileCap), &Value::Integer(256)),
            Ok(SettingValue::Integer(256))
        );
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::ThumbnailFileCap), &Value::Integer(257)),
            Err(super::ValidationError::performance_thumbnail_file_cap())
        );
        assert_eq!(super::ValidationError::performance_thumbnail_file_cap().fallback, "25");
        assert_eq!(
            validate(ConfigKey::Behavior(BehaviorKey::SmoothScrolling), &Value::String("yes".to_owned())),
            Err(super::ValidationError::behavior_smooth_scrolling())
        );
        assert_eq!(super::ValidationError::behavior_smooth_scrolling().fallback, "false");
        assert_eq!(
            validate(ConfigKey::Behavior(BehaviorKey::SmoothScrolling), &Value::Boolean(false)),
            Ok(SettingValue::Boolean(false))
        );
        for budget in [0, 800] {
            assert_eq!(
                validate(ConfigKey::Behavior(BehaviorKey::SmoothScrollMs), &Value::Integer(budget)),
                Ok(SettingValue::Integer(budget))
            );
        }
        assert_eq!(
            validate(ConfigKey::Behavior(BehaviorKey::SmoothScrollMs), &Value::Integer(801)),
            Err(super::ValidationError::behavior_smooth_scroll_ms())
        );
        assert_eq!(super::ValidationError::behavior_smooth_scroll_ms().fallback, "160");
        assert_eq!(
            validate(ConfigKey::ThumbnailFit, &Value::String("crop".to_owned())),
            Ok(SettingValue::ThumbnailFit(crate::config::ThumbnailFit::Crop))
        );

        let example = include_str!("../../../config.example.toml");
        assert!(example.contains("\nwindowed-rendering = true"), "the example carries the default");
        assert!(example.contains("\nstreamed-loading = true"), "the example carries the streaming default");
        assert!(example.contains("\nsmooth-scrolling = false"), "the example carries the smooth default");
        assert!(example.contains("\nsmooth-scroll-ms = 160"), "the example carries the budget default");
        assert!(example.contains("\nthumbnails = true"), "the example carries the thumbnail default");
        assert!(example.contains("\nthumbnail-file-cap = 25"), "the example carries the cap default");
        assert!(example.contains("\nthumbnail-fit = \"fit\""), "the example carries the fit default");
        assert!(example.contains("\nicon-cache = \"disk\""), "the example carries the icon cache default");
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::IconCache), &Value::String("off".to_owned())),
            Ok(SettingValue::CacheMode(crate::thumbs::CacheMode::Off))
        );
        assert_eq!(
            validate(ConfigKey::Performance(PerformanceKey::IconCache), &Value::String("sometimes".to_owned())),
            Err(super::ValidationError::performance_icon_cache())
        );

        let path = std::env::temp_dir().join(format!("tfm-performance-{}.toml", std::process::id()));
        std::fs::write(&path, "[performance]\nwindowed-rendering = \"yes\"\n").expect("the invalid config writes");
        let loaded = crate::config::load_startup(Some(&path)).expect("the invalid config falls back");
        let _ = std::fs::remove_file(&path);
        assert!(loaded.config.performance.windowed_rendering(), "the invalid value falls back to on");
        assert_eq!(
            loaded.warnings[0].to_string(),
            "Settings warning: 'performance.windowed-rendering' = 'yes' isn't valid; expected true or false. Using true."
        );
    }

    #[test]
    fn the_folder_icon_toggles_validate() {
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::FolderIcons), &Value::Boolean(true)),
            Ok(super::SettingValue::FolderIcons(true))
        );
        assert_eq!(
            validate(ConfigKey::Sidebar(SidebarKey::FolderIcons), &Value::Boolean(false)),
            Ok(super::SettingValue::FolderIcons(false))
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::FolderIcons), &Value::String("yes".to_owned())),
            Err(super::ValidationError::folder_icons())
        );
        assert_eq!(
            validate(ConfigKey::Sidebar(SidebarKey::FolderIcons), &Value::String("yes".to_owned())),
            Err(super::ValidationError::sidebar_folder_icons())
        );
        assert_eq!(key("file-view", "folder-icons"), Some(ConfigKey::FileView(FileViewKey::FolderIcons)));
        assert_eq!(key("sidebar", "folder-icons"), Some(ConfigKey::Sidebar(SidebarKey::FolderIcons)));
    }

    #[test]
    fn the_search_settings_load_and_validate() {
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::TypeToSearch), &Value::Boolean(true)),
            Ok(super::SettingValue::TypeToSearch(true))
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::SearchArrowNavigation), &Value::Boolean(true)),
            Ok(super::SettingValue::SearchArrowNavigation(true))
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::SearchArrowNavigation), &Value::String("yes".to_owned())),
            Err(super::ValidationError::search_arrow_navigation())
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::RecursiveSearch), &Value::Boolean(false)),
            Ok(super::SettingValue::RecursiveSearch(false))
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::MatchHighlight), &Value::Boolean(true)),
            Ok(super::SettingValue::MatchHighlight(true))
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::HiddenMuted), &Value::Boolean(true)),
            Ok(super::SettingValue::HiddenMuted(true))
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::HiddenMuted), &Value::String("yes".to_owned())),
            Err(super::ValidationError::hidden_muted())
        );
        assert_eq!(
            validate(ConfigKey::FileView(FileViewKey::TypeToSearch), &Value::String("yes".to_owned())),
            Err(super::ValidationError::type_to_search())
        );
        assert_eq!(super::legacy_key("ui", "type-to-search"), Some(ConfigKey::FileView(FileViewKey::TypeToSearch)));
        assert_eq!(
            super::legacy_key("ui", "recursive-search"),
            Some(ConfigKey::FileView(FileViewKey::RecursiveSearch))
        );
    }

    #[test]
    fn the_notification_settings_validate_and_map_the_legacy_alias() {
        use super::{NotificationKey, SettingValue};

        assert_eq!(key("notifications", "duration-ms"), Some(ConfigKey::Notification(NotificationKey::DurationMs)));
        assert_eq!(
            super::legacy_key("ui", "toast-duration-ms"),
            Some(ConfigKey::Notification(NotificationKey::DurationMs))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::DurationMs), &Value::Integer(1000)),
            Ok(SettingValue::Integer(1000))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::DurationMs), &Value::Integer(999)),
            Err(super::ValidationError::notification_duration())
        );
        assert_eq!(super::ValidationError::notification_duration().fallback, "3000");
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Desktop), &Value::String("always".to_owned())),
            Ok(SettingValue::DesktopNoticePolicy(crate::config::DesktopNoticePolicy::Always))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Desktop), &Value::String("sometimes".to_owned())),
            Err(super::ValidationError::notification_desktop())
        );
        assert_eq!(super::ValidationError::notification_desktop().fallback, "'auto'");
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Verbosity), &Value::String("errors".to_owned())),
            Ok(SettingValue::NotificationVerbosity(crate::config::notification::NotificationVerbosity::Errors))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Verbosity), &Value::String("quiet".to_owned())),
            Err(super::ValidationError::notification_verbosity())
        );
        assert_eq!(super::ValidationError::notification_verbosity().fallback, "'all'");
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Position), &Value::String("bottom-left".to_owned())),
            Ok(SettingValue::ToastPosition(crate::config::notification::ToastPosition::BottomLeft))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Position), &Value::String("middle".to_owned())),
            Err(super::ValidationError::notification_position())
        );
        assert_eq!(super::ValidationError::notification_position().fallback, "'top-right'");
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::BarStyle), &Value::String("pipes".to_owned())),
            Ok(SettingValue::BarStyle(crate::config::notification::BarStyle::Pipes))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::BarStyle), &Value::String("dots".to_owned())),
            Err(super::ValidationError::notification_bar_style())
        );
        assert_eq!(super::ValidationError::notification_bar_style().fallback, "'blocks'");
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::ShowIcons), &Value::Boolean(true)),
            Ok(SettingValue::Boolean(true))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::ShowIcons), &Value::String("yes".to_owned())),
            Err(super::ValidationError::notification_show_icons())
        );
        assert_eq!(super::ValidationError::notification_show_icons().fallback, "false");
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Animation), &Value::Boolean(false)),
            Ok(SettingValue::Boolean(false))
        );
        assert_eq!(
            validate(ConfigKey::Notification(NotificationKey::Animation), &Value::String("yes".to_owned())),
            Err(super::ValidationError::notification_animation())
        );
        assert_eq!(super::ValidationError::notification_animation().fallback, "true");
    }

    #[test]
    fn the_loading_delay_setting_loads_and_validates() {
        assert_eq!(
            validate(ConfigKey::Behavior(super::BehaviorKey::LoadingDelayMs), &Value::Integer(0)),
            Ok(super::SettingValue::Integer(0))
        );
        assert_eq!(
            validate(ConfigKey::Behavior(super::BehaviorKey::LoadingDelayMs), &Value::Integer(5000)),
            Ok(super::SettingValue::Integer(5000))
        );
        assert_eq!(
            validate(ConfigKey::Behavior(super::BehaviorKey::LoadingDelayMs), &Value::Integer(5001)),
            Err(super::ValidationError::loading_delay_ms())
        );
        assert_eq!(
            validate(ConfigKey::Behavior(super::BehaviorKey::LoadingDelayMs), &Value::String("fast".to_owned())),
            Err(super::ValidationError::loading_delay_ms())
        );
        let example = include_str!("../../../config.example.toml");
        assert!(example.contains("\nloading-delay-ms = 150"), "the example carries the delay default");
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one test walks every schema spec through the example")]
    fn the_example_config_documents_every_default() {
        let example = include_str!("../../../config.example.toml");
        let table: toml::Table = toml::from_str(example).expect("the example is valid TOML");
        let keys = crate::keys::config::KeyConfig::default();
        for spec in specs() {
            match spec.key {
                ConfigKey::ThemeOverride(key) => {
                    let preset = crate::theme::BUILT_INS
                        .iter()
                        .find(|preset| preset.slug == "tokyonight")
                        .expect("the Tokyo Night preset should exist");
                    let overrides = crate::theme::ThemeOverrides::from_resolved_theme(&preset.dark);
                    let expected = overrides.get(key).expect("the override has a Tokyo Night value").to_hex();
                    let prefix = format!("# {key} = ");
                    let line = example
                        .lines()
                        .map(str::trim_start)
                        .find(|line| line.starts_with(&prefix))
                        .unwrap_or_else(|| panic!("override {key} is documented"));
                    assert!(line.contains(&expected), "override {key} documents {expected}: {line}");
                }
                ConfigKey::Binding(action) => {
                    let expected: Vec<String> = keys
                        .binding_table()
                        .get(action)
                        .iter()
                        .map(|shortcut| {
                            crate::keys::presets::canonical_shortcut(shortcut).expect("default shortcut parses")
                        })
                        .collect();
                    let prefix = format!("# \"{}\" = [", action.command_name());
                    let line = example
                        .lines()
                        .map(str::trim_start)
                        .find(|line| line.starts_with(&prefix))
                        .unwrap_or_else(|| panic!("binding {} is documented", action.command_name()));
                    let list =
                        line.split_once('[').and_then(|(_, rest)| rest.split_once(']')).map_or("", |(list, _)| list);
                    let actual: Vec<String> = list
                        .trim_end_matches(']')
                        .split(',')
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                        .map(|part| {
                            crate::keys::presets::canonical_shortcut(part.trim_matches('"'))
                                .expect("example shortcut parses")
                        })
                        .collect();
                    assert_eq!(actual, expected, "binding {} matches the preset", action.command_name());
                }
                ConfigKey::FileView(FileViewKey::View | FileViewKey::TypeToSearch) => {
                    let commented = format!("# {} = ", spec.toml_key);
                    let line =
                        example.lines().map(str::trim_start).find(|line| line.starts_with(&commented)).unwrap_or_else(
                            || panic!("{}.{} is documented as a preset default", spec.section, spec.toml_key),
                        );
                    let value_text = line.split_once('=').map_or("", |(_, value)| value.trim());
                    let value: Value = format!("{} = {value_text}", spec.toml_key)
                        .parse::<toml::Table>()
                        .expect("the commented value is TOML")
                        .remove(spec.toml_key)
                        .expect("the commented key is present");
                    let default = match spec.kind {
                        SettingKind::Integer => Value::Integer(spec.default_text.parse().expect("integer default")),
                        SettingKind::Boolean => Value::Boolean(spec.default_text.parse().expect("boolean default")),
                        _ => Value::String(spec.default_text.to_owned()),
                    };
                    assert_eq!(value, default, "{}.{} shows its preset default", spec.section, spec.toml_key);
                    validate(spec.key, &value)
                        .unwrap_or_else(|_| panic!("{}.{} is valid", spec.section, spec.toml_key));
                }
                _ => {
                    let value = table
                        .get(spec.section)
                        .and_then(Value::as_table)
                        .and_then(|section| section.get(spec.toml_key))
                        .unwrap_or_else(|| panic!("{}.{} is documented", spec.section, spec.toml_key));
                    let default = match spec.kind {
                        SettingKind::Integer => Value::Integer(spec.default_text.parse().expect("integer default")),
                        SettingKind::Boolean => Value::Boolean(spec.default_text.parse().expect("boolean default")),
                        _ => Value::String(spec.default_text.to_owned()),
                    };
                    assert_eq!(value, &default, "{}.{} shows its default", spec.section, spec.toml_key);
                    validate(spec.key, value).unwrap_or_else(|_| panic!("{}.{} is valid", spec.section, spec.toml_key));
                }
            }
        }
        for (section, value) in &table {
            for name in value.as_table().expect("sections are tables").keys() {
                assert!(key(section, name).is_some(), "{section}.{name} is a supported setting");
            }
        }

        let mut expected_sections: Vec<&str> = Vec::new();
        for section in specs().map(|spec| spec.section) {
            if !expected_sections.contains(&section) {
                expected_sections.push(section);
            }
        }
        let actual_sections: Vec<&str> = example
            .lines()
            .filter_map(|line| line.trim().strip_prefix('[').and_then(|line| line.strip_suffix(']')))
            .collect();
        assert_eq!(actual_sections, expected_sections, "sections follow schema definition order");

        let mut actual_keys: Vec<(&str, String)> = Vec::new();
        let mut section = "";
        for line in example.lines() {
            let trimmed = line.trim();
            if let Some(name) = trimmed.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                section = name;
                continue;
            }
            let content = trimmed.strip_prefix('#').map_or(trimmed, str::trim);
            let Some((key, _)) = content.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_matches('"');
            if !key.is_empty() && !key.contains(' ') {
                actual_keys.push((section, key.to_owned()));
            }
        }
        let expected_keys: Vec<(&str, String)> = expected_sections
            .iter()
            .flat_map(|section| {
                specs()
                    .filter(move |spec| spec.section == *section)
                    .filter(|spec| actual_keys.iter().any(|(seen, key)| *seen == spec.section && key == spec.toml_key))
                    .map(|spec| (spec.section, spec.toml_key.to_owned()))
            })
            .collect();
        assert_eq!(actual_keys, expected_keys, "keys follow schema order inside each section");
    }

    /// A temp file that cleans itself up even if the test panics.
    struct ExampleFile(std::path::PathBuf);

    impl Drop for ExampleFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn the_example_config_loads_without_warnings() {
        let path = std::env::temp_dir().join(format!("tfm-example-{}.toml", std::process::id()));
        let _guard = ExampleFile(path.clone());
        std::fs::write(&path, include_str!("../../../config.example.toml")).expect("the example writes");
        let loaded = crate::config::load_startup(Some(&path)).expect("the example loads");
        assert!(loaded.warnings.is_empty(), "the example loads clean: {:?}", loaded.warnings);
    }

    #[test]
    fn every_schema_override_matches_the_theme_domain() {
        for override_key in crate::theme::ThemeOverrides::keys() {
            assert_eq!(key("appearance", override_key), Some(ConfigKey::ThemeOverride(override_key)));
        }
    }

    #[test]
    fn valid_values_are_converted_to_domain_types() {
        let value = Value::String("github".to_owned());
        assert_eq!(
            validate(ConfigKey::ThemeName, &value),
            Ok(super::SettingValue::ThemeName(ThemeName::parse("github").expect("the built-in theme should parse")))
        );

        let value = Value::String("light".to_owned());
        assert_eq!(validate(ConfigKey::ThemeMode, &value), Ok(super::SettingValue::ThemeMode(ThemeMode::Light)));

        let value = Value::String("outline".to_owned());
        assert_eq!(validate(ConfigKey::UiStyle, &value), Ok(super::SettingValue::UiStyle(UiStyle::Outline)));

        let value = Value::String("outline".to_owned());
        assert_eq!(validate(ConfigKey::IconStyle, &value), Ok(super::SettingValue::IconStyle(IconStyle::Outline)));

        let value = Value::String("alpha-except-floating".to_owned());
        assert_eq!(
            validate(ConfigKey::IconTransparency, &value),
            Ok(super::SettingValue::IconTransparency(IconTransparency::AlphaExceptFloating))
        );

        let value = Value::Boolean(true);
        assert_eq!(validate(ConfigKey::IconMode, &value), Ok(super::SettingValue::IconMode(IconMode::Glyph)));
    }

    #[test]
    fn icon_mode_accepts_every_value_and_legacy_booleans() {
        use super::{SettingValue, validate};

        for (text, mode) in [("raster", IconMode::Raster), ("blocks", IconMode::Blocks), ("glyph", IconMode::Glyph)] {
            let value = Value::String(text.to_owned());
            assert_eq!(validate(ConfigKey::IconMode, &value), Ok(SettingValue::IconMode(mode)), "{text}");
            assert_eq!(mode.as_str(), text);
            assert_eq!(IconMode::parse(text), Some(mode));
        }
        assert_eq!(IconMode::default(), IconMode::Raster);
        assert_eq!(validate(ConfigKey::IconMode, &Value::Boolean(false)), Ok(SettingValue::IconMode(IconMode::Raster)));
        assert_eq!(validate(ConfigKey::IconMode, &Value::Boolean(true)), Ok(SettingValue::IconMode(IconMode::Glyph)));
        assert!(validate(ConfigKey::IconMode, &Value::String("nope".to_owned())).is_err());
        assert_eq!(super::ValidationError::icon_mode().fallback, "'raster'");
    }

    #[test]
    fn transparent_bg_accepts_canonical_names_and_legacy_aliases() {
        use super::{SettingValue, TransparentBg};

        for (text, mode) in [
            ("off", TransparentBg::Off),
            ("force", TransparentBg::Force),
            ("opaque", TransparentBg::Off),
            ("on", TransparentBg::Force),
            ("transparent", TransparentBg::Force),
        ] {
            let value = Value::String(text.to_owned());
            assert_eq!(validate(ConfigKey::TransparentBg, &value), Ok(SettingValue::TransparentBg(mode)), "{text}");
        }
        assert_eq!(
            validate(ConfigKey::TransparentBg, &Value::Boolean(false)),
            Ok(SettingValue::TransparentBg(TransparentBg::Off))
        );
        assert_eq!(
            validate(ConfigKey::TransparentBg, &Value::Boolean(true)),
            Ok(SettingValue::TransparentBg(TransparentBg::Force))
        );
        assert!(validate(ConfigKey::TransparentBg, &Value::String("yes".to_owned())).is_err());
        assert!(validate(ConfigKey::TransparentBg, &Value::Integer(1)).is_err());
    }

    #[test]
    fn shortcut_lists_normalize_aliases_and_flatten_comma_lists() {
        let value = Value::Array(vec![
            Value::String("enter".to_owned()),
            Value::String("esc".to_owned()),
            Value::String("ctrl+a,ctrl+b".to_owned()),
        ]);
        assert_eq!(
            validate(ConfigKey::Binding(crate::keys::action::Action::Quit), &value),
            Ok(super::SettingValue::ShortcutList(vec![
                "enter".to_owned(),
                "escape".to_owned(),
                "ctrl+a".to_owned(),
                "ctrl+b".to_owned(),
            ]))
        );
    }

    #[test]
    fn a_shortcut_list_rejects_an_invalid_shortcut() {
        let key = ConfigKey::Binding(crate::keys::action::Action::Quit);
        for item in ["ctrl+", "not+a+key", "ctrl+a,"] {
            let value = Value::Array(vec![Value::String(item.to_owned())]);
            assert_eq!(validate(key, &value), Err(super::ValidationError::shortcut_list()), "{item}");
        }
        assert_eq!(validate(key, &Value::String("ctrl+q".to_owned())), Err(super::ValidationError::shortcut_list()));
    }
}
