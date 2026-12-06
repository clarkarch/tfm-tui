//! Settings pane, category, and row navigation inside the floating menu.
//!
//! States: a Settings pane with its search field. Invariants: every cursor
//! names an existing visible row, a focused search pane only exists while the
//! field is open, and collapsing the field clears the query and returns to the
//! category column.

use super::{MenuView, SettingsPane, SettingsSearch, ShellEffect, ShellMode, ShellState};
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsContext, SettingsModel, SettingsRowId};
use crate::config::{StatusBarSettings, TransparentBg, UiStyle};
use crate::icons::IconSettings;
use crate::shell::overlay::OverlayState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPaneFocus {
    Search,
    Category,
    Row,
}

impl ShellState {
    pub(super) fn move_settings_row(&mut self, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let Some(search) = settings_search(view).cloned() else {
            return Vec::new();
        };
        let rows = settings.rows(search.query(), &context, settings_row_filter(view));
        if rows.is_empty() {
            return Vec::new();
        }
        let current = selected_settings_row(view)
            .and_then(|selected| rows.iter().position(|row| row.id == selected))
            .unwrap_or(0);
        let next = match direction {
            SettingDirection::Previous => current.checked_sub(1).unwrap_or(rows.len() - 1),
            SettingDirection::Next => (current + 1) % rows.len(),
        };
        let Some(row) = rows.get(next) else {
            return Vec::new();
        };
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane: SettingsPane::Row { selected: row.id }, search, category };
        vec![ShellEffect::MenuChanged]
    }
    pub(super) fn change_search(&mut self, query: String) -> Vec<ShellEffect> {
        // The Right-click category has no visible field, so a stray input
        // change neither opens it nor filters the page.
        if matches!(self.menu_view(), Some(MenuView::Settings { category: SettingsCategory::ContextMenu, .. })) {
            if let Some(page) = &mut self.context_page {
                page.set_filter(String::new());
            }
            return Vec::new();
        }
        if let Some(page) = &mut self.context_page {
            page.set_filter(query.clone());
        }
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { search, .. } = view else {
            return Vec::new();
        };
        *search = SettingsSearch::Open { query: query.clone() };
        let rows = settings.rows(&query, &context, settings_row_filter(view));
        let pane = match rows.first() {
            Some(row) => {
                let selected = selected_settings_row(view)
                    .filter(|selected| rows.iter().any(|row| row.id == *selected))
                    .unwrap_or(row.id);
                SettingsPane::Search { selected }
            }
            None => SettingsPane::NoResults,
        };
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane, search: SettingsSearch::Open { query }, category };
        vec![ShellEffect::MenuChanged]
    }

    /// Expand the Settings search field, keeping the current selection.
    pub(super) fn open_settings_search(&mut self) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let current = selected_settings_row(view);
        let MenuView::Settings { pane, search, category } = view else {
            return Vec::new();
        };
        // The Right-click category owns its own filter keys, so it has no
        // Settings search. Selecting it collapses any open field.
        if *category == SettingsCategory::ContextMenu {
            if !search.is_open() {
                return Vec::new();
            }
            *search = SettingsSearch::Collapsed;
            return vec![ShellEffect::MenuChanged];
        }
        if search.is_open() {
            return Vec::new();
        }
        let rows = settings.rows("", &context, Some(*category));
        let selected = current
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        if let Some(selected) = selected {
            *pane = SettingsPane::Search { selected };
        }
        *search = SettingsSearch::Open { query: String::new() };
        vec![ShellEffect::MenuChanged]
    }

    /// Collapse the Settings search field and drop its query.
    pub(super) fn close_settings_search(&mut self) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let current = selected_settings_row(view);
        let MenuView::Settings { pane, search, category } = view else {
            return Vec::new();
        };
        if !search.is_open() {
            return Vec::new();
        }
        let rows = settings.rows("", &context, Some(*category));
        let selected = current
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        *search = SettingsSearch::Collapsed;
        if let Some(selected) = selected {
            *pane = SettingsPane::Category { selected };
        }
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn toggle_settings_search(&mut self) -> Vec<ShellEffect> {
        let (disabled, open) = match self.menu_view() {
            Some(MenuView::Settings { category, search, .. }) => {
                (*category == SettingsCategory::ContextMenu, search.is_open())
            }
            _ => (false, false),
        };
        if disabled {
            Vec::new()
        } else if open {
            self.close_settings_search()
        } else {
            self.open_settings_search()
        }
    }

    /// One typed character opens the search, then appends to its query.
    pub(super) fn type_settings_search(&mut self, character: char) -> Vec<ShellEffect> {
        // The Right-click page keeps its own type-ahead filter even though
        // the Settings search field is hidden there.
        if matches!(self.menu_view(), Some(MenuView::Settings { category: SettingsCategory::ContextMenu, .. })) {
            let Some(page) = &mut self.context_page else {
                return Vec::new();
            };
            page.push_filter(character);
            let rows = page.rows(&self.context_menu);
            if !page.focus().is_some_and(|focus| rows.contains(&focus)) {
                page.set_focus(rows.into_iter().find(|row| row.actionable()));
            }
            return vec![ShellEffect::ContextPageChanged];
        }
        let query = match self.menu_view() {
            Some(MenuView::Settings { search: SettingsSearch::Open { query }, .. }) => {
                let mut query = query.clone();
                query.push(character);
                query
            }
            Some(MenuView::Settings { search: SettingsSearch::Collapsed, .. }) => character.to_string(),
            _ => return Vec::new(),
        };
        self.change_search(query)
    }

    pub(super) fn escape_menu(&mut self) -> Vec<ShellEffect> {
        if let Some(page) = &self.context_page
            && page.insert_slot().is_some()
        {
            return self.context_page_action(|page, _| page.close_insert());
        }
        if let Some(page) = &self.context_page
            && !page.filter().is_empty()
        {
            return self.context_page_action(|page, _| page.clear_filter());
        }
        if matches!(self.menu_view(), Some(MenuView::Settings { search, .. }) if search.is_open()) {
            self.close_settings_search()
        } else {
            self.close_menu()
        }
    }

    pub(super) fn focus_search(&mut self) -> Vec<ShellEffect> {
        self.focus_settings_pane(SettingsPaneFocus::Search)
    }

    pub(super) fn focus_category(&mut self) -> Vec<ShellEffect> {
        self.focus_settings_pane(SettingsPaneFocus::Category)
    }

    pub(super) fn focus_row(&mut self) -> Vec<ShellEffect> {
        self.focus_settings_pane(SettingsPaneFocus::Row)
    }

    pub(super) fn focus_settings_pane(&mut self, focus: SettingsPaneFocus) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { category, search, .. } = view else {
            return Vec::new();
        };
        let category = *category;
        // The Right-click category has no search pane, so a request for it
        // lands on the rows instead.
        let focus = if matches!(focus, SettingsPaneFocus::Search) && category == SettingsCategory::ContextMenu {
            SettingsPaneFocus::Row
        } else {
            focus
        };
        if category == SettingsCategory::ContextMenu {
            *search = SettingsSearch::Collapsed;
        }
        if matches!(focus, SettingsPaneFocus::Search) && !search.is_open() {
            *search = SettingsSearch::Open { query: String::new() };
        }
        let search = search.clone();
        let rows = settings.rows(search.query(), &context, settings_row_filter(view));
        let Some(first) = rows.first() else {
            if matches!(focus, SettingsPaneFocus::Search) {
                *view = MenuView::Settings { pane: SettingsPane::NoResults, search, category };
            }
            return vec![ShellEffect::MenuChanged];
        };
        let selected = selected_settings_row(view)
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .unwrap_or(first.id);
        let pane = match focus {
            SettingsPaneFocus::Search => SettingsPane::Search { selected },
            SettingsPaneFocus::Category => SettingsPane::Category { selected },
            SettingsPaneFocus::Row => SettingsPane::Row { selected },
        };
        *view = MenuView::Settings { pane, search, category };
        vec![ShellEffect::MenuChanged]
    }

    /// Move focus off the Right-click editor page onto its category column.
    /// The page stays visible as a preview until another category is picked.
    pub(super) fn close_context_page(&mut self) -> Vec<ShellEffect> {
        self.pending_insert_slot = None;
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { pane, category, .. } = view else {
            return Vec::new();
        };
        let category = *category;
        let rows = settings.rows("", &context, Some(category));
        let Some(selected) = rows.first().map(|row| row.id) else {
            return Vec::new();
        };
        *pane = SettingsPane::Category { selected };
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn select_category(&mut self, category: SettingsCategory) -> Vec<ShellEffect> {
        self.context_page =
            (category == SettingsCategory::ContextMenu).then(crate::shell::context_settings::ContextPage::new);
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        if !SettingsModel::categories().contains(&category) {
            return Vec::new();
        }
        let Some(mut search) = settings_search(view).cloned() else {
            return Vec::new();
        };
        // The Right-click category has no search, so entering it drops a query
        // left open on another category.
        if category == SettingsCategory::ContextMenu {
            search = SettingsSearch::Collapsed;
        }
        let filter = if search.query().trim().is_empty() { Some(category) } else { None };
        let rows = settings.rows(search.query(), &context, filter);
        let Some(first) = rows.first() else {
            return Vec::new();
        };
        let selected = selected_settings_row(view)
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .unwrap_or(first.id);
        *view = MenuView::Settings { pane: SettingsPane::Category { selected }, search, category };
        vec![ShellEffect::MenuChanged]
    }

    /// Move the category column selection and show that category's rows.
    pub(super) fn move_category(&mut self, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { search, category, .. } = view else {
            return Vec::new();
        };
        let categories = SettingsModel::categories();
        let current = categories.iter().position(|candidate| candidate == category).unwrap_or(0);
        let next = match direction {
            SettingDirection::Previous => current.checked_sub(1).unwrap_or(categories.len() - 1),
            SettingDirection::Next => (current + 1) % categories.len(),
        };
        let Some(wanted) = categories.get(next).copied() else {
            return Vec::new();
        };
        // The Right-click category has no search, so entering it drops a query
        // left open on another category.
        let search = if wanted == SettingsCategory::ContextMenu { SettingsSearch::Collapsed } else { search.clone() };
        let filter = if search.query().trim().is_empty() { Some(wanted) } else { None };
        let rows = settings.rows(search.query(), &context, filter);
        let selected = rows.first().map(|row| row.id);
        let Some(selected) = selected else {
            return Vec::new();
        };
        self.context_page =
            (wanted == SettingsCategory::ContextMenu).then(crate::shell::context_settings::ContextPage::new);
        *view = MenuView::Settings { pane: SettingsPane::Category { selected }, search, category: wanted };
        vec![ShellEffect::MenuChanged]
    }

    /// The open Settings view, model, and search when `row` is still visible.
    fn visible_settings_row(
        &mut self,
        context: &SettingsContext,
        row: SettingsRowId,
    ) -> Option<(&mut MenuView, &mut SettingsModel, SettingsSearch)> {
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return None;
        };
        let search = settings_search(view).cloned()?;
        if !settings
            .rows(search.query(), context, settings_row_filter(view))
            .iter()
            .any(|candidate| candidate.id == row)
        {
            return None;
        }
        Some((view, settings, search))
    }

    pub(super) fn select_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let Some((view, _, search)) = self.visible_settings_row(&context, row) else {
            return Vec::new();
        };
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane: SettingsPane::Row { selected: row }, search, category };
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn hover_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let filter = settings_row_filter(view);
        let MenuView::Settings { pane, search, .. } = view else {
            return Vec::new();
        };
        let query = search.query().to_owned();
        if !settings.rows(&query, &context, filter).iter().any(|candidate| candidate.id == row) {
            return Vec::new();
        }
        // Hovering a resting row also gives it the arrow keys, but a hover
        // never steals typing from an open search field.
        *pane = match pane {
            SettingsPane::Category { .. } | SettingsPane::Row { .. } => SettingsPane::Row { selected: row },
            SettingsPane::Search { .. } => SettingsPane::Search { selected: row },
            SettingsPane::NoResults => SettingsPane::NoResults,
        };
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn adjust_setting(&mut self, row: SettingsRowId, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let Some((view, settings, search)) = self.visible_settings_row(&context, row) else {
            return Vec::new();
        };
        let Some(adjustment) = settings.adjust(row, direction, &context) else {
            return Vec::new();
        };
        settings.replace_theme_settings(adjustment.settings.clone());
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane: SettingsPane::Row { selected: row }, search, category };
        let mut effects = self.apply_config_change(adjustment.change);
        effects.push(ShellEffect::MenuChanged);
        effects
    }

    /// Activate one Settings row. The reset row restores defaults; every
    /// other row advances its value once, like clicking the centered value.
    pub(super) fn activate_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        // A queued click can arrive after the menu closed; only a visible row
        // in an open menu may activate, mirroring adjust_setting.
        let visible = {
            let context = self.settings_context();
            match &self.mode {
                ShellMode::Menu { view, settings, .. } => settings_query(view).is_some_and(|query| {
                    settings
                        .rows(query, &context, settings_row_filter(view))
                        .iter()
                        .any(|candidate| candidate.id == row)
                }),
                ShellMode::Workspace { .. }
                | ShellMode::Terminal { .. }
                | ShellMode::Toolbar { .. }
                | ShellMode::ContextMenu { .. }
                | ShellMode::Dialog { .. }
                | ShellMode::InlineEdit { .. } => false,
            }
        };
        if !visible {
            return Vec::new();
        }
        if let SettingsRowId::Binding(action) = row {
            if let Some(capture) = self.capture_mut() {
                let _ = crate::keys::capture::transition(capture, crate::keys::capture::CaptureEvent::Begin(action));
            }
            return vec![ShellEffect::MenuChanged];
        }
        if row == SettingsRowId::ResetDefaults {
            self.ui_style = UiStyle::default();
            self.transparent_bg = TransparentBg::default();
            self.icons = IconSettings::default();
            self.browser_layout = crate::browser::geometry::BrowserLayout::default();
            self.sidebar = crate::config::SidebarSettings::default();
            self.double_click_ms = crate::config::DOUBLE_CLICK_MS_DEFAULT;
            self.loading_delay_ms = crate::config::LOADING_DELAY_MS_DEFAULT;
            self.wheel_step = crate::config::WHEEL_STEP_DEFAULT;
            self.preview_open = false;
            self.preview_width = crate::config::PREVIEW_WIDTH_DEFAULT;
            self.type_to_search = true;
            self.search_arrow_navigation = true;
            self.recursive_search = false;
            self.match_highlight = true;
            self.hidden_muted = true;
            self.folder_icons = true;
            self.status_bar = StatusBarSettings::default();
            self.overlay = OverlayState::default();
            self.windowed_rendering = crate::config::WINDOWED_RENDERING_DEFAULT;
            self.smooth_scrolling = crate::config::SMOOTH_SCROLLING_DEFAULT;
            self.smooth_scroll_ms = crate::config::SMOOTH_SCROLL_MS_DEFAULT;
            self.notifications = crate::config::NotificationSettings::default();
            self.thumbnails = crate::config::THUMBNAILS_DEFAULT;
            self.thumbnail_file_cap = crate::config::THUMBNAIL_FILE_CAP_DEFAULT_MIB;
            self.thumbnail_cache = crate::config::THUMBNAIL_CACHE_DEFAULT;
            self.key_config = crate::keys::config::KeyConfig::default();
            self.reset_context_settings();
            if let Some(capture) = self.capture_mut() {
                *capture = crate::keys::capture::CaptureState::Idle;
            }
            return vec![ShellEffect::Layout, ShellEffect::MenuChanged, ShellEffect::ResetSettings];
        }
        self.adjust_setting(row, SettingDirection::Next)
    }
}

pub(crate) fn selected_settings_row(view: &MenuView) -> Option<SettingsRowId> {
    let MenuView::Settings { pane, .. } = view else {
        return None;
    };
    match pane {
        SettingsPane::Search { selected }
        | SettingsPane::Category { selected, .. }
        | SettingsPane::Row { selected } => Some(*selected),
        SettingsPane::NoResults => None,
    }
}

/// The category filter for the current Settings view: none while searching.
pub(super) fn settings_row_filter(view: &MenuView) -> Option<SettingsCategory> {
    let MenuView::Settings { search, category, .. } = view else {
        return None;
    };
    if search.query().trim().is_empty() { Some(*category) } else { None }
}

pub(super) fn settings_category_of(view: &MenuView) -> SettingsCategory {
    match view {
        MenuView::Settings { category, .. } => *category,
        _ => SettingsCategory::Appearance,
    }
}

fn settings_query(view: &MenuView) -> Option<&str> {
    match view {
        MenuView::Settings { search, .. } => Some(search.query()),
        _ => None,
    }
}

pub(super) fn settings_search(view: &MenuView) -> Option<&SettingsSearch> {
    match view {
        MenuView::Settings { search, .. } => Some(search),
        _ => None,
    }
}

pub(super) fn set_selected_settings_row(view: &mut MenuView, selected: SettingsRowId) {
    let MenuView::Settings { pane, .. } = view else {
        return;
    };
    *pane = match pane {
        SettingsPane::Search { .. } => SettingsPane::Search { selected },
        SettingsPane::Category { .. } => SettingsPane::Category { selected },
        SettingsPane::Row { .. } => SettingsPane::Row { selected },
        SettingsPane::NoResults => SettingsPane::NoResults,
    };
}
