//! The inline name editor: open, actions, submit, cancel, and its path accessor.
//!
//! Invariant: the editor remembers one restore target and restores it when it
//! closes. Cancel removes its placeholder without navigating.

use super::{FocusTarget, ShellEffect, ShellMode, ShellNotice, ShellNoticeKind, ShellState};

impl ShellState {
    /// The open inline editor.
    #[must_use]
    pub(crate) const fn inline_edit(&self) -> Option<&crate::shell::inline_edit::InlineEdit> {
        match &self.mode {
            ShellMode::InlineEdit { edit, .. } => Some(edit),
            _ => None,
        }
    }

    /// The entry the inline editor is renaming or creating.
    #[must_use]
    pub(crate) fn inline_path(&self) -> Option<&std::path::Path> {
        match &self.mode {
            ShellMode::InlineEdit { path, .. } => Some(path),
            _ => None,
        }
    }
    pub(super) fn open_inline(
        &mut self,
        edit: crate::shell::inline_edit::InlineEdit,
        path: std::path::PathBuf,
    ) -> Vec<ShellEffect> {
        let return_to = self.capture_suspend_return();
        // The overlay that owned the screen must hide itself; the inline editor
        // supersedes it and would otherwise leave its panel painted behind.
        let mut effects = match &self.mode {
            ShellMode::Menu { .. } => vec![ShellEffect::MenuChanged],
            ShellMode::ContextMenu { .. } => vec![ShellEffect::ContextMenuClosed],
            ShellMode::Dialog { .. } => vec![ShellEffect::DialogClosed],
            ShellMode::Toolbar { .. } => vec![ShellEffect::ToolbarChanged],
            ShellMode::Workspace { .. } | ShellMode::Terminal { .. } | ShellMode::InlineEdit { .. } => Vec::new(),
        };
        self.mode = ShellMode::InlineEdit { return_to, edit, path };
        effects.push(ShellEffect::InlineEditChanged);
        effects.push(ShellEffect::Focus(FocusTarget::InlineEdit));
        effects
    }

    pub(super) fn inline_action(
        &mut self,
        action: impl FnOnce(&mut crate::shell::inline_edit::InlineEdit),
    ) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        action(edit);
        vec![ShellEffect::InlineEditChanged]
    }

    pub(super) fn submit_inline(&mut self) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        match edit.submit() {
            Ok(target) => {
                let edit = edit.clone();
                let return_to = match &self.mode {
                    ShellMode::InlineEdit { return_to, .. } => return_to.clone(),
                    _ => return Vec::new(),
                };
                let focus = self.apply_restore(return_to);
                // The submission can open a conflict dialog, so it runs after
                // the workspace focus is restored and wins when it does.
                vec![
                    ShellEffect::InlineEditClosed,
                    ShellEffect::Focus(focus),
                    ShellEffect::InlineSubmitted { edit, target },
                ]
            }
            Err(error) => vec![
                ShellEffect::InlineEditChanged,
                ShellEffect::Notice(Some(ShellNotice { message: error, kind: ShellNoticeKind::Operation })),
            ],
        }
    }

    pub(super) fn cancel_inline(&mut self) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { return_to, edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        let placeholder = edit.cancel();
        let return_to = return_to.clone();
        let edit = edit.clone();
        let focus = self.apply_restore(return_to);
        let _ = edit;
        let mut effects = Vec::new();
        if let Some(placeholder) = placeholder {
            effects.push(ShellEffect::InlineCancelled { placeholder });
        }
        effects.push(ShellEffect::InlineEditClosed);
        effects.push(ShellEffect::Focus(focus));
        effects
    }
}
