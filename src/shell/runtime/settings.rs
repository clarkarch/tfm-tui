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
        let status_bar = self.state.status_bar();
        let _ = self.active_pane_mut().status.transition(StatusEvent::TransientCleared, status_bar);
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
        let default_preferences = preset.default_preferences();
        let active = (self.active_side().index(), self.active_pane().tabs.active_index());
        for (side, pane) in self.panes.iter_mut().enumerate() {
            for (index, tab) in pane.tabs.iter_mut().enumerate() {
                if (side, index) != active {
                    reset_hidden_tab(tab, default_preferences);
                }
            }
        }
        self.apply_browser_event(cx.app(), BrowserEvent::ResetPreferences(default_preferences, false));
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
        self.capture_gate.sync(self.state.capture());
        self.type_search_gate.sync(self.state.type_to_search());
        self.search_arrow_gate.sync(self.state.search_arrow_navigation());
        let Some(writer) = self.writer.as_ref().map(Arc::clone) else {
            // With no config path selected there is nothing to write, so the
            // live reset is complete on its own.
            self.reset_save = None;
            self.push_success(cx.app(), "Settings reset to their defaults.");
            return;
        };
        // The success toast waits for the write: pushing it here would claim a
        // reset that a failed save never made durable.
        self.reset_save = Some(self.save.submit_reset(Some(writer)));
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
            let _ = super::effects::post::refresh(self);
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
            ConfigChange::ScrimStyle(_) | ConfigChange::ScrimStrength(_) => {
                // The state already holds the new value; repaint the fill views,
                // the workspace opacity, and the raster shade together.
                if !super::effects::scrim::sync(self, cx.app()) {
                    self.sync_menu();
                }
            }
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
            ConfigChange::BrowserPreference(preference) => {
                self.apply_browser_preference(cx.app(), *preference);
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
                // A modal may be open (Settings itself): re-apply the scrim so
                // a drawer that moved under the workspace is not faded twice.
                let _ = super::effects::scrim::sync(self, cx.app());
                self.apply_effect(cx.app(), ShellEffect::Layout);
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarSectionTitles(_)
            | ConfigChange::SidebarTitlePosition(_)
            | ConfigChange::SidebarFolderIcons(_)
            | ConfigChange::SidebarEnabled(_)
            | ConfigChange::SidebarShowFreeSpace(_) => {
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
            ConfigChange::SizeUnits(_) => {
                // Every byte count shares the global formatter, so one repaint pass
                // refreshes the file rows, status bar, preview, sidebar, and any open
                // properties dialog without restarting work or touching listings.
                self.sync_file_area(cx.app());
                if self.state.dialog().is_some() {
                    self.sync_dialog(cx.app());
                }
                self.sync_menu();
            }
            ConfigChange::TypeToSearch(_) | ConfigChange::SearchArrowNavigation(_) => {
                self.type_search_gate.sync(self.state.type_to_search());
                self.search_arrow_gate.sync(self.state.search_arrow_navigation());
                self.sync_menu();
            }
            ConfigChange::DoubleClickMs(_) | ConfigChange::DragThresholdCells(_) | ConfigChange::LoadingDelayMs(_) => {
                self.sync_menu();
            }
            ConfigChange::RestoreSession(enabled) => {
                if !*enabled {
                    self.cancel_session_timer(cx.app());
                }
                self.sync_menu();
            }
            ConfigChange::PersistUndo(enabled) => {
                self.journal_toggle(*enabled);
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
            ConfigChange::TerminalEnabled(_)
            | ConfigChange::TerminalScrollbackMb(_)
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
            ConfigChange::TabBar(_) => {
                self.sync_file_area(cx.app());
                self.sync_tab_strip(cx.app());
                self.sync_menu();
            }
            ConfigChange::DualPane(enabled) => {
                self.set_dual_pane(cx.app(), *enabled);
                self.sync_menu();
            }
            change if change.is_preview_rendering() => {
                self.refresh_preview(cx.app());
                self.sync_menu();
            }
            ConfigChange::StatusBarEnabled(_)
            | ConfigChange::StatusBarPadding(_)
            | ConfigChange::StatusBarPosition(_)
            | ConfigChange::StatusBarSurface(_) => {
                let status_bar = self.state.status_bar();
                let _ = self.active_pane_mut().status.transition(StatusEvent::SettingsChanged, status_bar);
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
            ConfigChange::KeymapPreset(preset) => {
                self.reload_bindings(cx.app());
                if persist {
                    self.apply_preset_behavior(cx.app(), *preset, true);
                }
                self.sync_menu();
            }
            ConfigChange::Binding { .. } => {
                self.reload_bindings(cx.app());
                self.sync_menu();
            }
            ConfigChange::RecursiveSearch(_) => {
                // The scope uses the live flag directly; close an open box so
                // its displayed scope can never contradict the setting.
                if matches!(self.active_pane_mut().tabs.browser().search(), crate::browser::Search::Open { .. }) {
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
            ConfigChange::LogLevel(level) => {
                // The sink is the runtime owner of the level, so apply it here
                // and repaint the row that shows it.
                crate::log::set_level(*level);
                if *level == crate::log::Level::Off {
                    self.set_console(cx.app(), false);
                }
                self.sync_menu();
            }
            ConfigChange::LogConsole(open) => {
                self.set_console(cx.app(), *open && crate::log::enabled());
                self.sync_menu();
            }
            ConfigChange::WindowedRendering(_) => {
                // The state already holds the value; remount against it now.
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SmoothScrolling(_) | ConfigChange::SmoothScrollMs(_) => {
                // The state already holds the new pair. Stop both views so a
                // glide armed under the old budget cannot keep ticking.
                self.active_pane_mut().grid.stop_scroll_glide();
                self.active_pane_mut().list.stop_scroll_glide();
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
            ConfigChange::ResizeEdges(enabled) => {
                self.view.set_resize_enabled(*enabled);
                self.sync_menu();
            }
            ConfigChange::Animation(..) => {
                // Every surface reads its spec from the state snapshot on the
                // next sync, so one repaint pass carries the new value.
                self.sync_file_area(cx.app());
                self.sync_menu();
                if self.state.context_menu().is_some() {
                    self.sync_context_menu(cx.app());
                }
                if self.state.dialog().is_some() {
                    self.sync_dialog(cx.app());
                }
            }
            ConfigChange::IconEffect(_) => {
                super::effects::icon::sync(self, cx.app());
                self.sync_menu();
            }
            ConfigChange::Fun(_) => {
                super::effects::post::sync(self, cx.app());
                self.sync_menu();
            }
            ConfigChange::StreamedLoading(_) | ConfigChange::ContextMenuDocument(_) => self.sync_menu(),
            _ => {}
        }

        if persist {
            self.save_config(change);
        }
    }

    /// Apply the view and type-to-search defaults of one keymap preset.
    ///
    /// A preset that changes either value saves it when `persist` is set, and
    /// announces only what changed. Leaving Yazi therefore restores the grid
    /// view and type-to-search that the other presets declare.
    pub(in crate::shell::runtime) fn apply_preset_behavior(&mut self, app: &App, preset: KeymapPreset, persist: bool) {
        let view = preset.browser_view();
        let type_to_search = !preset.disables_type_to_search();
        let view_changed = self.active_pane().tabs.browser().preferences().view != view;
        let search_changed = self.state.type_to_search() != type_to_search;
        if view_changed {
            let preference = crate::browser::BrowserPreferenceChange::View(view);
            self.apply_browser_preference(app, preference);
            if persist {
                self.save_config(&ConfigChange::BrowserPreference(preference));
            }
        }
        if search_changed {
            let change = ConfigChange::TypeToSearch(type_to_search);
            let _ = self.state.apply_config_change(change.clone());
            self.sync_menu();
            self.type_search_gate.sync(self.state.type_to_search());
            if persist {
                self.save_config(&change);
            }
        }
        if persist && (view_changed || search_changed) {
            let mut changed = Vec::new();
            if view_changed {
                changed.push(format!("{} view", view.as_str()));
            }
            if search_changed {
                changed.push(format!("type-to-search {}", if type_to_search { "on" } else { "off" }));
            }
            self.push_info(app, &format!("{} keymap on: {}.", preset.label(), changed.join(", ")));
        }
    }

    /// Adopt one browsing preference in every tab while keeping each tab's
    /// other choices.
    ///
    /// The row edits the global config default. The active tab runs the full
    /// browser effect path; the other tabs only need their snapshot updated
    /// before they are shown again.
    pub(super) fn apply_browser_preference(&mut self, app: &App, preference: crate::browser::BrowserPreferenceChange) {
        let mut target = *self.active_pane().tabs.browser().preferences();
        preference.apply(&mut target);
        let active = (self.active_side().index(), self.active_pane().tabs.active_index());
        for (side, pane) in self.panes.iter_mut().enumerate() {
            for (index, tab) in pane.tabs.iter_mut().enumerate() {
                if (side, index) == active {
                    continue;
                }
                let mut preferences = *tab.browser().preferences();
                preference.apply(&mut preferences);
                reset_hidden_tab(tab, preferences);
            }
        }
        self.apply_browser_event(app, BrowserEvent::ResetPreferences(target, false));
    }

    /// Queue one change for the save worker and return at once.
    ///
    /// Without a config file there is nothing to write, so no job is started:
    /// a submit would only fail and arm a retry that can never succeed.
    pub(super) fn save_config(&mut self, change: &ConfigChange) {
        let Some(writer) = self.writer.as_ref().map(Arc::clone) else {
            return;
        };
        self.save.submit(Some(writer), change.clone());
    }

    /// Start the one-second live config poll after the file stat changed.
    pub(super) fn start_config_watch(&mut self, app: &App) {
        let Some(writer) = self.writer.as_ref() else {
            return;
        };
        if let Ok(loaded) = crate::config::loader::load_selected(writer.location()) {
            self.config_signature = Some(loaded.config);
            // Startup already surfaced these, so the first poll must not repeat them.
            self.config_warnings = loaded.warnings;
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
        let Ok(loaded) = crate::config::loader::load_selected(&location) else {
            return;
        };
        if let Ok(stat) = crate::sys::stat::stat(&location.path) {
            self.config_file_signature = Some((stat.st_mtime, stat.st_mtime_nsec, stat.st_size));
        }
        self.config_signature = Some(loaded.config);
        // The saved file is the new baseline; never re-alert on the next poll.
        self.config_warnings = loaded.warnings;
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
        let stat_changed = self.config_file_signature != Some(signature);
        match crate::config::loader::load_selected(&location) {
            Ok(loaded) => {
                self.config_file_signature = Some(signature);
                self.config_watch_error = false;
                // Surface the warnings this file version introduced even when
                // the effective config did not change: an invalid value can
                // fall back to the value already in use.
                self.report_config_warnings(cx.app(), &loaded.warnings);
                if self.config_signature.as_ref() == Some(&loaded.config) {
                    return;
                }
                if !stat_changed {
                    // A same-length edit can land within one filesystem
                    // timestamp tick, so the stat signature alone would miss it.
                    crate::log::debug("config", "reloading after a same-stat content change");
                }
                // The reload diffs against the config loaded last, so the new
                // one becomes the baseline only after it has been applied.
                self.reload_config(cx, &loaded.config);
                self.config_signature = Some(loaded.config);
            }
            Err(error) => {
                // Keep the old file signature: a transient read or parse error
                // must not suppress the retry on the next poll.
                if !self.config_watch_error {
                    self.config_watch_error = true;
                    let text = format!("Couldn't load the settings: {}.", super::notify_ops::ended(&error.to_string()));
                    self.push_error(cx.app(), &text);
                }
            }
        }
    }

    /// Surface the warnings one load introduced and keep them as the baseline.
    fn report_config_warnings(&mut self, app: &App, warnings: &[crate::config::ConfigWarning]) {
        let introduced = newly_introduced(&self.config_warnings, warnings);
        for warning in &introduced {
            crate::log::warn("config", &warning.to_string());
        }
        if let Some(first) = introduced.first() {
            let text = if introduced.len() == 1 {
                first.to_string()
            } else {
                format!("{} and {} more Settings warnings; see the log.", first, introduced.len() - 1)
            };
            self.push_info(app, &text);
        }
        self.config_warnings = warnings.to_vec();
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
        self.icon_runtime.set_accent(resolved.accent);
        self.icon_runtime.theme_changed(&changed_colors);

        let open_theme = super::theme_adapter::to_opentui(resolved, self.state.transparent_bg());
        cx.app().set_theme(open_theme);
        self.view.set_resolved_theme(*resolved);
        self.view.apply_theme(open_theme);
        self.menu.apply_theme(open_theme);
        self.sidebar.apply_theme(&open_theme);
        // Every pane keeps its own grid, list, and bar instances, so a theme
        // change must reach the hidden one too: activating it later does not
        // re-apply the theme.
        for pane in &mut self.panes {
            pane.grid.apply_theme(&open_theme);
            pane.list.apply_theme(&open_theme);
            pane.top_bar.apply_theme(open_theme);
        }
        self.terminal.sync_theme(resolved, self.state.transparent_bg());
        self.published_theme = *resolved;
        // The post layer backing and icon tint follow the canvas base.
        let _ = super::effects::post::refresh(self);
        // Re-apply the scrim plan on a theme change even though the fill stays
        // black today, so a future tinted fill needs no new call site.
        let _ = super::effects::scrim::sync(self, cx.app());
        self.repaint_icon_surfaces(cx.app());
        // A transparent preview image is flattened onto the pane surface, so
        // the cached pixels mount again over the new surface color.
        self.remount_preview_thumbnail();
    }
}

/// Apply a preference reset to a tab that is not active.
///
/// A hidden tab cannot run the search rearm its reset returns: the pane's
/// search timer and pool belong to the active tab. A filtered search left in
/// `Ranking` would name a job that was dropped, so reopen it as `Pending`. The
/// tab then stores the need itself and `resume_active_tab` re-arms it when the
/// tab is shown. A recursive search already stays `Pending`.
pub(super) fn reset_hidden_tab(tab: &mut crate::panes::tabs::Tab, preferences: crate::browser::Preferences) {
    let effect = tab.browser_mut().transition(BrowserEvent::ResetPreferences(preferences, false));
    if !matches!(effect, crate::browser::Effect::RankFilter { .. }) {
        return;
    }
    let Some(query) = tab.browser().query().map(str::to_owned) else {
        return;
    };
    let recursive = matches!(
        tab.browser().search(),
        crate::browser::Search::Open { scope: crate::browser::SearchScope::Recursive(_), .. }
    );
    let _ = tab.browser_mut().transition(BrowserEvent::ReplaceSearch { query, recursive });
}

/// Warnings in `current` that `previous` did not already report.
fn newly_introduced<'a>(
    previous: &[crate::config::ConfigWarning],
    current: &'a [crate::config::ConfigWarning],
) -> Vec<&'a crate::config::ConfigWarning> {
    current.iter().filter(|warning| !previous.contains(warning)).collect()
}

#[cfg(test)]
mod tests {
    use super::newly_introduced;
    use crate::config::ConfigWarning;
    use crate::config::schema::SettingsCategory;
    use crate::config::settings::SettingsRowId;
    use crate::config::writer::ConfigWriter;
    use crate::config::{ConfigLocation, ConfigOrigin};
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::state::{MenuOpenSource, RootMenuItem, ShellEvent};
    use crate::theme::ThemeSettings;
    use opentui::testing::TestApp;
    use std::sync::Arc;
    use std::time::Duration;

    fn invalid(setting: &str, value: &str) -> ConfigWarning {
        ConfigWarning::InvalidValue {
            setting: setting.to_owned(),
            value: value.to_owned(),
            expected: "a valid value".to_owned(),
            fallback: "the default".to_owned(),
        }
    }

    #[test]
    fn only_warnings_absent_from_the_previous_set_are_new() {
        let kept = invalid("appearance.mode", "'blue'");
        let added = invalid("appearance.name", "'nope'");
        let previous = vec![kept.clone()];
        let current = vec![kept, added.clone()];
        assert_eq!(newly_introduced(&previous, &current), vec![&added]);
        assert!(newly_introduced(&current, &current).is_empty(), "the same set is not new again");
    }

    #[test]
    fn turning_restore_session_off_cancels_the_armed_debounce() {
        use crate::config::writer::ConfigChange;
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        runtime.borrow_mut().schedule_session_save(&app);
        assert!(runtime.borrow().session_timer.is_some(), "the debounce is armed");
        app.proxy()
            .send(RuntimeEvent::State(ShellEvent::OpenMenu {
                source: MenuOpenSource::Escape,
                settings: ThemeSettings::default(),
            }))
            .expect("open menu");
        app.advance(Duration::ZERO);
        app.proxy()
            .send(RuntimeEvent::KeyChange(ConfigChange::RestoreSession(false)))
            .expect("toggle restore-session off");
        app.advance(Duration::ZERO);
        assert!(!runtime.borrow().state.restore_session());
        assert!(runtime.borrow().session_timer.is_none(), "the armed save debounce is canceled");
    }

    #[test]
    fn a_due_session_save_rechecks_restore_session() {
        use crate::config::writer::ConfigChange;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        runtime.borrow_mut().schedule_session_save(&app);
        let generation = runtime.borrow().session_generation;
        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(false));

        runtime.borrow_mut().session_save_due(&app, generation);

        assert!(runtime.borrow().session_pool.is_none(), "the due save rechecks the setting before writing");
    }

    #[test]
    fn resetting_restores_a_hidden_tab_preferences_too() {
        use crate::browser::Event as BrowserEvent;
        use crate::keys::presets::KeymapPreset;
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().open_tab(&app);
        let defaults = KeymapPreset::default().default_preferences();
        {
            let mut runtime_ref = runtime.borrow_mut();
            let active = runtime_ref.active_pane().tabs.active_index();
            let hidden = usize::from(active == 0);
            let mut changed = defaults;
            changed.show_hidden = true;
            changed.sort = crate::browser::SortMode::Size;
            let tab = runtime_ref.active_pane_mut().tabs.iter_mut().nth(hidden).expect("two tabs exist");
            let _ = tab.browser_mut().transition(BrowserEvent::ResetPreferences(changed, false));
        }
        let proxy = app.proxy();
        proxy
            .send(RuntimeEvent::State(ShellEvent::OpenMenu {
                source: MenuOpenSource::Escape,
                settings: ThemeSettings::default(),
            }))
            .expect("open menu");
        proxy.send(RuntimeEvent::State(ShellEvent::ActivateRoot(RootMenuItem::Settings))).expect("settings menu");
        proxy
            .send(RuntimeEvent::State(ShellEvent::SelectCategory(SettingsCategory::Advanced)))
            .expect("advanced category");
        proxy.send(RuntimeEvent::State(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults))).expect("reset row");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(20));
                runtime
                    .borrow()
                    .notify
                    .model()
                    .toasts()
                    .iter()
                    .any(|toast| toast.message().contains("Settings reset to their defaults."))
            }),
            "the reset finishes"
        );
        assert!(
            runtime.borrow().panes[0].tabs.iter().all(|tab| *tab.browser().preferences() == defaults),
            "both the active and hidden tabs restore default preferences"
        );
    }

    #[test]
    fn resetting_without_a_config_writer_succeeds_without_a_spurious_error() {
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(runtime.borrow().writer.is_none(), "the fixture has no config writer");
        let proxy = app.proxy();
        proxy
            .send(RuntimeEvent::State(ShellEvent::OpenMenu {
                source: MenuOpenSource::Escape,
                settings: ThemeSettings::default(),
            }))
            .expect("open menu");
        proxy.send(RuntimeEvent::State(ShellEvent::ActivateRoot(RootMenuItem::Settings))).expect("settings menu");
        proxy
            .send(RuntimeEvent::State(ShellEvent::SelectCategory(SettingsCategory::Advanced)))
            .expect("advanced category");
        proxy.send(RuntimeEvent::State(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults))).expect("reset row");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(20));
                runtime
                    .borrow()
                    .notify
                    .model()
                    .toasts()
                    .iter()
                    .any(|toast| toast.message().contains("Settings reset to their defaults."))
            }),
            "the live reset still announces success"
        );
        assert_eq!(runtime.borrow().state.save_error(), None, "no write was attempted, so no save error appears");
        assert!(
            runtime
                .borrow()
                .notify
                .model()
                .toasts()
                .iter()
                .all(|toast| !toast.message().contains("Settings not saved")),
            "no spurious save failure toast"
        );
    }

    #[test]
    fn an_external_invalid_edit_surfaces_a_warning_toast() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[appearance]\nmode = \"dark\"\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        std::fs::write(&path, "[appearance]\nmode = \"blue\"\n# changed\n").expect("the edit writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().notify.model().toasts().iter().any(|toast| toast.message().contains("appearance.mode"))
            }),
            "the invalid value is surfaced instead of silently falling back"
        );
    }
}
