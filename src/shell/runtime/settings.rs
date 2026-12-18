//! Theme and config application: live setting changes, atomic saves, theme
//! publication, and reset.
//!
//! A setting change reaches the widgets here, after the shell state has already
//! validated and applied it. Every save reports failure visibly; a theme
//! publication repaints every themed surface from the one published theme.

use super::ShellRuntime;
use crate::browser::Event as BrowserEvent;
use crate::config::writer::ConfigChange;
use crate::keys::presets::KeymapPreset;
use crate::notify::NotificationApi;
use crate::places;
use crate::shell::state::{ShellEffect, ShellEvent};
use crate::shell::status::StatusEvent;
use crate::theme::{ResolvedTheme, ThemeEffect, ThemeEvent, ThemeSettings};
use opentui::prelude::{App, Cx};
use std::sync::Arc;

impl ShellRuntime {
    /// Restore every setting to its default, live and on disk.
    ///
    /// The state already reset its fields and handed back one change per
    /// setting. Every change replays through [`Self::apply_setting_change`]
    /// without persisting, so a new setting cannot silently skip its surface.
    pub(super) fn reset_settings(&mut self, cx: &mut Cx<'_>, changes: &[ConfigChange]) {
        let defaults = ThemeSettings::default();
        super::dispatch::status::cancel_timer(self, cx.app());
        let focused = self.notify.focused();
        let cleared = self.notify.clear();
        self.apply_toast_effects(cx.app(), cleared);
        self.notify = NotificationApi::new(crate::config::NotificationSettings::default());
        self.notify.set_focused(focused);
        let (visible, corner) = (self.state.overlay().visible(), self.state.overlay().corner());
        super::effects::overlay::apply(self, cx.app(), visible, corner);
        let _ = self.status.transition(StatusEvent::TransientCleared, self.state.status_bar());
        for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(defaults.clone())) {
            if let ThemeEffect::Publish { resolution } = effect {
                self.publish_theme(cx, resolution.theme());
            }
        }
        for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(defaults.clone())) {
            self.apply_effect(cx.app(), effect);
        }
        // The browsing preferences (hidden files, sort, zoom, view) are not
        // plain shell state, so reset them through the browser's own path.
        let preset = KeymapPreset::default();
        self.apply_browser_event(cx.app(), BrowserEvent::ResetPreferences(preset.default_preferences(), false));
        for change in changes {
            self.apply_setting_change(cx, defaults.clone(), change, false);
        }
        // The key config reset directly, so install the default table once
        // instead of replaying one change per action.
        self.reload_bindings(cx.app());
        // Every change already synced its own surface; one final pass covers
        // ordering drift between changes.
        self.sync_file_area(cx.app());
        self.sync_menu();
        let writer = self.writer.as_ref().map(Arc::clone);
        self.save.submit_reset(writer);
        self.push_success(cx.app(), "Settings reset to their defaults.");
    }

    pub(super) fn show_notice(&mut self, app: &App, message: String) {
        let notice = super::ShellNotice { message, kind: super::ShellNoticeKind::Operation };
        for effect in self.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
            self.apply_effect(app, effect);
        }
    }

    pub(super) fn handle_theme(&mut self, cx: &mut Cx<'_>, event: &ThemeEvent) {
        let mut published = false;
        for effect in self.theme.transition_and_resolve(event.clone()) {
            if let ThemeEffect::Publish { resolution } = effect {
                self.publish_theme(cx, resolution.theme());
                published = true;
            }
        }
        // A preset theme does not re-publish on palette changes, but Force
        // flattens resting icons onto the detected terminal background, so
        // the observation alone must repaint the icon surfaces.
        if !published
            && matches!(event, ThemeEvent::TerminalPaletteObserved(_))
            && self.state.transparent_bg() == crate::config::TransparentBg::Force
        {
            self.repaint_icon_surfaces(cx.app());
        }
        let settings = self.theme.request().settings();
        for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(settings)) {
            self.apply_effect(cx.app(), effect);
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive dispatch keeps each live setting and its repaint together"
    )]
    pub(super) fn apply_setting_change(
        &mut self,
        cx: &mut Cx<'_>,
        settings: ThemeSettings,
        change: &ConfigChange,
        persist: bool,
    ) {
        match change {
            ConfigChange::ThemeName(_) | ConfigChange::ThemeMode(_) => {
                for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(settings)) {
                    if let ThemeEffect::Publish { resolution } = effect {
                        self.publish_theme(cx, resolution.theme());
                    }
                }
            }
            ConfigChange::UiStyle(style) => super::effects::layout::ui_style(self, cx.app(), *style),
            ConfigChange::TransparentBg(mode) => {
                self.view.apply_transparent_bg(*mode);
                // The mode changes the effective icon transparency, so the
                // runtime advances its generation and every icon re-presents.
                self.icon_runtime.set_transparent_bg(*mode);
                // The canvas base changed, so republish the current theme
                // through the mode-aware adapter. That also repaints every
                // icon surface with the new resting flatten base.
                let resolved = self.published_theme;
                self.publish_theme(cx, &resolved);
            }
            ConfigChange::IconStyle(_) | ConfigChange::IconMode(_) => {
                self.icon_runtime.invalidate();
                self.refresh_thumbnail_policy(cx.app());
                self.repaint_icon_surfaces(cx.app());
            }
            ConfigChange::ThumbnailFit(_)
            | ConfigChange::Thumbnails(_)
            | ConfigChange::ThumbnailFileCap(_)
            | ConfigChange::ThumbnailCache(_) => {
                self.refresh_thumbnail_policy(cx.app());
                self.sync_menu();
            }
            ConfigChange::IconCache(mode) => {
                self.refresh_icon_cache(cx.app(), *mode);
                self.sync_menu();
            }
            ConfigChange::BrowserLayout(_) => {
                // The shell state already applied the layout; repaint the
                // file views with the new sizes and the Settings rows.
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarWidth(_) | ConfigChange::TerminalHeight(_) => {
                self.apply_effect(cx.app(), ShellEffect::Layout);
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::TerminalInsideFileView(inside) => {
                // Moving the drawer between the workspace and the file column
                // reparents the mounted terminal, so its live session survives.
                self.view.set_terminal_placement(*inside);
                self.apply_effect(cx.app(), ShellEffect::Layout);
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarSectionTitles(_)
            | ConfigChange::SidebarTitlePosition(_)
            | ConfigChange::SidebarFolderIcons(_) => {
                self.sync_sidebar(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarTitle(title) => {
                // The block height is part of the places viewport, so the
                // title lands before the layout and sidebar sync.
                self.view.show_sidebar_title(*title);
                self.apply_effect(cx.app(), ShellEffect::Layout);
                self.sync_sidebar(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarShowRecent(_)
            | ConfigChange::SidebarShowStarred(_)
            | ConfigChange::SidebarShowTrash(_)
            | ConfigChange::SidebarShowUserDirs(_)
            | ConfigChange::SidebarShowBookmarks(_)
            | ConfigChange::SidebarShowDevices(_) => {
                let effects =
                    self.places.transition(places::Event::VisibilityChanged(self.state.sidebar().visibility()));
                self.apply_places_effects(cx.app(), effects);
                self.sync_menu();
            }
            ConfigChange::DoubleClickMs(_)
            | ConfigChange::DragThresholdCells(_)
            | ConfigChange::LoadingDelayMs(_)
            | ConfigChange::TypeToSearch(_)
            | ConfigChange::SearchArrowNavigation(_) => {
                self.sync_menu();
            }
            ConfigChange::TerminalThemeSync(_) => {
                // Apply the live flag first: turning sync back on must write
                // the palette now, and turning it off must not write once more.
                self.apply_settings_to_terminal();
                let resolved = self.published_theme;
                self.terminal.sync_theme(&resolved, self.state.transparent_bg());
                self.sync_menu();
            }
            ConfigChange::TerminalScrollbackMb(_)
            | ConfigChange::TerminalKeepOpenOnExit(_)
            | ConfigChange::TerminalPasteOnDrop(_)
            | ConfigChange::TerminalOpenAtHome(_)
            | ConfigChange::TerminalShell(_) => {
                self.apply_settings_to_terminal();
                self.sync_menu();
            }
            ConfigChange::WheelStep(_)
            | ConfigChange::PreviewWidth(_)
            | ConfigChange::PreviewEnabled(_)
            | ConfigChange::MatchHighlight(_)
            | ConfigChange::HiddenMuted(_)
            | ConfigChange::FolderIcons(_) => {
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::PreviewWrap(_)
            | ConfigChange::PreviewLineNumbers(_)
            | ConfigChange::PreviewInfo(_)
            | ConfigChange::PreviewInfoDetails(_)
            | ConfigChange::PreviewDivider(_)
            | ConfigChange::PreviewFolderStyle(_)
            | ConfigChange::PreviewFolderSummary(_)
            | ConfigChange::PreviewTreeStyle(_)
            | ConfigChange::PreviewTreeConnectorColor(_)
            | ConfigChange::PreviewFolderIcons(_) => {
                self.refresh_preview(cx.app());
                self.sync_menu();
            }
            ConfigChange::StatusBarEnabled(_)
            | ConfigChange::StatusBarPadding(_)
            | ConfigChange::StatusBarPosition(_)
            | ConfigChange::StatusBarSurface(_) => {
                let _ = self.status.transition(StatusEvent::SettingsChanged, self.state.status_bar());
                self.view.apply_status_settings(self.state.status_bar());
                if matches!(
                    change,
                    ConfigChange::StatusBarEnabled(_)
                        | ConfigChange::StatusBarPadding(_)
                        | ConfigChange::StatusBarPosition(_)
                ) {
                    self.apply_effect(cx.app(), ShellEffect::Layout);
                }
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::StatusBarTransient(enabled) | ConfigChange::StatusBarTransientNavigation(enabled) => {
                if !enabled {
                    super::dispatch::status::cancel_timer(self, cx.app());
                    super::dispatch::status::apply_event(self, cx.app(), StatusEvent::TransientCleared);
                }
                self.view.apply_status_settings(self.state.status_bar());
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::StatusBarAlign(_)
            | ConfigChange::StatusBarCount(_)
            | ConfigChange::StatusBarShowSize(_)
            | ConfigChange::StatusBarSizeFormat(_)
            | ConfigChange::StatusBarShowHidden(_)
            | ConfigChange::StatusBarShowBreakdown(_)
            | ConfigChange::StatusBarShowSort(_)
            | ConfigChange::StatusBarShowView(_)
            | ConfigChange::StatusBarClick(_)
            | ConfigChange::StatusBarTransientMs(_) => {
                self.view.apply_status_settings(self.state.status_bar());
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::KeymapPreset(_) => {
                self.reload_bindings(cx.app());
                self.sync_menu();
            }
            ConfigChange::Binding { .. } => self.reload_bindings(cx.app()),
            ConfigChange::RecursiveSearch(_) => {
                // The scope uses the live flag directly; close an open box so
                // its displayed scope can never contradict the setting.
                if matches!(self.browser.search(), crate::browser::Search::Open { .. }) {
                    self.close_search(cx);
                }
                self.sync_menu();
            }
            ConfigChange::DebugOverlay(_) | ConfigChange::DebugOverlayCorner(_) => {
                // The owned state already changed; keep the native mirror exact.
                super::effects::overlay::apply(
                    self,
                    cx.app(),
                    self.state.overlay().visible(),
                    self.state.overlay().corner(),
                );
            }
            ConfigChange::WindowedRendering(_) => {
                // The state already holds the flag; remount against it now.
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SmoothScrolling(_) | ConfigChange::SmoothScrollMs(_) => {
                // The state already holds the new pair. Stop both views so a
                // glide armed under the old budget cannot keep ticking.
                self.grid.stop_scroll_glide();
                self.list.stop_scroll_glide();
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::NotificationDurationMs(_)
            | ConfigChange::NotificationVerbosity(_)
            | ConfigChange::NotificationDesktop(_)
            | ConfigChange::NotificationPosition(_)
            | ConfigChange::NotificationBarStyle(_)
            | ConfigChange::NotificationShowIcons(_)
            | ConfigChange::NotificationAnimation(_) => {
                self.notify.set_settings(self.state.notifications());
                // A changed icon column or bar style changes the text budget, so
                // re-wrap the visible toasts instead of leaving them at the old
                // width.
                let (width, height) = cx.app().size();
                let measure = |text: &str| crate::shell::label::width_of(cx.app(), text);
                let effects = self.notify.relayout(width, height, &measure);
                self.apply_toast_effects(cx.app(), effects);
                self.sync_toasts(cx.app());
                self.sync_menu();
            }
            ConfigChange::ArchiveIndexCache(mode) => {
                self.listing_backend.set_archive_cache_mode(*mode);
                self.sync_menu();
            }
            ConfigChange::StreamedLoading(_) | ConfigChange::ContextMenuDocument(_) => self.sync_menu(),
        }

        if persist {
            self.save_config(change);
        }
    }

    /// Queue one change for the save worker and return at once.
    pub(super) fn save_config(&mut self, change: &ConfigChange) {
        let writer = self.writer.as_ref().map(Arc::clone);
        self.save.submit(writer, change.clone());
    }

    /// Start the one-second live config poll after the file stat changed.
    pub(super) fn start_config_watch(&mut self, app: &App) {
        let Some(writer) = self.writer.as_ref() else {
            return;
        };
        if let Ok(loaded) = crate::config::loader::load_selected(writer.location()) {
            self.config_signature = Some(loaded.config);
        }
        if let Ok(stat) = crate::sys::stat::stat(&writer.location().path) {
            self.config_file_signature = Some((stat.st_mtime, stat.st_mtime_nsec, stat.st_size));
        }
        let proxy = self.proxy.clone();
        if let Some(existing) = self.config_watch.take() {
            app.cancel_timer(existing);
        }
        self.config_watch = Some(app.set_interval(std::time::Duration::from_secs(1), move |_| {
            let _ = proxy.send(super::RuntimeEvent::ConfigWatch);
        }));
    }

    /// Refresh the stored signature from the file the worker just wrote.
    pub(super) fn refresh_written_config(&mut self) {
        let Some(writer) = self.writer.as_ref() else {
            return;
        };
        let location = writer.location().clone();
        if let Ok(stat) = crate::sys::stat::stat(&location.path) {
            self.config_file_signature = Some((stat.st_mtime, stat.st_mtime_nsec, stat.st_size));
        }
        if let Ok(loaded) = crate::config::loader::load_selected(&location) {
            self.config_signature = Some(loaded.config);
        }
    }

    pub(super) fn handle_config_watch(&mut self, cx: &mut Cx<'_>) {
        let Some(writer) = self.writer.as_ref().map(Arc::clone) else {
            return;
        };
        let location = writer.location().clone();
        let Ok(stat) = crate::sys::stat::stat(&location.path) else {
            return;
        };
        let signature = (stat.st_mtime, stat.st_mtime_nsec, stat.st_size);
        if self.config_file_signature == Some(signature) {
            return;
        }
        self.config_file_signature = Some(signature);
        match crate::config::loader::load_selected(&location) {
            Ok(loaded) => {
                self.config_watch_error = false;
                if self.config_signature.as_ref() == Some(&loaded.config) {
                    return;
                }
                self.config_signature = Some(loaded.config.clone());
                self.reload_config(cx, &loaded.config);
            }
            Err(error) => {
                if !self.config_watch_error {
                    self.config_watch_error = true;
                    let text = format!("Couldn't load the settings: {}.", super::notify_ops::ended(&error.to_string()));
                    self.push_error(cx.app(), &text);
                }
            }
        }
    }

    /// Apply a fully validated external config through the normal setting path.
    #[allow(clippy::too_many_lines, reason = "one exhaustive diff keeps every setting in one reload path")]
    fn reload_config(&mut self, cx: &mut Cx<'_>, config: &crate::config::Config) {
        let session = self.theme.request().settings().clone();
        if session != config.theme {
            self.handle_theme(cx, &ThemeEvent::SettingsChanged(config.theme.clone()));
            for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(config.theme.clone())) {
                self.apply_effect(cx.app(), effect);
            }
        }

        let preferences = self.browser.preferences();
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
        if self.state.thumbnail_fit() != config.ui.thumbnail_fit() {
            changes.push(ConfigChange::ThumbnailFit(config.ui.thumbnail_fit()));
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
    fn apply_reloaded_change(&mut self, cx: &mut Cx<'_>, change: &ConfigChange) {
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

    /// Push the live terminal settings into the widget adapter.
    fn apply_settings_to_terminal(&mut self) {
        let settings = self.state.terminal().clone();
        self.terminal.apply_settings(&settings);
    }

    pub(super) fn publish_theme(&mut self, cx: &mut Cx<'_>, resolved: &ResolvedTheme) {
        let changed_colors = self
            .published_theme
            .colors()
            .zip(resolved.colors())
            .filter(|(old, new)| old != new)
            .map(|(old, new)| crate::icons::state::ColorChange::new(old, new))
            .collect::<Vec<_>>();
        self.icon_runtime.theme_changed(&changed_colors);

        let open_theme = super::theme_adapter::to_opentui(resolved, self.state.transparent_bg());
        cx.app().set_theme(open_theme);
        self.view.set_resolved_theme(*resolved);
        self.view.apply_theme(open_theme);
        self.menu.apply_theme(open_theme);
        self.grid.apply_theme(&open_theme);
        self.list.apply_theme(&open_theme);
        self.sidebar.apply_theme(&open_theme);
        self.top_bar.apply_theme(open_theme);
        self.terminal.sync_theme(resolved, self.state.transparent_bg());
        self.published_theme = *resolved;
        self.repaint_icon_surfaces(cx.app());
    }
}
