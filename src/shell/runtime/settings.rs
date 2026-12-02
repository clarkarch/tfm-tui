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
    pub(super) fn reset_settings(&mut self, cx: &mut Cx<'_>) {
        let defaults = ThemeSettings::default();
        self.state.reset_context_settings();
        self.cancel_status_timer(cx.app());
        self.notify = NotificationApi::new(crate::config::NotificationSettings::default());
        let cleared = self.notify.clear();
        self.apply_toast_effects(cx.app(), cleared);
        let (visible, corner) = (self.state.overlay().visible(), self.state.overlay().corner());
        self.apply_overlay(cx.app(), visible, corner);
        let _ = self.status.transition(StatusEvent::TransientCleared);
        self.view.apply_status_settings(self.state.status_bar());
        // The state already restored the defaults. Bring the mounted style
        // and mode fields along before republishing, or the surfaces keep
        // the old Outline/Force treatment.
        self.view.apply_ui_style(self.state.ui_style());
        self.view.apply_transparent_bg(self.state.transparent_bg());
        self.menu.apply_ui_style(self.state.ui_style());
        self.context_view.apply_ui_style(self.state.ui_style());
        self.dialog_view.apply_ui_style(self.state.ui_style());
        self.icon_runtime.set_transparent_bg(self.state.transparent_bg());
        for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(defaults.clone())) {
            if let ThemeEffect::Publish { resolution } = effect {
                self.publish_theme(cx, resolution.theme());
            }
        }
        for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(defaults)) {
            self.apply_effect(cx.app(), effect);
        }
        let preset = KeymapPreset::default();
        self.apply_browser_event(cx.app(), BrowserEvent::ResetPreferences(preset.default_preferences()));
        self.reload_bindings(cx.app());
        let effects = self.places.transition(places::Event::VisibilityChanged(self.state.sidebar().visibility()));
        self.apply_places_effects(cx.app(), effects);
        let writer = self.writer.as_ref().map(Arc::clone);
        self.save.submit_reset(writer);
        self.push_success(cx.app(), "Settings reset", "Every setting is back at its default.");
        self.sync_file_area(cx.app());
        self.sync_menu();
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
    pub(super) fn apply_setting_change(&mut self, cx: &mut Cx<'_>, settings: ThemeSettings, change: &ConfigChange) {
        match change {
            ConfigChange::ThemeName(_) | ConfigChange::ThemeMode(_) => {
                for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(settings)) {
                    if let ThemeEffect::Publish { resolution } = effect {
                        self.publish_theme(cx, resolution.theme());
                    }
                }
            }
            ConfigChange::UiStyle(style) => {
                self.view.apply_ui_style(*style);
                self.menu.apply_ui_style(*style);
                self.context_view.apply_ui_style(*style);
                self.dialog_view.apply_ui_style(*style);
                // The file-area resting icon backdrop and the file geometry
                // both depend on the style. sync_file_area also resyncs the
                // sidebar, so one call covers every style-dependent surface.
                self.sync_file_area(cx.app());
                self.sync_menu();
                self.sync_dialog(cx.app());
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
            ConfigChange::IconStyle(_) | ConfigChange::ForcedGlyphs(_) => {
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
            ConfigChange::BrowserLayout(_) => {
                // The shell state already applied the layout; repaint the
                // file views with the new sizes and the Settings rows.
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarWidth(_) => {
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
            ConfigChange::DoubleClickMs(_) | ConfigChange::LoadingDelayMs(_) | ConfigChange::TypeToSearch(_) => {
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
            ConfigChange::StatusBarEnabled(_)
            | ConfigChange::StatusBarPadding(_)
            | ConfigChange::StatusBarPosition(_)
            | ConfigChange::StatusBarSurface(_) => {
                let _ = self.status.transition(StatusEvent::SettingsChanged);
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
                    self.cancel_status_timer(cx.app());
                    self.apply_status_event(cx.app(), StatusEvent::TransientCleared);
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
            ConfigChange::KeymapPreset(preset) => {
                self.reload_bindings(cx.app());
                self.apply_browser_event(cx.app(), BrowserEvent::SetView(preset.browser_view()));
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
                self.apply_overlay(cx.app(), self.state.overlay().visible(), self.state.overlay().corner());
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
            | ConfigChange::NotificationDesktop(_)
            | ConfigChange::NotificationAnimation(_) => {
                self.notify.set_settings(self.state.notifications());
                self.sync_toasts(cx.app());
                self.sync_menu();
            }
            ConfigChange::ContextMenuDocument(_) => self.sync_menu(),
        }

        self.save_config(change);
    }

    /// Queue one change for the save worker and return at once.
    pub(super) fn save_config(&mut self, change: &ConfigChange) {
        let writer = self.writer.as_ref().map(Arc::clone);
        self.save.submit(writer, change.clone());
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
        self.published_theme = *resolved;
        self.repaint_icon_surfaces(cx.app());
    }
}
