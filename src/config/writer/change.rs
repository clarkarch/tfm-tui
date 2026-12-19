//! The validated config changes the writer persists.
//!
//! One variant per setting family. The writer owns the key mapping and the
//! TOML value for each, so a new setting adds one variant and its two matches.

use crate::config::ui::{TransparentBg, UiStyle};
use crate::icons::{IconMode, IconStyle};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::theme::{ThemeMode, ThemeName};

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
    PreviewInfo(crate::config::preview::InfoMode),
    /// Change whether the preview header details line is shown.
    PreviewInfoDetails(bool),
    /// Change whether the preview header divider is shown.
    PreviewDivider(bool),
    /// Change how a folder preview shows its entries.
    PreviewFolderStyle(crate::config::preview::FolderStyle),
    /// Change whether the counts above a folder tree are shown.
    PreviewFolderSummary(bool),
    /// Change the branch connector style of a folder tree.
    PreviewTreeStyle(crate::config::preview::TreeStyle),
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
    /// Change the selected-size format.
    StatusBarSizeFormat(crate::config::status_bar::SizeFormat),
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
}
