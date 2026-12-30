//! Settings context and config application.
//!
//! States: the running validated config snapshot. Invariants: a Settings
//! adjustment produces validated theme settings or interface style before it
//! leaves the state machine, and a failed save stays visible without reverting
//! the live change.

use super::{MenuView, ShellEffect, ShellEvent, ShellMode, ShellNotice, ShellNoticeKind, ShellState};
use crate::config::settings::{SettingsContext, SettingsInputs, settings_getters};
use crate::config::writer::ConfigChange;
use crate::config::{StatusBarSettings, TransparentBg, UiStyle};
use crate::icons::IconSettings;
use crate::theme::ThemeSettings;

settings_getters! {
    ShellState {
        hidden_muted: bool,
        folder_icons: bool,
        tab_bar: bool,
        dual_pane: bool,
        restore_session: bool,
        persist_undo: bool,
        resize_edges: bool,
        size_units: crate::config::SizeUnits,
        status_bar: StatusBarSettings,
        windowed_rendering: bool,
        log_level: crate::log::Level,
        log_console: bool,
        streamed_loading: bool,
        smooth_scrolling: bool,
        smooth_scroll_ms: u16,
        scrim: crate::config::ScrimSettings,
        notifications: crate::config::NotificationSettings,
        thumbnail_fit: crate::config::ThumbnailFit,
        thumbnails: bool,
        thumbnail_file_cap: u16,
        thumbnail_cache: crate::thumbs::CacheMode,
        icon_cache: crate::thumbs::CacheMode,
        archive_index_cache: crate::thumbs::CacheMode,
        preview_wrap: crate::browser::geometry::WrapMode,
        preview_line_numbers: bool,
        preview_markdown_style: crate::config::preview::MarkdownStyle,
        preview_info: crate::config::preview::InfoMode,
        preview_info_details: bool,
        preview_divider: bool,
        fun: crate::config::FunSettings,
        preview_entry_style: crate::config::preview::EntryStyle,
        preview_folder_summary: bool,
        preview_tree_style: crate::config::preview::TreeStyle,
        preview_tree_connector_color: bool,
        preview_folder_icons: bool,
    }
}

impl ShellState {
    /// Adopt a whole animation document.
    pub(super) fn animations_changed(&mut self, settings: crate::config::AnimationSettings) -> Vec<ShellEffect> {
        self.animations = settings;
        Vec::new()
    }

    /// The authoritative running interface style.
    #[must_use]
    pub(crate) const fn ui_style(&self) -> UiStyle {
        self.ui_style
    }

    /// The authoritative running transparent-background mode.
    #[must_use]
    pub(crate) const fn transparent_bg(&self) -> TransparentBg {
        self.transparent_bg
    }

    /// The authoritative running file-view layout.
    #[must_use]
    pub(crate) const fn browser_layout(&self) -> crate::browser::geometry::BrowserLayout {
        self.browser_layout
    }

    /// The running places sidebar settings.
    #[must_use]
    pub(crate) const fn sidebar(&self) -> crate::config::SidebarSettings {
        self.sidebar
    }

    /// The running embedded-terminal settings.
    #[must_use]
    pub(crate) const fn terminal(&self) -> &crate::config::TerminalSettings {
        &self.terminal
    }

    /// Every surface's running animation spec.
    #[must_use]
    pub(crate) const fn animations(&self) -> crate::config::AnimationSettings {
        self.animations
    }

    /// One surface's running animation spec.
    #[must_use]
    pub(crate) const fn animation_spec(
        &self,
        surface: crate::config::AnimationSurface,
    ) -> crate::config::AnimationSpec {
        self.animations.spec(surface)
    }

    /// The double-click window in milliseconds.
    #[must_use]
    pub(crate) const fn double_click_ms(&self) -> u16 {
        self.double_click_ms
    }

    /// The movement in cells before a press becomes a drag.
    #[must_use]
    pub(crate) const fn drag_threshold_cells(&self) -> u16 {
        self.drag_threshold_cells
    }

    /// The delay before the loading placeholder paints.
    #[must_use]
    pub(crate) const fn loading_delay_ms(&self) -> u16 {
        self.loading_delay_ms
    }

    /// The wheel step per notch.
    #[must_use]
    pub(crate) const fn wheel_step(&self) -> u16 {
        self.wheel_step
    }
    /// Whether a bare printable key starts a search.
    #[must_use]
    pub(crate) const fn type_to_search(&self) -> bool {
        self.type_to_search
    }

    /// Whether arrows steer the file cursor while the search box owns input.
    #[must_use]
    pub(crate) const fn search_arrow_navigation(&self) -> bool {
        self.search_arrow_navigation
    }

    /// The running recursive-search flag.
    #[must_use]
    pub(crate) const fn recursive_search(&self) -> bool {
        self.recursive_search
    }

    /// Whether matched characters are highlighted.
    #[must_use]
    pub(crate) const fn match_highlight(&self) -> bool {
        self.match_highlight
    }

    /// Track the active tab's live preferences so Settings rows follow them.
    pub(crate) const fn set_preferences(&mut self, preferences: crate::browser::Preferences) {
        self.preferences = preferences;
    }
    /// The running icon presentation settings.
    pub(crate) const fn icons(&self) -> IconSettings {
        self.icons
    }
    pub(crate) fn settings_context(&self) -> SettingsContext {
        SettingsContext::new(SettingsInputs {
            ui_style: self.ui_style,
            transparent_bg: self.transparent_bg,
            thumbnail_fit: self.thumbnail_fit,
            icons: self.icons,
            layout: self.browser_layout,
            sidebar: self.sidebar,
            double_click_ms: self.double_click_ms,
            drag_threshold_cells: self.drag_threshold_cells,
            loading_delay_ms: self.loading_delay_ms,
            wheel_step: self.wheel_step,
            preferences: self.preferences,
            terminal: self.terminal.clone(),
            preview_width: self.preview_width,
            preview_enabled: self.preview_open,
            preview_wrap: self.preview_wrap,
            preview_line_numbers: self.preview_line_numbers,
            preview_markdown_style: self.preview_markdown_style,
            preview_info: self.preview_info,
            preview_info_details: self.preview_info_details,
            preview_divider: self.preview_divider,
            preview_entry_style: self.preview_entry_style,
            preview_folder_summary: self.preview_folder_summary,
            preview_tree_style: self.preview_tree_style,
            preview_tree_connector_color: self.preview_tree_connector_color,
            preview_folder_icons: self.preview_folder_icons,
            type_to_search: self.type_to_search,
            search_arrow_navigation: self.search_arrow_navigation,
            recursive_search: self.recursive_search,
            match_highlight: self.match_highlight,
            hidden_muted: self.hidden_muted,
            folder_icons: self.folder_icons,
            resize_edges: self.resize_edges,
            size_units: self.size_units,
            status_bar: self.status_bar,
            overlay_visible: self.overlay.visible(),
            overlay_corner: self.overlay.corner(),
            log_level: crate::log::level(),
            log_console: self.log_console,
            windowed_rendering: self.windowed_rendering,
            streamed_loading: self.streamed_loading,
            smooth_scrolling: self.smooth_scrolling,
            smooth_scroll_ms: self.smooth_scroll_ms,
            notifications: self.notifications,
            thumbnails: self.thumbnails,
            thumbnail_file_cap: self.thumbnail_file_cap,
            thumbnail_cache: self.thumbnail_cache,
            keys: self.key_config.clone(),
            context_menu: self.context_menu.clone(),
            icon_cache: self.icon_cache,
            animations: self.animations,
            fun: self.fun,
        })
        .with_archive_index_cache(self.archive_index_cache)
        .with_scrim(self.scrim)
        .with_tab_bar(self.tab_bar)
        .with_dual_pane(self.dual_pane)
        .with_restore_session(self.restore_session)
        .with_persist_undo(self.persist_undo)
    }
    /// The latest Settings save failure.
    #[must_use]
    pub(crate) fn save_error(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|notice| notice.kind == ShellNoticeKind::SaveError)
            .map(|notice| notice.message.as_str())
    }
    /// Apply one validated config change to the running state and report it.
    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch keeps each setting and its effect together")]
    pub(crate) fn apply_config_change(&mut self, change: ConfigChange) -> Vec<ShellEffect> {
        let overlay = match &change {
            ConfigChange::DebugOverlay(_) | ConfigChange::DebugOverlayCorner(_) => self.overlay.apply(&change),
            _ => None,
        };
        let mut effects: Vec<ShellEffect> = overlay.into_iter().collect();
        match &change {
            ConfigChange::UiStyle(style) => self.ui_style = *style,
            ConfigChange::TransparentBg(mode) => self.transparent_bg = *mode,
            ConfigChange::SizeUnits(units) => self.size_units = *units,
            ConfigChange::ScrimStyle(style) => self.scrim = self.scrim.with_style(*style),
            ConfigChange::ScrimStrength(strength) => self.scrim = self.scrim.with_strength(*strength),
            ConfigChange::ThumbnailFit(fit) => self.thumbnail_fit = *fit,
            ConfigChange::IconStyle(style) => self.icons = self.icons.with_style(*style),
            ConfigChange::IconMode(mode) => self.icons = self.icons.with_mode(*mode),
            ConfigChange::IconEffect(change) => self.icons.apply_effect(*change),
            ConfigChange::BrowserLayout(change) => self.browser_layout = self.browser_layout.apply(*change),
            ConfigChange::SidebarEnabled(_)
            | ConfigChange::SidebarWidth(_)
            | ConfigChange::SidebarTitle(_)
            | ConfigChange::SidebarSectionTitles(_)
            | ConfigChange::SidebarFolderIcons(_)
            | ConfigChange::SidebarTitlePosition(_)
            | ConfigChange::SidebarShowRecent(_)
            | ConfigChange::SidebarShowStarred(_)
            | ConfigChange::SidebarShowTrash(_)
            | ConfigChange::SidebarShowUserDirs(_)
            | ConfigChange::SidebarShowBookmarks(_)
            | ConfigChange::SidebarShowDevices(_)
            | ConfigChange::SidebarShowFreeSpace(_) => self.apply_sidebar_change(&change),
            ConfigChange::DoubleClickMs(ms) => self.double_click_ms = *ms,
            ConfigChange::DragThresholdCells(cells) => self.drag_threshold_cells = *cells,
            ConfigChange::LoadingDelayMs(ms) => self.loading_delay_ms = *ms,
            ConfigChange::WheelStep(step) => self.wheel_step = *step,
            ConfigChange::PreviewWidth(width) => self.preview_width = *width,
            ConfigChange::PreviewWrap(mode) => self.preview_wrap = *mode,
            ConfigChange::PreviewLineNumbers(enabled) => self.preview_line_numbers = *enabled,
            ConfigChange::PreviewMarkdownStyle(style) => self.preview_markdown_style = *style,
            ConfigChange::PreviewInfo(mode) => self.preview_info = *mode,
            ConfigChange::PreviewInfoDetails(enabled) => self.preview_info_details = *enabled,
            ConfigChange::PreviewDivider(enabled) => self.preview_divider = *enabled,
            ConfigChange::PreviewEntryStyle(style) => self.preview_entry_style = *style,
            ConfigChange::PreviewFolderSummary(enabled) => self.preview_folder_summary = *enabled,
            ConfigChange::PreviewTreeStyle(style) => self.preview_tree_style = *style,
            ConfigChange::PreviewTreeConnectorColor(enabled) => self.preview_tree_connector_color = *enabled,
            ConfigChange::PreviewFolderIcons(enabled) => self.preview_folder_icons = *enabled,
            ConfigChange::TerminalEnabled(enabled) => {
                self.terminal = self.terminal.apply(&change);
                if !*enabled {
                    effects.extend(self.close_terminal());
                }
            }
            ConfigChange::TerminalHeight(_)
            | ConfigChange::TerminalInsideFileView(_)
            | ConfigChange::TerminalScrollbackMb(_)
            | ConfigChange::TerminalThemeSync(_)
            | ConfigChange::TerminalKeepOpenOnExit(_)
            | ConfigChange::TerminalPasteOnDrop(_)
            | ConfigChange::TerminalOpenAtHome(_)
            | ConfigChange::TerminalShell(_) => self.terminal = self.terminal.apply(&change),
            ConfigChange::PreviewEnabled(enabled) => self.preview_open = *enabled,
            ConfigChange::TypeToSearch(enabled) => self.type_to_search = *enabled,
            ConfigChange::SearchArrowNavigation(enabled) => self.search_arrow_navigation = *enabled,
            ConfigChange::RecursiveSearch(enabled) => self.recursive_search = *enabled,
            ConfigChange::MatchHighlight(enabled) => self.match_highlight = *enabled,
            ConfigChange::HiddenMuted(enabled) => self.hidden_muted = *enabled,
            ConfigChange::FolderIcons(enabled) => self.folder_icons = *enabled,
            ConfigChange::TabBar(enabled) => self.tab_bar = *enabled,
            ConfigChange::DualPane(enabled) => self.dual_pane = *enabled,
            ConfigChange::RestoreSession(enabled) => self.restore_session = *enabled,
            ConfigChange::PersistUndo(enabled) => self.persist_undo = *enabled,
            ConfigChange::ResizeEdges(enabled) => self.resize_edges = *enabled,
            ConfigChange::StatusBarEnabled(_)
            | ConfigChange::StatusBarAlign(_)
            | ConfigChange::StatusBarPadding(_)
            | ConfigChange::StatusBarSurface(_)
            | ConfigChange::StatusBarCount(_)
            | ConfigChange::StatusBarShowSize(_)
            | ConfigChange::StatusBarShowHidden(_)
            | ConfigChange::StatusBarShowBreakdown(_)
            | ConfigChange::StatusBarShowSort(_)
            | ConfigChange::StatusBarShowView(_)
            | ConfigChange::StatusBarClick(_)
            | ConfigChange::StatusBarPosition(_)
            | ConfigChange::StatusBarTransient(_)
            | ConfigChange::StatusBarTransientMs(_)
            | ConfigChange::StatusBarTransientNavigation(_) => self.status_bar = self.status_bar.apply(&change),
            ConfigChange::WindowedRendering(enabled) => self.windowed_rendering = *enabled,
            ConfigChange::StreamedLoading(enabled) => self.streamed_loading = *enabled,
            ConfigChange::SmoothScrolling(enabled) => self.smooth_scrolling = *enabled,
            ConfigChange::SmoothScrollMs(ms) => {
                self.smooth_scroll_ms = crate::config::BehaviorSettings::clamp_smooth_ms(*ms);
            }
            ConfigChange::Thumbnails(enabled) => self.thumbnails = *enabled,
            ConfigChange::ThumbnailFileCap(cap) => {
                self.thumbnail_file_cap = crate::config::PerformanceSettings::clamp_cap(*cap);
            }
            ConfigChange::ThumbnailCache(mode) => self.thumbnail_cache = *mode,
            ConfigChange::IconCache(mode) => self.icon_cache = *mode,
            ConfigChange::ArchiveIndexCache(mode) => self.archive_index_cache = *mode,
            ConfigChange::NotificationDurationMs(ms) => {
                self.notifications = crate::config::NotificationSettings::new(
                    *ms,
                    self.notifications.desktop(),
                    self.notifications.animation(),
                )
                .with_presentation(
                    self.notifications.verbosity(),
                    self.notifications.position(),
                    self.notifications.bar_style(),
                    self.notifications.show_icons(),
                );
            }
            ConfigChange::NotificationVerbosity(verbosity) => {
                self.notifications = self.notifications.with_presentation(
                    *verbosity,
                    self.notifications.position(),
                    self.notifications.bar_style(),
                    self.notifications.show_icons(),
                );
            }
            ConfigChange::NotificationDesktop(policy) => {
                self.notifications = crate::config::NotificationSettings::new(
                    self.notifications.duration().get(),
                    *policy,
                    self.notifications.animation(),
                )
                .with_presentation(
                    self.notifications.verbosity(),
                    self.notifications.position(),
                    self.notifications.bar_style(),
                    self.notifications.show_icons(),
                );
            }
            ConfigChange::NotificationPosition(position) => {
                self.notifications = self.notifications.with_presentation(
                    self.notifications.verbosity(),
                    *position,
                    self.notifications.bar_style(),
                    self.notifications.show_icons(),
                );
            }
            ConfigChange::NotificationBarStyle(style) => {
                self.notifications = self.notifications.with_presentation(
                    self.notifications.verbosity(),
                    self.notifications.position(),
                    *style,
                    self.notifications.show_icons(),
                );
            }
            ConfigChange::NotificationShowIcons(show) => {
                self.notifications = self.notifications.with_presentation(
                    self.notifications.verbosity(),
                    self.notifications.position(),
                    self.notifications.bar_style(),
                    *show,
                );
            }
            ConfigChange::NotificationAnimation(enabled) => {
                self.notifications = crate::config::NotificationSettings::new(
                    self.notifications.duration().get(),
                    self.notifications.desktop(),
                    *enabled,
                )
                .with_presentation(
                    self.notifications.verbosity(),
                    self.notifications.position(),
                    self.notifications.bar_style(),
                    self.notifications.show_icons(),
                );
            }
            ConfigChange::ContextMenuDocument(document) => {
                self.context_menu = document.clone();
            }
            ConfigChange::Animation(key, value) => self.animations.set(key.surface(), *value),
            ConfigChange::Fun(change) => self.fun.apply(*change),
            ConfigChange::KeymapPreset(preset) => {
                self.key_config = crate::keys::config::KeyConfig::new(*preset, self.key_config.overrides().to_vec());
            }
            ConfigChange::Binding { action, shortcuts } => {
                self.key_config.set_binding(*action, shortcuts.clone());
            }
            ConfigChange::LogLevel(level) => self.log_level = *level,
            ConfigChange::LogConsole(open) => self.log_console = *open,
            ConfigChange::ThemeName(_)
            | ConfigChange::ThemeMode(_)
            | ConfigChange::DebugOverlay(_)
            | ConfigChange::DebugOverlayCorner(_)
            | ConfigChange::BrowserPreference(_) => {}
        }
        // A preview, sidebar, or terminal change moves geometry just like its
        // keyboard toggle. A disable also repairs any focus the hide strands.
        // The terminal and sidebar changes are laid out by the runtime, which
        // applies their widgets (and reparents the drawer) in one place.
        if matches!(
            &change,
            ConfigChange::PreviewWidth(_)
                | ConfigChange::PreviewEnabled(_)
                | ConfigChange::SidebarEnabled(_)
                | ConfigChange::TerminalEnabled(_)
        ) {
            effects.push(ShellEffect::Layout);
        }
        if matches!(&change, ConfigChange::PreviewEnabled(false) | ConfigChange::SidebarEnabled(false)) {
            effects.extend(self.repair_hidden_regions());
        }
        self.revalidate_suspended_settings();
        if let Some(page) = &mut self.context_page {
            page.repair_focus(&self.context_menu);
        }
        if self.menu_view().is_some() {
            self.revalidate_settings_focus();
        }
        let ShellMode::Menu { settings, .. } = &self.mode else {
            effects.push(ShellEffect::ConfigChanged(change));
            return effects;
        };
        effects.push(ShellEffect::MenuChanged);
        effects.push(ShellEffect::SettingChanged { settings: settings.theme_settings().clone(), change });
        effects
    }

    /// Apply one validated `[sidebar]` change to the running snapshot.
    pub(super) fn apply_sidebar_change(&mut self, change: &ConfigChange) {
        self.sidebar = self.sidebar.apply(change);
        if matches!(&change, ConfigChange::SidebarWidth(_)) {
            self.repair_hidden_restore_targets();
        }
    }
    pub(super) fn save_succeeded(&mut self) -> Vec<ShellEffect> {
        let mut effects = Vec::new();
        if self.notice.as_ref().is_some_and(|notice| notice.kind == ShellNoticeKind::SaveError) {
            effects.extend(self.transition(ShellEvent::NoticeChanged(None)));
        }
        if self.menu_view().is_some() {
            effects.push(ShellEffect::MenuChanged);
        }
        effects
    }

    pub(super) fn save_failed(&mut self, message: String) -> Vec<ShellEffect> {
        let notice = ShellNotice { message, kind: ShellNoticeKind::SaveError };
        let mut effects = self.transition(ShellEvent::NoticeChanged(Some(notice)));
        if self.menu_view().is_some() {
            effects.push(ShellEffect::MenuChanged);
        }
        effects
    }

    pub(super) fn theme_settings_changed(&mut self, settings: ThemeSettings) -> Vec<ShellEffect> {
        self.replace_suspended_theme(&settings);
        self.revalidate_suspended_settings();
        let context = self.settings_context();
        let ShellMode::Menu { view, settings: model, .. } = &mut self.mode else {
            return Vec::new();
        };
        model.replace_theme_settings(settings);
        let MenuView::Settings { focus, category } = view else {
            return vec![ShellEffect::MenuChanged];
        };
        let query = focus.query().to_owned();
        let filter = if query.trim().is_empty() { Some(*category) } else { None };
        let rows = model.rows(&query, &context, filter);
        if let Some(first) = rows.first() {
            let selected =
                focus.selected().filter(|selected| rows.iter().any(|row| row.id == *selected)).unwrap_or(first.id);
            if matches!(focus, super::SettingsFocus::Open { cursor: super::SettingsCursor::NoResults, .. }) {
                // A search that matched nothing keeps its query; the retarget
                // path cannot leave `NoResults`, so name the cursor explicitly.
                *focus = super::SettingsFocus::Open { query, cursor: super::SettingsCursor::Search { selected } };
            } else {
                focus.set_selected(selected);
            }
        } else if focus.is_open() {
            *focus = super::SettingsFocus::Open { query, cursor: super::SettingsCursor::NoResults };
        }
        vec![ShellEffect::MenuChanged]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::layout::ShellViewport;
    use crate::shell::state::{MenuOpenSource, RootMenuItem, SettingsCursor, SettingsFocus};

    fn state() -> ShellState {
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
            StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
            crate::config::AnimationSettings::default(),
            crate::config::FunSettings::default(),
        )
    }

    #[test]
    fn a_save_failure_goes_through_the_notice_owner_and_the_retry_clears_it() {
        let mut state = state();
        let notice = ShellNotice { message: "Settings not saved: denied".to_owned(), kind: ShellNoticeKind::SaveError };

        let effects = state.save_failed(notice.message.clone());
        assert_eq!(effects, vec![ShellEffect::Notice(Some(notice.clone()))]);
        assert_eq!(state.notice(), Some(&notice));

        let effects = state.save_succeeded();
        assert_eq!(effects, vec![ShellEffect::Notice(None)]);
        assert_eq!(state.notice(), None, "the successful retry clears the failure");
    }

    #[test]
    fn applying_size_units_and_free_space_updates_the_state_and_reset_restores_them() {
        let mut state = state();
        assert_eq!(state.size_units(), crate::config::SizeUnits::Compact);
        assert!(!state.sidebar().show_free_space());

        let _ = state.apply_config_change(ConfigChange::SizeUnits(crate::config::SizeUnits::Binary));
        let _ = state.apply_config_change(ConfigChange::SidebarShowFreeSpace(true));
        assert_eq!(state.size_units(), crate::config::SizeUnits::Binary);
        assert!(state.sidebar().show_free_space());
        assert_eq!(
            state.settings_context().size_units(),
            crate::config::SizeUnits::Binary,
            "the Settings context mirrors the running size units"
        );

        let changes = state.reset_to_defaults();
        assert_eq!(state.size_units(), crate::config::SizeUnits::Compact);
        assert!(!state.sidebar().show_free_space());
        assert!(changes.contains(&ConfigChange::SizeUnits(crate::config::SizeUnits::Compact)));
        assert!(changes.contains(&ConfigChange::SidebarShowFreeSpace(false)));
    }

    #[test]
    fn a_preset_cycle_keeps_explicit_overrides_and_reset_clears_them() {
        use crate::keys::action::Action;
        use crate::keys::presets::KeymapPreset;

        let mut state = state();
        let _ = state
            .apply_config_change(ConfigChange::Binding { action: Action::Quit, shortcuts: vec!["ctrl+x".to_owned()] });
        let _ = state.apply_config_change(ConfigChange::KeymapPreset(KeymapPreset::Yazi));
        assert_eq!(state.key_config().preset(), KeymapPreset::Yazi);
        assert_eq!(state.key_config().binding_table().get(Action::Quit), ["ctrl+x"], "the override survives");
        let _ = state.apply_config_change(ConfigChange::KeymapPreset(KeymapPreset::Tfm));
        assert_eq!(
            state.key_config().binding_table().get(Action::Quit),
            ["ctrl+x"],
            "cycling presets never loses the override or materializes defaults"
        );

        let changes = state.reset_to_defaults();
        assert_eq!(state.key_config(), &crate::keys::config::KeyConfig::default());
        assert_eq!(state.key_config().overrides(), []);
        assert_eq!(state.key_config().preset(), KeymapPreset::default());
        assert!(changes.contains(&ConfigChange::KeymapPreset(KeymapPreset::default())));
    }

    #[test]
    fn a_theme_change_leaves_a_no_results_search_for_the_first_row() {
        let mut state = state();
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        if let ShellMode::Menu { view: MenuView::Settings { focus, .. }, .. } = &mut state.mode {
            *focus = SettingsFocus::Open { query: String::new(), cursor: SettingsCursor::NoResults };
        }

        let effects = state.theme_settings_changed(ThemeSettings::default());

        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        let Some(MenuView::Settings { focus, .. }) = state.menu_view() else {
            panic!("the Settings menu is open");
        };
        assert!(!matches!(focus.cursor(), SettingsCursor::NoResults), "a match moves the cursor off NoResults");
        assert!(focus.selected().is_some());
    }
}
