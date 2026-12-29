//! The anchored context menu, its submenus, extras, and Settings context page.
//!
//! States: an open contextual menu with its filter, submenu, and the Settings
//! page with an insert slot. Invariants: the page document is the live config
//! document, and Escape clears the filter before closing.

use super::lifecycle::{CloseStep, OverlayKind};
use super::{FocusTarget, MenuView, OverlayPhase, ShellEffect, ShellMode, ShellState};
use crate::config::schema::SettingsCategory;
use crate::config::writer::ConfigChange;
use crate::shell::context_menu::MenuRow;

impl ShellState {
    /// Whether the Right-click Settings page is the visible menu view.
    ///
    /// A queued click or hover can arrive after the menu closed or the user
    /// picked another category. Only a live page may edit the document or
    /// persist a change.
    pub(super) fn context_page_live(&self) -> bool {
        if self.context_page.is_none() {
            return false;
        }
        match &self.mode {
            ShellMode::Menu { view: MenuView::Settings { category: SettingsCategory::ContextMenu, .. }, .. } => true,
            // The command editor suspends the page without leaving it: the
            // save path edits the page while the dialog still owns the screen.
            ShellMode::Dialog { return_to, .. } => super::workspace::restore_is_context_menu(return_to),
            _ => false,
        }
    }

    /// The live context menu document.
    #[must_use]
    pub(crate) const fn context_settings(&self) -> &crate::config::ContextMenuSettings {
        &self.context_menu
    }

    /// The live context menu document for mutation.
    pub(crate) fn context_settings_mut(&mut self) -> &mut crate::config::ContextMenuSettings {
        &mut self.context_menu
    }
    pub(super) fn open_context_menu(&mut self, menu: crate::shell::context_menu::ContextMenu) -> Vec<ShellEffect> {
        let return_to = self.capture_suspend_return();
        let mut effects: Vec<ShellEffect> =
            self.superseded_effect(super::workspace::Layer::ContextMenu).into_iter().collect();
        self.mode = ShellMode::ContextMenu { return_to, menu, phase: OverlayPhase::Open };
        effects.push(ShellEffect::ContextMenuChanged);
        effects.push(ShellEffect::Focus(FocusTarget::ContextMenu));
        effects
    }

    pub(super) fn close_context_menu(&mut self) -> Vec<ShellEffect> {
        if self.close_step(OverlayKind::ContextMenu) == CloseStep::Closing {
            return vec![ShellEffect::ContextMenuChanged];
        }
        self.finish_close_context_menu()
    }

    /// Drop the context menu after its exit settled or was skipped.
    pub(super) fn finish_close_context_menu(&mut self) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::ContextMenu { return_to, .. } => return_to.clone(),
            _ => return Vec::new(),
        };
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::ContextMenuClosed, ShellEffect::Focus(focus)]
    }

    pub(super) fn context_action(
        &mut self,
        action: impl FnOnce(&mut crate::shell::context_menu::ContextMenu),
    ) -> Vec<ShellEffect> {
        let ShellMode::ContextMenu { menu, .. } = &mut self.mode else {
            return Vec::new();
        };
        let before = menu.clone();
        action(menu);
        if *menu == before { Vec::new() } else { vec![ShellEffect::ContextMenuChanged] }
    }

    pub(super) fn context_submenu(&mut self, index: usize) -> Vec<ShellEffect> {
        let ShellMode::ContextMenu { menu, .. } = &mut self.mode else {
            return Vec::new();
        };
        if let Some(MenuRow::Submenu { id, enabled: true, .. }) = menu.rows().get(index) {
            let id = *id;
            menu.open_submenu(id);
            return vec![ShellEffect::ContextMenuChanged];
        }
        Vec::new()
    }

    pub(super) fn toggle_context_extra(&mut self, index: u8) -> Vec<ShellEffect> {
        if !self.context_page_live() {
            return Vec::new();
        }
        let document = &mut self.context_menu;
        let before = document.clone();
        match index {
            0 => document.set_enabled(!document.enabled()),
            1 => document.set_show_icons(!document.show_icons()),
            2 => document.set_show_shortcuts(!document.show_shortcuts()),
            3 => document.set_label_counts(!document.label_counts()),
            4 => document.set_show_header(!document.show_header()),
            5 => document.set_show_customize_row(!document.show_customize_row()),
            6 => document.set_type_ahead(!document.type_ahead()),
            7 => document.set_animate_reorder(!document.animate_reorder()),
            _ => {
                let value = document.reorder_ms().saturating_add(10).min(crate::config::context_menu::REORDER_MS_MAX);
                document.set_reorder_ms(value);
            }
        }
        if *document == before {
            return Vec::new();
        }
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(document.clone())),
        ]
    }

    pub(super) fn reset_all_confirm(&mut self) -> Vec<ShellEffect> {
        if !self.context_page_live() {
            return Vec::new();
        }
        let count = self.context_menu.commands().len();
        let commands = match count {
            1 => "1 custom command is removed".to_owned(),
            _ => format!("{count} custom commands are removed"),
        };
        vec![ShellEffect::OpenDialog(crate::shell::dialog::Dialog::confirm(
            "Reset all menus?",
            &format!("Every menu goes back to its defaults, and {commands}."),
            "Reset",
        ))]
    }

    pub(super) fn adjust_context_extra(&mut self, index: u8, up: bool) -> Vec<ShellEffect> {
        if !self.context_page_live() {
            return Vec::new();
        }
        let document = &mut self.context_menu;
        let before = document.clone();
        match index {
            0 => document.set_enabled(up),
            1 => document.set_show_icons(up),
            2 => document.set_show_shortcuts(up),
            3 => document.set_label_counts(up),
            4 => document.set_show_header(up),
            5 => document.set_show_customize_row(up),
            6 => document.set_type_ahead(up),
            7 => document.set_animate_reorder(up),
            _ => {
                let next = if up {
                    document.reorder_ms().saturating_add(10).min(crate::config::context_menu::REORDER_MS_MAX)
                } else {
                    document.reorder_ms().saturating_sub(10)
                };
                document.set_reorder_ms(next);
            }
        }
        if *document == before {
            return Vec::new();
        }
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(document.clone())),
        ]
    }

    pub(super) fn context_page_effects_with_open_editor() -> Vec<ShellEffect> {
        vec![ShellEffect::ContextPageChanged, ShellEffect::OpenCommandEditor(None)]
    }

    pub(super) fn context_page_effects(&self) -> Vec<ShellEffect> {
        if !self.context_page_live() {
            return Vec::new();
        }
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(self.context_menu.clone())),
        ]
    }
    /// The open context menu.
    #[must_use]
    pub(crate) const fn context_menu(&self) -> Option<&crate::shell::context_menu::ContextMenu> {
        match &self.mode {
            ShellMode::ContextMenu { menu, .. } => Some(menu),
            _ => None,
        }
    }

    /// The open context menu for mutation.
    pub(crate) fn context_menu_mut(&mut self) -> Option<&mut crate::shell::context_menu::ContextMenu> {
        match &mut self.mode {
            ShellMode::ContextMenu { menu, .. } => Some(menu),
            _ => None,
        }
    }

    pub(super) fn context_page_action(
        &mut self,
        action: impl FnOnce(&mut crate::shell::context_settings::ContextPage, &crate::config::ContextMenuSettings),
    ) -> Vec<ShellEffect> {
        if !self.context_page_live() {
            return Vec::new();
        }
        let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
        action(page, &self.context_menu);
        vec![ShellEffect::ContextPageChanged]
    }

    pub(super) fn context_edit(
        &mut self,
        edit: impl FnOnce(
            &mut crate::shell::context_settings::ContextPage,
            &mut crate::config::ContextMenuSettings,
        ) -> crate::shell::context_settings::PageChange,
    ) -> Vec<ShellEffect> {
        if !self.context_page_live() {
            return Vec::new();
        }
        let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
        let before = self.context_menu.clone();
        let change = edit(page, &mut self.context_menu);
        self.context_menu = change.document;
        let mut effects = vec![ShellEffect::ContextPageChanged];
        if self.context_menu != before {
            effects.push(ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(self.context_menu.clone())));
        }
        if let Some(notice) = change.notice {
            effects.extend(self.operation_notice(notice));
        } else {
            effects.extend(self.clear_operation_notice());
        }
        effects
    }

    /// The context Settings page.
    #[must_use]
    pub(crate) const fn context_page(&self) -> Option<&crate::shell::context_settings::ContextPage> {
        self.context_page.as_ref()
    }

    /// Replace the context document after an editor save or deletion, and
    /// repair any page focus the new document no longer projects.
    pub(crate) fn set_context_document(&mut self, document: crate::config::ContextMenuSettings) {
        self.context_menu = document;
        if let Some(page) = &mut self.context_page {
            page.repair_focus(&self.context_menu);
        }
    }

    /// Restore the right-click document and drop the open editor page.
    pub(crate) fn reset_context_settings(&mut self) {
        self.context_menu = crate::config::ContextMenuSettings::default();
        self.context_page = None;
    }

    /// Take the pending insert slot of the live page.
    pub(crate) fn take_pending_insert(&mut self) -> Option<usize> {
        self.context_page.as_mut().and_then(crate::shell::context_settings::ContextPage::take_pending_insert)
    }

    /// Drop a pending insert slot when its editor is cancelled, so a later
    /// save cannot land on a stale slot.
    pub(crate) fn clear_pending_insert(&mut self) {
        if let Some(page) = &mut self.context_page {
            page.clear_pending_insert();
        }
    }

    /// The live context document.
    #[must_use]
    pub(crate) const fn context_document(&self) -> &crate::config::ContextMenuSettings {
        &self.context_menu
    }

    pub(super) fn escape_context(&mut self) -> Vec<ShellEffect> {
        if self.context_menu_phase().is_some_and(OverlayPhase::is_closing) {
            return self.close_context_menu();
        }
        let ShellMode::ContextMenu { menu, .. } = &mut self.mode else {
            return Vec::new();
        };
        if menu.clear_filter() || menu.close_submenu() {
            vec![ShellEffect::ContextMenuChanged]
        } else {
            self.close_context_menu()
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::schema::SettingsCategory;
    use crate::icons::IconSettings;
    use crate::shell::context_settings::PageChange;
    use crate::shell::layout::ShellViewport;
    use crate::shell::state::{MenuOpenSource, RootMenuItem, ShellEffect, ShellEvent, ShellNoticeKind, ShellState};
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

    #[test]
    fn a_page_notice_is_owned_and_cleared_by_the_next_clean_edit() {
        let mut state = state();
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        state.transition(ShellEvent::SelectCategory(SettingsCategory::ContextMenu));
        assert!(state.context_page().is_some(), "the Right-click page is live");

        let effects = state.context_edit(|_page, document| PageChange {
            document: document.clone(),
            notice: Some("Menu reset to defaults.".to_owned()),
        });

        assert_eq!(
            state.notice().map(|notice| notice.kind),
            Some(ShellNoticeKind::Operation),
            "the page notice lives in the one notice slot"
        );
        assert!(effects.iter().any(
            |effect| matches!(effect, ShellEffect::Notice(Some(notice)) if notice.message == "Menu reset to defaults.")
        ));

        let effects = state.context_edit(|_page, document| PageChange { document: document.clone(), notice: None });

        assert_eq!(state.notice(), None, "a clean edit clears the stale page notice");
        assert!(effects.contains(&ShellEffect::Notice(None)), "the view is told to clear it");
    }
}
