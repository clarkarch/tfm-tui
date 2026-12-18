//! Settings context and config application.
//!
//! States: the running validated config snapshot. Invariants: a Settings
//! adjustment produces validated theme settings or interface style before it
//! leaves the state machine, and a failed save stays visible without reverting
//! the live change.

use super::menu_settings::{
    selected_settings_row, set_selected_settings_row, settings_category_of, settings_row_filter, settings_search,
};
use super::{MenuView, SettingsPane, ShellEffect, ShellMode, ShellNotice, ShellNoticeKind, ShellState};
use crate::config::settings::{SettingsContext, settings_getters};
use crate::config::writer::ConfigChange;
use crate::config::{StatusBarSettings, TransparentBg, UiStyle};
use crate::icons::IconSettings;
use crate::shell::overlay::OverlayState;
use crate::theme::ThemeSettings;

settings_getters! {
    ShellState {
        hidden_muted: bool,
        folder_icons: bool,
        status_bar: StatusBarSettings,
        windowed_rendering: bool,
        streamed_loading: bool,
        smooth_scrolling: bool,
        smooth_scroll_ms: u16,
        notifications: crate::config::NotificationSettings,
        thumbnail_fit: crate::config::ThumbnailFit,
        thumbnails: bool,
        thumbnail_file_cap: u16,
        thumbnail_cache: crate::thumbs::CacheMode,
        icon_cache: crate::thumbs::CacheMode,
        archive_index_cache: crate::thumbs::CacheMode,
        preview_wrap: crate::browser::geometry::WrapMode,
        preview_line_numbers: bool,
        preview_info: crate::config::preview::InfoMode,
        preview_info_details: bool,
        preview_divider: bool,
        preview_folder_style: crate::config::preview::FolderStyle,
        preview_folder_summary: bool,
        preview_tree_style: crate::config::preview::TreeStyle,
        preview_tree_connector_color: bool,
        preview_folder_icons: bool,
    }
}

impl ShellState {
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

    /// The places sidebar width in cells.
    #[must_use]
    pub(crate) const fn sidebar_width(&self) -> u16 {
        self.sidebar.width()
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

    /// Track the live file view so view-gated Settings rows follow it.
    pub(crate) const fn set_file_view(&mut self, view: crate::config::BrowserView) {
        self.file_view = view;
    }
    /// The running icon presentation settings.
    pub(crate) const fn icons(&self) -> IconSettings {
        self.icons
    }
    pub(crate) fn settings_context(&self) -> SettingsContext {
        SettingsContext::new(
            self.ui_style,
            self.transparent_bg,
            self.thumbnail_fit,
            self.icons,
            self.browser_layout,
            self.sidebar,
            self.double_click_ms,
            self.drag_threshold_cells,
            self.loading_delay_ms,
            self.wheel_step,
            self.file_view,
            self.terminal.clone(),
            self.preview_width,
            self.preview_open,
            self.preview_wrap,
            self.preview_line_numbers,
            self.preview_info,
            self.preview_info_details,
            self.preview_divider,
            self.preview_folder_style,
            self.preview_folder_summary,
            self.preview_tree_style,
            self.preview_tree_connector_color,
            self.preview_folder_icons,
            self.type_to_search,
            self.search_arrow_navigation,
            self.recursive_search,
            self.match_highlight,
            self.hidden_muted,
            self.folder_icons,
            self.status_bar,
            self.overlay.visible(),
            self.overlay.corner(),
            self.windowed_rendering,
            self.streamed_loading,
            self.smooth_scrolling,
            self.smooth_scroll_ms,
            self.notifications,
            self.thumbnails,
            self.thumbnail_file_cap,
            self.thumbnail_cache,
            self.key_config.clone(),
            self.context_menu.clone(),
            self.icon_cache,
        )
        .with_archive_index_cache(self.archive_index_cache)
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
        match &change {
            ConfigChange::UiStyle(style) => self.ui_style = *style,
            ConfigChange::TransparentBg(mode) => self.transparent_bg = *mode,
            ConfigChange::ThumbnailFit(fit) => self.thumbnail_fit = *fit,
            ConfigChange::IconStyle(style) => self.icons = self.icons.with_style(*style),
            ConfigChange::IconMode(mode) => self.icons = self.icons.with_mode(*mode),
            ConfigChange::BrowserLayout(change) => self.browser_layout = self.browser_layout.apply(*change),
            ConfigChange::SidebarWidth(_)
            | ConfigChange::SidebarTitle(_)
            | ConfigChange::SidebarSectionTitles(_)
            | ConfigChange::SidebarFolderIcons(_)
            | ConfigChange::SidebarTitlePosition(_)
            | ConfigChange::SidebarShowRecent(_)
            | ConfigChange::SidebarShowStarred(_)
            | ConfigChange::SidebarShowTrash(_)
            | ConfigChange::SidebarShowUserDirs(_)
            | ConfigChange::SidebarShowBookmarks(_)
            | ConfigChange::SidebarShowDevices(_) => self.apply_sidebar_change(&change),
            ConfigChange::DoubleClickMs(ms) => self.double_click_ms = *ms,
            ConfigChange::DragThresholdCells(cells) => self.drag_threshold_cells = *cells,
            ConfigChange::LoadingDelayMs(ms) => self.loading_delay_ms = *ms,
            ConfigChange::WheelStep(step) => self.wheel_step = *step,
            ConfigChange::PreviewWidth(width) => self.preview_width = *width,
            ConfigChange::PreviewWrap(mode) => self.preview_wrap = *mode,
            ConfigChange::PreviewLineNumbers(enabled) => self.preview_line_numbers = *enabled,
            ConfigChange::PreviewInfo(mode) => self.preview_info = *mode,
            ConfigChange::PreviewInfoDetails(enabled) => self.preview_info_details = *enabled,
            ConfigChange::PreviewDivider(enabled) => self.preview_divider = *enabled,
            ConfigChange::PreviewFolderStyle(style) => self.preview_folder_style = *style,
            ConfigChange::PreviewFolderSummary(enabled) => self.preview_folder_summary = *enabled,
            ConfigChange::PreviewTreeStyle(style) => self.preview_tree_style = *style,
            ConfigChange::PreviewTreeConnectorColor(enabled) => self.preview_tree_connector_color = *enabled,
            ConfigChange::PreviewFolderIcons(enabled) => self.preview_folder_icons = *enabled,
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
            ConfigChange::StatusBarEnabled(_)
            | ConfigChange::StatusBarAlign(_)
            | ConfigChange::StatusBarPadding(_)
            | ConfigChange::StatusBarSurface(_)
            | ConfigChange::StatusBarCount(_)
            | ConfigChange::StatusBarShowSize(_)
            | ConfigChange::StatusBarSizeFormat(_)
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
            ConfigChange::KeymapPreset(preset) => {
                self.key_config = crate::keys::config::KeyConfig::new(*preset, self.key_config.overrides().to_vec());
            }
            ConfigChange::Binding { action, shortcuts } => {
                self.key_config.set_binding(*action, shortcuts.clone());
            }
            ConfigChange::ThemeName(_)
            | ConfigChange::ThemeMode(_)
            | ConfigChange::DebugOverlay(_)
            | ConfigChange::DebugOverlayCorner(_) => {}
        }
        let mut effects: Vec<ShellEffect> = overlay.into_iter().collect();
        // A preview width or visibility change moves geometry just like the
        // keyboard toggle. A disable also repairs any focus the hide strands.
        if matches!(
            &change,
            ConfigChange::PreviewWidth(_)
                | ConfigChange::PreviewEnabled(_)
                | ConfigChange::TerminalHeight(_)
                | ConfigChange::TerminalInsideFileView(_)
        ) {
            effects.push(ShellEffect::Layout);
        }
        if matches!(&change, ConfigChange::PreviewEnabled(false)) {
            effects.extend(self.repair_hidden_preview_focus());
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
    #[allow(clippy::too_many_lines, reason = "one constructor call per sidebar field")]
    pub(super) fn apply_sidebar_change(&mut self, change: &ConfigChange) {
        match change {
            ConfigChange::SidebarWidth(width) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    *width,
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarTitle(title) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    *title,
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarSectionTitles(enabled) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    *enabled,
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarFolderIcons(enabled) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    *enabled,
                );
            }
            ConfigChange::SidebarTitlePosition(position) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    *position,
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowRecent(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_recent(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowStarred(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_starred(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowTrash(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_trash(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowUserDirs(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_user_dirs(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowBookmarks(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_bookmarks(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowDevices(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_devices(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.title(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            _ => {}
        }
        if matches!(&change, ConfigChange::SidebarWidth(_)) {
            self.repair_hidden_restore_targets();
        }
    }
    pub(super) fn save_succeeded(&mut self) -> Vec<ShellEffect> {
        let mut effects = Vec::new();
        if self.notice.as_ref().is_some_and(|notice| notice.kind == ShellNoticeKind::SaveError) {
            self.notice = None;
            effects.push(ShellEffect::Notice(None));
        }
        if self.menu_view().is_some() {
            effects.push(ShellEffect::MenuChanged);
        }
        effects
    }

    pub(super) fn save_failed(&mut self, message: String) -> Vec<ShellEffect> {
        let notice = ShellNotice { message, kind: ShellNoticeKind::SaveError };
        self.notice = Some(notice.clone());
        let mut effects = vec![ShellEffect::Notice(Some(notice))];
        if self.menu_view().is_some() {
            effects.push(ShellEffect::MenuChanged);
        }
        effects
    }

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
        self.thumbnail_fit = ui.thumbnail_fit();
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
            ConfigChange::ThumbnailFit(ui.thumbnail_fit()),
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

    pub(super) fn theme_settings_changed(&mut self, settings: ThemeSettings) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings: model, .. } = &mut self.mode else {
            return Vec::new();
        };
        model.replace_theme_settings(settings);
        let Some(search) = settings_search(view).cloned() else {
            return vec![ShellEffect::MenuChanged];
        };
        let rows = model.rows(search.query(), &context, settings_row_filter(view));
        if let Some(first) = rows.first() {
            let selected = selected_settings_row(view)
                .filter(|selected| rows.iter().any(|row| row.id == *selected))
                .unwrap_or(first.id);
            set_selected_settings_row(view, selected);
        } else if search.is_open() {
            let category = settings_category_of(view);
            *view = MenuView::Settings { pane: SettingsPane::NoResults, search, category };
        }
        vec![ShellEffect::MenuChanged]
    }
}
