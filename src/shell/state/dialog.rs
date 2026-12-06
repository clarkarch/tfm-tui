//! Modal dialogs: open, close, and action dispatch.
//!
//! Invariant: a dialog remembers one restore target and restores it when it
//! closes. Opening a dialog suspends an open menu whole.

use super::{FocusTarget, ShellEffect, ShellMode, ShellState};

impl ShellState {
    /// The open dialog.
    #[must_use]
    pub(crate) const fn dialog(&self) -> Option<&crate::shell::dialog::Dialog> {
        match &self.mode {
            ShellMode::Dialog { dialog, .. } => Some(dialog),
            _ => None,
        }
    }
    pub(super) fn open_dialog(&mut self, dialog: crate::shell::dialog::Dialog) -> Vec<ShellEffect> {
        let return_to = self.capture_suspend_return();
        self.mode = ShellMode::Dialog { return_to, dialog };
        vec![ShellEffect::DialogChanged, ShellEffect::Focus(FocusTarget::Dialog)]
    }

    pub(super) fn close_dialog(&mut self) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::Dialog { return_to, .. } => return_to.clone(),
            _ => return Vec::new(),
        };
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::DialogClosed, ShellEffect::Focus(focus)]
    }

    pub(super) fn dialog_action(&mut self, action: impl FnOnce(&mut crate::shell::dialog::Dialog)) -> Vec<ShellEffect> {
        let ShellMode::Dialog { dialog, .. } = &mut self.mode else {
            return Vec::new();
        };
        action(dialog);
        vec![ShellEffect::DialogChanged]
    }
}
