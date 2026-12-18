//! Atomic persistence for supported TOML settings.

use super::path::{ConfigLocation, quoted_path};
use super::schema::{ConfigKey, SettingValue, validate};
use super::ui::{TransparentBg, UiStyle};
use super::writer::render::{default_table, render_table, spec_for, spec_section};
use crate::icons::{IconMode, IconStyle};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::sys;
use crate::theme::{ThemeMode, ThemeName, ThemeOverrides};
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::str::Utf8Error;
use std::sync::atomic::{AtomicU64, Ordering};

mod normalize;
mod render;
use toml::{Table, Value};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    ScrimStyle(super::scrim::ScrimStyle),
    /// Change the modal scrim strength in percent.
    ScrimStrength(u8),
    /// Change the selected icon artwork variant.
    IconStyle(IconStyle),
    /// Change the selected icon presentation mode.
    IconMode(IconMode),
    /// Change the thumbnail fit.
    ThumbnailFit(super::browser::ThumbnailFit),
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
    /// Change the places sidebar width.
    SidebarWidth(u16),
    /// Change whether sidebar groups are named instead of divided.
    SidebarSectionTitles(bool),
    /// Change whether the sidebar XDG user folder icons are shown.
    SidebarFolderIcons(bool),
    /// Change where named section titles sit.
    SidebarTitlePosition(super::sidebar::TitlePosition),
    /// Change what sits above the places sidebar.
    SidebarTitle(super::sidebar::SidebarTitle),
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
    /// Change what the preview header shows.
    PreviewInfo(super::preview::InfoMode),
    /// Change whether the preview header details line is shown.
    PreviewInfoDetails(bool),
    /// Change whether the preview header divider is shown.
    PreviewDivider(bool),
    /// Change how a folder preview shows its entries.
    PreviewFolderStyle(super::preview::FolderStyle),
    /// Change whether the counts above a folder tree are shown.
    PreviewFolderSummary(bool),
    /// Change the branch connector style of a folder tree.
    PreviewTreeStyle(super::preview::TreeStyle),
    /// Change whether folder tree branch connectors take their entry's color.
    PreviewTreeConnectorColor(bool),
    /// Change whether folder preview entries show their icon.
    PreviewFolderIcons(bool),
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
    /// Change whether the status bar is visible.
    StatusBarEnabled(bool),
    /// Change the status bar alignment.
    StatusBarAlign(super::status_bar::Alignment),
    /// Change the status bar padding.
    StatusBarPadding(u16),
    /// Change the status bar resting surface.
    StatusBarSurface(super::status_bar::StatusSurface),
    /// Change how the status bar prints the selected count.
    StatusBarCount(super::status_bar::CountStyle),
    /// Change whether the status bar prints the selected size.
    StatusBarShowSize(bool),
    /// Change the selected-size format.
    StatusBarSizeFormat(super::status_bar::SizeFormat),
    /// Change whether the status bar counts hidden entries.
    StatusBarShowHidden(bool),
    /// Change whether the status bar prints a folder and file breakdown.
    StatusBarShowBreakdown(bool),
    /// Change whether the status bar prints the sort mode.
    StatusBarShowSort(bool),
    /// Change whether the status bar prints the file view.
    StatusBarShowView(bool),
    /// Change the status bar click action.
    StatusBarClick(super::status_bar::StatusClick),
    /// Change the status bar position.
    StatusBarPosition(super::status_bar::BarPosition),
    /// Change whether transient messages are enabled.
    StatusBarTransient(bool),
    /// Change the transient timeout.
    StatusBarTransientMs(u16),
    /// Change whether navigation opens a transient message.
    StatusBarTransientNavigation(bool),
    /// Change whether the debug overlay is shown.
    DebugOverlay(bool),
    /// Change the debug overlay corner.
    DebugOverlayCorner(super::advanced::OverlayCorner),
    /// Change whether only the visible rows are mounted.
    WindowedRendering(bool),
    /// Change whether directory pages and search hits paint as they arrive.
    StreamedLoading(bool),
    /// Change whether wheel and focus scrolls glide.
    SmoothScrolling(bool),
    /// Change the drain budget for one scroll burst.
    SmoothScrollMs(u16),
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
    NotificationVerbosity(super::notification::NotificationVerbosity),
    /// Change the desktop-notice policy.
    NotificationDesktop(super::notification::DesktopNoticePolicy),
    /// Change the toast stack corner.
    NotificationPosition(super::notification::ToastPosition),
    /// Change the progress bar glyph pair.
    NotificationBarStyle(super::notification::BarStyle),
    /// Change whether the level icon column is shown.
    NotificationShowIcons(bool),
    /// Change whether toast motion is enabled.
    NotificationAnimation(bool),
    /// Replace the complete right-click menu document.
    ContextMenuDocument(super::context_menu::ContextMenuSettings),
}

impl ConfigChange {
    fn key(&self) -> ConfigKey {
        match self {
            Self::ThemeName(_) => ConfigKey::ThemeName,
            Self::ThemeMode(_) => ConfigKey::ThemeMode,
            Self::UiStyle(_) => ConfigKey::UiStyle,
            Self::TransparentBg(_) => ConfigKey::TransparentBg,
            Self::ScrimStyle(_) => ConfigKey::ScrimStyle,
            Self::ScrimStrength(_) => ConfigKey::ScrimStrength,
            Self::IconStyle(_) => ConfigKey::IconStyle,
            Self::IconMode(_) => ConfigKey::IconMode,
            Self::ThumbnailFit(_) => ConfigKey::FileView(super::schema::FileViewKey::ThumbnailFit),
            Self::KeymapPreset(_) => ConfigKey::KeymapPreset,
            Self::Binding { action, .. } => ConfigKey::Binding(*action),
            Self::BrowserLayout(change) => ConfigKey::FileView(layout_key(*change)),
            Self::SidebarWidth(_) => ConfigKey::Sidebar(super::schema::SidebarKey::Width),
            Self::SidebarSectionTitles(_) => ConfigKey::Sidebar(super::schema::SidebarKey::SectionTitles),
            Self::SidebarFolderIcons(_) => ConfigKey::Sidebar(super::schema::SidebarKey::FolderIcons),
            Self::SidebarTitlePosition(_) => ConfigKey::Sidebar(super::schema::SidebarKey::TitlePosition),
            Self::SidebarTitle(_) => ConfigKey::Sidebar(super::schema::SidebarKey::Title),
            Self::SidebarShowRecent(_) => ConfigKey::Sidebar(super::schema::SidebarKey::ShowRecent),
            Self::SidebarShowStarred(_) => ConfigKey::Sidebar(super::schema::SidebarKey::ShowStarred),
            Self::SidebarShowTrash(_) => ConfigKey::Sidebar(super::schema::SidebarKey::ShowTrash),
            Self::SidebarShowUserDirs(_) => ConfigKey::Sidebar(super::schema::SidebarKey::ShowUserDirs),
            Self::SidebarShowBookmarks(_) => ConfigKey::Sidebar(super::schema::SidebarKey::ShowBookmarks),
            Self::SidebarShowDevices(_) => ConfigKey::Sidebar(super::schema::SidebarKey::ShowDevices),
            Self::DoubleClickMs(_) => ConfigKey::Behavior(super::schema::BehaviorKey::DoubleClickMs),
            Self::DragThresholdCells(_) => ConfigKey::Behavior(super::schema::BehaviorKey::DragThresholdCells),
            Self::LoadingDelayMs(_) => ConfigKey::Behavior(super::schema::BehaviorKey::LoadingDelayMs),
            Self::WheelStep(_) => ConfigKey::Behavior(super::schema::BehaviorKey::WheelStep),
            Self::PreviewWidth(_) => ConfigKey::Preview(super::schema::PreviewKey::Width),
            Self::PreviewEnabled(_) => ConfigKey::Preview(super::schema::PreviewKey::Enabled),
            Self::PreviewWrap(_) => ConfigKey::Preview(super::schema::PreviewKey::Wrap),
            Self::PreviewLineNumbers(_) => ConfigKey::Preview(super::schema::PreviewKey::LineNumbers),
            Self::PreviewInfo(_) => ConfigKey::Preview(super::schema::PreviewKey::Info),
            Self::PreviewInfoDetails(_) => ConfigKey::Preview(super::schema::PreviewKey::InfoDetails),
            Self::PreviewDivider(_) => ConfigKey::Preview(super::schema::PreviewKey::Divider),
            Self::PreviewFolderStyle(_) => ConfigKey::Preview(super::schema::PreviewKey::FolderStyle),
            Self::PreviewFolderSummary(_) => ConfigKey::Preview(super::schema::PreviewKey::FolderSummary),
            Self::PreviewTreeStyle(_) => ConfigKey::Preview(super::schema::PreviewKey::TreeStyle),
            Self::PreviewTreeConnectorColor(_) => ConfigKey::Preview(super::schema::PreviewKey::TreeConnectorColor),
            Self::PreviewFolderIcons(_) => ConfigKey::Preview(super::schema::PreviewKey::FolderIcons),
            Self::TerminalHeight(_) => ConfigKey::Terminal(super::schema::TerminalKey::Height),
            Self::TerminalInsideFileView(_) => ConfigKey::Terminal(super::schema::TerminalKey::InsideFileView),
            Self::TerminalScrollbackMb(_) => ConfigKey::Terminal(super::schema::TerminalKey::ScrollbackMb),
            Self::TerminalThemeSync(_) => ConfigKey::Terminal(super::schema::TerminalKey::ThemeSync),
            Self::TerminalKeepOpenOnExit(_) => ConfigKey::Terminal(super::schema::TerminalKey::KeepOpenOnExit),
            Self::TerminalPasteOnDrop(_) => ConfigKey::Terminal(super::schema::TerminalKey::PasteOnDrop),
            Self::TerminalOpenAtHome(_) => ConfigKey::Terminal(super::schema::TerminalKey::OpenAtHome),
            Self::TerminalShell(_) => ConfigKey::Terminal(super::schema::TerminalKey::Shell),
            Self::TypeToSearch(_) => ConfigKey::FileView(super::schema::FileViewKey::TypeToSearch),
            Self::SearchArrowNavigation(_) => ConfigKey::FileView(super::schema::FileViewKey::SearchArrowNavigation),
            Self::RecursiveSearch(_) => ConfigKey::FileView(super::schema::FileViewKey::RecursiveSearch),
            Self::MatchHighlight(_) => ConfigKey::FileView(super::schema::FileViewKey::MatchHighlight),
            Self::HiddenMuted(_) => ConfigKey::FileView(super::schema::FileViewKey::HiddenMuted),
            Self::FolderIcons(_) => ConfigKey::FileView(super::schema::FileViewKey::FolderIcons),
            Self::StatusBarEnabled(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Enabled),
            Self::StatusBarAlign(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Align),
            Self::StatusBarPadding(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Padding),
            Self::StatusBarSurface(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Surface),
            Self::StatusBarCount(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Count),
            Self::StatusBarShowSize(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::ShowSize),
            Self::StatusBarSizeFormat(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::SizeFormat),
            Self::StatusBarShowHidden(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::ShowHidden),
            Self::StatusBarShowBreakdown(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::ShowBreakdown),
            Self::StatusBarShowSort(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::ShowSort),
            Self::StatusBarShowView(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::ShowView),
            Self::StatusBarClick(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Click),
            Self::StatusBarPosition(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Position),
            Self::StatusBarTransient(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::Transient),
            Self::StatusBarTransientMs(_) => ConfigKey::StatusBar(super::schema::StatusBarKey::TransientMs),
            Self::StatusBarTransientNavigation(_) => {
                ConfigKey::StatusBar(super::schema::StatusBarKey::TransientNavigation)
            }
            Self::DebugOverlay(_) => ConfigKey::Advanced(super::schema::AdvancedKey::DebugOverlay),
            Self::DebugOverlayCorner(_) => ConfigKey::Advanced(super::schema::AdvancedKey::DebugOverlayCorner),
            Self::WindowedRendering(_) => ConfigKey::Performance(super::schema::PerformanceKey::WindowedRendering),
            Self::StreamedLoading(_) => ConfigKey::Performance(super::schema::PerformanceKey::StreamedLoading),
            Self::SmoothScrolling(_) => ConfigKey::Behavior(super::schema::BehaviorKey::SmoothScrolling),
            Self::SmoothScrollMs(_) => ConfigKey::Behavior(super::schema::BehaviorKey::SmoothScrollMs),
            Self::Thumbnails(_) => ConfigKey::Performance(super::schema::PerformanceKey::Thumbnails),
            Self::ThumbnailFileCap(_) => ConfigKey::Performance(super::schema::PerformanceKey::ThumbnailFileCap),
            Self::ThumbnailCache(_) => ConfigKey::Performance(super::schema::PerformanceKey::ThumbnailCache),
            Self::IconCache(_) => ConfigKey::Performance(super::schema::PerformanceKey::IconCache),
            Self::ArchiveIndexCache(_) => ConfigKey::Performance(super::schema::PerformanceKey::ArchiveIndexCache),
            Self::NotificationDurationMs(_) => ConfigKey::Notification(super::schema::NotificationKey::DurationMs),
            Self::NotificationVerbosity(_) => ConfigKey::Notification(super::schema::NotificationKey::Verbosity),
            Self::NotificationDesktop(_) => ConfigKey::Notification(super::schema::NotificationKey::Desktop),
            Self::NotificationPosition(_) => ConfigKey::Notification(super::schema::NotificationKey::Position),
            Self::NotificationBarStyle(_) => ConfigKey::Notification(super::schema::NotificationKey::BarStyle),
            Self::NotificationShowIcons(_) => ConfigKey::Notification(super::schema::NotificationKey::ShowIcons),
            Self::NotificationAnimation(_) => ConfigKey::Notification(super::schema::NotificationKey::Animation),
            Self::ContextMenuDocument(_) => ConfigKey::ContextMenu(super::schema::ContextMenuKey::Enabled),
        }
    }

    fn status_string(&self) -> Option<&'static str> {
        match self {
            Self::StatusBarAlign(value) => Some(value.as_str()),
            Self::StatusBarCount(value) => Some(value.as_str()),
            Self::StatusBarSurface(value) => Some(value.as_str()),
            Self::StatusBarSizeFormat(value) => Some(value.as_str()),
            Self::StatusBarClick(value) => Some(value.as_str()),
            Self::StatusBarPosition(value) => Some(value.as_str()),
            Self::NotificationDesktop(value) => Some(value.as_str()),
            Self::NotificationVerbosity(value) => Some(value.as_str()),
            Self::NotificationPosition(value) => Some(value.as_str()),
            Self::NotificationBarStyle(value) => Some(value.as_str()),
            Self::DebugOverlayCorner(value) => Some(value.as_str()),
            Self::PreviewInfo(value) => Some(value.as_str()),
            Self::PreviewFolderStyle(value) => Some(value.as_str()),
            Self::PreviewTreeStyle(value) => Some(value.as_str()),
            Self::PreviewWrap(value) => Some(value.as_str()),
            Self::ScrimStyle(value) => Some(value.as_str()),
            Self::ContextMenuDocument(_)
            | Self::ThemeName(_)
            | Self::ThemeMode(_)
            | Self::UiStyle(_)
            | Self::TransparentBg(_)
            | Self::IconStyle(_)
            | Self::IconMode(_)
            | Self::ThumbnailFit(_)
            | Self::KeymapPreset(_)
            | Self::Binding { .. }
            | Self::BrowserLayout(_)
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

    fn toml_value(&self) -> Value {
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
            Self::ThumbnailFit(fit) => Value::String(fit.as_str().to_owned()),
            Self::ThumbnailCache(mode) | Self::IconCache(mode) | Self::ArchiveIndexCache(mode) => {
                Value::String(mode.as_str().to_owned())
            }
            Self::ContextMenuDocument(document) => Value::Table(document.to_toml()),
            Self::PreviewEnabled(enabled)
            | Self::PreviewLineNumbers(enabled)
            | Self::PreviewInfoDetails(enabled)
            | Self::PreviewDivider(enabled)
            | Self::PreviewFolderSummary(enabled)
            | Self::PreviewTreeConnectorColor(enabled)
            | Self::PreviewFolderIcons(enabled)
            | Self::SidebarSectionTitles(enabled)
            | Self::SidebarFolderIcons(enabled)
            | Self::SidebarShowRecent(enabled)
            | Self::SidebarShowStarred(enabled)
            | Self::SidebarShowTrash(enabled)
            | Self::SidebarShowUserDirs(enabled)
            | Self::SidebarShowBookmarks(enabled)
            | Self::SidebarShowDevices(enabled)
            | Self::TypeToSearch(enabled)
            | Self::SearchArrowNavigation(enabled)
            | Self::RecursiveSearch(enabled)
            | Self::MatchHighlight(enabled)
            | Self::HiddenMuted(enabled)
            | Self::FolderIcons(enabled)
            | Self::StatusBarEnabled(enabled)
            | Self::StatusBarShowSize(enabled)
            | Self::StatusBarShowHidden(enabled)
            | Self::StatusBarShowBreakdown(enabled)
            | Self::StatusBarShowSort(enabled)
            | Self::StatusBarShowView(enabled)
            | Self::StatusBarTransient(enabled)
            | Self::StatusBarTransientNavigation(enabled)
            | Self::DebugOverlay(enabled)
            | Self::WindowedRendering(enabled)
            | Self::StreamedLoading(enabled)
            | Self::SmoothScrolling(enabled)
            | Self::Thumbnails(enabled)
            | Self::NotificationShowIcons(enabled)
            | Self::NotificationAnimation(enabled)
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
            | Self::StatusBarSizeFormat(_)
            | Self::StatusBarClick(_)
            | Self::StatusBarPosition(_)
            | Self::NotificationDesktop(_)
            | Self::NotificationVerbosity(_)
            | Self::NotificationPosition(_)
            | Self::NotificationBarStyle(_)
            | Self::DebugOverlayCorner(_)
            | Self::PreviewInfo(_)
            | Self::PreviewFolderStyle(_)
            | Self::PreviewTreeStyle(_)
            | Self::PreviewWrap(_)
            | Self::ScrimStyle(_) => {
                self.status_string().map_or(Value::String(String::new()), |text| Value::String(text.to_owned()))
            }
        }
    }
}

/// The schema key for one layout change.
fn layout_key(change: crate::browser::geometry::LayoutChange) -> super::schema::FileViewKey {
    use crate::browser::geometry::LayoutChange;
    match change {
        LayoutChange::TileWidth(_) => super::schema::FileViewKey::TileWidth,
        LayoutChange::TileHeight(_) => super::schema::FileViewKey::TileHeight,
        LayoutChange::Gap(_) => super::schema::FileViewKey::Gap,
        LayoutChange::IconSize(_) => super::schema::FileViewKey::IconSize,
        LayoutChange::ListRowHeight(_) => super::schema::FileViewKey::ListRowHeight,
        LayoutChange::Wrap(_) => super::schema::FileViewKey::Wrap,
        LayoutChange::Truncate(_) => super::schema::FileViewKey::TruncatePosition,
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

/// The owner of atomic config writes for one selected location.
#[derive(Debug)]
pub struct ConfigWriter {
    location: ConfigLocation,
    writes: AtomicU64,
}

impl Clone for ConfigWriter {
    fn clone(&self) -> Self {
        Self { location: self.location.clone(), writes: AtomicU64::new(self.writes.load(Ordering::Relaxed)) }
    }
}

impl PartialEq for ConfigWriter {
    fn eq(&self, other: &Self) -> bool {
        self.location == other.location
    }
}

impl Eq for ConfigWriter {}

impl ConfigWriter {
    /// Create a writer for the startup-selected config location.
    #[must_use]
    pub const fn new(location: ConfigLocation) -> Self {
        Self { location, writes: AtomicU64::new(0) }
    }

    /// The selected location, including the path that may be a symlink.
    #[must_use]
    pub const fn location(&self) -> &ConfigLocation {
        &self.location
    }

    /// Save one validated setting atomically.
    ///
    /// Existing TOML values outside the changed key survive. If the file
    /// became invalid after startup, it is left untouched.
    ///
    /// # Errors
    ///
    /// Return [`ConfigSaveError`] when the file cannot be read, parsed,
    /// rendered, written, or atomically replaced.
    pub fn save(&self, change: &ConfigChange) -> Result<(), ConfigSaveError> {
        self.save_all(&[change])
    }

    /// Save several validated settings in one read/patch/write cycle.
    ///
    /// Changes patch the same normalized table in order and the file is
    /// rendered, synced, and renamed once. Existing values outside the changed
    /// keys survive, and a batch is rejected whole when any change has no
    /// supported key.
    ///
    /// # Errors
    ///
    /// Return [`ConfigSaveError`] when the file cannot be read, parsed,
    /// rendered, written, or atomically replaced.
    pub fn save_all(&self, changes: &[&ConfigChange]) -> Result<(), ConfigSaveError> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        let path = &self.location.path;
        let mut table = Self::read_table(path)?;
        normalize::normalize_legacy_sections(&mut table);
        for change in changes {
            patch_table(path, &mut table, change)?;
        }
        self.write_table(&table)
    }

    /// The number of write cycles this writer performed. Test instrumentation.
    #[cfg_attr(not(test), allow(dead_code, reason = "only the tests read the counter"))]
    pub(crate) fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    /// Write a clean default config, regenerating every setting comment.
    ///
    /// # Errors
    ///
    /// Return [`ConfigSaveError`] when the file cannot be written or atomically
    /// replaced.
    pub(crate) fn reset(&self) -> Result<(), ConfigSaveError> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.write_table(&default_table())
    }

    fn write_table(&self, table: &Table) -> Result<(), ConfigSaveError> {
        let path = resolve_write_path(&self.location.path);
        let path = path.as_path();
        let rendered = render_table(table)?;
        let parent = parent_directory(path).unwrap_or_else(|| Path::new("."));
        let anchor = if parent.is_absolute() { Path::new("/") } else { Path::new(".") };
        let anchor_fd = sys::dir::open_dir(anchor).map_err(|source| ConfigSaveError::CreateDirectory {
            path: parent.to_owned(),
            source: io::Error::from(source),
        })?;
        sys::dir::create_dir_all_at(&anchor_fd, parent).map_err(|source| ConfigSaveError::CreateDirectory {
            path: parent.to_owned(),
            source: io::Error::from(source),
        })?;

        let directory = sys::dir::open_dir(parent).map_err(|source| ConfigSaveError::CreateTemporary {
            path: parent.to_owned(),
            source: io::Error::from(source),
        })?;
        let file_name = path.file_name().unwrap_or_else(|| OsStr::new("config.toml"));
        let mode = sys::stat::stat(path).ok().map(|stat| rustix::fs::Mode::from_raw_mode(stat.st_mode));
        let mut temporary =
            write_temporary(&directory, parent, Path::new(file_name), file_name, rendered.as_bytes(), mode)?;
        temporary.persist();
        Ok(())
    }

    fn read_table(path: &Path) -> Result<Table, ConfigSaveError> {
        let fd = match sys::file::open_read(path) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(Table::new()),
            Err(source) => {
                return Err(ConfigSaveError::ReadExisting { path: path.to_owned(), source: io::Error::from(source) });
            }
        };
        let read = sys::file::read_capped(&fd, sys::file::CONFIG_READ_MAX).map_err(|source| {
            ConfigSaveError::ReadExisting { path: path.to_owned(), source: io::Error::from(source) }
        })?;
        if read.truncated {
            return Err(ConfigSaveError::TooLarge { path: path.to_owned(), cap: sys::file::CONFIG_READ_MAX });
        }
        let text = String::from_utf8(read.bytes)
            .map_err(|source| ConfigSaveError::Utf8Existing { path: path.to_owned(), source: source.utf8_error() })?;
        text.parse::<Table>().map_err(|source| ConfigSaveError::ParseExisting { path: path.to_owned(), source })
    }
}

/// Resolve a symlinked config path to the file that actually receives the
/// write. Relative link targets resolve against the link's parent. A chain is
/// followed until a non-link or a 40-hop bound.
fn resolve_write_path(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        let Ok(stat) = sys::stat::lstat(&current) else {
            return current;
        };
        if !sys::stat::is_symlink(&stat) {
            return current;
        }
        let parent = parent_directory(&current).map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
        let Some(name) = current.file_name() else {
            return current;
        };
        let Ok(directory) = sys::dir::open_dir(&parent) else {
            return current;
        };
        let Ok(target) = sys::dir::readlinkat(&directory, Path::new(name)) else {
            return current;
        };
        let target = PathBuf::from(std::ffi::OsString::from_vec(target.into_bytes()));
        current = if target.is_absolute() { target } else { parent.join(target) };
    }
    current
}

fn write_temporary(
    directory: &OwnedFd,
    parent: &Path,
    target_name: &Path,
    file_name: &OsStr,
    bytes: &[u8],
    mode: Option<rustix::fs::Mode>,
) -> Result<TemporaryPath, ConfigSaveError> {
    for _ in 0..128 {
        let sequence = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("{}.tfm-tmp-{}-{sequence}", file_name.to_string_lossy(), sys::proc::pid());
        let name_path = Path::new(&name);
        let temp_path = parent.join(name_path);
        let file = match sys::file::create_exclusive_at(directory, name_path) {
            Ok(file) => file,
            Err(Errno::EXIST) => continue,
            Err(error) => {
                return Err(ConfigSaveError::CreateTemporary { path: temp_path, source: io::Error::from(error) });
            }
        };
        let temporary = TemporaryPath::new(temp_path.clone());
        if let Some(mode) = mode
            && let Err(source) = sys::file::fchmod(&file, mode)
        {
            return Err(ConfigSaveError::ChmodTemporary { path: temp_path, source: io::Error::from(source) });
        }
        if let Err(source) = sys::file::write_all(&file, bytes) {
            return Err(ConfigSaveError::WriteTemporary { path: temp_path, source: io::Error::from(source) });
        }
        if let Err(source) = sys::file::fsync(&file) {
            return Err(ConfigSaveError::SyncTemporary { path: temp_path, source: io::Error::from(source) });
        }
        drop(file);
        if let Err(source) = sys::dir::rename_at(directory, name_path, directory, target_name) {
            return Err(ConfigSaveError::ReplaceTarget {
                path: parent.join(target_name),
                source: io::Error::from(source),
            });
        }
        if let Err(source) = sys::file::fsync_dir(directory) {
            return Err(ConfigSaveError::SyncDirectory { path: parent.to_owned(), source: io::Error::from(source) });
        }
        return Ok(temporary);
    }
    Err(ConfigSaveError::CreateTemporary {
        path: parent.to_owned(),
        source: io::Error::new(io::ErrorKind::AlreadyExists, "couldn't create a temporary settings file"),
    })
}

/// Explain why tfm could not save a setting.
#[derive(Debug)]
pub enum ConfigSaveError {
    /// The existing config file could not be read.
    ReadExisting {
        /// The config path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The existing config file is not valid UTF-8.
    Utf8Existing {
        /// The config path.
        path: PathBuf,
        /// The UTF-8 error.
        source: Utf8Error,
    },
    /// The existing config file is not valid TOML.
    ParseExisting {
        /// The config path.
        path: PathBuf,
        /// The TOML parser error.
        source: toml::de::Error,
    },
    /// The existing config file is larger than the read cap.
    TooLarge {
        /// The config path.
        path: PathBuf,
        /// The byte cap that stopped the read.
        cap: usize,
    },
    /// A config section cannot hold supported settings.
    InvalidSection {
        /// The section that could not be patched.
        section: String,
        /// The config path.
        path: PathBuf,
    },
    /// The config parent directory could not be created.
    CreateDirectory {
        /// The parent directory.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// A temporary config file could not be created.
    CreateTemporary {
        /// The intended temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary config file could not be written.
    WriteTemporary {
        /// The temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary config file could not be synced.
    SyncTemporary {
        /// The temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary config file could not take the target mode.
    ChmodTemporary {
        /// The temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary file could not replace the config file.
    ReplaceTarget {
        /// The config path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The config parent directory could not be synced.
    SyncDirectory {
        /// The parent directory.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The config table could not be rendered as TOML.
    Serialize {
        /// The TOML serializer error.
        source: toml::ser::Error,
    },
}

impl fmt::Display for ConfigSaveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadExisting { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
            Self::Utf8Existing { path, source } => {
                write!(formatter, "couldn't read settings {}: invalid UTF-8: {source}", quoted_path(path))
            }
            Self::ParseExisting { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
            Self::TooLarge { path, cap } => {
                write!(formatter, "couldn't save settings to {}: over {cap} bytes", quoted_path(path))
            }
            Self::InvalidSection { section, path } => {
                write!(formatter, "couldn't save settings to {}: '[{section}]' must be a table", quoted_path(path))
            }
            Self::CreateDirectory { path, source } => {
                write!(formatter, "couldn't create the settings folder {}: {source}", quoted_path(path))
            }
            Self::CreateTemporary { path, source } => {
                write!(formatter, "couldn't create a temporary file at {}: {source}", quoted_path(path))
            }
            Self::WriteTemporary { path, source } => {
                write!(formatter, "couldn't write {}: {source}", quoted_path(path))
            }
            Self::SyncTemporary { path, source } => write!(formatter, "couldn't save {}: {source}", quoted_path(path)),
            Self::ChmodTemporary { path, source } => {
                write!(formatter, "couldn't set permissions on {}: {source}", quoted_path(path))
            }
            Self::ReplaceTarget { path, source } => {
                write!(formatter, "couldn't replace {}: {source}", quoted_path(path))
            }
            Self::SyncDirectory { path, source } => {
                write!(formatter, "couldn't save the settings folder {}: {source}", quoted_path(path))
            }
            Self::Serialize { source } => write!(formatter, "couldn't write the settings as TOML: {source}"),
        }
    }
}

impl std::error::Error for ConfigSaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ReadExisting { source, .. }
            | Self::CreateDirectory { source, .. }
            | Self::CreateTemporary { source, .. }
            | Self::WriteTemporary { source, .. }
            | Self::SyncTemporary { source, .. }
            | Self::ChmodTemporary { source, .. }
            | Self::ReplaceTarget { source, .. }
            | Self::SyncDirectory { source, .. } => Some(source),
            Self::Utf8Existing { source, .. } => Some(source),
            Self::ParseExisting { source, .. } => Some(source),
            Self::Serialize { source } => Some(source),
            Self::TooLarge { .. } | Self::InvalidSection { .. } => None,
        }
    }
}

/// A claimed temporary sibling, armed until the rename lands.
enum TemporaryPath {
    /// The temporary file exists and must be cleaned up on failure.
    Armed(PathBuf),
    /// The rename landed; nothing left to clean up.
    Persisted,
}

impl TemporaryPath {
    fn new(path: PathBuf) -> Self {
        Self::Armed(path)
    }

    fn persist(&mut self) {
        *self = Self::Persisted;
    }
}

impl Drop for TemporaryPath {
    fn drop(&mut self) {
        if let Self::Armed(path) = self {
            let (Some(parent), Some(name)) = (parent_directory(path), path.file_name()) else {
                return;
            };
            let Ok(directory) = sys::dir::open_dir(parent) else {
                return;
            };
            let _ = sys::dir::remove_file_at(&directory, Path::new(name));
        }
    }
}

fn parent_directory(path: &Path) -> Option<&Path> {
    path.parent().filter(|parent| !parent.as_os_str().is_empty())
}

fn patch_table(path: &Path, table: &mut Table, change: &ConfigChange) -> Result<(), ConfigSaveError> {
    let spec = spec_for(change.key()).ok_or_else(|| ConfigSaveError::InvalidSection {
        section: spec_section(change.key()),
        path: path.to_owned(),
    })?;
    match spec.section {
        "context-menu" => {
            let entry = table.entry("context-menu").or_insert_with(|| Value::Table(Table::new()));
            let Some(existing) = entry.as_table_mut() else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            if let ConfigChange::ContextMenuDocument(document) = change {
                merge_tables(existing, &document.to_toml());
            } else {
                existing.insert(spec.toml_key.to_owned(), change.toml_value());
            }
        }
        "appearance" => {
            let appearance = table.entry("appearance").or_insert_with(|| Value::Table(Table::new()));
            let Some(appearance) = appearance.as_table_mut() else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            if matches!(change.key(), ConfigKey::ThemeName | ConfigKey::ThemeMode) {
                remove_materialized_theme_palette(appearance);
            }
            appearance.insert(spec.toml_key.to_owned(), change.toml_value());
        }
        "sidebar" | "file-view" | "behavior" | "preview" | "terminal" | "status-bar" | "advanced" | "performance"
        | "notifications" | "keys" => {
            let section = table.entry(spec.section).or_insert_with(|| Value::Table(Table::new()));
            let Some(section) = section.as_table_mut() else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            section.insert(spec.toml_key.to_owned(), change.toml_value());
        }
        _ => return Err(ConfigSaveError::InvalidSection { section: spec.section.to_owned(), path: path.to_owned() }),
    }
    Ok(())
}

/// Merge a generated table into a live one. Nested tables merge, while scalars
/// and arrays the generated document owns replace the old value.
fn merge_tables(target: &mut Table, generated: &Table) {
    for (key, value) in generated {
        match (target.get_mut(key), value) {
            (Some(Value::Table(existing)), Value::Table(generated)) => merge_tables(existing, generated),
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

fn remove_materialized_theme_palette(theme: &mut Table) {
    let mut overrides = ThemeOverrides::default();
    for key in ThemeOverrides::keys() {
        let Some(value) = theme.get(key) else {
            return;
        };
        let Ok(SettingValue::Color(color)) = validate(ConfigKey::ThemeOverride(key), value) else {
            return;
        };
        if overrides.set(key, color).is_err() {
            return;
        }
    }
    if overrides.matching_builtin_palette().is_none() {
        return;
    }
    for key in ThemeOverrides::keys() {
        theme.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigChange, ConfigWriter};
    use crate::config::path::{ConfigLocation, ConfigOrigin};
    use crate::config::ui::{TransparentBg, UiStyle};
    use crate::icons::{IconMode, IconStyle};
    use crate::theme::{BUILT_INS, Color, ThemeMode, ThemeName, ThemeOverrides};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_PATH: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new(label: &str) -> Self {
            let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-writer-{label}-{}-{sequence}", std::process::id()));
            fs::create_dir_all(&path).expect("the test directory should be created");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn writer(path: PathBuf) -> ConfigWriter {
        ConfigWriter::new(ConfigLocation { path, origin: ConfigOrigin::Default })
    }

    fn append_overrides(contents: &mut String, overrides: &ThemeOverrides) {
        for key in ThemeOverrides::keys() {
            let color = overrides.get(key).expect("the test override should be present");
            contents.push_str(key);
            contents.push_str(" = \"");
            contents.push_str(&color.to_hex());
            contents.push_str("\"\n");
        }
    }

    fn tokyonight_overrides() -> ThemeOverrides {
        let preset =
            BUILT_INS.iter().find(|preset| preset.slug == "tokyonight").expect("the Tokyo Night preset should exist");
        ThemeOverrides::from_resolved_theme(&preset.dark)
    }

    #[test]
    fn a_missing_config_is_created_with_its_parent_directories() {
        let directory = TestDirectory::new("missing");
        let path = directory.path().join("nested").join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("[appearance]"));
        assert!(contents.contains("mode = \"light\""));
    }

    #[test]
    fn a_save_changes_only_the_selected_key_and_preserves_other_values() {
        let directory = TestDirectory::new("preserve");
        let path = directory.path().join("config.toml");
        fs::write(
            &path,
            "[appearance]\nname = \"github\"\nmode = \"dark\"\nbg = \"#010203\"\nnotAKey = true\n[file-view]\nanything = 42\n",
        )
        .expect("the config should be written");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::ThemeName(ThemeName::parse("dracula").expect("the theme should parse")))
            .expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("name = \"dracula\""));
        assert!(contents.contains("mode = \"dark\""));
        assert!(contents.contains("bg = \"#010203\""));
        assert!(contents.contains("notAKey = true"));
        assert!(contents.contains("[file-view]"));
        assert!(contents.contains("anything = 42"));
    }

    #[test]
    fn a_batch_save_lands_every_change_in_one_write() {
        let directory = TestDirectory::new("batch");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n[file-view]\nanything = 42\n")
            .expect("the config should be written");
        let writer = writer(path.clone());
        let mode = ConfigChange::ThemeMode(ThemeMode::Light);
        let width = ConfigChange::SidebarWidth(30);

        writer.save_all(&[&mode, &width]).expect("the batch should save");

        assert_eq!(writer.writes(), 1, "the whole batch rewrites the file once");
        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["mode"].as_str(), Some("light"));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(30));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["file-view"]["anything"].as_integer(), Some(42));
    }

    #[test]
    fn a_single_save_is_one_batch_write() {
        let directory = TestDirectory::new("single-batch");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the save should succeed");

        assert_eq!(writer.writes(), 1, "save delegates to one batch write");
        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("mode = \"light\""));
    }

    #[test]
    fn a_later_batch_change_wins_over_an_earlier_one() {
        let directory = TestDirectory::new("batch-order");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());
        let light = ConfigChange::ThemeMode(ThemeMode::Light);
        let dark = ConfigChange::ThemeMode(ThemeMode::Dark);

        writer.save_all(&[&light, &dark]).expect("the batch should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("mode = \"dark\""), "the last value wins: {contents}");
    }

    #[test]
    fn saving_a_theme_removes_a_materialized_builtin_palette() {
        let directory = TestDirectory::new("materialized-preset");
        let path = directory.path().join("config.toml");
        let mut contents = String::from("[appearance]\nname = \"tokyonight\"\n");
        append_overrides(&mut contents, &tokyonight_overrides());
        fs::write(&path, contents).expect("the config should be written");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::ThemeName(ThemeName::parse("aura").expect("the theme should parse")))
            .expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["name"].as_str(), Some("aura"));
        assert!(
            ThemeOverrides::keys().all(|key| table["appearance"].get(key).is_none()),
            "the materialized palette should be removed"
        );
    }

    #[test]
    fn saving_a_theme_preserves_a_complete_custom_palette() {
        let directory = TestDirectory::new("custom-palette");
        let path = directory.path().join("config.toml");
        let mut overrides = tokyonight_overrides();
        overrides.set("bg", Color::from_rgb(0x01, 0x02, 0x03)).expect("the background override should be known");
        let mut contents = String::from("[appearance]\nname = \"tokyonight\"\n");
        append_overrides(&mut contents, &overrides);
        fs::write(&path, contents).expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["mode"].as_str(), Some("light"));
        assert_eq!(table["appearance"]["bg"].as_str(), Some("#010203"), "the custom palette should remain intact");
        assert!(
            ThemeOverrides::keys().filter(|key| *key != "bg").all(|key| table["appearance"].get(key).is_some()),
            "the complete custom palette should remain intact"
        );
    }

    #[test]
    fn advanced_settings_save_under_the_advanced_section() {
        let directory = TestDirectory::new("advanced");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[advanced]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::DebugOverlay(true)).expect("the overlay toggle saves");
        writer
            .save(&ConfigChange::DebugOverlayCorner(crate::config::OverlayCorner::BottomRight))
            .expect("the corner saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["advanced"]["debug-overlay"].as_bool(), Some(true));
        assert_eq!(table["advanced"]["debug-overlay-corner"].as_str(), Some("bottom-right"));
        assert_eq!(table["advanced"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Diagnostics and maintenance settings."));
        assert!(contents.contains("# Show frame statistics. Redraws once a second while idle."));
        assert!(contents.contains("# Choose where the panel sits."));
    }

    #[test]
    fn windowed_rendering_saves_under_the_performance_section() {
        let directory = TestDirectory::new("performance");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[performance]\nnotAKey = true\n[status-bar]\nenabled = false\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WindowedRendering(false)).expect("the toggle saves");
        writer.save(&ConfigChange::StreamedLoading(false)).expect("the streaming toggle saves");
        writer.save(&ConfigChange::SmoothScrolling(false)).expect("the smooth toggle saves");
        writer.save(&ConfigChange::SmoothScrollMs(240)).expect("the budget saves");
        writer.save(&ConfigChange::IconCache(crate::thumbs::CacheMode::Memory)).expect("the icon cache saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["performance"]["windowed-rendering"].as_bool(), Some(false));
        assert_eq!(table["performance"]["streamed-loading"].as_bool(), Some(false));
        assert_eq!(table["behavior"]["smooth-scrolling"].as_bool(), Some(false));
        assert_eq!(table["behavior"]["smooth-scroll-ms"].as_integer(), Some(240));
        assert_eq!(table["performance"]["icon-cache"].as_str(), Some("memory"));
        assert_eq!(table["performance"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["status-bar"]["enabled"].as_bool(), Some(false), "other sections survive");
        assert!(contents.contains("# Cache and rendering settings."));
        assert!(contents.contains("# Draw only the visible rows plus a few more."));
        assert!(contents.contains("# Off draws every file, which uses more memory in huge folders."));
        assert!(contents.contains("# Show files and search results page by page as they arrive."));
        assert!(contents.contains("# Off waits for the whole folder before the first item."));
        assert!(contents.contains("# Glide wheel notches and focus reveals instead of jumping."));
        assert!(contents.contains("# How long a scroll takes to settle, from 0 to 800; 0 is instant."));
    }

    #[test]
    fn notification_settings_save_under_the_notifications_section() {
        let directory = TestDirectory::new("notifications");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[notifications]\nnotAKey = true\n[file-view]\nfolder-icons = false\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::NotificationDurationMs(2500)).expect("the duration saves");
        writer
            .save(&ConfigChange::NotificationDesktop(crate::config::DesktopNoticePolicy::Off))
            .expect("the policy saves");
        writer.save(&ConfigChange::NotificationAnimation(false)).expect("the animation flag saves");
        writer
            .save(&ConfigChange::NotificationVerbosity(crate::config::notification::NotificationVerbosity::Errors))
            .expect("the verbosity saves");
        writer
            .save(&ConfigChange::NotificationPosition(crate::config::notification::ToastPosition::BottomLeft))
            .expect("the position saves");
        writer
            .save(&ConfigChange::NotificationBarStyle(crate::config::notification::BarStyle::Chevrons))
            .expect("the bar style saves");
        writer.save(&ConfigChange::NotificationShowIcons(true)).expect("the icon column saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["notifications"]["duration-ms"].as_integer(), Some(2500));
        assert_eq!(table["notifications"]["desktop"].as_str(), Some("off"));
        assert_eq!(table["notifications"]["animation"].as_bool(), Some(false));
        assert_eq!(table["notifications"]["verbosity"].as_str(), Some("errors"));
        assert_eq!(table["notifications"]["position"].as_str(), Some("bottom-left"));
        assert_eq!(table["notifications"]["bar-style"].as_str(), Some("chevrons"));
        assert_eq!(table["notifications"]["show-icons"].as_bool(), Some(true));
        assert_eq!(table["notifications"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["file-view"]["folder-icons"].as_bool(), Some(false), "other sections survive");
        assert!(contents.contains("# Notification settings."));
        assert!(contents.contains("# Milliseconds a toast stays, from 1000 to 10000."));
    }

    #[test]
    fn the_ui_style_saves_under_the_appearance_section() {
        let directory = TestDirectory::new("ui-style");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::UiStyle(UiStyle::Outline)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["ui-style"].as_str(), Some("outline"));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Choose solid or outlined surfaces."));
    }

    #[test]
    fn the_transparent_bg_saves_its_canonical_name_under_appearance() {
        let directory = TestDirectory::new("transparent-bg");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::TransparentBg(TransparentBg::Force)).expect("the mode should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["transparent-bg"].as_str(), Some("force"));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Show your terminal background behind the app; off keeps the set color."));
    }

    #[test]
    fn the_scrim_settings_save_under_appearance() {
        let directory = TestDirectory::new("scrim-settings");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nscrim = \"dim\"\nscrim-dim = 40\n").expect("the legacy config should be written");
        let writer = writer(path.clone());
        let style = ConfigChange::ScrimStyle(crate::config::ScrimStyle::None);
        let strength = ConfigChange::ScrimStrength(60);

        writer.save_all(&[&style, &strength]).expect("both scrim settings should save");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["scrim-style"].as_str(), Some("none"));
        assert_eq!(table["appearance"]["scrim-strength"].as_integer(), Some(60));
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn saving_normalizes_the_legacy_ui_transparent_bg() {
        let directory = TestDirectory::new("transparent-bg-legacy");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\ntransparent-bg = true\n").expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::TransparentBg(TransparentBg::Off)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["transparent-bg"].as_str(), Some("off"), "the changed value wins");
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn icon_settings_save_under_the_appearance_section() {
        let directory = TestDirectory::new("icon-settings");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nicon-transparency = \"alpha-except-floating\"\nnotAKey = true\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::IconStyle(IconStyle::Outline)).expect("the icon style should save");
        writer.save(&ConfigChange::IconMode(IconMode::Glyph)).expect("the icon mode should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["icon-style"].as_str(), Some("outline"));
        assert_eq!(table["appearance"]["icon-transparency"].as_str(), Some("alpha-except-floating"));
        assert_eq!(table["appearance"]["icon-mode"].as_str(), Some("glyph"));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
    }

    #[test]
    fn the_file_view_folder_icons_flag_saves() {
        let directory = TestDirectory::new("folder-icons");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[file-view]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::FolderIcons(false)).expect("the folder icons flag should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["file-view"]["folder-icons"].as_bool(), Some(false));
        assert_eq!(table["file-view"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Show identity, lock, and link artwork on folder tiles."));
    }

    #[test]
    fn sidebar_flags_save_under_the_sidebar_section() {
        let directory = TestDirectory::new("sidebar-flags");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[sidebar]\nsidebar-width = 30\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::SidebarSectionTitles(true)).expect("the titles flag should save");
        writer
            .save(&ConfigChange::SidebarTitlePosition(crate::config::TitlePosition::Right))
            .expect("the title position should save");
        writer.save(&ConfigChange::SidebarTitle(crate::config::SidebarTitle::None)).expect("the title should save");
        writer.save(&ConfigChange::SidebarShowUserDirs(false)).expect("the user-dirs flag should save");
        writer.save(&ConfigChange::SidebarShowBookmarks(false)).expect("the bookmarks flag should save");
        writer.save(&ConfigChange::SidebarShowDevices(false)).expect("the devices flag should save");
        writer.save(&ConfigChange::SidebarFolderIcons(false)).expect("the folder icons flag should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["sidebar"]["section-titles"].as_bool(), Some(true));
        assert_eq!(table["sidebar"]["section-title-position"].as_str(), Some("right"));
        assert_eq!(table["sidebar"]["title"].as_str(), Some("none"));
        assert_eq!(table["sidebar"]["show-user-dirs"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["show-bookmarks"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["show-devices"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["folder-icons"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(30));
        assert_eq!(table["sidebar"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Name each sidebar group instead of using dividers."));
    }

    #[test]
    fn status_bar_settings_save_under_the_status_bar_section() {
        use crate::config::{Alignment, BarPosition, CountStyle, SizeFormat, StatusClick, StatusSurface};

        let directory = TestDirectory::new("status-bar");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[status-bar]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::StatusBarAlign(Alignment::Right)).expect("the alignment saves");
        writer.save(&ConfigChange::StatusBarPadding(3)).expect("the padding saves");
        writer.save(&ConfigChange::StatusBarSurface(StatusSurface::Transparent)).expect("the surface saves");
        writer.save(&ConfigChange::StatusBarSizeFormat(SizeFormat::Bytes)).expect("the format saves");
        writer.save(&ConfigChange::StatusBarClick(StatusClick::InvertSelection)).expect("the click saves");
        writer.save(&ConfigChange::StatusBarCount(CountStyle::Selected)).expect("the count style saves");
        writer.save(&ConfigChange::StatusBarPosition(BarPosition::Top)).expect("the position saves");
        writer.save(&ConfigChange::StatusBarTransient(false)).expect("the transient toggle saves");
        writer.save(&ConfigChange::StatusBarTransientMs(4000)).expect("the timeout saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["status-bar"]["align"].as_str(), Some("right"));
        assert_eq!(table["status-bar"]["padding"].as_integer(), Some(3));
        assert_eq!(table["status-bar"]["surface"].as_str(), Some("transparent"));
        assert_eq!(table["status-bar"]["size-format"].as_str(), Some("bytes"));
        assert_eq!(table["status-bar"]["click-action"].as_str(), Some("invert-selection"));
        assert_eq!(table["status-bar"]["count"].as_str(), Some("selected"));
        assert_eq!(table["status-bar"]["position"].as_str(), Some("top"));
        assert_eq!(table["status-bar"]["transient"].as_bool(), Some(false));
        assert_eq!(table["status-bar"]["transient-ms"].as_integer(), Some(4000));
        assert_eq!(table["status-bar"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Status bar settings."));
    }

    #[test]
    fn a_preset_save_leaves_explicit_search_preferences_untouched() {
        let directory = TestDirectory::new("search-flags");
        let path = directory.path().join("config.toml");
        fs::write(&path, "").expect("write");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::TypeToSearch(false)).expect("the flag should save");
        writer.save(&ConfigChange::SearchArrowNavigation(false)).expect("the flag should save");
        writer.save(&ConfigChange::RecursiveSearch(true)).expect("the flag should save");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["type-to-search"].as_bool(), Some(false));
        assert_eq!(table["file-view"]["navigate-during-search"].as_bool(), Some(false));
        assert_eq!(table["file-view"]["recursive-search"].as_bool(), Some(true));

        writer.save(&ConfigChange::KeymapPreset(crate::keys::presets::KeymapPreset::Yazi)).expect("the preset saves");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["keys"]["preset"].as_str(), Some("yazi"));
        assert_eq!(table["file-view"]["type-to-search"].as_bool(), Some(false), "the explicit value survives");

        writer.save(&ConfigChange::KeymapPreset(crate::keys::presets::KeymapPreset::Tfm)).expect("the preset saves");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["type-to-search"].as_bool(), Some(false), "still the explicit value");
    }

    #[test]
    fn saving_normalizes_renamed_legacy_sidebar_flags() {
        let directory = TestDirectory::new("sidebar-legacy-normalize");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nsidebar-section-titles = true\nsidebar-show-devices = false\n")
            .expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::SidebarWidth(28)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["sidebar"]["section-titles"].as_bool(), Some(true), "the renamed key lands correctly");
        assert_eq!(table["sidebar"]["show-devices"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(28));
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn saving_moves_a_key_out_of_its_current_section() {
        let directory = TestDirectory::new("current-section-move");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nthumbnail-fit = \"stretch\"\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the unrelated save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["thumbnail-fit"].as_str(), Some("stretch"), "the key lands in file-view");
        assert!(table["appearance"].get("thumbnail-fit").is_none(), "the old location is gone");

        writer.save(&ConfigChange::ThumbnailFit(crate::config::ThumbnailFit::Crop)).expect("the fit should save");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["thumbnail-fit"].as_str(), Some("crop"), "a fit change writes to file-view");
    }

    #[test]
    fn an_unrelated_save_rewrites_legacy_spellings_canonically() {
        let directory = TestDirectory::new("legacy-canonical");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nsidebar-title = true\ntransparent-bg = \"on\"\nforced-glyphs = true\n")
            .expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the unrelated save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["sidebar"]["title"].as_str(), Some("tfm"), "the boolean title becomes its mode");
        assert_eq!(table["appearance"]["transparent-bg"].as_str(), Some("force"), "\"on\" becomes force");
        assert_eq!(table["appearance"]["icon-mode"].as_str(), Some("glyph"), "forced glyphs become glyph mode");
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn every_written_section_and_key_carries_its_help_comment() {
        use crate::config::schema::specs;

        let directory = TestDirectory::new("comment-coverage");
        let path = directory.path().join("config.toml");
        writer(path.clone()).reset().expect("the default document should save");
        let contents = fs::read_to_string(&path).expect("the config should exist");

        let mut section = String::new();
        let mut comments: Vec<String> = Vec::new();
        let mut previous = String::from("# (start)");
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                assert!(previous.starts_with("# "), "section {trimmed} needs a header comment");
                section = trimmed.trim_matches(['[', ']']).to_owned();
                comments.clear();
            } else if let Some(comment) = trimmed.strip_prefix("# ") {
                comments.push(comment.to_owned());
            } else if let Some((key, _)) = trimmed.split_once('=') {
                let key = key.trim().trim_matches('"');
                if let Some(spec) = specs().find(|spec| spec.section == section && spec.toml_key == key) {
                    assert!(
                        comments.iter().any(|comment| comment == spec.help),
                        "{section}.{key} should carry its help comment"
                    );
                }
                comments.clear();
            }
            previous = trimmed.to_owned();
        }
    }

    #[test]
    fn saving_keeps_the_surface_value_over_a_legacy_duplicate() {
        let directory = TestDirectory::new("duplicate-save");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[browser]\ntile-gap = 2\n[file-view]\ntile-gap = 4\n").expect("write");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WheelStep(3)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["tile-gap"].as_integer(), Some(4), "the live value survives");
        assert!(table.get("browser").is_none(), "the losing legacy duplicate is dropped");
    }

    #[test]
    fn normalize_leaves_non_table_legacy_sections_alone() {
        let directory = TestDirectory::new("non-table-legacy");
        let path = directory.path().join("config.toml");
        fs::write(&path, "browser = true\n[ui]\nsidebar-width = 32\n").expect("write");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WheelStep(2)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["browser"].as_bool(), Some(true), "unknown shapes survive untouched");
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(32));
        assert!(table.get("ui").is_none());
    }

    #[test]
    fn saving_a_theme_removes_a_legacy_materialized_palette() {
        let directory = TestDirectory::new("legacy-materialized-save");
        let path = directory.path().join("config.toml");
        let mut contents = String::from("[theme]\nname = \"tokyonight\"\n");
        append_overrides(&mut contents, &tokyonight_overrides());
        fs::write(&path, contents).expect("write");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::ThemeName(ThemeName::parse("aura").expect("the theme should parse")))
            .expect("the config should save");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["name"].as_str(), Some("aura"));
        assert!(
            ThemeOverrides::keys().all(|key| table["appearance"].get(key).is_none()),
            "the materialized palette should be gone"
        );
        assert!(table.get("theme").is_none());
    }

    #[test]
    fn saving_normalizes_legacy_sections_and_keeps_unknown_keys() {
        let directory = TestDirectory::new("normalize");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[browser]\ntile-gap = 2\ndouble-click-ms = 150\nnotAKey = true\n[ui]\nsidebar-width = 32\n")
            .expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WheelStep(3)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["tile-gap"].as_integer(), Some(2));
        assert_eq!(table["behavior"]["double-click-ms"].as_integer(), Some(150));
        assert_eq!(table["behavior"]["wheel-step"].as_integer(), Some(3));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(32));
        assert_eq!(table["browser"]["notAKey"].as_bool(), Some(true), "unknown keys stay where they were");
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn a_non_table_ui_section_reports_a_typed_save_error() {
        let directory = TestDirectory::new("invalid-ui-section");
        let path = directory.path().join("config.toml");
        fs::write(&path, "appearance = true\n").expect("the config should be written");
        let writer = writer(path);

        let error =
            writer.save(&ConfigChange::UiStyle(UiStyle::Outline)).expect_err("a non-table UI section should fail");

        assert!(matches!(error, super::ConfigSaveError::InvalidSection { .. }));
    }

    #[test]
    fn every_integer_schema_default_parses() {
        use crate::config::schema::{SettingKind, specs};

        for spec in specs() {
            if spec.kind == SettingKind::Integer {
                assert!(
                    spec.default_text.parse::<i64>().is_ok(),
                    "{:?} default {:?} must parse, or the default table drops it",
                    spec.key,
                    spec.default_text
                );
            }
        }
    }

    #[test]
    fn generated_comments_describe_supported_settings() {
        let directory = TestDirectory::new("comments");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::System)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("# Choose dark or light, or let the terminal decide."));
        assert!(!contents.contains("# Applies now."));
    }

    #[test]
    fn invalid_existing_toml_is_not_overwritten() {
        let directory = TestDirectory::new("invalid");
        let path = directory.path().join("config.toml");
        let original = "[theme\nname = \"github\"\n";
        fs::write(&path, original).expect("the config should be written");
        let writer = writer(path.clone());

        let error = writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect_err("invalid TOML should fail");

        assert!(matches!(error, super::ConfigSaveError::ParseExisting { .. }));
        assert_eq!(fs::read_to_string(path).expect("the config should exist"), original);
    }

    #[test]
    fn a_successful_save_leaves_no_temporary_file() {
        let directory = TestDirectory::new("temporary");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let entries: Vec<_> = fs::read_dir(directory.path())
            .expect("the directory should be readable")
            .map(|entry| entry.expect("the entry should be readable").file_name())
            .collect();
        assert_eq!(entries, [path.file_name().expect("the config should have a file name")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_temporary_write_leaves_the_original_target_intact() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TestDirectory::new("failed-write");
        let path = directory.path().join("config.toml");
        let original = "[appearance]\nname = \"github\"\n";
        fs::write(&path, original).expect("the config should be written");
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o500))
            .expect("the directory permissions should change");
        let writer = writer(path.clone());

        let error =
            writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect_err("the temporary write should fail");

        assert!(matches!(error, super::ConfigSaveError::CreateTemporary { .. }));
        assert_eq!(fs::read_to_string(path).expect("the config should exist"), original);
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
            .expect("the directory permissions should be restored");
    }

    #[test]
    fn the_saved_file_parses_back_to_the_expected_setting() {
        let directory = TestDirectory::new("round-trip");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["mode"].as_str(), Some("light"));
    }
}

#[cfg(test)]
mod review_tests {
    use super::{ConfigChange, ConfigWriter};
    use crate::config::ConfigLocation;
    use crate::config::ConfigOrigin;
    use crate::theme::ThemeMode;
    use std::fs;
    use std::path::Path;

    #[test]
    fn saving_keeps_a_symlinked_config_a_link() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-symlink-{}", std::process::id()));
        let target = directory.join("dotfiles.toml");
        let link = directory.join("config.toml");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        fs::write(&target, "[appearance]\nname = \"github\"\n").expect("target");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        let writer = ConfigWriter::new(ConfigLocation { path: link.clone(), origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");
        assert!(fs::symlink_metadata(&link).expect("link").file_type().is_symlink(), "the link stays a link");
        assert!(fs::read_to_string(&target).expect("target").contains("mode = \"light\""), "the target receives it");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_preserves_the_target_mode_through_a_relative_link() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = std::env::temp_dir().join(format!("tfm-writer-symlink-mode-{}", std::process::id()));
        let real = directory.join("real");
        let link = directory.join("config.toml");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&real).expect("directory");
        fs::write(real.join("dotfiles.toml"), "[appearance]\nname = \"github\"\n").expect("target");
        fs::set_permissions(real.join("dotfiles.toml"), fs::Permissions::from_mode(0o640)).expect("mode");
        symlink(Path::new("real/dotfiles.toml"), &link).expect("relative link");
        let writer = ConfigWriter::new(ConfigLocation { path: link, origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");
        let mode = fs::metadata(real.join("dotfiles.toml")).expect("target").permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "the target keeps its mode");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_config_over_the_read_cap_reports_a_save_error() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-too-large-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let path = directory.join("config.toml");
        fs::write(&path, "x".repeat(crate::sys::file::CONFIG_READ_MAX + 1)).expect("large file");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });
        let error = writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect_err("too large");
        assert!(matches!(error, super::ConfigSaveError::TooLarge { .. }), "{error}");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn identical_keys_in_two_sections_each_get_their_comment() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-comments-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let path = directory.join("config.toml");
        fs::write(&path, "[status-bar]\nenabled = false\n[context-menu]\nenabled = true\n").expect("config");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::NotificationDurationMs(2500)).expect("save");
        let text = fs::read_to_string(&path).expect("config");
        let commented = text
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[1].starts_with("enabled =") && pair[0].starts_with("# "))
            .count();
        assert_eq!(commented, 2, "both sections keep their own enabled comment:\n{text}");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_a_context_document_merges_and_keeps_unknown_keys() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-context-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let path = directory.join("config.toml");
        fs::write(
            &path,
            "[context-menu]\nunknown-top = true\n\n[context-menu.layout]\nfiles = [\"open\"]\nunknown-surface = [\"x\"]\n\n[pick]\nfoo = 1\n",
        )
        .expect("config");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });
        let document = crate::config::ContextMenuSettings::default();
        writer.save(&ConfigChange::ContextMenuDocument(document)).expect("save");
        let table: toml::Table = fs::read_to_string(&path).expect("config").parse().expect("parse");
        assert_eq!(table["context-menu"]["unknown-top"].as_bool(), Some(true));
        assert_eq!(table["context-menu"]["layout"]["unknown-surface"][0].as_str(), Some("x"));
        assert_eq!(table["pick"]["foo"].as_integer(), Some(1));
        assert!(table["context-menu"]["layout"]["files"].as_array().is_some());
        let _ = fs::remove_dir_all(&directory);
    }
}
