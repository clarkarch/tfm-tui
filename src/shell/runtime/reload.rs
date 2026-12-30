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
            // `handle_theme` resolves the new settings and applies the shell's
            // `ThemeSettingsChanged` effects itself, so the reload must not
            // transition the same event a second time.
            self.handle_theme(cx, &ThemeEvent::SettingsChanged(config.theme.clone()));
        }

        // Diff the file against the config it had last time, not against the
        // live browser: a hidden-file toggle or a sort the user just changed
        // must survive an unrelated external edit.
        let previous = self.config_signature.as_ref().map(|config| config.browser.preferences());
        let wanted = config.browser.preferences();
        let active = (self.active_side().index(), self.active_pane().tabs.active_index());
        let active_live = *self.active_pane().tabs.browser().preferences();
        let active_target = merged_preferences(active_live, previous, wanted);
        for (side, pane) in self.panes.iter_mut().enumerate() {
            for (index, tab) in pane.tabs.iter_mut().enumerate() {
                if (side, index) == active {
                    continue;
                }
                let live = *tab.browser().preferences();
                let target = merged_preferences(live, previous, wanted);
                if target != live {
                    super::settings::reset_hidden_tab(tab, target);
                }
            }
        }
        if active_target != active_live {
            self.apply_browser_event(cx.app(), BrowserEvent::ResetPreferences(active_target, true));
        }
        self.state.set_preferences(*self.active_pane().tabs.browser().preferences());
        let layout = self.state.browser_layout();
        let target = config.browser.layout();
        let mut changes = Vec::new();
        if self.state.ui_style() != config.ui.style() {
            changes.push(ConfigChange::UiStyle(config.ui.style()));
        }
        if self.state.transparent_bg() != config.ui.transparent_bg() {
            changes.push(ConfigChange::TransparentBg(config.ui.transparent_bg()));
        }
        if self.state.size_units() != config.ui.size_units() {
            changes.push(ConfigChange::SizeUnits(config.ui.size_units()));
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
        changes.extend(self.state.icons().effect().diff(&config.icons.effect()).map(ConfigChange::IconEffect));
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
        let previous_sidebar = self.config_signature.as_ref().map(|config| config.sidebar.enabled());
        if let Some(enabled) =
            merged_toggle(Toggle { live: sidebar.enabled(), wanted: config.sidebar.enabled() }, previous_sidebar)
        {
            changes.push(ConfigChange::SidebarEnabled(enabled));
        }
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
        if sidebar.show_free_space() != config.sidebar.show_free_space() {
            changes.push(ConfigChange::SidebarShowFreeSpace(config.sidebar.show_free_space()));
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
        if self.state.resize_edges() != config.behavior.resize_edges() {
            changes.push(ConfigChange::ResizeEdges(config.behavior.resize_edges()));
        }
        if self.state.restore_session() != config.behavior.restore_session() {
            changes.push(ConfigChange::RestoreSession(config.behavior.restore_session()));
        }
        if self.state.persist_undo() != config.behavior.persist_undo() {
            changes.push(ConfigChange::PersistUndo(config.behavior.persist_undo()));
        }

        let terminal = self.state.terminal().clone();
        if terminal.enabled() != config.terminal.enabled() {
            changes.push(ConfigChange::TerminalEnabled(config.terminal.enabled()));
        }
        if terminal.height() != config.terminal.height() {
            changes.push(ConfigChange::TerminalHeight(config.terminal.height()));
        }
        if terminal.inside_file_view() != config.terminal.inside_file_view() {
            changes.push(ConfigChange::TerminalInsideFileView(config.terminal.inside_file_view()));
        }
        if terminal.scrollback_mb() != config.terminal.scrollback_mb() {
            changes.push(ConfigChange::TerminalScrollbackMb(config.terminal.scrollback_mb()));
        }
        if terminal.theme_sync() != config.terminal.theme_sync() {
            changes.push(ConfigChange::TerminalThemeSync(config.terminal.theme_sync()));
        }
        if terminal.keep_open_on_exit() != config.terminal.keep_open_on_exit() {
            changes.push(ConfigChange::TerminalKeepOpenOnExit(config.terminal.keep_open_on_exit()));
        }
        if terminal.paste_on_drop() != config.terminal.paste_on_drop() {
            changes.push(ConfigChange::TerminalPasteOnDrop(config.terminal.paste_on_drop()));
        }
        if terminal.open_at_home() != config.terminal.open_at_home() {
            changes.push(ConfigChange::TerminalOpenAtHome(config.terminal.open_at_home()));
        }
        if terminal.shell() != config.terminal.shell() {
            changes.push(ConfigChange::TerminalShell(config.terminal.shell().to_owned()));
        }

        changes.extend(super::preview::config_changes(&self.state, self.config_signature.as_ref(), config));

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
        if self.state.log_level() != config.advanced.log_level() {
            changes.push(ConfigChange::LogLevel(config.advanced.log_level()));
        }
        if self.state.log_console() != config.advanced.log_console() {
            changes.push(ConfigChange::LogConsole(config.advanced.log_console()));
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

        let previous_keys = self.config_signature.as_ref().map(|config| &config.keys);
        changes.extend(keymap_changes(self.state.key_config(), previous_keys, &config.keys));
        changes.extend(self.state.fun().diff(&config.fun).map(ConfigChange::Fun));

        if !changes.is_empty() {
            self.push_info(cx.app(), &format!("Updated {}.", crate::text::plural(changes.len(), "setting")));
        }
        for change in changes {
            let label = crate::config::schema::specs()
                .find(|spec| spec.key == change.key())
                .map_or("setting", |spec| spec.label);
            crate::log::info("config", &format!("apply {label}"));
            self.apply_reloaded_change(cx, &change);
        }
        // Animation specs are one document, so a reload replaces them once
        // instead of replaying one sync per field.
        if self.state.animations() != config.animations {
            for effect in self.state.transition(ShellEvent::AnimationsChanged(config.animations)) {
                self.apply_effect(cx.app(), effect);
            }
            self.sync_file_area(cx.app());
            self.sync_menu();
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

/// Keymap changes the file actually made, keeping runtime-only edits.
///
/// The live keymap can differ from the file because the user rebound a key in
/// this session. Comparing live against the new file would revert that edit on
/// any unrelated external change, so compare the new file with the one loaded
/// last and re-apply only what the file changed.
fn keymap_changes(
    live: &crate::keys::config::KeyConfig,
    previous: Option<&crate::keys::config::KeyConfig>,
    wanted: &crate::keys::config::KeyConfig,
) -> Vec<ConfigChange> {
    let mut changes = Vec::new();
    let target = wanted.binding_table();
    let live_table = live.binding_table();
    let preset_changed = previous.is_none_or(|previous| previous.preset() != wanted.preset());
    if preset_changed && live.preset() != wanted.preset() {
        changes.push(ConfigChange::KeymapPreset(wanted.preset()));
    }
    // Compare explicit file overrides, not resolved preset defaults: a preset
    // change already carries its own default table, and replaying every
    // changed default as a Binding would materialize the old preset into
    // runtime overrides.
    let previous_overrides = previous.map(crate::keys::config::KeyConfig::overrides);
    let wanted_overrides = wanted.overrides();
    for action in crate::keys::action::Action::all() {
        let target = target.get(action);
        let file_changed = match previous_overrides {
            Some(previous) => override_for(previous, action) != override_for(wanted_overrides, action),
            None => override_for(wanted_overrides, action).is_some(),
        };
        if file_changed && live_table.get(action) != target {
            changes.push(ConfigChange::Binding { action, shortcuts: target.to_vec() });
        }
    }
    changes
}

/// One action's explicit override from a file, or `None` when it follows the preset.
fn override_for(
    overrides: &[(crate::keys::action::Action, Vec<String>)],
    action: crate::keys::action::Action,
) -> Option<&[String]> {
    overrides.iter().find(|(candidate, _)| *candidate == action).map(|(_, shortcuts)| shortcuts.as_slice())
}

/// A live toggle the file owns only when the file itself changed it.
///
/// Runtime toggles (the sidebar and preview keys) change the live value
/// without writing the file. Comparing live against the new file would revert
/// them on any unrelated edit, so compare the new file against the one loaded
/// last and return the file value only when it really changed.
pub(super) fn merged_toggle(toggle: Toggle, previous: Option<bool>) -> Option<bool> {
    let file_changed = previous.is_none_or(|previous| previous != toggle.wanted);
    (file_changed && toggle.live != toggle.wanted).then_some(toggle.wanted)
}

/// The live and file values of one boolean setting.
#[allow(
    clippy::struct_excessive_bools,
    reason = "a toggle is exactly two independent booleans: the live value and the file value"
)]
#[derive(Clone, Copy)]
pub(super) struct Toggle {
    /// The value currently in effect.
    pub live: bool,
    /// The value the config file now asks for.
    pub wanted: bool,
}

/// Overlay only the preferences the config file changed onto the live values.
///
/// The live browser owns interactive changes (a hidden-file toggle, a sort the
/// user picked). A reload must apply what the file changed and keep the rest,
/// so it compares the new file against the one loaded last, not against the
/// live state.
fn merged_preferences(
    live: crate::browser::Preferences,
    previous: Option<crate::browser::Preferences>,
    wanted: crate::browser::Preferences,
) -> crate::browser::Preferences {
    let Some(previous) = previous else {
        return wanted;
    };
    if previous == wanted {
        return live;
    }
    let mut merged = live;
    if previous.show_hidden != wanted.show_hidden {
        merged.show_hidden = wanted.show_hidden;
    }
    if previous.sort != wanted.sort {
        merged.sort = wanted.sort;
    }
    if previous.direction != wanted.direction {
        merged.direction = wanted.direction;
    }
    if previous.zoom != wanted.zoom {
        merged.zoom = wanted.zoom;
    }
    if previous.view != wanted.view {
        merged.view = wanted.view;
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::{keymap_changes, merged_preferences};
    use crate::browser::{Preferences, SortDirection, SortMode, ViewMode};
    use crate::config::writer::ConfigChange;
    use crate::config::writer::ConfigWriter;
    use crate::config::{ConfigLocation, ConfigOrigin};
    use crate::keys::action::Action;
    use crate::keys::config::KeyConfig;
    use crate::keys::presets::KeymapPreset;
    use opentui::testing::TestApp;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn a_runtime_keymap_edit_survives_an_unrelated_reload() {
        let previous = KeyConfig::new(KeymapPreset::Tfm, Vec::new());
        let mut live = previous.clone();
        live.set_binding(Action::Quit, vec!["ctrl+q".to_owned()]);

        let unchanged = keymap_changes(&live, Some(&previous), &previous);
        assert!(unchanged.is_empty(), "the file changed nothing, so the live edit stays");

        let mut wanted = previous.clone();
        wanted.set_binding(Action::Quit, vec!["x".to_owned()]);
        let changes = keymap_changes(&live, Some(&previous), &wanted);
        assert_eq!(changes.len(), 1, "only the action the file changed is applied");
        match &changes[0] {
            ConfigChange::Binding { action, shortcuts } => {
                assert_eq!(*action, Action::Quit);
                assert_eq!(shortcuts, &vec!["x".to_owned()]);
            }
            other => panic!("expected one binding change, got {other:?}"),
        }
    }

    #[test]
    fn an_external_preset_change_does_not_materialize_preset_defaults() {
        let previous = KeyConfig::new(KeymapPreset::Tfm, Vec::new());
        let mut live = previous.clone();
        live.set_binding(Action::Quit, vec!["ctrl+x".to_owned()]);
        let wanted = KeyConfig::new(KeymapPreset::Yazi, Vec::new());

        let changes = keymap_changes(&live, Some(&previous), &wanted);

        assert_eq!(changes, vec![ConfigChange::KeymapPreset(KeymapPreset::Yazi)], "only the preset changes");
    }

    fn preferences(show_hidden: bool, sort: SortMode, zoom: i8, view: ViewMode) -> Preferences {
        Preferences { show_hidden, sort, direction: SortDirection::Ascending, zoom, view }
    }

    #[test]
    fn a_reload_applies_only_the_preferences_the_file_changed() {
        let previous = preferences(false, SortMode::Name, 0, ViewMode::Grid);
        let wanted = preferences(false, SortMode::Size, 0, ViewMode::Grid);
        let live = preferences(true, SortMode::Name, 2, ViewMode::List);

        let merged = merged_preferences(live, Some(previous), wanted);

        assert_eq!(merged.sort, SortMode::Size, "the file's sort change applies");
        assert!(merged.show_hidden, "the interactive hidden-file toggle survives");
        assert_eq!(merged.zoom, 2, "the interactive zoom survives");
        assert_eq!(merged.view, ViewMode::List, "the interactive view survives");
    }

    #[test]
    fn an_unchanged_file_keeps_every_interactive_preference() {
        let previous = preferences(false, SortMode::Name, 0, ViewMode::Grid);
        let live = preferences(true, SortMode::Modified, 3, ViewMode::List);

        assert_eq!(merged_preferences(live, Some(previous), previous), live);
    }

    #[test]
    fn an_external_preset_change_keeps_explicit_view_and_has_no_materialized_overrides() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[file-view]\nview = \"grid\"\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        std::fs::write(&path, "[file-view]\nview = \"grid\"\n[keys]\npreset = \"yazi\"\n").expect("the edit writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                let runtime = runtime.borrow();
                runtime.state.key_config().preset() == KeymapPreset::Yazi
                    && !runtime.state.type_to_search()
                    && runtime.active_pane().tabs.browser().preferences().view == ViewMode::Grid
            }),
            "the preset applies while the explicit view wins"
        );
        assert!(
            runtime.borrow().state.key_config().overrides().is_empty(),
            "a preset change does not materialize binding overrides"
        );
        assert_eq!(
            runtime.borrow().state.settings_context().preferences().view,
            ViewMode::Grid,
            "the preference mirror follows the reloaded view"
        );
    }

    #[test]
    fn an_external_resize_edges_change_reloads_live() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[behavior]\nresize-edges = true\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        std::fs::write(&path, "[behavior]\nresize-edges = false\n").expect("the edit writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                !runtime.borrow().state.resize_edges()
            }),
            "the resize-edges change applies without a restart"
        );
    }

    #[test]
    fn an_external_panel_change_reloads_live() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[terminal]\nheight = 12\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        std::fs::write(&path, "[terminal]\nheight = 8\nenabled = false\n[sidebar]\nenabled = false\n")
            .expect("the edit writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                let runtime = runtime.borrow();
                runtime.state.terminal().height() == 8
                    && !runtime.state.terminal().enabled()
                    && !runtime.state.sidebar().enabled()
            }),
            "the external panel changes apply without a restart"
        );
    }

    #[test]
    fn a_runtime_layout_toggle_survives_an_unrelated_reload() {
        use crate::shell::state::ShellEvent;

        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        let write = |body: &str| std::fs::write(&path, body).expect("the config writes");
        write("[sidebar]\nenabled = true\n[preview]\npreview-enabled = false\n[terminal]\nheight = 12\n");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
            let _ = runtime.state.transition(ShellEvent::ToggleSidebar);
            let _ = runtime.state.transition(ShellEvent::TogglePreview);
        }
        assert!(!runtime.borrow().state.sidebar().enabled(), "the sidebar toggled off");
        assert!(runtime.borrow().state.preview_open(), "the preview toggled on");

        // An unrelated key changes, so the reload runs.
        write("[sidebar]\nenabled = true\n[preview]\npreview-enabled = false\n[terminal]\nheight = 8\n");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().state.terminal().height() == 8
            }),
            "the unrelated terminal change applies"
        );
        assert!(!runtime.borrow().state.sidebar().enabled(), "the runtime sidebar toggle survives");
        assert!(runtime.borrow().state.preview_open(), "the runtime preview toggle survives");

        // Toggle back, then change the layout keys themselves.
        {
            let mut runtime = runtime.borrow_mut();
            let _ = runtime.state.transition(ShellEvent::ToggleSidebar);
            let _ = runtime.state.transition(ShellEvent::TogglePreview);
        }
        write("[sidebar]\nenabled = false\n[preview]\npreview-enabled = true\n[terminal]\nheight = 8\n");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                let runtime = runtime.borrow();
                !runtime.state.sidebar().enabled() && runtime.state.preview_open()
            }),
            "the file's own layout changes apply"
        );
    }

    #[test]
    fn a_reload_applies_a_preference_to_a_hidden_tab() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[file-view]\nsort = \"name\"\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
            runtime.open_tab(&app);
            let active = runtime.active_pane().tabs.active_index();
            let hidden = usize::from(active == 0);
            let mut preferences = *runtime.active_pane().tabs.browser().preferences();
            preferences.show_hidden = true;
            let tab = runtime.active_pane_mut().tabs.iter_mut().nth(hidden).expect("two tabs exist");
            let _ = tab.browser_mut().transition(crate::browser::Event::ResetPreferences(preferences, false));
        }
        std::fs::write(&path, "[file-view]\nsort = \"size\"\n").expect("the edit writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().panes[0].tabs.iter().all(|tab| tab.browser().preferences().sort == SortMode::Size)
            }),
            "the file's sort change reaches every tab, not just the visible one"
        );
        let runtime_ref = runtime.borrow();
        let active = runtime_ref.panes[0].tabs.active_index();
        let hidden = usize::from(active == 0);
        let hidden_tab = runtime_ref.panes[0].tabs.iter().nth(hidden).expect("two tabs exist");
        assert!(hidden_tab.browser().preferences().show_hidden, "the hidden tab keeps its runtime override");
    }

    #[test]
    fn a_hidden_tab_keeps_its_search_resumable_after_a_preference_change() {
        use crate::browser::{BrowserPreferenceChange, FilterPhase, Search, SearchScope};

        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().open_tab(&app);
        {
            let mut runtime = runtime.borrow_mut();
            let tab = runtime.panes[0].tabs.iter_mut().next().expect("the first tab stays");
            let _ = tab
                .browser_mut()
                .transition(crate::browser::Event::OpenSearch { query: "x".to_owned(), recursive: false });
            let generation = tab.browser().search_generation();
            let _ = tab.browser_mut().transition(crate::browser::Event::SearchDue { generation });
            assert!(
                matches!(
                    tab.browser().search(),
                    Search::Open { scope: SearchScope::Filter(FilterPhase::Ranking { .. }), .. }
                ),
                "the hidden tab starts with a ranking job"
            );
        }

        runtime.borrow_mut().apply_browser_preference(&app, BrowserPreferenceChange::ShowHidden(true));

        let runtime = runtime.borrow();
        let tab = runtime.panes[0].tabs.iter().next().expect("the first tab stays");
        assert!(tab.browser().preferences().show_hidden, "the preference reaches the hidden tab");
        assert!(
            matches!(tab.browser().search(), Search::Open { scope: SearchScope::Filter(FilterPhase::Pending), .. }),
            "the dropped ranking job becomes a resumable pending search"
        );
    }
}
