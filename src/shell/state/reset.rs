//! Restore the live settings snapshot to its defaults.

use super::ShellState;
use crate::config::StatusBarSettings;
use crate::config::writer::ConfigChange;
use crate::icons::IconSettings;
use crate::shell::overlay::OverlayState;

impl ShellState {
    /// Restore every live setting to its default.
    ///
    /// Returns one [`ConfigChange`] per restored setting so the runtime can
    /// replay each through the normal live-apply path. The state is already at
    /// the defaults when this returns; the changes only drive the visuals.
    #[allow(clippy::too_many_lines, reason = "one default per live setting keeps the reset complete")]
    pub(super) fn reset_to_defaults(&mut self) -> Vec<ConfigChange> {
        use crate::browser::geometry::LayoutChange;

        let ui = crate::config::UiSettings::default();
        let icons = IconSettings::default();
        let layout = crate::browser::geometry::BrowserLayout::default();
        let sidebar = crate::config::SidebarSettings::default();
        let visibility = sidebar.visibility();
        let status = StatusBarSettings::default();
        let notifications = crate::config::NotificationSettings::default();
        let preset = crate::keys::presets::KeymapPreset::default();
        let overlay = OverlayState::default();

        self.ui_style = ui.style();
        self.transparent_bg = ui.transparent_bg();
        self.scrim = ui.scrim();
        self.thumbnail_fit = crate::config::ThumbnailFit::default();
        self.icons = icons;
        self.browser_layout = layout;
        self.sidebar = sidebar;
        self.double_click_ms = crate::config::DOUBLE_CLICK_MS_DEFAULT;
        self.drag_threshold_cells = crate::config::DRAG_THRESHOLD_CELLS_DEFAULT;
        self.loading_delay_ms = crate::config::LOADING_DELAY_MS_DEFAULT;
        self.wheel_step = crate::config::WHEEL_STEP_DEFAULT;
        self.preview_open = false;
        self.preview_width = crate::config::PREVIEW_WIDTH_DEFAULT;
        self.preview_wrap = crate::browser::geometry::WrapMode::None;
        self.preview_line_numbers = false;
        self.preview_info = crate::config::preview::InfoMode::None;
        self.preview_info_details = false;
        self.preview_divider = false;
        self.preview_folder_style = crate::config::preview::FolderStyle::Tree;
        self.preview_folder_summary = false;
        self.preview_tree_style = crate::config::preview::TreeStyle::Line;
        self.preview_tree_connector_color = false;
        self.preview_folder_icons = true;
        self.terminal = crate::config::TerminalSettings::default();
        self.file_view = preset.browser_view();
        self.type_to_search = !preset.disables_type_to_search();
        self.search_arrow_navigation = true;
        self.recursive_search = false;
        self.match_highlight = true;
        self.hidden_muted = true;
        self.folder_icons = true;
        self.tab_bar = false;
        self.dual_pane = false;
        self.restore_session = false;
        self.status_bar = status;
        self.overlay = overlay;
        self.windowed_rendering = crate::config::WINDOWED_RENDERING_DEFAULT;
        self.streamed_loading = crate::config::STREAMED_LOADING_DEFAULT;
        self.smooth_scrolling = crate::config::SMOOTH_SCROLLING_DEFAULT;
        self.smooth_scroll_ms = crate::config::SMOOTH_SCROLL_MS_DEFAULT;
        self.notifications = notifications;
        self.thumbnails = crate::config::THUMBNAILS_DEFAULT;
        self.thumbnail_file_cap = crate::config::THUMBNAIL_FILE_CAP_DEFAULT_MIB;
        self.thumbnail_cache = crate::config::THUMBNAIL_CACHE_DEFAULT;
        self.icon_cache = crate::config::ICON_CACHE_DEFAULT;
        self.archive_index_cache = crate::config::ARCHIVE_INDEX_CACHE_DEFAULT;
        self.key_config = crate::keys::config::KeyConfig::default();
        self.binding_errors.clear();
        self.reset_context_settings();
        if let Some(capture) = self.capture_mut() {
            *capture = crate::keys::capture::CaptureState::Idle;
        }
        vec![
            ConfigChange::UiStyle(ui.style()),
            ConfigChange::TransparentBg(ui.transparent_bg()),
            ConfigChange::ScrimStyle(ui.scrim().style()),
            ConfigChange::ScrimStrength(ui.scrim().strength()),
            ConfigChange::ThumbnailFit(crate::config::ThumbnailFit::default()),
            ConfigChange::IconStyle(icons.style()),
            ConfigChange::IconMode(icons.mode()),
            ConfigChange::BrowserLayout(LayoutChange::TileWidth(layout.tile_width())),
            ConfigChange::BrowserLayout(LayoutChange::TileHeight(layout.tile_height())),
            ConfigChange::BrowserLayout(LayoutChange::Gap(layout.gap())),
            ConfigChange::BrowserLayout(LayoutChange::IconSize(layout.icon_size())),
            ConfigChange::BrowserLayout(LayoutChange::ListRowHeight(layout.list_row_height())),
            ConfigChange::BrowserLayout(LayoutChange::Wrap(layout.wrap())),
            ConfigChange::BrowserLayout(LayoutChange::Truncate(layout.truncate())),
            ConfigChange::SidebarWidth(sidebar.width()),
            ConfigChange::SidebarTitle(sidebar.title()),
            ConfigChange::SidebarSectionTitles(sidebar.section_titles()),
            ConfigChange::SidebarTitlePosition(sidebar.title_position()),
            ConfigChange::SidebarFolderIcons(sidebar.folder_icons()),
            ConfigChange::SidebarShowRecent(visibility.recent()),
            ConfigChange::SidebarShowStarred(visibility.starred()),
            ConfigChange::SidebarShowTrash(visibility.trash()),
            ConfigChange::SidebarShowUserDirs(visibility.user_dirs()),
            ConfigChange::SidebarShowBookmarks(visibility.bookmarks()),
            ConfigChange::SidebarShowDevices(visibility.devices()),
            ConfigChange::DoubleClickMs(self.double_click_ms),
            ConfigChange::DragThresholdCells(self.drag_threshold_cells),
            ConfigChange::LoadingDelayMs(self.loading_delay_ms),
            ConfigChange::WheelStep(self.wheel_step),
            ConfigChange::PreviewWidth(self.preview_width),
            ConfigChange::PreviewEnabled(self.preview_open),
            ConfigChange::PreviewWrap(self.preview_wrap),
            ConfigChange::PreviewLineNumbers(self.preview_line_numbers),
            ConfigChange::PreviewInfo(self.preview_info),
            ConfigChange::PreviewInfoDetails(self.preview_info_details),
            ConfigChange::PreviewDivider(self.preview_divider),
            ConfigChange::PreviewFolderStyle(self.preview_folder_style),
            ConfigChange::PreviewFolderSummary(self.preview_folder_summary),
            ConfigChange::PreviewTreeStyle(self.preview_tree_style),
            ConfigChange::PreviewTreeConnectorColor(self.preview_tree_connector_color),
            ConfigChange::PreviewFolderIcons(self.preview_folder_icons),
            ConfigChange::TerminalHeight(self.terminal.height()),
            ConfigChange::TerminalInsideFileView(self.terminal.inside_file_view()),
            ConfigChange::TerminalScrollbackMb(self.terminal.scrollback_mb()),
            ConfigChange::TerminalThemeSync(self.terminal.theme_sync()),
            ConfigChange::TerminalKeepOpenOnExit(self.terminal.keep_open_on_exit()),
            ConfigChange::TerminalPasteOnDrop(self.terminal.paste_on_drop()),
            ConfigChange::TerminalOpenAtHome(self.terminal.open_at_home()),
            ConfigChange::TerminalShell(self.terminal.shell().to_owned()),
            ConfigChange::TypeToSearch(self.type_to_search),
            ConfigChange::SearchArrowNavigation(self.search_arrow_navigation),
            ConfigChange::RecursiveSearch(self.recursive_search),
            ConfigChange::MatchHighlight(self.match_highlight),
            ConfigChange::HiddenMuted(self.hidden_muted),
            ConfigChange::FolderIcons(self.folder_icons),
            ConfigChange::TabBar(self.tab_bar),
            ConfigChange::DualPane(self.dual_pane),
            ConfigChange::RestoreSession(self.restore_session),
            ConfigChange::StatusBarEnabled(status.enabled()),
            ConfigChange::StatusBarAlign(status.align()),
            ConfigChange::StatusBarPadding(status.padding()),
            ConfigChange::StatusBarSurface(status.surface()),
            ConfigChange::StatusBarCount(status.count()),
            ConfigChange::StatusBarShowSize(status.show_size()),
            ConfigChange::StatusBarSizeFormat(status.size_format()),
            ConfigChange::StatusBarShowHidden(status.show_hidden()),
            ConfigChange::StatusBarShowBreakdown(status.show_breakdown()),
            ConfigChange::StatusBarShowSort(status.show_sort()),
            ConfigChange::StatusBarShowView(status.show_view()),
            ConfigChange::StatusBarClick(status.click()),
            ConfigChange::StatusBarPosition(status.position()),
            ConfigChange::StatusBarTransient(status.transient()),
            ConfigChange::StatusBarTransientMs(status.transient_ms()),
            ConfigChange::StatusBarTransientNavigation(status.transient_navigation()),
            ConfigChange::DebugOverlay(overlay.visible()),
            ConfigChange::DebugOverlayCorner(overlay.corner()),
            ConfigChange::WindowedRendering(self.windowed_rendering),
            ConfigChange::StreamedLoading(self.streamed_loading),
            ConfigChange::SmoothScrolling(self.smooth_scrolling),
            ConfigChange::SmoothScrollMs(self.smooth_scroll_ms),
            ConfigChange::NotificationDurationMs(notifications.duration().get()),
            ConfigChange::NotificationVerbosity(notifications.verbosity()),
            ConfigChange::NotificationDesktop(notifications.desktop()),
            ConfigChange::NotificationPosition(notifications.position()),
            ConfigChange::NotificationBarStyle(notifications.bar_style()),
            ConfigChange::NotificationShowIcons(notifications.show_icons()),
            ConfigChange::NotificationAnimation(notifications.animation()),
            ConfigChange::Thumbnails(self.thumbnails),
            ConfigChange::ThumbnailFileCap(self.thumbnail_file_cap),
            ConfigChange::ThumbnailCache(self.thumbnail_cache),
            ConfigChange::IconCache(self.icon_cache),
            ConfigChange::ArchiveIndexCache(self.archive_index_cache),
            ConfigChange::ContextMenuDocument(self.context_menu.clone()),
            ConfigChange::KeymapPreset(preset),
        ]
    }
}
