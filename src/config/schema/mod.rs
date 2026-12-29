//! The single schema for supported config settings.

use super::advanced::OverlayCorner;
use super::browser::BrowserView;
use super::notification::{
    BarStyle, DesktopNoticePolicy, NOTIFICATION_DURATION_RANGE, NotificationVerbosity, ToastPosition,
};
use super::status_bar::{Alignment, BarPosition, CountStyle, StatusClick, StatusSurface};
use super::ui::{TransparentBg, UiStyle};
use super::{scrim::ScrimStyle, size_units::SizeUnits};
use crate::browser::geometry::{
    ICON_SIZE_RANGE, LIST_ROW_HEIGHT_RANGE, TILE_GAP_RANGE, TILE_HEIGHT_RANGE, TILE_WIDTH_RANGE, TruncatePosition,
    WrapMode,
};
use crate::browser::{SortDirection, SortMode};
use crate::config::{EntryStyle, InfoMode, MarkdownStyle, STATUS_PADDING_RANGE, TRANSIENT_MS_RANGE, TreeStyle};
use crate::icons::{IconMode, IconStyle};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::theme::{Color, ThemeMode, ThemeName, ThemeOverrides};
use toml::Value;

mod animation;
mod behavior;
mod category;
mod error;
mod file_view;
mod fun;
mod legacy;
mod performance;
mod preview;
mod sidebar;

pub use crate::config::fun::FunKey;
pub use animation::AnimationKey;
pub use behavior::BehaviorKey;
pub use category::SettingsCategory;

use behavior::{
    DOUBLE_CLICK_MS_SPEC, DRAG_THRESHOLD_CELLS_SPEC, LOADING_DELAY_MS_SPEC, PERSIST_UNDO_SPEC, RESIZE_EDGES_SPEC,
    RESTORE_SESSION_SPEC, SMOOTH_SCROLL_MS_SPEC, SMOOTH_SCROLLING_SPEC, WHEEL_STEP_SPEC,
};
pub use error::ValidationError;
pub(crate) use legacy::{legacy_key, legacy_section_rank, legacy_value};
pub use performance::PerformanceKey;
use performance::{
    ARCHIVE_INDEX_CACHE_SPEC, ICON_CACHE_SPEC, STREAMED_LOADING_SPEC, THUMBNAIL_CACHE_SPEC, THUMBNAIL_FILE_CAP_SPEC,
    THUMBNAILS_SPEC, WINDOWED_RENDERING_SPEC, validate_performance,
};
pub use preview::PreviewKey;
pub use sidebar::SidebarKey;
use sidebar::{
    SIDEBAR_ENABLED_SPEC, SIDEBAR_FOLDER_ICONS_SPEC, SIDEBAR_SECTION_TITLES_SPEC, SIDEBAR_SHOW_BOOKMARKS_SPEC,
    SIDEBAR_SHOW_DEVICES_SPEC, SIDEBAR_SHOW_FREE_SPACE_SPEC, SIDEBAR_SHOW_RECENT_SPEC, SIDEBAR_SHOW_STARRED_SPEC,
    SIDEBAR_SHOW_TRASH_SPEC, SIDEBAR_SHOW_USER_DIRS_SPEC, SIDEBAR_TITLE_POSITION_SPEC, SIDEBAR_TITLE_SPEC,
    SIDEBAR_WIDTH_SPEC, validate_sidebar,
};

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
    /// The selected modal scrim style.
    ScrimStyle,
    /// The modal scrim strength in percent.
    ScrimStrength,
    /// The selected icon artwork variant.
    IconStyle,
    /// The selected icon presentation mode.
    IconMode,
    /// The global byte-size display units.
    SizeUnits,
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
    /// One entrance or exit field from `[animations]`.
    Animation(AnimationKey),
    /// One right-click menu behavior from `[context-menu]`.
    ContextMenu(ContextMenuKey),
    /// One post-processing setting from `[fun]`.
    Fun(FunKey),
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
    /// How a thumbnail fills its slot.
    ThumbnailFit,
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
    /// Whether the tab strip is forced visible with one tab.
    TabBar,
    /// Whether two file panes are shown side by side.
    DualPane,
}

/// One embedded-terminal setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalKey {
    /// Whether the terminal drawer can open.
    Enabled,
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
    /// How much detail the diagnostic log keeps.
    LogLevel,
    /// Whether the log console opens at startup.
    LogConsole,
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
    /// Whether toast motion is enabled.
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
    /// A modal scrim style.
    ScrimStyle,
    /// An icon artwork variant.
    IconStyle,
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
    /// A global byte-size display format.
    SizeUnits,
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
    /// An animation slide direction.
    AnimationSlideDir,
    /// An animation easing name.
    AnimationEase,
    /// A debug overlay corner.
    OverlayCorner,
    /// How much detail the diagnostic log keeps.
    LogLevel,
    /// What the preview header shows.
    InfoMode,
    /// How a multi-entry preview shows its entries.
    EntryStyle,
    /// The branch connector style of a folder tree.
    TreeStyle,
    /// How a Markdown preview is mounted.
    MarkdownStyle,
    /// A named keymap preset.
    KeymapPreset,
    /// A post-processing effect.
    PostEffect,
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

#[rustfmt::skip]
const ICON_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconMode, section: "appearance", toml_key: "icon-mode", kind: SettingKind::IconMode,
    label: "Icon mode", category: SettingsCategory::Appearance, default_text: "raster",
    help: "Choose pictures, half blocks, or text symbols.",
    tradeoff: Some("Symbols need a font that has them."),
    presentation: SettingsPresentation::Choice, gate: None,
};

const SCRIM_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ScrimStyle,
    section: "appearance",
    toml_key: "scrim-style",
    kind: SettingKind::ScrimStyle,
    label: "Scrim style",
    category: SettingsCategory::Appearance,
    default_text: "fill",
    help: "Fill paints a translucent layer, dim fades the content, none leaves it clear.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const SCRIM_STRENGTH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ScrimStrength,
    section: "appearance",
    toml_key: "scrim-strength",
    kind: SettingKind::Integer,
    label: "Scrim strength",
    category: SettingsCategory::Appearance,
    default_text: "50",
    help: "How much a modal backdrop darkens, from 0 to 80 percent.",
    tradeoff: Some("Fill overlays the workspace; dim fades the content itself."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::ScrimStyle, allowed: &["fill", "dim"] }),
};

const SIZE_UNITS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::SizeUnits,
    section: "appearance",
    toml_key: "size-units",
    kind: SettingKind::SizeUnits,
    label: "Size units",
    category: SettingsCategory::Appearance,
    default_text: "compact",
    help: "Show sizes as 43.2G, 43.2 GiB, 43.2 GB, or exact bytes.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const TERMINAL_ENABLED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Terminal(TerminalKey::Enabled),
    section: "terminal",
    toml_key: "enabled",
    kind: SettingKind::Boolean,
    label: "Terminal",
    category: SettingsCategory::Terminal,
    default_text: "true",
    help: "Allow the terminal drawer to open.",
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::Terminal(TerminalKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::StatusBar(StatusBarKey::Enabled), allowed: &["true"] }),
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
    label: "Toast motion",
    category: SettingsCategory::Notifications,
    default_text: "true",
    help: "Slide a new toast in and fade it out; off applies every final position at once.",
    tradeoff: None,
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
    help: "Choose the TfM, Explorer, Finder, Nautilus, Dolphin, Thunar, or Yazi shortcuts.",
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

const LOG_LEVEL_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Advanced(AdvancedKey::LogLevel),
    section: "advanced",
    toml_key: "log-level",
    kind: SettingKind::LogLevel,
    label: "Log level",
    category: SettingsCategory::Advanced,
    default_text: "off",
    help: "Write diagnostics to tfm.log: off, error, warn, info, or debug.",
    tradeoff: Some("Debug grows the file fast; it rotates at 5 MiB."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

const LOG_CONSOLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Advanced(AdvancedKey::LogConsole),
    section: "advanced",
    toml_key: "log-console",
    kind: SettingKind::Boolean,
    label: "Console",
    category: SettingsCategory::Advanced,
    default_text: "false",
    help: "Show the log console.",
    tradeoff: Some("The console takes the keyboard until you close it with Escape."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate {
        key: ConfigKey::Advanced(AdvancedKey::LogLevel),
        allowed: &["error", "warn", "info", "debug"],
    }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    gate: Some(SettingGate { key: ConfigKey::ContextMenu(ContextMenuKey::Enabled), allowed: &["true"] }),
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
    ICON_MODE_SPEC,
    SCRIM_STYLE_SPEC,
    SCRIM_STRENGTH_SPEC,
    SIZE_UNITS_SPEC,
    file_view::FILE_VIEW_VIEW_SPEC,
    file_view::FILE_VIEW_SHOW_HIDDEN_SPEC,
    file_view::FILE_VIEW_SORT_SPEC,
    file_view::FILE_VIEW_SORT_DIRECTION_SPEC,
    file_view::FILE_VIEW_ZOOM_SPEC,
    file_view::FILE_VIEW_WRAP_SPEC,
    file_view::FILE_VIEW_TRUNCATE_SPEC,
    file_view::FILE_VIEW_TILE_WIDTH_SPEC,
    file_view::FILE_VIEW_TILE_HEIGHT_SPEC,
    file_view::FILE_VIEW_GAP_SPEC,
    file_view::FILE_VIEW_ICON_SIZE_SPEC,
    file_view::FILE_VIEW_THUMBNAIL_FIT_SPEC,
    file_view::FILE_VIEW_LIST_ROW_HEIGHT_SPEC,
    file_view::FILE_TYPE_TO_SEARCH_SPEC,
    file_view::FILE_SEARCH_ARROW_NAVIGATION_SPEC,
    file_view::FILE_RECURSIVE_SEARCH_SPEC,
    file_view::FILE_MATCH_HIGHLIGHT_SPEC,
    file_view::FILE_HIDDEN_FOLDER_MUTED_SPEC,
    file_view::FILE_FOLDER_ICONS_SPEC,
    file_view::FILE_TAB_BAR_SPEC,
    file_view::FILE_DUAL_PANE_SPEC,
    SIDEBAR_ENABLED_SPEC,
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
    SIDEBAR_SHOW_FREE_SPACE_SPEC,
    preview::WIDTH_SPEC,
    preview::ENABLED_SPEC,
    preview::WRAP_SPEC,
    preview::LINE_NUMBERS_SPEC,
    preview::MARKDOWN_STYLE_SPEC,
    preview::INFO_SPEC,
    preview::INFO_DETAILS_SPEC,
    preview::DIVIDER_SPEC,
    preview::ENTRY_STYLE_SPEC,
    preview::FOLDER_SUMMARY_SPEC,
    preview::TREE_STYLE_SPEC,
    preview::TREE_CONNECTOR_COLOR_SPEC,
    preview::FOLDER_ICONS_SPEC,
    TERMINAL_ENABLED_SPEC,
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
    RESTORE_SESSION_SPEC,
    RESIZE_EDGES_SPEC,
    PERSIST_UNDO_SPEC,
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
    LOG_LEVEL_SPEC,
    LOG_CONSOLE_SPEC,
    fun::FUN_POST_PROCESSING_SPEC,
    fun::FUN_ANIMATED_EFFECT_SPEC,
    fun::FUN_INTENSITY_SPEC,
];

/// Visit every supported setting in schema order.
pub fn specs() -> impl Iterator<Item = SettingSpec> + Clone {
    BASE_SPECS
        .iter()
        .copied()
        .chain(animation::specs())
        .chain(ThemeOverrides::keys().map(override_spec))
        .chain(Action::all().map(binding_spec))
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
        ConfigKey::ScrimStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::scrim_style());
            };
            ScrimStyle::parse(text).map(SettingValue::ScrimStyle).map_err(|_| ValidationError::scrim_style())
        }
        ConfigKey::ScrimStrength => {
            validate_size(value, crate::config::SCRIM_STRENGTH_RANGE, ValidationError::scrim_strength)
        }
        ConfigKey::IconStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::icon_style());
            };
            IconStyle::parse(text).map(SettingValue::IconStyle).ok_or_else(ValidationError::icon_style)
        }
        #[rustfmt::skip]
        ConfigKey::IconMode => match value {
            Value::Boolean(enabled) => Ok(SettingValue::IconMode(if *enabled { IconMode::Glyph } else { IconMode::Raster })),
            Value::String(text) => IconMode::parse(text).map(SettingValue::IconMode).ok_or_else(ValidationError::icon_mode),
            _ => Err(ValidationError::icon_mode()),
        },
        ConfigKey::SizeUnits => validate_size_units(value),
        ConfigKey::ThemeOverride(_) => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::color());
            };
            Color::parse(text).map(SettingValue::Color).map_err(|_| ValidationError::color())
        }
        ConfigKey::Sidebar(sidebar_key) => validate_sidebar(sidebar_key, value),
        ConfigKey::FileView(browser_key) => validate_browser(browser_key, value),
        ConfigKey::Behavior(behavior_key) => behavior::validate(behavior_key, value),
        ConfigKey::Terminal(terminal_key) => validate_terminal(terminal_key, value),
        ConfigKey::Preview(preview_key) => preview::validate(preview_key, value),
        ConfigKey::StatusBar(status_key) => validate_status_bar(status_key, value),
        ConfigKey::Advanced(advanced_key) => validate_advanced(advanced_key, value),
        ConfigKey::Performance(performance_key) => validate_performance(performance_key, value),
        ConfigKey::Notification(notification_key) => validate_notification(notification_key, value),
        ConfigKey::Animation(animation_key) => animation::validate(animation_key, value),
        ConfigKey::ContextMenu(context_key) => validate_context_menu(context_key, value),
        ConfigKey::Fun(fun_key) => fun::validate(fun_key, value),
        ConfigKey::KeymapPreset => validate_keymap_preset(value),
        ConfigKey::Binding(_) => validate_shortcut_list(value),
    }
}

fn validate_size_units(value: &Value) -> Result<SettingValue, ValidationError> {
    value.as_str().and_then(SizeUnits::parse).map(SettingValue::SizeUnits).ok_or_else(ValidationError::size_units)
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
        AdvancedKey::LogLevel => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::advanced_log_level());
            };
            crate::log::Level::parse(text).map(SettingValue::LogLevel).ok_or_else(ValidationError::advanced_log_level)
        }
        AdvancedKey::LogConsole => match value.as_bool() {
            Some(open) => Ok(SettingValue::Boolean(open)),
            None => Err(ValidationError::advanced_log_console()),
        },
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
        NotificationKey::Animation => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::notification_animation()),
        },
        NotificationKey::ShowIcons => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::notification_show_icons()),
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
        TerminalKey::Enabled => validate_terminal_flag(value, ValidationError::terminal_enabled),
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

#[allow(clippy::too_many_lines, reason = "one exhaustive dispatch over every file-view key")]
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
                Ok(level)
                    if (crate::browser::geometry::ZOOM_MIN..=crate::browser::geometry::ZOOM_MAX).contains(&level) =>
                {
                    Ok(SettingValue::Zoom(level))
                }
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
        FileViewKey::ThumbnailFit => value
            .as_str()
            .and_then(|text| super::browser::ThumbnailFit::parse(text).ok())
            .map(SettingValue::ThumbnailFit)
            .ok_or_else(ValidationError::thumbnail_fit),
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
        FileViewKey::TabBar => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::tab_bar());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        FileViewKey::DualPane => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::dual_pane());
            };
            Ok(SettingValue::Boolean(enabled))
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
    /// A validated modal scrim style.
    ScrimStyle(ScrimStyle),
    /// A validated icon artwork variant.
    IconStyle(IconStyle),
    /// A validated thumbnail fit.
    ThumbnailFit(super::browser::ThumbnailFit),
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
    /// A validated global byte-size display format.
    SizeUnits(SizeUnits),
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
    /// A validated animation field value.
    Animation(crate::config::animation::AnimationValue),
    /// A validated debug overlay corner.
    OverlayCorner(OverlayCorner),
    /// A validated diagnostic log level.
    LogLevel(crate::log::Level),
    /// A validated preview header mode.
    InfoMode(InfoMode),
    /// A validated entry style.
    EntryStyle(EntryStyle),
    /// A validated folder tree connector style.
    TreeStyle(TreeStyle),
    /// A validated Markdown preview style.
    MarkdownStyle(MarkdownStyle),
    /// A validated boolean.
    Boolean(bool),
    /// A validated integer size.
    Integer(i64),
    /// A validated keymap preset.
    KeymapPreset(KeymapPreset),
    /// A validated post-processing effect.
    PostEffect(crate::config::PostEffect),
    /// A validated list of shortcut strings.
    ShortcutList(Vec<String>),
    /// Free text for the shell override.
    TerminalShell(String),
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
    use crate::config::animation::{AnimationField, AnimationSurface};
    use crate::config::ui::UiStyle;
    use crate::icons::{IconMode, IconStyle};
    use crate::theme::{ThemeMode, ThemeName};
    use toml::Value;

    #[test]
    fn the_schema_contains_every_supported_setting_and_flat_override() {
        let rows: Vec<_> = specs().collect();
        assert_eq!(rows.len(), 317);
        assert_eq!(rows[0].key, ConfigKey::ThemeName);
        assert_eq!(rows[1].key, ConfigKey::ThemeMode);
        assert_eq!(rows[2].key, ConfigKey::UiStyle);
        assert_eq!(rows[3].key, ConfigKey::TransparentBg);
        assert_eq!(rows[4].key, ConfigKey::IconStyle);
        assert_eq!(rows[5].key, ConfigKey::IconMode);
        assert_eq!(rows[6].key, ConfigKey::ScrimStyle);
        assert_eq!(rows[7].key, ConfigKey::ScrimStrength);
        assert_eq!(rows[8].key, ConfigKey::SizeUnits);
        assert_eq!(rows[9].key, ConfigKey::FileView(FileViewKey::View));
        assert_eq!(rows[1].kind, SettingKind::ThemeMode);
        assert_eq!(rows[1].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[2].kind, SettingKind::UiStyle);
        assert_eq!(rows[2].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[3].kind, SettingKind::TransparentBg);
        assert_eq!(rows[3].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[6].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[7].kind, SettingKind::Integer);
        assert_eq!(rows[8].kind, SettingKind::SizeUnits);
        assert_eq!(rows[9].kind, SettingKind::BrowserView);
        assert_eq!(rows[20].kind, SettingKind::ThumbnailFit);
        assert_eq!(rows[20].presentation, SettingsPresentation::Choice);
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

        // Every animation surface field is a row, except the directory bar's
        // eight aliases of the top-bar spec, plus the global animation ceiling.
        assert_eq!(rows.len(), 199);
        assert_eq!(rows[0].label, "Theme");
        assert_eq!(rows[1].label, "Theme mode");
        assert_eq!(rows[2].label, "UI style");
        assert_eq!(rows[3].label, "Transparent background");
        assert_eq!(rows[4].label, "Icon style");
        assert_eq!(rows[5].label, "Icon mode");
        assert_eq!(rows[6].label, "Scrim style");
        assert_eq!(rows[7].label, "Scrim strength");
        assert_eq!(rows[41].label, "Devices");
        assert_eq!(rows[42].label, "Free space");
        assert_eq!(rows[10].label, "Show hidden");
        assert_eq!(rows[11].label, "Sort");
        assert_eq!(rows[12].label, "Sort direction");
        assert_eq!(rows[13].label, "Zoom");
        assert_eq!(rows[8].label, "Size units");
        assert_eq!(rows[9].label, "View");
        assert_eq!(rows[14].label, "Name wrap");
        assert_eq!(rows[15].label, "Ellipsis position");
        assert_eq!(rows[16].label, "Tile width");
        assert_eq!(rows[17].label, "Tile height");
        assert_eq!(rows[18].label, "Tile gap");
        assert_eq!(rows[19].label, "Icon size");
        assert_eq!(rows[20].label, "Thumbnail fit");
        assert_eq!(rows[21].label, "List row height");
        assert_eq!(rows[22].label, "Type to search");
        assert_eq!(rows[23].label, "Navigate during search");
        assert_eq!(rows[24].label, "Recursive search");
        assert_eq!(rows[25].label, "Match highlight");
        assert_eq!(rows[26].label, "Muted hidden items");
        assert_eq!(rows[27].label, "Folder icons");
        assert_eq!(rows[29].label, "Dual pane");
        assert_eq!(rows[30].label, "Sidebar");
        assert_eq!(rows[31].label, "Sidebar width");
        assert_eq!(rows[32].label, "Section titles");
        assert_eq!(rows[33].label, "Title");
        assert_eq!(rows[34].label, "Folder icons");
        assert_eq!(rows[35].label, "Title position");
        assert_eq!(rows[36].label, "Recent");
        assert_eq!(rows[37].label, "Starred");
        assert_eq!(rows[38].label, "Trash");
        assert_eq!(rows[39].label, "User folders");
        assert_eq!(rows[40].label, "Bookmarks");
        assert_eq!(rows[41].label, "Devices");

        assert_eq!(rows[43].label, "Preview width");
        assert_eq!(rows[44].label, "Preview");
        assert_eq!(rows[45].label, "Preview wrap");
        assert_eq!(rows[46].label, "Line numbers");
        assert_eq!(rows[47].label, "Markdown style");
        assert_eq!(rows[48].label, "Header");
        assert_eq!(rows[49].label, "Header details");
        assert_eq!(rows[50].label, "Header divider");
        assert_eq!(rows[51].label, "Entry style");
        assert_eq!(rows[52].label, "Folder summary");
        assert_eq!(rows[53].label, "Tree style");
        assert_eq!(rows[54].label, "Tree connector color");
        assert_eq!(rows[55].label, "Folder icons");
        assert_eq!(rows[56].label, "Terminal");
        assert_eq!(rows[57].label, "Height");
        assert_eq!(rows[58].label, "Inside file view");
        assert_eq!(rows[59].label, "Scrollback");
        assert_eq!(rows[60].label, "Theme sync");
        assert_eq!(rows[61].label, "Keep on exit");
        assert_eq!(rows[62].label, "Paste on drop");
        assert_eq!(rows[63].label, "Open at home");
        assert_eq!(rows[64].label, "Status bar");
        assert_eq!(rows[65].label, "Alignment");
        assert_eq!(rows[66].label, "Padding");
        assert_eq!(rows[67].label, "Surface");
        assert_eq!(rows[68].label, "Count");
        assert_eq!(rows[69].label, "Show size");
        assert_eq!(rows[70].label, "Show hidden count");
        assert_eq!(rows[71].label, "Show breakdown");
        assert_eq!(rows[72].label, "Show sort");
        assert_eq!(rows[73].label, "Show view");
        assert_eq!(rows[74].label, "Click action");
        assert_eq!(rows[75].label, "Position");
        assert_eq!(rows[76].label, "Transient messages");
        assert_eq!(rows[77].label, "Transient duration");
        assert_eq!(rows[78].label, "Navigation messages");
        assert_eq!(rows[79].label, "Double-click window");
        assert_eq!(rows[80].label, "Drag threshold");
        assert_eq!(rows[81].label, "Loading delay");
        assert_eq!(rows[82].label, "Wheel step");
        assert_eq!(rows[83].label, "Smooth scrolling");
        assert_eq!(rows[84].label, "Smooth scroll duration");
        assert_eq!(rows[85].label, "Restore session");
        assert_eq!(rows[86].label, "Mouse resize");
        assert_eq!(rows[87].label, "Persistent undo");
        assert_eq!(rows[88].label, "Toast duration");
        assert_eq!(rows[89].label, "Verbosity");
        assert_eq!(rows[90].label, "Desktop notices");
        assert_eq!(rows[91].label, "Toast position");
        assert_eq!(rows[92].label, "Progress bar");
        assert_eq!(rows[93].label, "Show icons");
        assert_eq!(rows[95].label, "Keymap preset");
        assert_eq!(rows[96].label, "Right-click menus");
        assert_eq!(rows[97].label, "Show icons");
        assert_eq!(rows[98].label, "Show shortcut hints");
        assert_eq!(rows[99].label, "Count items in labels");
        assert_eq!(rows[100].label, "Show target header");
        assert_eq!(rows[101].label, "Show Customize row");
        assert_eq!(rows[102].label, "Type-ahead");
        assert_eq!(rows[103].label, "Animate reordering");
        assert_eq!(rows[104].label, "Reorder length");
        assert_eq!(rows[105].label, "Windowed rendering");
        assert_eq!(rows[106].label, "Streamed loading");
        assert_eq!(rows[107].label, "Thumbnails");
        assert_eq!(rows[108].label, "Thumbnail file cap");
        assert_eq!(rows[109].label, "Thumbnail cache");
        assert_eq!(rows[110].label, "Icon cache");
        assert_eq!(rows[111].label, "Archive index cache");
        assert_eq!(rows[112].label, "Debug overlay");
        assert_eq!(rows[113].label, "Corner");
        assert!(rows[..9].iter().all(|row| row.category == SettingsCategory::Appearance));
        assert!(rows[9..30].iter().all(|row| row.category == SettingsCategory::FileView));
        assert!(rows[30..43].iter().all(|row| row.category == SettingsCategory::Sidebar));
        assert!(rows[43..56].iter().all(|row| row.category == SettingsCategory::Preview));
        assert!(rows[56..64].iter().all(|row| row.category == SettingsCategory::Terminal));
        assert!(rows[64..79].iter().all(|row| row.category == SettingsCategory::StatusBar));
        assert!(rows[79..88].iter().all(|row| row.category == SettingsCategory::Behavior));
        assert!(rows[88..95].iter().all(|row| row.category == SettingsCategory::Notifications));
        assert_eq!(rows[95].category, SettingsCategory::Keys);
        assert!(rows[96..105].iter().all(|row| row.category == SettingsCategory::ContextMenu));
        assert!(rows[105..112].iter().all(|row| row.category == SettingsCategory::Performance));
        assert!(rows[112..116].iter().all(|row| row.category == SettingsCategory::Advanced));
        assert!(rows[116..119].iter().all(|row| row.category == SettingsCategory::Fun));
        assert_eq!(rows[119..].len(), 80, "the directory-bar aliases are hidden");
        assert!(rows[119..].iter().all(|row| row.category == SettingsCategory::Animations));
        assert_eq!(
            rows.iter().filter(|row| row.category == SettingsCategory::Performance).count(),
            7,
            "the performance category carries windowing, streaming, three thumbnail keys, the icon cache, and the archive index cache"
        );
        assert_eq!(rows[0].help, "Pick a theme, or System to match your terminal.");
        assert_eq!(rows[1].help, "Choose dark or light, or let the terminal decide.");
        assert_eq!(rows[2].help, "Choose solid or outlined surfaces.");
        assert_eq!(rows[3].help, "Show your terminal background behind the app; off keeps the set color.");
        assert_eq!(rows[6].help, "Fill paints a translucent layer, dim fades the content, none leaves it clear.");
        assert_eq!(rows[7].help, "How much a modal backdrop darkens, from 0 to 80 percent.");
        assert_eq!(rows[4].help, "Choose filled or outline icon artwork.");
        assert_eq!(rows[5].help, "Choose pictures, half blocks, or text symbols.");
        assert_eq!(rows[20].help, "Fit shows it all, crop fills the box, stretch distorts.");
        assert_eq!(rows[23].help, "Arrow keys move the highlight while the search box is open, not the text cursor.");
        assert_eq!(rows[26].help, "Dim dotfiles and their icons.");
        assert_eq!(rows[27].help, "Show identity, lock, and link artwork on folder tiles.");
        assert_eq!(rows[34].help, "Show the icon for each user folder.");
        assert_eq!(rows[88].help, "Milliseconds a toast stays, from 1000 to 10000.");
        assert_eq!(rows[89].help, "Show every toast, results only, or errors only. Errors always show.");
        assert_eq!(rows[90].help, "Send a desktop notice when the terminal is unfocused: auto, always, or off.");
        assert_eq!(rows[91].help, "Anchor the toast stack in a corner: top or bottom, left or right.");
        assert_eq!(rows[92].help, "Pick the progress bar glyphs; the percent shows whenever the total is known.");
        assert_eq!(rows[93].help, "Show a level icon on each toast; off colors the sentence by level.");
        assert_eq!(rows[96].help, "Open the menu on right click.");
        assert_eq!(rows[105].help, "Draw only the visible rows plus a few more.");
        assert_eq!(rows[106].help, "Show files and search results page by page as they arrive.");
        assert_eq!(
            rows[81].help,
            "Delay before the loading screen appears, from 0 to 5000; 0 shows it at once and a large value keeps the old listing."
        );
        assert_eq!(rows[83].help, "Glide wheel notches and focus reveals instead of jumping.");
        assert_eq!(rows[84].help, "How long a scroll takes to settle, from 0 to 800; 0 is instant.");
        assert_eq!(rows[107].help, "Show image and video thumbnails instead of icons.");
        assert_eq!(rows[108].help, "Largest file in MiB that still gets a thumbnail, from 1 to 256.");
        assert_eq!(rows[109].help, "Keep ready thumbnails off, in memory, or on disk across restarts.");
        assert_eq!(rows[110].help, "Keep drawn icons off, in memory, or on disk across restarts.");
        assert_eq!(rows[111].help, "Keep a browsed archive's file list off or in memory.");
        assert_eq!(rows[112].help, "Show frame statistics. Redraws once a second while idle.");
        assert_eq!(rows[113].help, "Choose where the panel sits.");
        assert!(rows[83].tradeoff.is_some());
        assert!(rows[84].tradeoff.is_some());
        assert!(rows[88].tradeoff.is_some());
        assert!(rows[89].tradeoff.is_none());
        assert!(rows[90].tradeoff.is_some());
        assert!(rows[91].tradeoff.is_none());
        assert!(rows[92].tradeoff.is_none());
        assert!(rows[93].tradeoff.is_none());
        assert!(rows[95].tradeoff.is_some());
        assert!(rows[105].tradeoff.is_some());
        assert!(rows[106].tradeoff.is_some());
        assert!(rows[107].tradeoff.is_some());
        assert!(rows[108].tradeoff.is_some());
        assert!(rows[109].tradeoff.is_some());
        assert!(rows[110].tradeoff.is_some());
        assert!(rows[111].tradeoff.is_some());
        assert!(rows[112].tradeoff.is_some());
        assert!(rows[113].tradeoff.is_none());
        assert!(rows[..5].iter().all(|row| row.tradeoff.is_none()));
        assert!(rows[5].tradeoff.is_some());
        assert!(rows[7].tradeoff.is_some());
        assert!(rows[20].tradeoff.is_none());
        assert!(rows[23].tradeoff.is_some());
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
            gate(ConfigKey::FileView(FileViewKey::Zoom)),
            Some(SettingGate { key: ConfigKey::FileView(FileViewKey::View), allowed: &["grid"] })
        );
        assert_eq!(
            gate(ConfigKey::FileView(FileViewKey::ThumbnailFit)),
            Some(SettingGate { key: ConfigKey::Performance(super::PerformanceKey::Thumbnails), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::FileView(FileViewKey::HiddenMuted)),
            Some(SettingGate { key: ConfigKey::FileView(FileViewKey::ShowHidden), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::ScrimStrength),
            Some(SettingGate { key: ConfigKey::ScrimStyle, allowed: &["fill", "dim"] })
        );
        assert_eq!(
            gate(ConfigKey::Sidebar(SidebarKey::TitlePosition)),
            Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::SectionTitles), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::Sidebar(SidebarKey::FolderIcons)),
            Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::Preview(super::PreviewKey::Enabled)), None);
        assert_eq!(
            gate(ConfigKey::Preview(super::PreviewKey::Width)),
            Some(SettingGate { key: ConfigKey::Preview(super::PreviewKey::Enabled), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::Preview(super::PreviewKey::FolderSummary)),
            Some(SettingGate { key: ConfigKey::Preview(super::PreviewKey::EntryStyle), allowed: &["tree"] })
        );
        assert_eq!(gate(ConfigKey::Terminal(super::TerminalKey::Enabled)), None);
        assert_eq!(
            gate(ConfigKey::Terminal(super::TerminalKey::Height)),
            Some(SettingGate { key: ConfigKey::Terminal(super::TerminalKey::Enabled), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::StatusBar(super::StatusBarKey::Enabled)), None);
        assert_eq!(
            gate(ConfigKey::StatusBar(super::StatusBarKey::Align)),
            Some(SettingGate { key: ConfigKey::StatusBar(super::StatusBarKey::Enabled), allowed: &["true"] })
        );
        assert_eq!(
            gate(ConfigKey::Sidebar(SidebarKey::ShowFreeSpace)),
            Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] })
        );
        assert_eq!(gate(ConfigKey::SizeUnits), None);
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
        assert_eq!(gate(ConfigKey::KeymapPreset), None);
        assert_eq!(gate(ConfigKey::ContextMenu(super::ContextMenuKey::Enabled)), None);
        for key in [
            super::ContextMenuKey::ShowShortcuts,
            super::ContextMenuKey::LabelCounts,
            super::ContextMenuKey::ShowHeader,
            super::ContextMenuKey::ShowCustomizeRow,
            super::ContextMenuKey::TypeAhead,
            super::ContextMenuKey::AnimateReorder,
        ] {
            assert_eq!(
                gate(ConfigKey::ContextMenu(key)),
                Some(SettingGate { key: ConfigKey::ContextMenu(super::ContextMenuKey::Enabled), allowed: &["true"] }),
                "{key:?}"
            );
        }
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
        let animation = |surface, field| ConfigKey::Animation(super::AnimationKey::new(surface, field));
        assert_eq!(gate(animation(AnimationSurface::Files, AnimationField::Enabled)), None);
        assert_eq!(
            gate(animation(AnimationSurface::Files, AnimationField::Fade)),
            Some(SettingGate { key: animation(AnimationSurface::Files, AnimationField::Enabled), allowed: &["true"] })
        );
        assert_eq!(
            gate(animation(AnimationSurface::Terminal, AnimationField::Fade)),
            None,
            "terminal rows stay visible with their ignored-setting help"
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
        assert_eq!(
            super::legacy_key("status-bar", "size-format"),
            Some(ConfigKey::SizeUnits),
            "the old status-bar format moved to appearance"
        );
        assert_eq!(
            super::legacy_value(ConfigKey::SizeUnits, &Value::String("human".to_owned())),
            Value::String("compact".to_owned())
        );
        assert_eq!(
            super::legacy_value(ConfigKey::SizeUnits, &Value::String("bytes".to_owned())),
            Value::String("bytes".to_owned())
        );
    }

    #[test]
    fn size_units_validate_and_fall_back_to_compact() {
        use super::{SettingValue, validate};

        for (text, units) in [
            ("compact", crate::config::SizeUnits::Compact),
            ("binary", crate::config::SizeUnits::Binary),
            ("decimal", crate::config::SizeUnits::Decimal),
            ("bytes", crate::config::SizeUnits::Bytes),
        ] {
            assert_eq!(
                validate(ConfigKey::SizeUnits, &Value::String(text.to_owned())),
                Ok(SettingValue::SizeUnits(units))
            );
        }
        assert_eq!(
            validate(ConfigKey::SizeUnits, &Value::String("human".to_owned())),
            Err(super::ValidationError::size_units())
        );
        assert_eq!(super::ValidationError::size_units().fallback, "'compact'");
        assert_eq!(validate(ConfigKey::SizeUnits, &Value::Boolean(true)), Err(super::ValidationError::size_units()));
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
        for level in [
            crate::log::Level::Off,
            crate::log::Level::Error,
            crate::log::Level::Warn,
            crate::log::Level::Info,
            crate::log::Level::Debug,
        ] {
            assert_eq!(
                validate(ConfigKey::Advanced(AdvancedKey::LogLevel), &Value::String(level.as_str().to_owned())),
                Ok(SettingValue::LogLevel(level))
            );
        }
        assert_eq!(
            validate(ConfigKey::Advanced(AdvancedKey::LogLevel), &Value::String("trace".to_owned())),
            Err(super::ValidationError::advanced_log_level())
        );
        assert_eq!(
            validate(ConfigKey::Advanced(AdvancedKey::LogLevel), &Value::Boolean(true)),
            Err(super::ValidationError::advanced_log_level())
        );
        for open in [true, false] {
            assert_eq!(
                validate(ConfigKey::Advanced(AdvancedKey::LogConsole), &Value::Boolean(open)),
                Ok(SettingValue::Boolean(open))
            );
        }
        assert_eq!(
            validate(ConfigKey::Advanced(AdvancedKey::LogConsole), &Value::String("yes".to_owned())),
            Err(super::ValidationError::advanced_log_console())
        );
        assert_eq!(super::ValidationError::advanced_debug_overlay_corner().fallback, "'top-right'");
        assert_eq!(super::ValidationError::advanced_debug_overlay().fallback, "false");
        assert_eq!(super::ValidationError::advanced_log_level().fallback, "'off'");
        assert_eq!(super::ValidationError::advanced_log_console().fallback, "false");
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
            validate(ConfigKey::FileView(FileViewKey::ThumbnailFit), &Value::String("crop".to_owned())),
            Ok(SettingValue::ThumbnailFit(crate::config::ThumbnailFit::Crop))
        );

        let example = include_str!("../../../config.example.toml");
        assert!(example.contains("\nsize-units = \"compact\""), "the example carries the size-units default");
        assert!(example.contains("\nshow-free-space = false"), "the example carries the free-space default");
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
    fn the_scrim_settings_validate_and_map_the_legacy_aliases() {
        use super::{SettingValue, ValidationError};
        use crate::config::ScrimStyle;

        for (text, style) in [("fill", ScrimStyle::Fill), ("dim", ScrimStyle::Dim), ("none", ScrimStyle::None)] {
            assert_eq!(
                validate(ConfigKey::ScrimStyle, &Value::String(text.to_owned())),
                Ok(SettingValue::ScrimStyle(style)),
                "{text} parses"
            );
        }
        assert_eq!(
            validate(ConfigKey::ScrimStyle, &Value::String("blur".to_owned())),
            Err(ValidationError::scrim_style())
        );
        for strength in [0, 35, 80] {
            assert_eq!(
                validate(ConfigKey::ScrimStrength, &Value::Integer(strength)),
                Ok(SettingValue::Integer(strength))
            );
        }
        assert_eq!(validate(ConfigKey::ScrimStrength, &Value::Integer(81)), Err(ValidationError::scrim_strength()));
        assert_eq!(
            validate(ConfigKey::ScrimStrength, &Value::String("half".to_owned())),
            Err(ValidationError::scrim_strength())
        );
        assert_eq!(super::legacy_key("ui", "scrim"), Some(ConfigKey::ScrimStyle), "the old style key maps");
        assert_eq!(super::legacy_key("ui", "scrim-dim"), Some(ConfigKey::ScrimStrength), "the old strength key maps");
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
        assert_eq!(super::legacy_key("ui", "tab-bar"), Some(ConfigKey::FileView(FileViewKey::TabBar)));
        assert_eq!(super::legacy_key("ui", "dual-pane"), Some(ConfigKey::FileView(FileViewKey::DualPane)));
        assert_eq!(
            super::legacy_key("ui", "restore-session"),
            Some(ConfigKey::Behavior(super::BehaviorKey::RestoreSession))
        );
        assert_eq!(super::legacy_key("ui", "persist-undo"), Some(ConfigKey::Behavior(super::BehaviorKey::PersistUndo)));
        assert_eq!(
            validate(ConfigKey::Behavior(super::BehaviorKey::PersistUndo), &Value::Boolean(true)),
            Ok(super::SettingValue::Boolean(true))
        );
        assert_eq!(
            validate(ConfigKey::Behavior(super::BehaviorKey::PersistUndo), &Value::String("yes".to_owned())),
            Err(super::ValidationError::persist_undo())
        );
        assert_eq!(super::ValidationError::persist_undo().fallback, "false");
        assert_eq!(
            super::legacy_key("ui", "recursive-search"),
            Some(ConfigKey::FileView(FileViewKey::RecursiveSearch))
        );
    }

    #[test]
    fn legacy_ui_and_theme_keys_follow_the_section_they_moved_to() {
        assert_eq!(super::legacy_key("ui", "tile-width"), Some(ConfigKey::FileView(FileViewKey::TileWidth)));
        assert_eq!(super::legacy_key("ui", "list-row-height"), Some(ConfigKey::FileView(FileViewKey::ListRowHeight)));
        assert_eq!(super::legacy_key("ui", "view-mode"), Some(ConfigKey::FileView(FileViewKey::View)));
        assert_eq!(super::legacy_key("ui", "wrap-mode"), Some(ConfigKey::FileView(FileViewKey::Wrap)));
        assert_eq!(super::legacy_key("ui", "sort-mode"), Some(ConfigKey::FileView(FileViewKey::Sort)));
        assert_eq!(super::legacy_key("ui", "icon-cells"), Some(ConfigKey::FileView(FileViewKey::IconSize)));
        assert_eq!(super::legacy_key("ui", "show-hidden"), Some(ConfigKey::FileView(FileViewKey::ShowHidden)));
        assert_eq!(super::legacy_key("ui", "preview-width"), Some(ConfigKey::Preview(super::PreviewKey::Width)));
        assert_eq!(super::legacy_key("ui", "preview-enabled"), Some(ConfigKey::Preview(super::PreviewKey::Enabled)));
        assert_eq!(
            super::legacy_key("ui", "smooth-scrolling"),
            Some(ConfigKey::Behavior(super::BehaviorKey::SmoothScrolling))
        );
        assert_eq!(
            super::legacy_key("ui", "double-click-ms"),
            Some(ConfigKey::Behavior(super::BehaviorKey::DoubleClickMs))
        );
        assert_eq!(
            super::legacy_key("ui", "drag-threshold-cells"),
            Some(ConfigKey::Behavior(super::BehaviorKey::DragThresholdCells))
        );
        assert_eq!(
            super::legacy_key("theme", "tile-width"),
            Some(ConfigKey::FileView(FileViewKey::TileWidth)),
            "a [theme] key follows the same route"
        );
        assert_eq!(super::legacy_key("theme", "bg"), Some(ConfigKey::ThemeOverride("bg")));
        assert_eq!(super::legacy_key("ui", "file-animation"), None, "a removed key stays unknown");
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
        fn lookup<'a>(table: &'a toml::Table, section: &str) -> Option<&'a Value> {
            let mut parts = section.split('.');
            let mut value = table.get(parts.next()?)?;
            for part in parts {
                value = value.as_table()?.get(part)?;
            }
            Some(value)
        }

        let example = include_str!("../../../config.example.toml");
        let table: toml::Table = toml::from_str(example).expect("the example is valid TOML");
        // The inline comment is the schema help, so a stale generator drifts
        // here even when the TOML values still match.
        let mut helps: std::collections::HashMap<(String, String), String> = std::collections::HashMap::new();
        let mut section = String::new();
        for line in example.lines() {
            let trimmed = line.trim();
            if let Some(name) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                section = name.to_owned();
                continue;
            }
            let Some((code, help)) = trimmed.split_once('#') else { continue };
            if let Some((key, _)) = code.trim().split_once('=') {
                helps.insert((section.clone(), key.trim().to_owned()), help.trim().to_owned());
            }
        }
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
                    let value = lookup(&table, &format!("{}.{}", spec.section, spec.toml_key))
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
            if let Some(help) = helps.get(&(spec.section.to_owned(), spec.toml_key.to_owned())) {
                assert_eq!(help, spec.help, "{}.{} help matches the schema", spec.section, spec.toml_key);
            }
        }
        for (section, value) in &table {
            for name in value.as_table().expect("sections are tables").keys() {
                if section == "animations" {
                    let surface = value
                        .as_table()
                        .and_then(|table| table.get(name))
                        .and_then(Value::as_table)
                        .unwrap_or_else(|| panic!("animations.{name} is a table"));
                    for field in surface.keys() {
                        assert!(
                            key(&format!("animations.{name}"), field).is_some(),
                            "animations.{name}.{field} is a supported setting"
                        );
                    }
                } else {
                    assert!(key(section, name).is_some(), "{section}.{name} is a supported setting");
                }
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
    fn keymap_preset_accepts_every_named_preset() {
        use super::SettingValue;
        use crate::keys::presets::KeymapPreset;

        for preset in KeymapPreset::ALL {
            let value = Value::String(preset.as_str().to_owned());
            assert_eq!(validate(ConfigKey::KeymapPreset, &value), Ok(SettingValue::KeymapPreset(preset)));
        }
        assert!(validate(ConfigKey::KeymapPreset, &Value::String("unknown".to_owned())).is_err());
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
