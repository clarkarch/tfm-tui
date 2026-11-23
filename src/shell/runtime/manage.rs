//! The floating menu and its Settings rows.
//!
//! The menu is a projection of the shell's menu state: every key is translated
//! to a shell event and the next sync rebuilds the panel. The row cursor is
//! read from the state, never stored here.

use super::ShellRuntime;
use crate::config::settings::SettingDirection;
use crate::icons::catalog::{CLOSE_ROLE, INFORMATION_ROLE};
use crate::icons::runtime::IconSemanticRequest;
use crate::shell::menu_view::{MENU_ICON_SLOT, MenuPaint, SETTINGS_FOOTER_ICON_SLOT};
use crate::shell::state::{
    CloseButtonState, MenuDirection, MenuView as MenuState, RootMenuItem, SettingsPane, ShellEvent,
};
use crate::shell::surfaces;
use opentui::prelude::Cx;

impl ShellRuntime {
    pub(super) fn sync_menu(&mut self) {
        let state = self.state.menu_view().cloned();
        let settings = self.state.menu_settings().cloned();
        let context = self.state.settings_context();
        let save_error = self.state.save_error().map(str::to_owned);
        let close_button = self.state.close_button_state();
        let resolved = self.published_theme;
        let selection_base = surfaces::selection_base(&resolved, self.state.ui_style());
        let (selected_surface, selected_text) = surfaces::selected_colors(&resolved, selection_base);
        let paint = MenuPaint {
            context: &context,
            selected_surface,
            selected_text,
            save_error: save_error.as_deref(),
            close_button,
            capture: self.state.capture(),
        };
        self.menu.sync(state.as_ref(), settings.as_ref(), &paint);

        let selected = match state.as_ref() {
            Some(MenuState::Root { selected }) => *selected,
            _ => None,
        };
        let active_category = match state.as_ref() {
            Some(MenuState::Settings { category, .. }) => Some(*category),
            _ => None,
        };
        let close_tint = match close_button {
            CloseButtonState::Resting => self.published_theme.text_muted,
            CloseButtonState::Hovered => self.published_theme.text_base,
        };
        let close_background = match close_button {
            CloseButtonState::Resting => self.published_theme.surface_raised,
            CloseButtonState::Hovered => self.published_theme.surface_high,
        };
        let _ = self.icon_runtime.present_semantic(
            self.menu.close_icon(),
            IconSemanticRequest::new(CLOSE_ROLE, MENU_ICON_SLOT, context.icons(), close_tint, close_background, true),
        );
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
            let is_active = active_category == Some(category);
            let tint = if is_active { paint.selected_text } else { self.published_theme.text_base };
            let background = if is_active { paint.selected_surface } else { self.published_theme.surface_raised };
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

    pub(super) fn handle_menu_key(&mut self, cx: &mut Cx<'_>, key: super::MenuKey) {
        let Some(view) = self.state.menu_view() else {
            return;
        };
        let event = match view {
            MenuState::Root { selected } => match key {
                super::MenuKey::Up => Some(ShellEvent::MoveRoot(MenuDirection::Previous)),
                super::MenuKey::Down => Some(ShellEvent::MoveRoot(MenuDirection::Next)),
                super::MenuKey::Enter => selected.map(ShellEvent::ActivateRoot),
                super::MenuKey::Left | super::MenuKey::Right | super::MenuKey::Tab | super::MenuKey::BackTab => None,
            },
            MenuState::Settings { pane, .. } => match (pane, key) {
                (SettingsPane::Category { .. }, super::MenuKey::Up) => {
                    Some(ShellEvent::MoveCategory(SettingDirection::Previous))
                }
                (SettingsPane::Category { .. }, super::MenuKey::Down) => {
                    Some(ShellEvent::MoveCategory(SettingDirection::Next))
                }
                (SettingsPane::Category { .. }, super::MenuKey::Enter | super::MenuKey::Right) => {
                    Some(ShellEvent::FocusRow)
                }
                // Tab cycling must stay reachable from every pane, including
                // Category, so it is matched before the Category catch-all.
                (_, super::MenuKey::Tab) => Some(match pane {
                    SettingsPane::Search { .. } => ShellEvent::FocusCategory,
                    SettingsPane::Category { .. } => ShellEvent::FocusRow,
                    SettingsPane::Row { .. } | SettingsPane::NoResults => ShellEvent::FocusSearch,
                }),
                (_, super::MenuKey::BackTab) => Some(match pane {
                    SettingsPane::Row { .. } => ShellEvent::FocusCategory,
                    _ => ShellEvent::FocusSearch,
                }),
                (SettingsPane::Category { .. }, _) => None,
                (_, super::MenuKey::Up) => Some(ShellEvent::MoveSettingsRow(SettingDirection::Previous)),
                (_, super::MenuKey::Down) => Some(ShellEvent::MoveSettingsRow(SettingDirection::Next)),
                (_, super::MenuKey::Left) => super::selected_settings_row(view)
                    .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Previous }),
                (_, super::MenuKey::Right) => super::selected_settings_row(view)
                    .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Next }),
                (_, super::MenuKey::Enter) => match pane {
                    SettingsPane::Search { .. } => Some(ShellEvent::FocusCategory),
                    SettingsPane::Row { .. } => super::selected_settings_row(view).map(ShellEvent::ActivateRow),
                    SettingsPane::NoResults => Some(ShellEvent::FocusSearch),
                    SettingsPane::Category { .. } => None,
                },
            },
            MenuState::Help | MenuState::About => None,
        };
        if let Some(event) = event {
            self.apply_state_event(cx, event);
        }
    }
}
