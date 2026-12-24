//! Modal dialogs: open, close, and action dispatch.
//!
//! Invariant: a dialog remembers one restore target and restores it when it
//! closes. Opening a dialog suspends an open menu whole.

use super::lifecycle::{CloseStep, OverlayKind};
use super::{FocusTarget, OverlayPhase, ShellEffect, ShellMode, ShellState};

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
        let mut effects: Vec<ShellEffect> =
            self.superseded_effect(super::workspace::Layer::Dialog).into_iter().collect();
        self.mode = ShellMode::Dialog { return_to, dialog, phase: OverlayPhase::Open };
        effects.push(ShellEffect::DialogChanged);
        effects.push(ShellEffect::Focus(FocusTarget::Dialog));
        effects
    }

    pub(super) fn close_dialog(&mut self) -> Vec<ShellEffect> {
        if self.close_step(OverlayKind::Dialog) == CloseStep::Closing {
            return vec![ShellEffect::DialogChanged];
        }
        self.finish_close_dialog()
    }

    /// Drop the dialog after its exit settled or was skipped.
    ///
    /// A confirm stacked over another dialog restores it instead of leaving
    /// the overlay: cancelling must return to the intact draft underneath.
    pub(super) fn finish_close_dialog(&mut self) -> Vec<ShellEffect> {
        let (return_to, under) = match &mut self.mode {
            ShellMode::Dialog { return_to, dialog, .. } => (return_to.clone(), dialog.take_under()),
            _ => return Vec::new(),
        };
        if let Some(under) = under {
            self.mode = ShellMode::Dialog { return_to, dialog: under, phase: OverlayPhase::Open };
            return vec![ShellEffect::DialogChanged, ShellEffect::Focus(FocusTarget::Dialog)];
        }
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::DialogClosed, ShellEffect::Focus(focus)]
    }

    /// Drop the dialog stacked under a confirm before its action runs.
    pub(crate) fn discard_stacked_dialog(&mut self) {
        if let ShellMode::Dialog { dialog, .. } = &mut self.mode {
            dialog.discard_under();
        }
    }

    pub(super) fn dialog_action(&mut self, action: impl FnOnce(&mut crate::shell::dialog::Dialog)) -> Vec<ShellEffect> {
        let ShellMode::Dialog { dialog, .. } = &mut self.mode else {
            return Vec::new();
        };
        let before = dialog.clone();
        action(dialog);
        if *dialog == before { Vec::new() } else { vec![ShellEffect::DialogChanged] }
    }

    /// Routes one dialog text replacement to the password draft or editor field.
    pub(super) fn dialog_set_text(
        &mut self,
        field: crate::shell::dialog::EditorField,
        value: String,
    ) -> Vec<ShellEffect> {
        self.dialog_action(|dialog| {
            if let Some(prompt) = dialog.password_prompt_mut() {
                if field == crate::shell::dialog::EditorField::Password {
                    prompt.set_draft(value);
                }
            } else if let Some(editor) = dialog.editor_mut() {
                editor.set_text(field, value);
            }
        })
    }

    /// Updates the password prompt after one failed attempt or error.
    pub(super) fn update_password_prompt(&mut self, attempts: u32, error: Option<String>) -> Vec<ShellEffect> {
        self.dialog_action(|dialog| dialog.update_password(attempts, error))
    }

    /// Types one character into the focused dialog field.
    pub(super) fn dialog_type_char(&mut self, character: char) -> Vec<ShellEffect> {
        self.dialog_action(|dialog| {
            if let Some(prompt) = dialog.password_prompt_mut() {
                prompt.push(character);
            } else if let Some(editor) = dialog.editor_mut() {
                if editor.focus.is_text() {
                    editor.edit_text(character);
                } else {
                    editor.move_focus(true);
                }
            } else {
                dialog.bulk_type(character);
            }
        })
    }

    /// Removes one character from the focused dialog field.
    pub(super) fn dialog_backspace(&mut self) -> Vec<ShellEffect> {
        self.dialog_action(|dialog| {
            if let Some(prompt) = dialog.password_prompt_mut() {
                prompt.backspace();
            } else if let Some(editor) = dialog.editor_mut() {
                editor.backspace();
            } else if dialog.picker().is_some() {
                if let Some(picker) = dialog.picker_mut() {
                    let mut filter = picker.filter().to_owned();
                    let _ = filter.pop();
                    picker.set_filter(filter);
                }
            } else {
                dialog.bulk_backspace();
            }
        })
    }
}
