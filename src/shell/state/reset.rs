//! Restore the live settings snapshot to its defaults.

use super::ShellState;
use crate::config::writer::ConfigChange;
use crate::shell::overlay::OverlayState;

impl ShellState {
    /// Restore every live setting to its default.
    ///
    /// Returns one [`ConfigChange`] per restored setting so the runtime can
    /// replay each through the normal live-apply path. The state is already at
    /// the defaults when this returns; the changes only drive the visuals.
    ///
    /// The defaults come from one [`crate::config::Config::default`] snapshot,
    /// the same owner construction reads, so a changed default cannot drift
    /// between startup and reset.
    #[allow(clippy::too_many_lines, reason = "one default per live setting keeps the reset complete")]
    pub(super) fn reset_to_defaults(&mut self) -> Vec<ConfigChange> {
        use crate::browser::geometry::LayoutChange;

        let defaults = crate::config::Config::default();
        let ui = defaults.ui;
        let icons = defaults.icons;
        let layout = defaults.browser.layout();
        let preferences = defaults.browser.preferences();
        let sidebar = defaults.sidebar;
        let visibility = sidebar.visibility();
        let behavior = defaults.behavior;
        let status = defaults.status_bar;
        let notifications = defaults.notifications;
        let overlay = OverlayState::new(defaults.advanced.enabled(), defaults.advanced.corner());

        self.ui_style = ui.style();
        self.transparent_bg = ui.transparent_bg();
        self.size_units = ui.size_units();
        self.scrim = ui.scrim();
        self.thumbnail_fit = defaults.browser.thumbnail_fit();
        let icon_effect_changes: Vec<ConfigChange> =
            self.icons.effect().diff(&icons.effect()).map(ConfigChange::IconEffect).collect();
        self.icons = icons;
        self.browser_layout = layout;
        self.sidebar = sidebar;
        self.double_click_ms = behavior.double_click_ms();
        self.drag_threshold_cells = behavior.drag_threshold_cells();
        self.loading_delay_ms = behavior.loading_delay_ms();
        self.wheel_step = behavior.wheel_step();
        self.preview_open = defaults.preview.enabled();
        self.preview_width = defaults.preview.width();
        self.preview_wrap = defaults.preview.wrap();
        self.preview_line_numbers = defaults.preview.line_numbers();
        self.preview_markdown_style = defaults.preview.markdown_style();
        self.preview_info = defaults.preview.info();
        self.preview_info_details = defaults.preview.info_details();
        self.preview_divider = defaults.preview.divider();
        self.preview_entry_style = defaults.preview.entry_style();
        self.preview_folder_summary = defaults.preview.folder_summary();
        self.preview_tree_style = defaults.preview.tree_style();
        self.preview_tree_connector_color = defaults.preview.tree_connector_color();
        self.preview_folder_icons = defaults.preview.folder_icons();
        self.terminal = defaults.terminal.clone();
        self.preferences = preferences;
        self.type_to_search = defaults.browser.type_to_search();
        self.search_arrow_navigation = defaults.browser.search_arrow_navigation();
        self.recursive_search = defaults.browser.recursive_search();
        self.match_highlight = defaults.browser.match_highlight();
        self.hidden_muted = defaults.browser.hidden_muted();
        self.folder_icons = defaults.browser.folder_icons();
        self.tab_bar = defaults.browser.tab_bar();
        self.dual_pane = defaults.browser.dual_pane();
        self.restore_session = behavior.restore_session();
        self.persist_undo = behavior.persist_undo();
        self.resize_edges = behavior.resize_edges();
        self.status_bar = status;
        self.overlay = overlay;
        self.log_level = defaults.advanced.log_level();
        self.log_console = defaults.advanced.log_console();
        self.windowed_rendering = defaults.performance.windowed_rendering();
        self.streamed_loading = defaults.performance.streamed_loading();
        self.smooth_scrolling = behavior.smooth_scrolling();
        self.smooth_scroll_ms = behavior.smooth_scroll_ms();
        self.notifications = notifications;
        self.animations = crate::config::AnimationSettings::default();
        let fun_changes: Vec<ConfigChange> = self.fun.diff(&defaults.fun).map(ConfigChange::Fun).collect();
        self.fun = defaults.fun;
        self.thumbnails = defaults.performance.thumbnails();
        self.thumbnail_file_cap = defaults.performance.thumbnail_file_cap();
        self.thumbnail_cache = defaults.performance.thumbnail_cache();
        self.icon_cache = defaults.performance.icon_cache();
        self.archive_index_cache = defaults.performance.archive_index_cache();
        self.key_config = defaults.keys.clone();
        self.binding_errors.clear();
        self.reset_context_settings();
        if let Some(capture) = self.capture_mut() {
            *capture = crate::keys::capture::CaptureState::Idle;
        }
        let mut changes = vec![
            ConfigChange::UiStyle(ui.style()),
            ConfigChange::TransparentBg(ui.transparent_bg()),
            ConfigChange::SizeUnits(ui.size_units()),
            ConfigChange::ScrimStyle(ui.scrim().style()),
            ConfigChange::ScrimStrength(ui.scrim().strength()),
            ConfigChange::ThumbnailFit(defaults.browser.thumbnail_fit()),
            ConfigChange::IconStyle(icons.style()),
            ConfigChange::IconMode(icons.mode()),
            ConfigChange::BrowserLayout(LayoutChange::TileWidth(layout.tile_width())),
            ConfigChange::BrowserLayout(LayoutChange::TileHeight(layout.tile_height())),
            ConfigChange::BrowserLayout(LayoutChange::Gap(layout.gap())),
            ConfigChange::BrowserLayout(LayoutChange::IconSize(layout.icon_size())),
            ConfigChange::BrowserLayout(LayoutChange::ListRowHeight(layout.list_row_height())),
            ConfigChange::BrowserLayout(LayoutChange::Wrap(layout.wrap())),
            ConfigChange::BrowserLayout(LayoutChange::Truncate(layout.truncate())),
            ConfigChange::SidebarEnabled(sidebar.enabled()),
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
            ConfigChange::SidebarShowFreeSpace(sidebar.show_free_space()),
            ConfigChange::DoubleClickMs(self.double_click_ms),
            ConfigChange::DragThresholdCells(self.drag_threshold_cells),
            ConfigChange::LoadingDelayMs(self.loading_delay_ms),
            ConfigChange::WheelStep(self.wheel_step),
            ConfigChange::PreviewWidth(self.preview_width),
            ConfigChange::PreviewEnabled(self.preview_open),
            ConfigChange::PreviewWrap(self.preview_wrap),
            ConfigChange::PreviewLineNumbers(self.preview_line_numbers),
            ConfigChange::PreviewMarkdownStyle(self.preview_markdown_style),
            ConfigChange::PreviewInfo(self.preview_info),
            ConfigChange::PreviewInfoDetails(self.preview_info_details),
            ConfigChange::PreviewDivider(self.preview_divider),
            ConfigChange::PreviewEntryStyle(self.preview_entry_style),
            ConfigChange::PreviewFolderSummary(self.preview_folder_summary),
            ConfigChange::PreviewTreeStyle(self.preview_tree_style),
            ConfigChange::PreviewTreeConnectorColor(self.preview_tree_connector_color),
            ConfigChange::PreviewFolderIcons(self.preview_folder_icons),
            ConfigChange::TerminalEnabled(self.terminal.enabled()),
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
            ConfigChange::PersistUndo(self.persist_undo),
            ConfigChange::ResizeEdges(self.resize_edges),
            ConfigChange::StatusBarEnabled(status.enabled()),
            ConfigChange::StatusBarAlign(status.align()),
            ConfigChange::StatusBarPadding(status.padding()),
            ConfigChange::StatusBarSurface(status.surface()),
            ConfigChange::StatusBarCount(status.count()),
            ConfigChange::StatusBarShowSize(status.show_size()),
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
            ConfigChange::LogLevel(self.log_level),
            ConfigChange::LogConsole(self.log_console),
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
            ConfigChange::KeymapPreset(defaults.keys.preset()),
        ];
        changes.extend(icon_effect_changes);
        changes.extend(fun_changes);
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::ShellState;
    use crate::config::writer::ConfigChange;
    use crate::icons::IconSettings;
    use crate::shell::layout::ShellViewport;

    fn constructed() -> ShellState {
        ShellState::new_with_settings(
            ShellViewport { width: 120, height: 24 },
            crate::config::UiSettings::default(),
            crate::config::SidebarSettings::default(),
            IconSettings::default(),
            crate::config::browser::BrowserSettings::default(),
            crate::config::BehaviorSettings::default(),
            crate::config::PreviewSettings::default(),
            crate::config::TerminalSettings::default(),
            crate::keys::config::KeyConfig::default(),
            crate::config::StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
            crate::config::AnimationSettings::default(),
            crate::config::FunSettings::default(),
        )
    }

    #[test]
    fn reset_restores_the_snapshot_construction_uses() {
        let mut state = constructed();
        let _ = state.apply_config_change(ConfigChange::WheelStep(9));
        let _ = state.apply_config_change(ConfigChange::IconStyle(crate::icons::IconStyle::Outline));
        let _ = state.apply_config_change(ConfigChange::IconEffect(crate::config::IconEffectChange::Effect(
            crate::config::IconEffect::Shadow,
        )));
        let _ = state.apply_config_change(ConfigChange::TerminalHeight(4));
        let _ = state.apply_config_change(ConfigChange::Fun(crate::config::FunChange::PostProcessing(
            crate::config::PostEffect::Sepia,
        )));

        let changes = state.reset_to_defaults();
        let fresh = constructed();

        assert_eq!(state.wheel_step(), fresh.wheel_step());
        assert_eq!(state.icons(), fresh.icons());
        assert_eq!(state.terminal(), fresh.terminal());
        assert_eq!(state.sidebar(), fresh.sidebar());
        assert_eq!(state.status_bar(), fresh.status_bar());
        assert_eq!(state.notifications(), fresh.notifications());
        assert_eq!(state.thumbnails(), fresh.thumbnails());
        assert_eq!(state.thumbnail_file_cap(), fresh.thumbnail_file_cap());
        assert_eq!(state.fun(), fresh.fun());
        assert!(changes.contains(&ConfigChange::WheelStep(fresh.wheel_step())));
        assert!(changes.contains(&ConfigChange::IconStyle(fresh.icons().style())));
        assert!(changes.contains(&ConfigChange::IconEffect(crate::config::IconEffectChange::Effect(
            fresh.icons().effect().effect(),
        ))));
        assert!(
            changes.contains(&ConfigChange::Fun(crate::config::FunChange::PostProcessing(
                crate::config::PostEffect::None
            )))
        );
    }
}
