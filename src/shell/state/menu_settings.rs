//! Settings pane, category, and row navigation inside the floating menu.
//!
//! States: a Settings panel whose [`SettingsFocus`] is either a collapsed
//! field over one column or an open field carrying a query and a cursor.
//! Invariants: every cursor names an existing visible row, a focused search
//! field only exists while the field is open, and collapsing the field clears
//! the query and returns to the category column.

use super::{
    MenuView, OverlayPhase, SettingsColumn, SettingsCursor, SettingsFocus, ShellEffect, ShellMode, ShellState,
};
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsContext, SettingsModel, SettingsRowId};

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
        let MenuView::Settings { focus, category } = view else {
            return Vec::new();
        };
        let query = focus.query().to_owned();
        let filter = if query.trim().is_empty() { Some(*category) } else { None };
        let rows = settings.rows(&query, &context, filter);
        if rows.is_empty() {
            return Vec::new();
        }
        let current = focus.selected().and_then(|selected| rows.iter().position(|row| row.id == selected));
        let next = match current {
            Some(current) => match direction {
                SettingDirection::Previous => current.checked_sub(1).unwrap_or(rows.len() - 1),
                SettingDirection::Next => (current + 1) % rows.len(),
            },
            // A stale selection has no position to step from: the first Next
            // starts at the top and the first Previous at the bottom.
            None => match direction {
                SettingDirection::Previous => rows.len() - 1,
                SettingDirection::Next => 0,
            },
        };
        let Some(row) = rows.get(next) else {
            return Vec::new();
        };
        focus.focus_column(SettingsColumn::row(row.id));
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
        let MenuView::Settings { focus, category } = view else {
            return Vec::new();
        };
        let filter = if query.trim().is_empty() { Some(*category) } else { None };
        let rows = settings.rows(&query, &context, filter);
        let selected = focus
            .selected()
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        *focus = match selected {
            Some(selected) => SettingsFocus::Open { query, cursor: SettingsCursor::Search { selected } },
            None => SettingsFocus::Open { query, cursor: SettingsCursor::NoResults },
        };
        vec![ShellEffect::MenuChanged]
    }

    /// Expand the Settings search field, keeping the current selection.
    pub(super) fn open_settings_search(&mut self) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { focus, category } = view else {
            return Vec::new();
        };
        // The Right-click category owns its own filter keys, so it has no
        // Settings search. Selecting it collapses any open field.
        if *category == SettingsCategory::ContextMenu {
            if !focus.is_open() {
                return Vec::new();
            }
            let selected =
                focus.selected().or_else(|| settings.rows("", &context, Some(*category)).first().map(|row| row.id));
            let Some(selected) = selected else {
                return Vec::new();
            };
            focus.collapse(SettingsColumn::category(selected));
            return vec![ShellEffect::MenuChanged];
        }
        if focus.is_open() {
            return Vec::new();
        }
        let current = focus.selected();
        let rows = settings.rows("", &context, Some(*category));
        let selected = current
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        *focus = SettingsFocus::Open {
            query: String::new(),
            cursor: selected.map_or(SettingsCursor::NoResults, |selected| SettingsCursor::Search { selected }),
        };
        vec![ShellEffect::MenuChanged]
    }

    /// Collapse the Settings search field and drop its query.
    pub(super) fn close_settings_search(&mut self) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { focus, category } = view else {
            return Vec::new();
        };
        if !focus.is_open() {
            return Vec::new();
        }
        let rows = settings.rows("", &context, Some(*category));
        let Some(first) = rows.first() else {
            return Vec::new();
        };
        let selected =
            focus.selected().filter(|selected| rows.iter().any(|row| row.id == *selected)).unwrap_or(first.id);
        focus.collapse(SettingsColumn::category(selected));
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn toggle_settings_search(&mut self) -> Vec<ShellEffect> {
        let (disabled, open) = match self.menu_view() {
            Some(MenuView::Settings { category, focus, .. }) => {
                (*category == SettingsCategory::ContextMenu, focus.is_open())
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
            Some(MenuView::Settings { focus: SettingsFocus::Open { query, .. }, .. }) => {
                let mut query = query.clone();
                query.push(character);
                query
            }
            Some(MenuView::Settings { focus: SettingsFocus::Collapsed(_), .. }) => character.to_string(),
            _ => return Vec::new(),
        };
        self.change_search(query)
    }

    pub(super) fn escape_menu(&mut self) -> Vec<ShellEffect> {
        if self.menu_phase().is_some_and(OverlayPhase::is_closing) {
            return self.close_menu();
        }
        if self.context_page_live()
            && let Some(page) = &self.context_page
            && page.insert_slot().is_some()
        {
            return self.context_page_action(|page, _| page.close_insert());
        }
        if self.context_page_live()
            && let Some(page) = &self.context_page
            && !page.filter().is_empty()
        {
            return self.context_page_action(|page, _| page.clear_filter());
        }
        if matches!(self.menu_view(), Some(MenuView::About { view: super::AboutView::Credits { .. } })) {
            self.back_about()
        } else if matches!(self.menu_view(), Some(MenuView::Settings { focus, .. }) if focus.is_open()) {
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
        let MenuView::Settings { focus: current, category } = view else {
            return Vec::new();
        };
        let category = *category;
        // The Right-click category has no search pane, so a request for it
        // lands on the rows instead.
        let target = if matches!(focus, SettingsPaneFocus::Search) && category == SettingsCategory::ContextMenu {
            SettingsPaneFocus::Row
        } else {
            focus
        };
        let query = if matches!(target, SettingsPaneFocus::Search) && !current.is_open() {
            String::new()
        } else {
            current.query().to_owned()
        };
        let filter = if query.trim().is_empty() { Some(category) } else { None };
        let rows = settings.rows(&query, &context, filter);
        let Some(first) = rows.first() else {
            if matches!(target, SettingsPaneFocus::Search) {
                *current = SettingsFocus::Open { query, cursor: SettingsCursor::NoResults };
            }
            return vec![ShellEffect::MenuChanged];
        };
        let selected =
            current.selected().filter(|selected| rows.iter().any(|row| row.id == *selected)).unwrap_or(first.id);
        match target {
            SettingsPaneFocus::Search => {
                *current = SettingsFocus::Open { query, cursor: SettingsCursor::Search { selected } };
            }
            SettingsPaneFocus::Category if category == SettingsCategory::ContextMenu => {
                current.collapse(SettingsColumn::category(selected));
            }
            SettingsPaneFocus::Category => current.focus_column(SettingsColumn::category(selected)),
            SettingsPaneFocus::Row if category == SettingsCategory::ContextMenu => {
                current.collapse(SettingsColumn::row(selected));
            }
            SettingsPaneFocus::Row => current.focus_column(SettingsColumn::row(selected)),
        }
        vec![ShellEffect::MenuChanged]
    }

    /// Move focus off the Right-click editor page onto its category column.
    /// The page stays visible as a preview until another category is picked.
    pub(super) fn close_context_page(&mut self) -> Vec<ShellEffect> {
        self.clear_pending_insert();
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { focus, category } = view else {
            return Vec::new();
        };
        let rows = settings.rows("", &context, Some(*category));
        let Some(first) = rows.first() else {
            return Vec::new();
        };
        focus.focus_column(SettingsColumn::category(first.id));
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn select_category(&mut self, category: SettingsCategory) -> Vec<ShellEffect> {
        let settings_open = matches!(&self.mode, ShellMode::Menu { view: MenuView::Settings { .. }, .. });
        if !settings_open || !SettingsModel::categories().contains(&category) {
            return Vec::new();
        }
        self.context_page =
            (category == SettingsCategory::ContextMenu).then(crate::shell::context_settings::ContextPage::new);
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { focus, category: current } = view else {
            return Vec::new();
        };
        let query = if category == SettingsCategory::ContextMenu { "" } else { focus.query() }.to_owned();
        let filter = if query.trim().is_empty() { Some(category) } else { None };
        let rows = settings.rows(&query, &context, filter);
        let Some(first) = rows.first() else {
            return Vec::new();
        };
        let selected =
            focus.selected().filter(|selected| rows.iter().any(|row| row.id == *selected)).unwrap_or(first.id);
        *current = category;
        if category == SettingsCategory::ContextMenu {
            focus.collapse(SettingsColumn::category(selected));
        } else {
            focus.focus_column(SettingsColumn::category(selected));
        }
        vec![ShellEffect::MenuChanged]
    }

    /// Move the category column selection and show that category's rows.
    pub(super) fn move_category(&mut self, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { focus, category } = view else {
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
        let query = if wanted == SettingsCategory::ContextMenu { "" } else { focus.query() }.to_owned();
        let filter = if query.trim().is_empty() { Some(wanted) } else { None };
        let rows = settings.rows(&query, &context, filter);
        let Some(first) = rows.first() else {
            return Vec::new();
        };
        self.context_page =
            (wanted == SettingsCategory::ContextMenu).then(crate::shell::context_settings::ContextPage::new);
        *category = wanted;
        if wanted == SettingsCategory::ContextMenu {
            focus.collapse(SettingsColumn::category(first.id));
        } else {
            focus.focus_column(SettingsColumn::category(first.id));
        }
        vec![ShellEffect::MenuChanged]
    }

    /// The open Settings view, model, and search query when `row` is still visible.
    fn visible_settings_row(
        &mut self,
        context: &SettingsContext,
        row: SettingsRowId,
    ) -> Option<(&mut MenuView, &mut SettingsModel, String)> {
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return None;
        };
        let MenuView::Settings { focus, category } = view else {
            return None;
        };
        let query = focus.query().to_owned();
        let filter = if query.trim().is_empty() { Some(*category) } else { None };
        if !settings.rows(&query, context, filter).iter().any(|candidate| candidate.id == row) {
            return None;
        }
        Some((view, settings, query))
    }

    pub(super) fn select_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let Some((view, _, _)) = self.visible_settings_row(&context, row) else {
            return Vec::new();
        };
        let MenuView::Settings { focus, .. } = view else {
            return Vec::new();
        };
        focus.focus_column(SettingsColumn::row(row));
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn hover_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { focus, category } = view else {
            return Vec::new();
        };
        let query = focus.query().to_owned();
        let filter = if query.trim().is_empty() { Some(*category) } else { None };
        if !settings.rows(&query, &context, filter).iter().any(|candidate| candidate.id == row) {
            return Vec::new();
        }
        // Hovering a resting row also gives it the arrow keys, but a hover
        // never steals typing from an open search field.
        match focus {
            SettingsFocus::Collapsed(column) => *column = SettingsColumn::row(row),
            SettingsFocus::Open { cursor, .. } => match cursor {
                SettingsCursor::Search { .. } => *cursor = SettingsCursor::Search { selected: row },
                SettingsCursor::Category { .. } | SettingsCursor::Row { .. } => {
                    *cursor = SettingsCursor::Row { selected: row };
                }
                SettingsCursor::NoResults => {}
            },
        }
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn adjust_setting(&mut self, row: SettingsRowId, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let Some((view, settings, _)) = self.visible_settings_row(&context, row) else {
            return Vec::new();
        };
        let Some(adjustment) = settings.adjust(row, direction, &context) else {
            return Vec::new();
        };
        settings.replace_theme_settings(adjustment.settings.clone());
        let MenuView::Settings { focus, .. } = view else {
            return Vec::new();
        };
        focus.focus_column(SettingsColumn::row(row));
        // `apply_config_change` already reports `MenuChanged` for an open menu.
        let effects = self.apply_config_change(adjustment.change);
        self.revalidate_settings_focus();
        effects
    }

    /// Keep the Settings focus on a row that is still visible after a change.
    ///
    /// A change may close a gate and hide the focused row. The first visible
    /// row takes over; an open field with no rows left reports no results.
    fn revalidate_settings_focus(&mut self) {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return;
        };
        let MenuView::Settings { focus, category } = view else {
            return;
        };
        let query = focus.query().to_owned();
        let filter = if query.trim().is_empty() { Some(*category) } else { None };
        let rows = settings.rows(&query, &context, filter);
        let selected = focus
            .selected()
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        match selected {
            Some(row) => focus.focus_column(SettingsColumn::row(row)),
            None => {
                if let SettingsFocus::Open { cursor, .. } = focus {
                    *cursor = SettingsCursor::NoResults;
                }
            }
        }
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
        if row == SettingsRowId::ClearCache {
            return vec![ShellEffect::ClearCache];
        }
        if row == SettingsRowId::ResetDefaults {
            let changes = self.reset_to_defaults();
            let mut effects = vec![ShellEffect::Layout, ShellEffect::MenuChanged];
            // Closing Defaults can hide the preview focus a live disable
            // would strand, so repair the suspended restore target too.
            effects.extend(self.repair_hidden_preview_focus());
            effects.push(ShellEffect::ResetSettings(changes));
            return effects;
        }
        self.adjust_setting(row, SettingDirection::Next)
    }
}

pub(crate) fn selected_settings_row(view: &MenuView) -> Option<SettingsRowId> {
    match view {
        MenuView::Settings { focus, .. } => focus.selected(),
        _ => None,
    }
}

/// The category filter for the current Settings view: none while searching.
pub(super) fn settings_row_filter(view: &MenuView) -> Option<SettingsCategory> {
    let MenuView::Settings { focus, category } = view else {
        return None;
    };
    if focus.query().trim().is_empty() { Some(*category) } else { None }
}

pub(super) fn settings_query(view: &MenuView) -> Option<&str> {
    match view {
        MenuView::Settings { focus, .. } => Some(focus.query()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::IconSettings;
    use crate::shell::layout::ShellViewport;
    use crate::shell::state::{MenuOpenSource, RootMenuItem, ShellEvent};
    use crate::theme::ThemeSettings;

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
            crate::config::StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
            crate::config::AnimationSettings::default(),
            crate::config::FunSettings::default(),
        )
    }

    fn open_settings(state: &mut ShellState) {
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
    }

    fn selected(state: &ShellState) -> Option<SettingsRowId> {
        match state.menu_view() {
            Some(MenuView::Settings { focus, .. }) => focus.selected(),
            _ => None,
        }
    }

    fn first_row(state: &ShellState, category: SettingsCategory) -> SettingsRowId {
        let context = state.settings_context();
        state
            .menu_settings()
            .and_then(|settings| settings.rows("", &context, Some(category)).first().map(|row| row.id))
            .expect("the category has a row")
    }

    fn set_focus(state: &mut ShellState, focus: SettingsFocus) {
        let ShellMode::Menu { view: MenuView::Settings { focus: current, .. }, .. } = &mut state.mode else {
            panic!("the Settings menu is open");
        };
        *current = focus;
    }

    #[test]
    fn an_invalid_mode_leaves_the_context_page_alone() {
        let mut state = state();
        let effects = state.select_category(SettingsCategory::ContextMenu);
        assert_eq!(effects, []);
        assert!(state.context_page().is_none(), "a category is never assigned without a live Settings view");
    }

    #[test]
    fn escape_does_not_clear_a_context_page_that_is_not_live() {
        let mut state = state();
        open_settings(&mut state);
        state.open_settings_search();
        state.context_page = Some(crate::shell::context_settings::ContextPage::new());
        if let Some(page) = state.context_page.as_mut() {
            page.set_filter("keep".to_owned());
        }

        let effects = state.escape_menu();

        assert_eq!(
            state.context_page().map(crate::shell::context_settings::ContextPage::filter),
            Some("keep"),
            "the dead page keeps its filter"
        );
        assert!(!effects.contains(&ShellEffect::ContextPageChanged));
    }

    #[test]
    fn a_stale_selection_starts_next_at_the_first_row() {
        let mut state = state();
        open_settings(&mut state);
        state.select_category(SettingsCategory::Appearance);
        let stale_row = first_row(&state, SettingsCategory::Appearance);
        state.select_category(SettingsCategory::FileView);
        let expected = first_row(&state, SettingsCategory::FileView);
        assert_ne!(stale_row, expected, "the stale row belongs to another category");
        set_focus(&mut state, SettingsFocus::Collapsed(SettingsColumn::row(stale_row)));

        state.move_settings_row(SettingDirection::Next);

        assert_eq!(selected(&state), Some(expected), "the first Next lands on row zero, not row one");
    }

    #[test]
    fn a_focus_left_on_a_hidden_row_moves_to_the_first_visible_row() {
        let mut state = state();
        open_settings(&mut state);
        state.select_category(SettingsCategory::FileView);
        let expected = first_row(&state, SettingsCategory::FileView);
        let hidden = first_row(&state, SettingsCategory::Appearance);
        set_focus(
            &mut state,
            SettingsFocus::Open { query: String::new(), cursor: SettingsCursor::Row { selected: hidden } },
        );

        state.revalidate_settings_focus();

        assert_eq!(selected(&state), Some(expected));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { focus: SettingsFocus::Open { cursor: SettingsCursor::Row { .. }, .. }, .. })
        ));
    }
}
