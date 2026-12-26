//! The floating menu and its Settings rows.
//!
//! The menu is a projection of the shell's menu state: every key is translated
//! to a shell event and the next sync rebuilds the panel. The row cursor is
//! read from the state, never stored here.

use super::ShellRuntime;
use crate::config::settings::SettingDirection;
use crate::icons::catalog::{CLOSE_ROLE, INFORMATION_ROLE, SEARCH_ROLE};
use crate::icons::runtime::IconSemanticRequest;
use crate::shell::menu_view::{MENU_ICON_SLOT, MenuPaint, SETTINGS_FOOTER_ICON_SLOT};
use crate::shell::state::{
    HeaderButtonState, MenuDirection, MenuView as MenuState, RootMenuItem, SettingsCursor, ShellEvent,
};
use crate::shell::surfaces;
use opentui::prelude::Cx;

impl ShellRuntime {
    #[allow(clippy::too_many_lines, reason = "one sync pass sets every menu field together")]
    pub(super) fn sync_menu(&mut self) {
        let state = self.state.menu_view().cloned();
        let settings = self.state.menu_settings().cloned();
        let context = self.state.settings_context();
        let save_error = self.state.save_error().map(str::to_owned);
        let binding_errors = self.state.binding_errors().to_vec();
        let close_button = self.state.close_button_state();
        let search_button = self.state.search_button_state();
        let hovered_category = self.state.hovered_category();
        let capture = self.state.capture().clone();
        let resolved = self.published_theme;
        let selection_base = surfaces::selection_base(&resolved, self.state.ui_style());
        let (selected_surface, selected_text) = surfaces::selected_colors(&resolved, selection_base);
        let match_fg = resolved.feedback_warning.readable_on(resolved.surface_raised);
        let selected_match_fg = resolved.feedback_warning.readable_on(selected_surface);
        let context_page = self.state.context_page().cloned();
        let context_document = self.state.context_settings().clone();
        let update = self.state.update_status().clone();
        let paint = MenuPaint {
            context: &context,
            selected_surface,
            selected_text,
            hover_surface: resolved.surface_selected,
            hover_text: resolved.text_selected,
            hovered_category,
            save_error: save_error.as_deref(),
            binding_errors: &binding_errors,
            close_button,
            search_button,
            match_fg,
            selected_match_fg,
            capture: &capture,
            resolved: &resolved,
            context_page: context_page.as_ref(),
            context_document: &context_document,
            settings_focused: matches!(state.as_ref(), Some(MenuState::Settings { .. })),
            phase: self.state.menu_phase().unwrap_or(crate::shell::state::OverlayPhase::Open),
            animation: self.state.animation_spec(crate::config::AnimationSurface::Menu),
            scrim_fades: self.state.scrim().style() == crate::config::scrim::ScrimStyle::Fill,
        };
        self.menu.sync(state.as_ref(), settings.as_ref(), &update, &paint);

        let selected = match state.as_ref() {
            Some(MenuState::Root { selected }) => *selected,
            _ => None,
        };
        let active_category = match state.as_ref() {
            Some(MenuState::Settings { category, .. }) => Some(*category),
            _ => None,
        };
        let searching = matches!(
            state.as_ref(),
            Some(MenuState::Settings { focus, .. }) if !focus.query().trim().is_empty()
        );
        self.present_header_buttons(context.icons(), close_button, search_button);
        for item in RootMenuItem::ALL {
            let is_selected = selected == Some(item);
            let tint = if is_selected { self.published_theme.text_selected } else { self.published_theme.text_base };
            let background =
                if is_selected { self.published_theme.surface_selected } else { self.published_theme.surface_raised };
            let Some(icon) = self.menu.root_icon(item) else {
                continue;
            };
            let _ = self.icon_runtime.present_semantic(
                icon,
                IconSemanticRequest::new(item.icon_role(), MENU_ICON_SLOT, context.icons(), tint, background, true),
            );
        }
        for category in self.menu.categories().collect::<Vec<_>>() {
            let is_active = !searching && active_category == Some(category);
            let is_hovered = hovered_category == Some(category);
            let tint = if is_active {
                paint.selected_text
            } else if is_hovered {
                paint.hover_text
            } else if searching {
                self.published_theme.text_muted
            } else {
                self.published_theme.text_base
            };
            let background = if is_active {
                paint.selected_surface
            } else if is_hovered {
                paint.hover_surface
            } else {
                self.published_theme.surface_raised
            };
            let Some(icon) = self.menu.category_icon(category) else {
                continue;
            };
            let _ = self.icon_runtime.present_semantic(
                icon,
                IconSemanticRequest::new(category.icon_role(), MENU_ICON_SLOT, context.icons(), tint, background, true),
            );
        }
        let _ = self.icon_runtime.present_semantic(
            self.menu.footer_icon(),
            IconSemanticRequest::new(
                INFORMATION_ROLE,
                SETTINGS_FOOTER_ICON_SLOT,
                context.icons(),
                self.published_theme.text_muted,
                self.published_theme.surface_raised,
                true,
            ),
        );
    }

    #[allow(
        clippy::match_same_arms,
        clippy::too_many_lines,
        reason = "one exhaustive key table keeps the menu and About actions together"
    )]
    pub(super) fn handle_menu_key(&mut self, cx: &mut Cx<'_>, key: super::MenuKey) {
        let Some(view) = self.state.menu_view() else {
            return;
        };
        if let MenuState::Settings { focus, category, .. } = view
            && *category == crate::config::schema::SettingsCategory::ContextMenu
            && focus.is_row()
        {
            self.handle_context_settings_key(cx, key);
            return;
        }
        if key == super::MenuKey::Escape {
            if matches!(view, MenuState::About { view: crate::shell::state::AboutView::Credits { .. } }) {
                self.apply_state_event(cx, ShellEvent::BackAbout);
            } else {
                self.apply_state_event(cx, ShellEvent::EscapeMenu);
            }
            return;
        }
        if matches!(view, MenuState::Help) {
            self.menu.scroll_help(key);
            return;
        }
        let event = match view {
            MenuState::Root { selected } => match key {
                super::MenuKey::Up => Some(ShellEvent::MoveRoot(MenuDirection::Previous)),
                super::MenuKey::Down => Some(ShellEvent::MoveRoot(MenuDirection::Next)),
                super::MenuKey::Enter => selected.map(ShellEvent::ActivateRoot),
                super::MenuKey::Left
                | super::MenuKey::Right
                | super::MenuKey::ShiftUp
                | super::MenuKey::ShiftDown
                | super::MenuKey::Home
                | super::MenuKey::End
                | super::MenuKey::PageUp
                | super::MenuKey::PageDown
                | super::MenuKey::Insert
                | super::MenuKey::Delete
                | super::MenuKey::Backspace
                | super::MenuKey::Tab
                | super::MenuKey::BackTab
                | super::MenuKey::Escape
                | super::MenuKey::Char(_) => None,
            },
            MenuState::Settings { focus, category, .. } => {
                let cursor = focus.cursor();
                match (cursor, key) {
                    (_, super::MenuKey::Char(character)) => Some(ShellEvent::TypeSettingsSearch(character)),
                    (_, super::MenuKey::Backspace)
                        if *category == crate::config::schema::SettingsCategory::ContextMenu =>
                    {
                        Some(ShellEvent::BackspaceContextFilter)
                    }
                    (_, super::MenuKey::Backspace | super::MenuKey::Insert | super::MenuKey::Delete) => None,
                    (_, super::MenuKey::PageUp | super::MenuKey::PageDown | super::MenuKey::Escape) => None,
                    (SettingsCursor::Category { .. }, super::MenuKey::Up) => {
                        Some(ShellEvent::MoveCategory(SettingDirection::Previous))
                    }
                    (SettingsCursor::Category { .. }, super::MenuKey::Down) => {
                        Some(ShellEvent::MoveCategory(SettingDirection::Next))
                    }
                    (SettingsCursor::Category { .. }, super::MenuKey::Enter | super::MenuKey::Right) => {
                        Some(ShellEvent::FocusRow)
                    }
                    // Tab cycling must stay reachable from every place, including
                    // Category, so it is matched before the Category catch-all.
                    // With the search field open the cycle is
                    // Search -> Category -> Row -> Search, and BackTab reverses
                    // it. A collapsed field has no search place to reach, so Tab
                    // only swaps Category and Row. The Right-click page has no
                    // visible search place, so it uses that collapsed cycle too.
                    (_, super::MenuKey::Tab | super::MenuKey::BackTab) => {
                        let direction =
                            if key == super::MenuKey::BackTab { TabDirection::Reverse } else { TabDirection::Forward };
                        Some(match settings_tab_target(cursor, focus.is_open(), direction) {
                            SettingsTabTarget::Search => ShellEvent::FocusSearch,
                            SettingsTabTarget::Category => ShellEvent::FocusCategory,
                            SettingsTabTarget::Row => ShellEvent::FocusRow,
                        })
                    }
                    (SettingsCursor::Category { .. }, _) => None,
                    (_, super::MenuKey::ShiftUp | super::MenuKey::Home | super::MenuKey::Up) => {
                        Some(ShellEvent::MoveSettingsRow(SettingDirection::Previous))
                    }
                    (_, super::MenuKey::ShiftDown | super::MenuKey::End | super::MenuKey::Down) => {
                        Some(ShellEvent::MoveSettingsRow(SettingDirection::Next))
                    }
                    (_, super::MenuKey::Left) => super::selected_settings_row(view)
                        .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Previous }),
                    (_, super::MenuKey::Right) => super::selected_settings_row(view)
                        .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Next }),
                    (_, super::MenuKey::Enter) => match cursor {
                        SettingsCursor::Search { .. } => Some(ShellEvent::FocusCategory),
                        SettingsCursor::Row { .. } => super::selected_settings_row(view).map(ShellEvent::ActivateRow),
                        SettingsCursor::NoResults => Some(ShellEvent::FocusSearch),
                        SettingsCursor::Category { .. } => None,
                    },
                }
            }
            MenuState::Help => None,
            MenuState::About { .. } => match key {
                super::MenuKey::Up => Some(ShellEvent::MoveAbout(crate::shell::state::AboutMove::Previous)),
                super::MenuKey::Down => Some(ShellEvent::MoveAbout(crate::shell::state::AboutMove::Next)),
                super::MenuKey::Home => Some(ShellEvent::MoveAbout(crate::shell::state::AboutMove::First)),
                super::MenuKey::End => Some(ShellEvent::MoveAbout(crate::shell::state::AboutMove::Last)),
                super::MenuKey::Enter => Some(ShellEvent::ActivateAbout),
                super::MenuKey::Left
                | super::MenuKey::Right
                | super::MenuKey::ShiftUp
                | super::MenuKey::ShiftDown
                | super::MenuKey::PageUp
                | super::MenuKey::PageDown
                | super::MenuKey::Insert
                | super::MenuKey::Delete
                | super::MenuKey::Backspace
                | super::MenuKey::Tab
                | super::MenuKey::BackTab
                | super::MenuKey::Escape
                | super::MenuKey::Char(_) => None,
            },
        };
        if let Some(event) = event {
            self.apply_state_event(cx, event);
        }
    }

    #[allow(
        clippy::too_many_lines,
        clippy::match_same_arms,
        reason = "one exhaustive key table keeps every page action together"
    )]
    fn handle_context_settings_key(&mut self, cx: &mut Cx<'_>, key: super::MenuKey) {
        let Some(page) = self.state.context_page().cloned() else {
            return;
        };
        let document = self.state.context_settings().clone();
        if let Some(slot) = page.insert_slot() {
            match key {
                super::MenuKey::Up => {
                    self.apply_state_event(cx, ShellEvent::FocusInsert(false));
                    return;
                }
                super::MenuKey::Down => {
                    self.apply_state_event(cx, ShellEvent::FocusInsert(true));
                    return;
                }
                super::MenuKey::Enter | super::MenuKey::Char(' ') => {
                    if let Some(crate::shell::context_settings::ContextRow::Insert(choice)) = page.focus() {
                        self.apply_state_event(cx, ShellEvent::InsertContext { slot, choice });
                    }
                    return;
                }
                _ => {}
            }
        }
        let mut events = Vec::new();
        match key {
            super::MenuKey::ShiftUp => events.push(ShellEvent::MoveContextRow(true)),
            super::MenuKey::ShiftDown => events.push(ShellEvent::MoveContextRow(false)),
            super::MenuKey::Up => events.push(ShellEvent::FocusContextMove(false)),
            super::MenuKey::Down => events.push(ShellEvent::FocusContextMove(true)),
            super::MenuKey::Home => events.push(ShellEvent::FocusContextEnd(false)),
            super::MenuKey::End => events.push(ShellEvent::FocusContextEnd(true)),
            super::MenuKey::PageUp | super::MenuKey::PageDown => {}
            super::MenuKey::Escape => events.push(ShellEvent::EscapeMenu),
            super::MenuKey::Delete => {
                if let Some(index) = page.focused_entry() {
                    events.push(ShellEvent::ToggleContextRow(index));
                }
            }
            super::MenuKey::Insert => {
                // A slot is an entry index, never a painted row index, so the
                // Add panel projects it among the entries.
                let slot = page.focused_entry().unwrap_or_else(|| page.entry_count(&document));
                events.push(ShellEvent::OpenContextInsert(slot));
            }
            // The page carries no search, so Tab cycles between the category
            // column and its rows instead of reaching a search pane.
            super::MenuKey::Tab => events.push(ShellEvent::FocusCategory),
            super::MenuKey::BackTab => events.push(ShellEvent::FocusCategory),
            super::MenuKey::Char(character) => {
                if matches!(page.focus(), Some(crate::shell::context_settings::ContextRow::SubmenuLabel)) {
                    events.push(ShellEvent::AppendContextLabel(character));
                } else if character == ' ' {
                    if let Some(index) = page.focused_entry() {
                        events.push(ShellEvent::ToggleContextRow(index));
                    } else if let Some(choice) = page.focused_available() {
                        events.push(ShellEvent::InsertContext { slot: usize::MAX, choice });
                    } else if let Some(crate::shell::context_settings::ContextRow::Extra(index)) = page.focus() {
                        events.push(ShellEvent::ToggleContextExtra(index));
                    }
                } else {
                    events.push(ShellEvent::TypeSettingsSearch(character));
                }
            }
            super::MenuKey::Backspace => {
                if matches!(page.focus(), Some(crate::shell::context_settings::ContextRow::SubmenuLabel)) {
                    events.push(ShellEvent::BackspaceContextLabel);
                } else if !page.filter().is_empty() {
                    events.push(ShellEvent::BackspaceContextFilter);
                    if let Some(next) = page.focus_after_filter_pop(&document) {
                        events.push(ShellEvent::FocusContextRow(Some(next)));
                    }
                }
            }
            super::MenuKey::Enter => match page.focus() {
                Some(crate::shell::context_settings::ContextRow::SubmenuLabel) => {
                    events.push(ShellEvent::FocusContextMove(true));
                }
                Some(crate::shell::context_settings::ContextRow::Entry { .. }) => {
                    if let Some(index) = page.focused_entry() {
                        events.push(ShellEvent::ToggleContextRow(index));
                    }
                }
                Some(crate::shell::context_settings::ContextRow::Available(choice)) => {
                    events.push(ShellEvent::InsertContext { slot: usize::MAX, choice });
                }
                Some(crate::shell::context_settings::ContextRow::Back) => {
                    events.push(ShellEvent::LeaveContextSubmenu);
                }
                Some(crate::shell::context_settings::ContextRow::Reset) => {
                    events.push(ShellEvent::ResetContextSurface);
                }
                Some(crate::shell::context_settings::ContextRow::ResetAll) => {
                    events.push(ShellEvent::ResetContextAll);
                }
                Some(crate::shell::context_settings::ContextRow::Extra(index)) => {
                    events.push(ShellEvent::ToggleContextExtra(index));
                }
                _ => {}
            },
            super::MenuKey::Left => {
                if let Some(crate::shell::context_settings::ContextRow::Extra(index)) = page.focus() {
                    events.push(ShellEvent::AdjustContextExtra { index, up: false });
                } else if page.submenu().is_some() {
                    events.push(ShellEvent::LeaveContextSubmenu);
                }
            }
            super::MenuKey::Right => {
                if let Some(crate::shell::context_settings::ContextRow::Extra(index)) = page.focus() {
                    events.push(ShellEvent::AdjustContextExtra { index, up: true });
                } else if let Some(crate::shell::context_settings::ContextRow::Available(
                    crate::shell::context_settings::InsertChoice::Custom(id),
                )) = page.focus()
                {
                    events.push(ShellEvent::OpenCommandEditor(Some(id)));
                } else if let Some(crate::shell::context_settings::ContextRow::Entry { entry, .. }) = page.focus()
                    && let crate::config::MenuEntry::Submenu(id) = entry
                {
                    events.push(ShellEvent::EnterContextSubmenu(id));
                }
            }
        }
        for event in events {
            self.apply_state_event(cx, event);
        }
    }

    /// Present the close button and the Settings search button together.
    fn present_header_buttons(
        &mut self,
        icons: crate::icons::IconSettings,
        close: HeaderButtonState,
        search: HeaderButtonState,
    ) {
        let (close_tint, close_background) = self.header_button_colors(close);
        let _ = self.icon_runtime.present_semantic(
            self.menu.close_icon(),
            IconSemanticRequest::new(CLOSE_ROLE, MENU_ICON_SLOT, icons, close_tint, close_background, true),
        );
        let (search_tint, search_background) = self.header_button_colors(search);
        let _ = self.icon_runtime.present_semantic(
            self.menu.search_icon(),
            IconSemanticRequest::new(SEARCH_ROLE, MENU_ICON_SLOT, icons, search_tint, search_background, true),
        );
    }

    fn header_button_colors(&self, state: HeaderButtonState) -> (crate::theme::Color, crate::theme::Color) {
        match state {
            HeaderButtonState::Resting => (self.published_theme.text_muted, self.published_theme.surface_raised),
            HeaderButtonState::Hovered => (self.published_theme.text_base, self.published_theme.surface_high),
        }
    }
}

/// The pane a Settings `Tab` or `BackTab` moves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTabTarget {
    Search,
    Category,
    Row,
}

/// Which direction a Settings pane cycle runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabDirection {
    Forward,
    Reverse,
}

/// Resolve one Settings `Tab` or `BackTab`.
///
/// With the search field open the cycle is `Search` -> `Category` -> `Row` ->
/// `Search`, and a reverse step walks it backwards. A collapsed field has no
/// search pane, so the cycle is `Category` -> `Row` -> `Category`. The
/// Right-click page has no search pane either, and it always swaps its
/// category column and rows.
fn settings_tab_target(cursor: SettingsCursor, search_open: bool, direction: TabDirection) -> SettingsTabTarget {
    use SettingsCursor::{Category, NoResults, Row, Search};
    use SettingsTabTarget as Target;
    use TabDirection::{Forward, Reverse};

    match (cursor, search_open, direction) {
        (Search { .. }, _, Forward)
        | (Row { .. } | NoResults, false, Forward)
        | (Row { .. } | NoResults, _, Reverse) => Target::Category,
        (Category { .. }, _, Forward) | (Search { .. }, _, Reverse) | (Category { .. }, false, Reverse) => Target::Row,
        (Row { .. } | NoResults, true, Forward) | (Category { .. }, true, Reverse) => Target::Search,
    }
}

#[cfg(test)]
mod tests {
    use super::{SettingsCursor, SettingsTabTarget, TabDirection, settings_tab_target};

    fn cursors() -> [SettingsCursor; 3] {
        let selected = crate::config::settings::SettingsRowId::ThemeMode;
        [SettingsCursor::Search { selected }, SettingsCursor::Category { selected }, SettingsCursor::Row { selected }]
    }

    fn target(cursor: SettingsCursor, search_open: bool, direction: TabDirection) -> SettingsTabTarget {
        settings_tab_target(cursor, search_open, direction)
    }

    #[test]
    fn an_open_search_cycles_search_category_row_and_backtab_reverses_it() {
        use SettingsTabTarget::{Category, Row, Search};
        use TabDirection::{Forward, Reverse};
        let [search, category, row] = cursors();
        assert_eq!(target(search, true, Forward), Category);
        assert_eq!(target(category, true, Forward), Row);
        assert_eq!(target(row, true, Forward), Search);
        assert_eq!(target(search, true, Reverse), Row);
        assert_eq!(target(row, true, Reverse), Category);
        assert_eq!(target(category, true, Reverse), Search);
    }

    #[test]
    fn a_collapsed_search_only_swaps_category_and_row() {
        use SettingsTabTarget::{Category, Row};
        use TabDirection::{Forward, Reverse};
        let [search, category, row] = cursors();
        assert_eq!(target(category, false, Forward), Row);
        assert_eq!(target(row, false, Forward), Category);
        assert_eq!(target(row, false, Reverse), Category);
        assert_eq!(target(category, false, Reverse), Row);
        // The search cursor cannot be focused while collapsed; asking anyway
        // still leaves it instead of opening the field.
        assert_eq!(target(search, false, Forward), Category);
        assert_eq!(target(search, false, Reverse), Row);
    }
}
