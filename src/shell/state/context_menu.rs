//! The anchored context menu, its submenus, extras, and Settings context page.
//!
//! States: an open contextual menu with its filter, submenu, and the Settings
//! page with an insert slot. Invariants: the page document is the live config
//! document, and Escape clears the filter before closing.

use super::{FocusTarget, RestoreFocus, ShellEffect, ShellMode, ShellNotice, ShellNoticeKind, ShellState};
use crate::config::writer::ConfigChange;
use crate::shell::context_menu::MenuRow;

impl ShellState {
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
        let mut effects = Vec::new();
        match &self.mode {
            ShellMode::Dialog { return_to, .. } => {
                let return_to = return_to.clone();
                self.mode = ShellMode::ContextMenu { return_to, menu };
                // The dialog scrim would otherwise stay above the new menu.
                effects.push(ShellEffect::DialogClosed);
            }
            ShellMode::InlineEdit { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. } => {
                let return_to = return_to.clone();
                self.mode = ShellMode::ContextMenu { return_to, menu };
            }
            ShellMode::Workspace { focus, terminal } => {
                let return_to = RestoreFocus::Workspace { region: *focus, terminal: *terminal };
                self.mode = ShellMode::ContextMenu { return_to, menu };
            }
            ShellMode::Terminal { return_to } => {
                self.mode =
                    ShellMode::ContextMenu { return_to: RestoreFocus::Terminal { return_to: *return_to }, menu };
            }
        }
        effects.push(ShellEffect::ContextMenuChanged);
        effects.push(ShellEffect::Focus(FocusTarget::ContextMenu));
        effects
    }

    pub(super) fn close_context_menu(&mut self) -> Vec<ShellEffect> {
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
        action(menu);
        vec![ShellEffect::ContextMenuChanged]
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
        let document = &mut self.context_menu;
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
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(document.clone())),
        ]
    }

    pub(super) fn reset_all_confirm(&mut self) -> Vec<ShellEffect> {
        let count = self.context_menu.commands().len();
        let commands = match count {
            1 => "1 custom command is removed".to_owned(),
            _ => format!("{count} custom commands are removed"),
        };
        vec![ShellEffect::OpenDialog(crate::shell::dialog::Dialog::confirm(
            "Reset all menus?",
            &format!("Every menu goes back to its defaults, and {commands}."),
            crate::shell::dialog::Consequence::Destructive,
            "Reset",
        ))]
    }

    pub(super) fn adjust_context_extra(&mut self, index: u8, up: bool) -> Vec<ShellEffect> {
        let document = &mut self.context_menu;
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
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(document.clone())),
        ]
    }

    pub(super) fn context_page_effects_with_open_editor() -> Vec<ShellEffect> {
        vec![ShellEffect::ContextPageChanged, ShellEffect::OpenCommandEditor(None)]
    }

    pub(super) fn context_page_effects(&self) -> Vec<ShellEffect> {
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
        let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
        let change = edit(page, &mut self.context_menu);
        self.context_menu = change.document;
        let mut effects = vec![ShellEffect::ContextPageChanged];
        effects.push(ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(self.context_menu.clone())));
        if let Some(notice) = change.notice {
            effects.push(ShellEffect::Notice(Some(ShellNotice { message: notice, kind: ShellNoticeKind::Operation })));
        }
        effects
    }

    /// The context Settings page.
    #[must_use]
    pub(crate) const fn context_page(&self) -> Option<&crate::shell::context_settings::ContextPage> {
        self.context_page.as_ref()
    }

    /// Replace the context document after an editor save.
    pub(crate) fn set_context_document(&mut self, document: crate::config::ContextMenuSettings) {
        self.context_menu = document;
    }

    /// Restore the right-click document and drop the open editor page.
    pub(crate) fn reset_context_settings(&mut self) {
        self.context_menu = crate::config::ContextMenuSettings::default();
        self.context_page = None;
        self.pending_insert_slot = None;
    }

    /// Take the pending insert slot.
    pub(crate) fn take_pending_insert(&mut self) -> Option<usize> {
        self.pending_insert_slot.take()
    }

    /// The live context document.
    #[must_use]
    pub(crate) const fn context_document(&self) -> &crate::config::ContextMenuSettings {
        &self.context_menu
    }

    pub(super) fn escape_context(&mut self) -> Vec<ShellEffect> {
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
