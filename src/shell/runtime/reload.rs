//! Live config reload: diff one validated config into the running shell.

use super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::config::writer::ConfigChange;
use crate::shell::state::{ShellEffect, ShellEvent};
use crate::theme::ThemeEvent;
use opentui::prelude::Cx;

impl ShellRuntime {
    /// Apply a fully validated external config through the normal setting path.
    #[allow(clippy::too_many_lines, reason = "one exhaustive diff keeps every setting in one reload path")]
    pub(super) fn reload_config(&mut self, cx: &mut Cx<'_>, config: &crate::config::Config) {
        let session = self.theme.request().settings().clone();
        if session != config.theme {
            self.handle_theme(cx, &ThemeEvent::SettingsChanged(config.theme.clone()));
            for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(config.theme.clone())) {
                self.apply_effect(cx.app(), effect);
            }
        }

        let preferences = self.active_pane_mut().tabs.browser().preferences();
        if *preferences != config.browser.preferences() {
            self.apply_browser_event(cx.app(), BrowserEvent::ResetPreferences(config.browser.preferences(), true));
        }
        let layout = self.state.browser_layout();
        let target = config.browser.layout();
        let mut changes = Vec::new();
        if self.state.ui_style() != config.ui.style() {
            changes.push(ConfigChange::UiStyle(config.ui.style()));
        }
        if self.state.transparent_bg() != config.ui.transparent_bg() {
            changes.push(ConfigChange::TransparentBg(config.ui.transparent_bg()));
        }
        if self.state.scrim().style() != config.ui.scrim().style() {
            changes.push(ConfigChange::ScrimStyle(config.ui.scrim().style()));
        }
        if self.state.scrim().strength() != config.ui.scrim().strength() {
            changes.push(ConfigChange::ScrimStrength(config.ui.scrim().strength()));
        }
        if self.state.thumbnail_fit() != config.browser.thumbnail_fit() {
            changes.push(ConfigChange::ThumbnailFit(config.browser.thumbnail_fit()));
        }
        if self.state.icons().style() != config.icons.style() {
            changes.push(ConfigChange::IconStyle(config.icons.style()));
        }
        if self.state.icons().mode() != config.icons.mode() {
            changes.push(ConfigChange::IconMode(config.icons.mode()));
        }
        if layout.tile_width() != target.tile_width() {
            changes.push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::TileWidth(
                target.tile_width(),
            )));
        }
        if layout.tile_height() != target.tile_height() {
            changes.push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::TileHeight(
                target.tile_height(),
            )));
        }
        if layout.gap() != target.gap() {
            changes.push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::Gap(target.gap())));
        }
        if layout.icon_size() != target.icon_size() {
            changes.push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::IconSize(
                target.icon_size(),
            )));
        }
        if layout.list_row_height() != target.list_row_height() {
            changes.push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::ListRowHeight(
                target.list_row_height(),
            )));
        }
        if layout.wrap() != target.wrap() {
            changes.push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::Wrap(target.wrap())));
        }
        if layout.truncate() != target.truncate() {
            changes
                .push(ConfigChange::BrowserLayout(crate::browser::geometry::LayoutChange::Truncate(target.truncate())));
        }
        if self.state.type_to_search() != config.browser.type_to_search() {
            changes.push(ConfigChange::TypeToSearch(config.browser.type_to_search()));
        }
        if self.state.search_arrow_navigation() != config.browser.search_arrow_navigation() {
            changes.push(ConfigChange::SearchArrowNavigation(config.browser.search_arrow_navigation()));
        }
        if self.state.recursive_search() != config.browser.recursive_search() {
            changes.push(ConfigChange::RecursiveSearch(config.browser.recursive_search()));
        }
        if self.state.match_highlight() != config.browser.match_highlight() {
            changes.push(ConfigChange::MatchHighlight(config.browser.match_highlight()));
        }
        if self.state.hidden_muted() != config.browser.hidden_muted() {
            changes.push(ConfigChange::HiddenMuted(config.browser.hidden_muted()));
        }
        if self.state.folder_icons() != config.browser.folder_icons() {
            changes.push(ConfigChange::FolderIcons(config.browser.folder_icons()));
        }
        if self.state.tab_bar() != config.browser.tab_bar() {
            changes.push(ConfigChange::TabBar(config.browser.tab_bar()));
        }
        if self.state.dual_pane() != config.browser.dual_pane() {
            changes.push(ConfigChange::DualPane(config.browser.dual_pane()));
        }

        let sidebar = self.state.sidebar();
        if sidebar.width() != config.sidebar.width() {
            changes.push(ConfigChange::SidebarWidth(config.sidebar.width()));
        }
        if sidebar.title() != config.sidebar.title() {
            changes.push(ConfigChange::SidebarTitle(config.sidebar.title()));
        }
        if sidebar.section_titles() != config.sidebar.section_titles() {
            changes.push(ConfigChange::SidebarSectionTitles(config.sidebar.section_titles()));
        }
        if sidebar.title_position() != config.sidebar.title_position() {
            changes.push(ConfigChange::SidebarTitlePosition(config.sidebar.title_position()));
        }
        if sidebar.folder_icons() != config.sidebar.folder_icons() {
            changes.push(ConfigChange::SidebarFolderIcons(config.sidebar.folder_icons()));
        }
        let visibility = sidebar.visibility();
        let target_visibility = config.sidebar.visibility();
        if visibility.recent() != target_visibility.recent() {
            changes.push(ConfigChange::SidebarShowRecent(target_visibility.recent()));
        }
        if visibility.starred() != target_visibility.starred() {
            changes.push(ConfigChange::SidebarShowStarred(target_visibility.starred()));
        }
        if visibility.trash() != target_visibility.trash() {
            changes.push(ConfigChange::SidebarShowTrash(target_visibility.trash()));
        }
        if visibility.user_dirs() != target_visibility.user_dirs() {
            changes.push(ConfigChange::SidebarShowUserDirs(target_visibility.user_dirs()));
        }
        if visibility.bookmarks() != target_visibility.bookmarks() {
            changes.push(ConfigChange::SidebarShowBookmarks(target_visibility.bookmarks()));
        }
        if visibility.devices() != target_visibility.devices() {
            changes.push(ConfigChange::SidebarShowDevices(target_visibility.devices()));
        }

        if self.state.double_click_ms() != config.behavior.double_click_ms() {
            changes.push(ConfigChange::DoubleClickMs(config.behavior.double_click_ms()));
        }
        if self.state.drag_threshold_cells() != config.behavior.drag_threshold_cells() {
            changes.push(ConfigChange::DragThresholdCells(config.behavior.drag_threshold_cells()));
        }
        if self.state.loading_delay_ms() != config.behavior.loading_delay_ms() {
            changes.push(ConfigChange::LoadingDelayMs(config.behavior.loading_delay_ms()));
        }
        if self.state.wheel_step() != config.behavior.wheel_step() {
            changes.push(ConfigChange::WheelStep(config.behavior.wheel_step()));
        }
        if self.state.smooth_scrolling() != config.behavior.smooth_scrolling() {
            changes.push(ConfigChange::SmoothScrolling(config.behavior.smooth_scrolling()));
        }
        if self.state.smooth_scroll_ms() != config.behavior.smooth_scroll_ms() {
            changes.push(ConfigChange::SmoothScrollMs(config.behavior.smooth_scroll_ms()));
        }
        if self.state.restore_session() != config.behavior.restore_session() {
            changes.push(ConfigChange::RestoreSession(config.behavior.restore_session()));
        }

        changes.extend(super::preview::config_changes(&self.state, config));

        let status = self.state.status_bar();
        if status.enabled() != config.status_bar.enabled() {
            changes.push(ConfigChange::StatusBarEnabled(config.status_bar.enabled()));
        }
        if status.align() != config.status_bar.align() {
            changes.push(ConfigChange::StatusBarAlign(config.status_bar.align()));
        }
        if status.padding() != config.status_bar.padding() {
            changes.push(ConfigChange::StatusBarPadding(config.status_bar.padding()));
        }
        if status.surface() != config.status_bar.surface() {
            changes.push(ConfigChange::StatusBarSurface(config.status_bar.surface()));
        }
        if status.count() != config.status_bar.count() {
            changes.push(ConfigChange::StatusBarCount(config.status_bar.count()));
        }
        if status.show_size() != config.status_bar.show_size() {
            changes.push(ConfigChange::StatusBarShowSize(config.status_bar.show_size()));
        }
        if status.size_format() != config.status_bar.size_format() {
            changes.push(ConfigChange::StatusBarSizeFormat(config.status_bar.size_format()));
        }
        if status.show_hidden() != config.status_bar.show_hidden() {
            changes.push(ConfigChange::StatusBarShowHidden(config.status_bar.show_hidden()));
        }
        if status.show_breakdown() != config.status_bar.show_breakdown() {
            changes.push(ConfigChange::StatusBarShowBreakdown(config.status_bar.show_breakdown()));
        }
        if status.show_sort() != config.status_bar.show_sort() {
            changes.push(ConfigChange::StatusBarShowSort(config.status_bar.show_sort()));
        }
        if status.show_view() != config.status_bar.show_view() {
            changes.push(ConfigChange::StatusBarShowView(config.status_bar.show_view()));
        }
        if status.click() != config.status_bar.click() {
            changes.push(ConfigChange::StatusBarClick(config.status_bar.click()));
        }
        if status.position() != config.status_bar.position() {
            changes.push(ConfigChange::StatusBarPosition(config.status_bar.position()));
        }
        if status.transient() != config.status_bar.transient() {
            changes.push(ConfigChange::StatusBarTransient(config.status_bar.transient()));
        }
        if status.transient_ms() != config.status_bar.transient_ms() {
            changes.push(ConfigChange::StatusBarTransientMs(config.status_bar.transient_ms()));
        }
        if status.transient_navigation() != config.status_bar.transient_navigation() {
            changes.push(ConfigChange::StatusBarTransientNavigation(config.status_bar.transient_navigation()));
        }

        if self.state.overlay().visible() != config.advanced.enabled() {
            changes.push(ConfigChange::DebugOverlay(config.advanced.enabled()));
        }
        if self.state.overlay().corner() != config.advanced.corner() {
            changes.push(ConfigChange::DebugOverlayCorner(config.advanced.corner()));
        }

        if self.state.windowed_rendering() != config.performance.windowed_rendering() {
            changes.push(ConfigChange::WindowedRendering(config.performance.windowed_rendering()));
        }
        if self.state.streamed_loading() != config.performance.streamed_loading() {
            changes.push(ConfigChange::StreamedLoading(config.performance.streamed_loading()));
        }
        if self.state.thumbnails() != config.performance.thumbnails() {
            changes.push(ConfigChange::Thumbnails(config.performance.thumbnails()));
        }
        if self.state.thumbnail_file_cap() != config.performance.thumbnail_file_cap() {
            changes.push(ConfigChange::ThumbnailFileCap(config.performance.thumbnail_file_cap()));
        }
        if self.state.thumbnail_cache() != config.performance.thumbnail_cache() {
            changes.push(ConfigChange::ThumbnailCache(config.performance.thumbnail_cache()));
        }
        if self.state.icon_cache() != config.performance.icon_cache() {
            changes.push(ConfigChange::IconCache(config.performance.icon_cache()));
        }
        if self.state.archive_index_cache() != config.performance.archive_index_cache() {
            changes.push(ConfigChange::ArchiveIndexCache(config.performance.archive_index_cache()));
        }

        let notifications = self.state.notifications();
        if notifications.duration().get() != config.notifications.duration().get() {
            changes.push(ConfigChange::NotificationDurationMs(config.notifications.duration().get()));
        }
        if notifications.desktop() != config.notifications.desktop() {
            changes.push(ConfigChange::NotificationDesktop(config.notifications.desktop()));
        }
        if notifications.verbosity() != config.notifications.verbosity() {
            changes.push(ConfigChange::NotificationVerbosity(config.notifications.verbosity()));
        }
        if notifications.position() != config.notifications.position() {
            changes.push(ConfigChange::NotificationPosition(config.notifications.position()));
        }
        if notifications.bar_style() != config.notifications.bar_style() {
            changes.push(ConfigChange::NotificationBarStyle(config.notifications.bar_style()));
        }
        if notifications.show_icons() != config.notifications.show_icons() {
            changes.push(ConfigChange::NotificationShowIcons(config.notifications.show_icons()));
        }
        if notifications.animation() != config.notifications.animation() {
            changes.push(ConfigChange::NotificationAnimation(config.notifications.animation()));
        }

        if self.state.context_settings() != &config.context_menu {
            changes.push(ConfigChange::ContextMenuDocument(config.context_menu.clone()));
        }

        if self.state.key_config().preset() != config.keys.preset() {
            changes.push(ConfigChange::KeymapPreset(config.keys.preset()));
        }
        let current_bindings = self.state.key_config().binding_table();
        let target_bindings = config.keys.binding_table();
        for action in crate::keys::action::Action::all() {
            if current_bindings.get(action) != target_bindings.get(action) {
                changes.push(ConfigChange::Binding { action, shortcuts: target_bindings.get(action).to_vec() });
            }
        }

        if !changes.is_empty() {
            self.push_info(
                cx.app(),
                &format!("Updated {} setting{}.", changes.len(), if changes.len() == 1 { "" } else { "s" }),
            );
        }
        for change in changes {
            self.apply_reloaded_change(cx, &change);
        }
    }

    /// Apply a change that came from a config reload, without saving it back.
    ///
    /// The reloaded file already holds the value; writing it again would feed
    /// the watcher its own output.
    pub(super) fn apply_reloaded_change(&mut self, cx: &mut Cx<'_>, change: &ConfigChange) {
        let settings = self.theme.request().settings().clone();
        let effects = self.state.apply_config_change(change.clone());
        for effect in effects {
            match effect {
                ShellEffect::ConfigChanged(_) => self.apply_setting_change(cx, settings.clone(), change, false),
                ShellEffect::SettingChanged { settings, change } => {
                    self.apply_setting_change(cx, settings, &change, false);
                }
                other => self.apply_effect(cx.app(), other),
            }
        }
        // A reload bypasses the shell-effect path, so the key gates need the
        // fresh live values here or they keep the previous file's behavior.
        self.type_search_gate.sync(self.state.type_to_search());
        self.search_arrow_gate.sync(self.state.search_arrow_navigation());
    }
}
