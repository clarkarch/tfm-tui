//! The validated config changes the writer persists.
//!
//! One variant per setting family. This module owns both the variant list and
//! its key and TOML value mapping, so a new setting adds one variant and its
//! two matches here.

use crate::config::schema::ConfigKey;
use crate::config::ui::{TransparentBg, UiStyle};
use crate::config::{FunChange, IconEffectChange};
use crate::icons::{IconMode, IconStyle};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::theme::{ThemeMode, ThemeName};
use toml::Value;

/// One validated config change that the writer can persist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigChange {
    /// Change the selected theme name.
    ThemeName(ThemeName),
    /// Change the requested theme mode.
    ThemeMode(ThemeMode),
    /// Change the selected interface style.
    UiStyle(UiStyle),
    /// Change the workspace background treatment.
    TransparentBg(TransparentBg),
    /// Change the modal scrim style.
    ScrimStyle(crate::config::scrim::ScrimStyle),
    /// Change the modal scrim strength in percent.
    ScrimStrength(u8),
    /// Change the selected icon artwork variant.
    IconStyle(IconStyle),
    /// Change the selected icon presentation mode.
    IconMode(IconMode),
    /// Change one icon effect field.
    IconEffect(IconEffectChange),
    /// Change the global byte-size display units.
    SizeUnits(crate::config::SizeUnits),
    /// Change the thumbnail fit.
    ThumbnailFit(crate::config::browser::ThumbnailFit),
    /// Change the keymap preset.
    KeymapPreset(KeymapPreset),
    /// Change one action's binding list.
    Binding {
        /// The action to rebind.
        action: Action,
        /// The new shortcut list.
        shortcuts: Vec<String>,
    },
    /// Change one file-view layout setting.
    BrowserLayout(crate::browser::geometry::LayoutChange),
    /// Change one live browsing preference.
    BrowserPreference(crate::browser::BrowserPreferenceChange),
    /// Change whether the places sidebar is shown.
    SidebarEnabled(bool),
    /// Change the places sidebar width.
    SidebarWidth(u16),
    /// Change whether sidebar groups are named instead of divided.
    SidebarSectionTitles(bool),
    /// Change whether the sidebar XDG user folder icons are shown.
    SidebarFolderIcons(bool),
    /// Change where named section titles sit.
    SidebarTitlePosition(crate::config::sidebar::TitlePosition),
    /// Change what sits above the places sidebar.
    SidebarTitle(crate::config::sidebar::SidebarTitle),
    /// Change whether the Recent place is shown.
    SidebarShowRecent(bool),
    /// Change whether the Starred place is shown.
    SidebarShowStarred(bool),
    /// Change whether the Trash place is shown.
    SidebarShowTrash(bool),
    /// Change whether XDG user folders are shown.
    SidebarShowUserDirs(bool),
    /// Change whether GTK bookmarks are shown.
    SidebarShowBookmarks(bool),
    /// Change whether devices are shown.
    SidebarShowDevices(bool),
    /// Change whether mounted drives show their available free space.
    SidebarShowFreeSpace(bool),
    /// Change the double-click window.
    DoubleClickMs(u16),
    /// Change the drag threshold in cells.
    DragThresholdCells(u16),
    /// Change the delay before the loading placeholder paints.
    LoadingDelayMs(u16),
    /// Change the wheel step per notch.
    WheelStep(u16),
    /// Change the preview width.
    PreviewWidth(u16),
    /// Change whether the preview starts open.
    PreviewEnabled(bool),
    /// Change how preview code wraps.
    PreviewWrap(crate::browser::geometry::WrapMode),
    /// Change whether the preview code gutter is shown.
    PreviewLineNumbers(bool),
    /// Change how a Markdown preview is mounted.
    PreviewMarkdownStyle(crate::config::preview::MarkdownStyle),
    /// Change what the preview header shows.
    PreviewInfo(crate::config::preview::InfoMode),
    /// Change whether the preview header details line is shown.
    PreviewInfoDetails(bool),
    /// Change whether the preview header divider is shown.
    PreviewDivider(bool),
    /// Change how a multi-entry preview shows its entries.
    PreviewEntryStyle(crate::config::preview::EntryStyle),
    /// Change whether the counts above a folder tree are shown.
    PreviewFolderSummary(bool),
    /// Change the branch connector style of a folder tree.
    PreviewTreeStyle(crate::config::preview::TreeStyle),
    /// Change whether folder tree branch connectors take their entry's color.
    PreviewTreeConnectorColor(bool),
    /// Change whether folder preview entries show their icon.
    PreviewFolderIcons(bool),
    /// Change whether the terminal drawer can open.
    TerminalEnabled(bool),
    /// Change the terminal drawer height.
    TerminalHeight(u16),
    /// Change whether the drawer sits inside the file view.
    TerminalInsideFileView(bool),
    /// Change the terminal scrollback size in MiB.
    TerminalScrollbackMb(u16),
    /// Change whether a theme publish writes the shell palette.
    TerminalThemeSync(bool),
    /// Change whether the final screen stays after the shell exits.
    TerminalKeepOpenOnExit(bool),
    /// Change whether a drawer drop pastes quoted paths.
    TerminalPasteOnDrop(bool),
    /// Change whether the shell starts in the home directory.
    TerminalOpenAtHome(bool),
    /// Change the shell program override.
    TerminalShell(String),
    /// Change whether a bare printable key starts a search.
    TypeToSearch(bool),
    /// Change whether arrows steer the file cursor while the search box owns input.
    SearchArrowNavigation(bool),
    /// Change whether a search walks the subtree.
    RecursiveSearch(bool),
    /// Change whether matched characters are highlighted.
    MatchHighlight(bool),
    /// Change whether dot-prefixed folders use the muted text color.
    HiddenMuted(bool),
    /// Change whether folder identity, lock, and link artwork is shown.
    FolderIcons(bool),
    /// Change whether the tab strip is forced visible with one tab.
    TabBar(bool),
    /// Change whether two file panes are shown side by side.
    DualPane(bool),
    /// Change whether the status bar is visible.
    StatusBarEnabled(bool),
    /// Change the status bar alignment.
    StatusBarAlign(crate::config::status_bar::Alignment),
    /// Change the status bar padding.
    StatusBarPadding(u16),
    /// Change the status bar resting surface.
    StatusBarSurface(crate::config::status_bar::StatusSurface),
    /// Change how the status bar prints the selected count.
    StatusBarCount(crate::config::status_bar::CountStyle),
    /// Change whether the status bar prints the selected size.
    StatusBarShowSize(bool),
    /// Change whether the status bar counts hidden entries.
    StatusBarShowHidden(bool),
    /// Change whether the status bar prints a folder and file breakdown.
    StatusBarShowBreakdown(bool),
    /// Change whether the status bar prints the sort mode.
    StatusBarShowSort(bool),
    /// Change whether the status bar prints the file view.
    StatusBarShowView(bool),
    /// Change the status bar click action.
    StatusBarClick(crate::config::status_bar::StatusClick),
    /// Change the status bar position.
    StatusBarPosition(crate::config::status_bar::BarPosition),
    /// Change whether transient messages are enabled.
    StatusBarTransient(bool),
    /// Change the transient timeout.
    StatusBarTransientMs(u16),
    /// Change whether navigation opens a transient message.
    StatusBarTransientNavigation(bool),
    /// Change whether the debug overlay is shown.
    DebugOverlay(bool),
    /// Change the debug overlay corner.
    DebugOverlayCorner(crate::config::advanced::OverlayCorner),
    /// Change how much detail the diagnostic log keeps.
    LogLevel(crate::log::Level),
    /// Change whether the log console opens at startup.
    LogConsole(bool),
    /// Change whether only the visible rows are mounted.
    WindowedRendering(bool),
    /// Change whether directory pages and search hits paint as they arrive.
    StreamedLoading(bool),
    /// Change whether wheel and focus scrolls glide.
    SmoothScrolling(bool),
    /// Change the drain budget for one scroll burst.
    SmoothScrollMs(u16),
    /// Change whether the last session is restored on startup.
    RestoreSession(bool),
    /// Change whether the region edges show their drag handles.
    ResizeEdges(bool),
    /// Change whether undo and redo are persisted across restarts.
    PersistUndo(bool),
    /// Change whether thumbnails are generated.
    Thumbnails(bool),
    /// Change the largest thumbnail source in MiB.
    ThumbnailFileCap(u16),
    /// Change the thumbnail cache mode.
    ThumbnailCache(crate::thumbs::CacheMode),
    /// Change the icon cache mode.
    IconCache(crate::thumbs::CacheMode),
    /// Change the archive index cache mode.
    ArchiveIndexCache(crate::thumbs::CacheMode),
    /// Change the toast duration.
    NotificationDurationMs(u16),
    /// Change which plain-toast levels are shown.
    NotificationVerbosity(crate::config::notification::NotificationVerbosity),
    /// Change the desktop-notice policy.
    NotificationDesktop(crate::config::notification::DesktopNoticePolicy),
    /// Change the toast stack corner.
    NotificationPosition(crate::config::notification::ToastPosition),
    /// Change the progress bar glyph pair.
    NotificationBarStyle(crate::config::notification::BarStyle),
    /// Change whether the level icon column is shown.
    NotificationShowIcons(bool),
    /// Change whether toast motion is enabled.
    NotificationAnimation(bool),
    /// Replace the complete right-click menu document.
    ContextMenuDocument(crate::config::context_menu::ContextMenuSettings),
    /// Change one animation field of one surface.
    Animation(crate::config::AnimationKey, crate::config::AnimationValue),
    /// Change one post-processing field.
    Fun(FunChange),
}

impl ConfigChange {
    #[allow(clippy::too_many_lines, reason = "one exhaustive key map keeps every config change in one place")]
    pub(crate) fn key(&self) -> ConfigKey {
        match self {
            Self::ThemeName(_) => ConfigKey::ThemeName,
            Self::ThemeMode(_) => ConfigKey::ThemeMode,
            Self::UiStyle(_) => ConfigKey::UiStyle,
            Self::TransparentBg(_) => ConfigKey::TransparentBg,
            Self::ScrimStyle(_) => ConfigKey::ScrimStyle,
            Self::ScrimStrength(_) => ConfigKey::ScrimStrength,
            Self::IconStyle(_) => ConfigKey::IconStyle,
            Self::IconMode(_) => ConfigKey::IconMode,
            Self::IconEffect(change) => match change {
                IconEffectChange::Effect(_) => ConfigKey::IconEffect,
                IconEffectChange::Intensity(_) => ConfigKey::IconEffectIntensity,
                IconEffectChange::Direction(_) => ConfigKey::IconEffectDirection,
                IconEffectChange::Spread(_) => ConfigKey::IconEffectSpread,
                IconEffectChange::Block(_) => ConfigKey::IconEffectBlock,
            },
            Self::SizeUnits(_) => ConfigKey::SizeUnits,
            Self::ThumbnailFit(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::ThumbnailFit),
            Self::KeymapPreset(_) => ConfigKey::KeymapPreset,
            Self::Binding { action, .. } => ConfigKey::Binding(*action),
            Self::BrowserLayout(change) => ConfigKey::FileView(layout_key(*change)),
            Self::BrowserPreference(change) => ConfigKey::FileView(preference_key(*change)),
            Self::SidebarEnabled(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::Enabled),
            Self::SidebarWidth(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::Width),
            Self::SidebarSectionTitles(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::SectionTitles),
            Self::SidebarFolderIcons(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::FolderIcons),
            Self::SidebarTitlePosition(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::TitlePosition),
            Self::SidebarTitle(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::Title),
            Self::SidebarShowRecent(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowRecent),
            Self::SidebarShowStarred(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowStarred),
            Self::SidebarShowTrash(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowTrash),
            Self::SidebarShowUserDirs(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowUserDirs),
            Self::SidebarShowBookmarks(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowBookmarks),
            Self::SidebarShowDevices(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowDevices),
            Self::SidebarShowFreeSpace(_) => ConfigKey::Sidebar(crate::config::schema::SidebarKey::ShowFreeSpace),
            Self::DoubleClickMs(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::DoubleClickMs),
            Self::DragThresholdCells(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::DragThresholdCells),
            Self::LoadingDelayMs(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::LoadingDelayMs),
            Self::WheelStep(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::WheelStep),
            Self::RestoreSession(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::RestoreSession),
            Self::ResizeEdges(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::ResizeEdges),
            Self::PersistUndo(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::PersistUndo),
            Self::PreviewWidth(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::Width),
            Self::PreviewEnabled(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::Enabled),
            Self::PreviewWrap(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::Wrap),
            Self::PreviewLineNumbers(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::LineNumbers),
            Self::PreviewMarkdownStyle(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::MarkdownStyle),
            Self::PreviewInfo(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::Info),
            Self::PreviewInfoDetails(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::InfoDetails),
            Self::PreviewDivider(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::Divider),
            Self::PreviewEntryStyle(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::EntryStyle),
            Self::PreviewFolderSummary(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::FolderSummary),
            Self::PreviewTreeStyle(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::TreeStyle),
            Self::PreviewTreeConnectorColor(_) => {
                ConfigKey::Preview(crate::config::schema::PreviewKey::TreeConnectorColor)
            }
            Self::PreviewFolderIcons(_) => ConfigKey::Preview(crate::config::schema::PreviewKey::FolderIcons),
            Self::TerminalEnabled(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::Enabled),
            Self::TerminalHeight(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::Height),
            Self::TerminalInsideFileView(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::InsideFileView),
            Self::TerminalScrollbackMb(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::ScrollbackMb),
            Self::TerminalThemeSync(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::ThemeSync),
            Self::TerminalKeepOpenOnExit(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::KeepOpenOnExit),
            Self::TerminalPasteOnDrop(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::PasteOnDrop),
            Self::TerminalOpenAtHome(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::OpenAtHome),
            Self::TerminalShell(_) => ConfigKey::Terminal(crate::config::schema::TerminalKey::Shell),
            Self::TypeToSearch(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::TypeToSearch),
            Self::SearchArrowNavigation(_) => {
                ConfigKey::FileView(crate::config::schema::FileViewKey::SearchArrowNavigation)
            }
            Self::RecursiveSearch(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::RecursiveSearch),
            Self::MatchHighlight(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::MatchHighlight),
            Self::HiddenMuted(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::HiddenMuted),
            Self::FolderIcons(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::FolderIcons),
            Self::TabBar(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::TabBar),
            Self::DualPane(_) => ConfigKey::FileView(crate::config::schema::FileViewKey::DualPane),
            Self::StatusBarEnabled(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Enabled),
            Self::StatusBarAlign(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Align),
            Self::StatusBarPadding(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Padding),
            Self::StatusBarSurface(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Surface),
            Self::StatusBarCount(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Count),
            Self::StatusBarShowSize(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::ShowSize),
            Self::StatusBarShowHidden(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::ShowHidden),
            Self::StatusBarShowBreakdown(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::ShowBreakdown),
            Self::StatusBarShowSort(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::ShowSort),
            Self::StatusBarShowView(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::ShowView),
            Self::StatusBarClick(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Click),
            Self::StatusBarPosition(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Position),
            Self::StatusBarTransient(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::Transient),
            Self::StatusBarTransientMs(_) => ConfigKey::StatusBar(crate::config::schema::StatusBarKey::TransientMs),
            Self::StatusBarTransientNavigation(_) => {
                ConfigKey::StatusBar(crate::config::schema::StatusBarKey::TransientNavigation)
            }
            Self::DebugOverlay(_) => ConfigKey::Advanced(crate::config::schema::AdvancedKey::DebugOverlay),
            Self::DebugOverlayCorner(_) => ConfigKey::Advanced(crate::config::schema::AdvancedKey::DebugOverlayCorner),
            Self::LogLevel(_) => ConfigKey::Advanced(crate::config::schema::AdvancedKey::LogLevel),
            Self::LogConsole(_) => ConfigKey::Advanced(crate::config::schema::AdvancedKey::LogConsole),
            Self::WindowedRendering(_) => {
                ConfigKey::Performance(crate::config::schema::PerformanceKey::WindowedRendering)
            }
            Self::StreamedLoading(_) => ConfigKey::Performance(crate::config::schema::PerformanceKey::StreamedLoading),
            Self::SmoothScrolling(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::SmoothScrolling),
            Self::SmoothScrollMs(_) => ConfigKey::Behavior(crate::config::schema::BehaviorKey::SmoothScrollMs),
            Self::Thumbnails(_) => ConfigKey::Performance(crate::config::schema::PerformanceKey::Thumbnails),
            Self::ThumbnailFileCap(_) => {
                ConfigKey::Performance(crate::config::schema::PerformanceKey::ThumbnailFileCap)
            }
            Self::ThumbnailCache(_) => ConfigKey::Performance(crate::config::schema::PerformanceKey::ThumbnailCache),
            Self::IconCache(_) => ConfigKey::Performance(crate::config::schema::PerformanceKey::IconCache),
            Self::ArchiveIndexCache(_) => {
                ConfigKey::Performance(crate::config::schema::PerformanceKey::ArchiveIndexCache)
            }
            Self::NotificationDurationMs(_) => {
                ConfigKey::Notification(crate::config::schema::NotificationKey::DurationMs)
            }
            Self::NotificationVerbosity(_) => {
                ConfigKey::Notification(crate::config::schema::NotificationKey::Verbosity)
            }
            Self::NotificationDesktop(_) => ConfigKey::Notification(crate::config::schema::NotificationKey::Desktop),
            Self::NotificationPosition(_) => ConfigKey::Notification(crate::config::schema::NotificationKey::Position),
            Self::NotificationBarStyle(_) => ConfigKey::Notification(crate::config::schema::NotificationKey::BarStyle),
            Self::NotificationShowIcons(_) => {
                ConfigKey::Notification(crate::config::schema::NotificationKey::ShowIcons)
            }
            Self::NotificationAnimation(_) => {
                ConfigKey::Notification(crate::config::schema::NotificationKey::Animation)
            }
            Self::ContextMenuDocument(_) => ConfigKey::ContextMenu(crate::config::schema::ContextMenuKey::Enabled),
            Self::Animation(key, _) => ConfigKey::Animation(*key),
            Self::Fun(change) => ConfigKey::Fun(change.key()),
        }
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive string table keeps every config change in one place")]
    fn status_string(&self) -> Option<&'static str> {
        match self {
            Self::StatusBarAlign(value) => Some(value.as_str()),
            Self::StatusBarCount(value) => Some(value.as_str()),
            Self::StatusBarSurface(value) => Some(value.as_str()),
            Self::SizeUnits(value) => Some(value.as_str()),
            Self::StatusBarClick(value) => Some(value.as_str()),
            Self::StatusBarPosition(value) => Some(value.as_str()),
            Self::NotificationDesktop(value) => Some(value.as_str()),
            Self::NotificationVerbosity(value) => Some(value.as_str()),
            Self::NotificationPosition(value) => Some(value.as_str()),
            Self::NotificationBarStyle(value) => Some(value.as_str()),
            Self::DebugOverlayCorner(value) => Some(value.as_str()),
            Self::LogLevel(value) => Some(value.as_str()),
            Self::PreviewInfo(value) => Some(value.as_str()),
            Self::PreviewEntryStyle(value) => Some(value.as_str()),
            Self::PreviewTreeStyle(value) => Some(value.as_str()),
            Self::PreviewMarkdownStyle(value) => Some(value.as_str()),
            Self::PreviewWrap(value) => Some(value.as_str()),
            Self::ScrimStyle(value) => Some(value.as_str()),
            Self::ContextMenuDocument(_)
            | Self::ThemeName(_)
            | Self::ThemeMode(_)
            | Self::UiStyle(_)
            | Self::TransparentBg(_)
            | Self::IconStyle(_)
            | Self::IconMode(_)
            | Self::IconEffect(_)
            | Self::ThumbnailFit(_)
            | Self::KeymapPreset(_)
            | Self::Binding { .. }
            | Self::BrowserLayout(_)
            | Self::BrowserPreference(_)
            | Self::SidebarEnabled(_)
            | Self::SidebarWidth(_)
            | Self::SidebarSectionTitles(_)
            | Self::SidebarFolderIcons(_)
            | Self::SidebarTitlePosition(_)
            | Self::SidebarTitle(_)
            | Self::SidebarShowRecent(_)
            | Self::SidebarShowStarred(_)
            | Self::SidebarShowTrash(_)
            | Self::SidebarShowUserDirs(_)
            | Self::SidebarShowBookmarks(_)
            | Self::SidebarShowDevices(_)
            | Self::SidebarShowFreeSpace(_)
            | Self::DoubleClickMs(_)
            | Self::DragThresholdCells(_)
            | Self::LoadingDelayMs(_)
            | Self::WheelStep(_)
            | Self::PreviewWidth(_)
            | Self::PreviewEnabled(_)
            | Self::PreviewLineNumbers(_)
            | Self::PreviewInfoDetails(_)
            | Self::PreviewDivider(_)
            | Self::PreviewFolderSummary(_)
            | Self::PreviewTreeConnectorColor(_)
            | Self::PreviewFolderIcons(_)
            | Self::TypeToSearch(_)
            | Self::SearchArrowNavigation(_)
            | Self::RecursiveSearch(_)
            | Self::MatchHighlight(_)
            | Self::HiddenMuted(_)
            | Self::FolderIcons(_)
            | Self::TabBar(_)
            | Self::DualPane(_)
            | Self::RestoreSession(_)
            | Self::ResizeEdges(_)
            | Self::PersistUndo(_)
            | Self::StatusBarEnabled(_)
            | Self::StatusBarPadding(_)
            | Self::StatusBarShowSize(_)
            | Self::StatusBarShowHidden(_)
            | Self::StatusBarShowBreakdown(_)
            | Self::StatusBarShowSort(_)
            | Self::StatusBarShowView(_)
            | Self::StatusBarTransient(_)
            | Self::StatusBarTransientMs(_)
            | Self::StatusBarTransientNavigation(_)
            | Self::DebugOverlay(_)
            | Self::LogConsole(_)
            | Self::WindowedRendering(_)
            | Self::StreamedLoading(_)
            | Self::SmoothScrolling(_)
            | Self::SmoothScrollMs(_)
            | Self::ScrimStrength(_)
            | Self::Thumbnails(_)
            | Self::ThumbnailFileCap(_)
            | Self::ThumbnailCache(_)
            | Self::IconCache(_)
            | Self::ArchiveIndexCache(_)
            | Self::NotificationDurationMs(_)
            | Self::NotificationShowIcons(_)
            | Self::NotificationAnimation(_)
            | Self::Animation(..)
            | Self::Fun(_)
            | Self::TerminalEnabled(_)
            | Self::TerminalHeight(_)
            | Self::TerminalInsideFileView(_)
            | Self::TerminalScrollbackMb(_)
            | Self::TerminalThemeSync(_)
            | Self::TerminalKeepOpenOnExit(_)
            | Self::TerminalPasteOnDrop(_)
            | Self::TerminalOpenAtHome(_)
            | Self::TerminalShell(_) => None,
        }
    }

    /// Whether the change affects how an existing preview renders.
    #[must_use]
    pub(crate) const fn is_preview_rendering(&self) -> bool {
        matches!(
            self,
            Self::PreviewWrap(_)
                | Self::PreviewLineNumbers(_)
                | Self::PreviewMarkdownStyle(_)
                | Self::PreviewInfo(_)
                | Self::PreviewInfoDetails(_)
                | Self::PreviewDivider(_)
                | Self::PreviewEntryStyle(_)
                | Self::PreviewFolderSummary(_)
                | Self::PreviewTreeStyle(_)
                | Self::PreviewTreeConnectorColor(_)
                | Self::PreviewFolderIcons(_)
        )
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive value map keeps every config change in one place")]
    pub(super) fn toml_value(&self) -> Value {
        if let Some(text) = self.status_string() {
            return Value::String(text.to_owned());
        }
        match self {
            Self::ThemeName(name) => Value::String(name.as_str().to_owned()),
            Self::TerminalShell(text) => Value::String(text.clone()),
            Self::ThemeMode(mode) => Value::String(mode.as_str().to_owned()),
            Self::UiStyle(style) => Value::String(style.as_str().to_owned()),
            Self::TransparentBg(mode) => Value::String(mode.as_str().to_owned()),
            Self::IconStyle(style) => Value::String(style.as_str().to_owned()),
            Self::IconMode(mode) => Value::String(mode.as_str().to_owned()),
            Self::IconEffect(change) => icon_effect_value(*change),
            Self::ThumbnailFit(fit) => Value::String(fit.as_str().to_owned()),
            Self::ThumbnailCache(mode) | Self::IconCache(mode) | Self::ArchiveIndexCache(mode) => {
                Value::String(mode.as_str().to_owned())
            }
            Self::ContextMenuDocument(document) => Value::Table(document.to_toml()),
            Self::Animation(_, value) => animation_value(*value),
            Self::Fun(change) => fun_value(*change),
            Self::PreviewEnabled(enabled)
            | Self::PreviewLineNumbers(enabled)
            | Self::PreviewInfoDetails(enabled)
            | Self::PreviewDivider(enabled)
            | Self::PreviewFolderSummary(enabled)
            | Self::PreviewTreeConnectorColor(enabled)
            | Self::PreviewFolderIcons(enabled)
            | Self::SidebarEnabled(enabled)
            | Self::SidebarSectionTitles(enabled)
            | Self::SidebarFolderIcons(enabled)
            | Self::SidebarShowRecent(enabled)
            | Self::SidebarShowStarred(enabled)
            | Self::SidebarShowTrash(enabled)
            | Self::SidebarShowUserDirs(enabled)
            | Self::SidebarShowBookmarks(enabled)
            | Self::SidebarShowDevices(enabled)
            | Self::SidebarShowFreeSpace(enabled)
            | Self::TypeToSearch(enabled)
            | Self::SearchArrowNavigation(enabled)
            | Self::RecursiveSearch(enabled)
            | Self::MatchHighlight(enabled)
            | Self::HiddenMuted(enabled)
            | Self::FolderIcons(enabled)
            | Self::TabBar(enabled)
            | Self::DualPane(enabled)
            | Self::RestoreSession(enabled)
            | Self::ResizeEdges(enabled)
            | Self::PersistUndo(enabled)
            | Self::StatusBarEnabled(enabled)
            | Self::StatusBarShowSize(enabled)
            | Self::StatusBarShowHidden(enabled)
            | Self::StatusBarShowBreakdown(enabled)
            | Self::StatusBarShowSort(enabled)
            | Self::StatusBarShowView(enabled)
            | Self::StatusBarTransient(enabled)
            | Self::StatusBarTransientNavigation(enabled)
            | Self::DebugOverlay(enabled)
            | Self::LogConsole(enabled)
            | Self::WindowedRendering(enabled)
            | Self::StreamedLoading(enabled)
            | Self::SmoothScrolling(enabled)
            | Self::Thumbnails(enabled)
            | Self::NotificationShowIcons(enabled)
            | Self::NotificationAnimation(enabled)
            | Self::TerminalEnabled(enabled)
            | Self::TerminalInsideFileView(enabled)
            | Self::TerminalThemeSync(enabled)
            | Self::TerminalKeepOpenOnExit(enabled)
            | Self::TerminalPasteOnDrop(enabled)
            | Self::TerminalOpenAtHome(enabled) => Value::Boolean(*enabled),
            Self::StatusBarPadding(value)
            | Self::StatusBarTransientMs(value)
            | Self::TerminalHeight(value)
            | Self::TerminalScrollbackMb(value) => Value::Integer(i64::from(*value)),
            Self::KeymapPreset(preset) => Value::String(preset.as_str().to_owned()),
            Self::SidebarTitlePosition(position) => Value::String(position.as_str().to_owned()),
            Self::SidebarTitle(title) => Value::String(title.as_str().to_owned()),
            Self::Binding { shortcuts, .. } => Value::Array(shortcuts.iter().cloned().map(Value::String).collect()),
            Self::BrowserLayout(change) => layout_value(*change),
            Self::BrowserPreference(change) => preference_value(*change),
            Self::SidebarWidth(width) | Self::PreviewWidth(width) => Value::Integer(i64::from(*width)),
            Self::DoubleClickMs(ms) | Self::LoadingDelayMs(ms) => Value::Integer(i64::from(*ms)),
            Self::DragThresholdCells(cells) => Value::Integer(i64::from(*cells)),
            Self::WheelStep(step) | Self::ThumbnailFileCap(step) | Self::SmoothScrollMs(step) => {
                Value::Integer(i64::from(*step))
            }
            Self::ScrimStrength(step) => Value::Integer(i64::from(*step)),
            Self::NotificationDurationMs(step) => Value::Integer(i64::from(*step)),
            Self::StatusBarAlign(_)
            | Self::StatusBarSurface(_)
            | Self::StatusBarCount(_)
            | Self::SizeUnits(_)
            | Self::StatusBarClick(_)
            | Self::StatusBarPosition(_)
            | Self::NotificationDesktop(_)
            | Self::NotificationVerbosity(_)
            | Self::NotificationPosition(_)
            | Self::NotificationBarStyle(_)
            | Self::DebugOverlayCorner(_)
            | Self::LogLevel(_)
            | Self::PreviewInfo(_)
            | Self::PreviewEntryStyle(_)
            | Self::PreviewTreeStyle(_)
            | Self::PreviewMarkdownStyle(_)
            | Self::PreviewWrap(_)
            | Self::ScrimStyle(_) => {
                self.status_string().map_or(Value::String(String::new()), |text| Value::String(text.to_owned()))
            }
        }
    }
}

/// The TOML value for one animation field.
fn animation_value(value: crate::config::AnimationValue) -> Value {
    use crate::config::AnimationValue;
    match value {
        AnimationValue::Enabled(enabled) | AnimationValue::Exit(enabled) => Value::Boolean(enabled),
        AnimationValue::Fade(spread) | AnimationValue::Stagger(spread) => Value::Integer(i64::from(spread)),
        AnimationValue::Slide(travel) | AnimationValue::Ms(travel) => Value::Integer(i64::from(travel)),
        AnimationValue::SlideDir(direction) => Value::String(direction.as_str().to_owned()),
        AnimationValue::Ease(ease) => Value::String(ease.as_str().to_owned()),
    }
}

/// The TOML value for one post-processing change.
fn fun_value(change: FunChange) -> Value {
    match change {
        FunChange::PostProcessing(effect) => Value::String(effect.as_str().to_owned()),
        FunChange::AnimatedEffect(enabled) => Value::Boolean(enabled),
        FunChange::Intensity(intensity) => Value::Integer(i64::from(intensity)),
    }
}

/// The TOML value for one icon effect change.
fn icon_effect_value(change: IconEffectChange) -> Value {
    match change {
        IconEffectChange::Effect(effect) => Value::String(effect.as_str().to_owned()),
        IconEffectChange::Intensity(intensity) => Value::Integer(i64::from(intensity)),
        IconEffectChange::Direction(direction) => Value::String(direction.as_str().to_owned()),
        IconEffectChange::Spread(spread) => Value::Integer(i64::from(spread)),
        IconEffectChange::Block(block) => Value::Integer(i64::from(block)),
    }
}

/// The schema key for one layout change.
fn layout_key(change: crate::browser::geometry::LayoutChange) -> crate::config::schema::FileViewKey {
    use crate::browser::geometry::LayoutChange;
    match change {
        LayoutChange::TileWidth(_) => crate::config::schema::FileViewKey::TileWidth,
        LayoutChange::TileHeight(_) => crate::config::schema::FileViewKey::TileHeight,
        LayoutChange::Gap(_) => crate::config::schema::FileViewKey::Gap,
        LayoutChange::IconSize(_) => crate::config::schema::FileViewKey::IconSize,
        LayoutChange::ListRowHeight(_) => crate::config::schema::FileViewKey::ListRowHeight,
        LayoutChange::Wrap(_) => crate::config::schema::FileViewKey::Wrap,
        LayoutChange::Truncate(_) => crate::config::schema::FileViewKey::TruncatePosition,
    }
}

/// The schema key for one browsing preference change.
fn preference_key(change: crate::browser::BrowserPreferenceChange) -> crate::config::schema::FileViewKey {
    use crate::browser::BrowserPreferenceChange;
    use crate::config::schema::FileViewKey;
    match change {
        BrowserPreferenceChange::View(_) => FileViewKey::View,
        BrowserPreferenceChange::ShowHidden(_) => FileViewKey::ShowHidden,
        BrowserPreferenceChange::Sort(_) => FileViewKey::Sort,
        BrowserPreferenceChange::SortDirection(_) => FileViewKey::SortDirection,
        BrowserPreferenceChange::Zoom(_) => FileViewKey::Zoom,
    }
}

/// The TOML value for one browsing preference change.
fn preference_value(change: crate::browser::BrowserPreferenceChange) -> Value {
    use crate::browser::BrowserPreferenceChange;
    match change {
        BrowserPreferenceChange::View(view) => Value::String(view.as_str().to_owned()),
        BrowserPreferenceChange::ShowHidden(show) => Value::Boolean(show),
        BrowserPreferenceChange::Sort(sort) => Value::String(sort.as_str().to_owned()),
        BrowserPreferenceChange::SortDirection(direction) => Value::String(direction.as_str().to_owned()),
        BrowserPreferenceChange::Zoom(zoom) => Value::Integer(i64::from(zoom)),
    }
}

/// The TOML value for one layout change.
fn layout_value(change: crate::browser::geometry::LayoutChange) -> Value {
    use crate::browser::geometry::LayoutChange;
    match change {
        LayoutChange::TileWidth(size)
        | LayoutChange::TileHeight(size)
        | LayoutChange::Gap(size)
        | LayoutChange::IconSize(size)
        | LayoutChange::ListRowHeight(size) => Value::Integer(i64::from(size)),
        LayoutChange::Wrap(mode) => Value::String(mode.as_str().to_owned()),
        LayoutChange::Truncate(position) => Value::String(position.as_str().to_owned()),
    }
}
