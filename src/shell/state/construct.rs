//! Shell state construction from one validated settings snapshot.

use super::{ShellMode, ShellState, TerminalDrawer, WorkspaceRegion};
use crate::config::{AdvancedSettings, StatusBarSettings};
use crate::icons::IconSettings;
use crate::shell::layout::ShellViewport;
use crate::shell::overlay::OverlayState;

impl ShellState {
    /// Create the initial shell state with validated interface, icon, and browser settings.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "one validated snapshot per config domain; a builder would hide missing domains"
    )]
    pub(crate) fn new_with_settings(
        viewport: ShellViewport,
        ui: crate::config::UiSettings,
        sidebar: crate::config::SidebarSettings,
        icons: IconSettings,
        browser: crate::config::browser::BrowserSettings,
        behavior: crate::config::BehaviorSettings,
        preview: crate::config::PreviewSettings,
        terminal: crate::config::TerminalSettings,
        keys: crate::keys::config::KeyConfig,
        status_bar: StatusBarSettings,
        advanced: AdvancedSettings,
        performance: crate::config::PerformanceSettings,
        notifications: crate::config::NotificationSettings,
        context_menu: crate::config::ContextMenuSettings,
        animations: crate::config::AnimationSettings,
        fun: crate::config::FunSettings,
    ) -> Self {
        Self {
            mode: ShellMode::Workspace { focus: WorkspaceRegion::Files, terminal: TerminalDrawer::Closed },
            viewport,
            notice: None,
            ui_style: ui.style(),
            transparent_bg: ui.transparent_bg(),
            size_units: ui.size_units(),
            scrim: ui.scrim(),
            thumbnail_fit: browser.thumbnail_fit(),
            icons,
            browser_layout: browser.layout(),
            sidebar,
            double_click_ms: behavior.double_click_ms(),
            drag_threshold_cells: behavior.drag_threshold_cells(),
            loading_delay_ms: behavior.loading_delay_ms(),
            wheel_step: behavior.wheel_step(),
            preview_open: preview.enabled(),
            preview_width: preview.width(),
            preview_wrap: preview.wrap(),
            preview_line_numbers: preview.line_numbers(),
            preview_markdown_style: preview.markdown_style(),
            preview_info: preview.info(),
            preview_info_details: preview.info_details(),
            preview_divider: preview.divider(),
            preview_entry_style: preview.entry_style(),
            preview_folder_summary: preview.folder_summary(),
            preview_tree_style: preview.tree_style(),
            preview_tree_connector_color: preview.tree_connector_color(),
            preview_folder_icons: preview.folder_icons(),
            terminal,
            preferences: browser.preferences(),
            key_config: keys,
            binding_errors: Vec::new(),
            type_to_search: browser.type_to_search(),
            search_arrow_navigation: browser.search_arrow_navigation(),
            recursive_search: browser.recursive_search(),
            match_highlight: browser.match_highlight(),
            hidden_muted: browser.hidden_muted(),
            folder_icons: browser.folder_icons(),
            tab_bar: browser.tab_bar(),
            dual_pane: browser.dual_pane(),
            restore_session: behavior.restore_session(),
            persist_undo: behavior.persist_undo(),
            resize_edges: behavior.resize_edges(),
            status_bar,
            overlay: OverlayState::new(advanced.enabled(), advanced.corner()),
            log_level: advanced.log_level(),
            log_console: advanced.log_console(),
            windowed_rendering: performance.windowed_rendering(),
            streamed_loading: performance.streamed_loading(),
            smooth_scrolling: behavior.smooth_scrolling(),
            smooth_scroll_ms: behavior.smooth_scroll_ms(),
            notifications,
            thumbnails: performance.thumbnails(),
            thumbnail_file_cap: performance.thumbnail_file_cap(),
            thumbnail_cache: performance.thumbnail_cache(),
            icon_cache: performance.icon_cache(),
            archive_index_cache: performance.archive_index_cache(),
            context_menu,
            context_page: None,
            next_overlay_token: 0,
            animations,
            fun,
            update: crate::update::UpdateStatus::Idle,
            update_generation: 0,
            desktop_prompt: super::desktop::DesktopPromptState::Idle,
            desktop_generation: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ShellState;
    use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};
    use crate::shell::layout::ShellViewport;

    #[test]
    fn construction_adopts_the_loaded_animation_snapshot() {
        let mut animations = AnimationSettings::default();
        animations.set(AnimationSurface::TopBar, AnimationValue::Enabled(true));
        animations.set(AnimationSurface::StatusBar, AnimationValue::Enabled(true));
        let state = ShellState::new_with_settings(
            ShellViewport { width: 120, height: 24 },
            crate::config::UiSettings::default(),
            crate::config::SidebarSettings::default(),
            crate::icons::IconSettings::default(),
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
            animations,
            crate::config::FunSettings::default(),
        );
        // The first sync inside ShellRuntime::new reads this snapshot, so a
        // loaded top-bar or status-bar spec enters on the very first paint.
        assert!(state.animation_spec(AnimationSurface::TopBar).enabled());
        assert!(state.animation_spec(AnimationSurface::StatusBar).enabled());
        assert!(!state.animation_spec(AnimationSurface::Files).enabled(), "others keep their default");
    }
}
