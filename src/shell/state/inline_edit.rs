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
        let mut effects: Vec<ShellEffect> =
            self.superseded_effect(super::workspace::Layer::InlineEdit).into_iter().collect();
        // A superseded create editor still owns its placeholder; release it
        // before the new editor takes over so no orphan row is left behind.
        let superseded_placeholder = match &mut self.mode {
            ShellMode::InlineEdit { edit, .. } => edit.cancel(),
            _ => None,
        };
        if let Some(placeholder) = superseded_placeholder {
            effects.push(ShellEffect::InlineCancelled { placeholder });
        }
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
        let before = edit.clone();
        action(edit);
        if *edit == before { Vec::new() } else { vec![ShellEffect::InlineEditChanged] }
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
                let mut effects = vec![
                    ShellEffect::InlineEditClosed,
                    ShellEffect::Focus(focus),
                    ShellEffect::InlineSubmitted { edit, target },
                ];
                // The name was accepted, so the error from an earlier attempt
                // is no longer true.
                effects.extend(self.clear_operation_notice());
                effects
            }
            Err(error) => {
                let mut effects = vec![ShellEffect::InlineEditChanged];
                effects.extend(self.operation_notice(error));
                effects
            }
        }
    }

    /// Record an operation notice in the shell's one notice slot and return
    /// the effect that paints it.
    ///
    /// A notice emitted as an effect alone is invisible to the slot, so no
    /// later transition could ever clear it. Every operation notice goes
    /// through here instead.
    pub(super) fn operation_notice(&mut self, message: String) -> Vec<ShellEffect> {
        // A startup warning or a Settings save failure has a longer-lived
        // owner; an operation notice never replaces it.
        if self.notice.as_ref().is_some_and(|notice| notice.kind != ShellNoticeKind::Operation) {
            return Vec::new();
        }
        let notice = ShellNotice { message, kind: ShellNoticeKind::Operation };
        self.notice = Some(notice.clone());
        vec![ShellEffect::Notice(Some(notice))]
    }

    /// Clear an operation notice, leaving a startup warning or a save error to
    /// its own owner.
    pub(super) fn clear_operation_notice(&mut self) -> Vec<ShellEffect> {
        if self.notice.as_ref().is_some_and(|notice| notice.kind == ShellNoticeKind::Operation) {
            self.notice = None;
            vec![ShellEffect::Notice(None)]
        } else {
            Vec::new()
        }
    }

    pub(super) fn cancel_inline(&mut self) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { return_to, edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        let placeholder = edit.cancel();
        let return_to = return_to.clone();
        let focus = self.apply_restore(return_to);
        let mut effects = Vec::new();
        if let Some(placeholder) = placeholder {
            effects.push(ShellEffect::InlineCancelled { placeholder });
        }
        effects.push(ShellEffect::InlineEditClosed);
        effects.push(ShellEffect::Focus(focus));
        effects
    }
}

#[cfg(test)]
mod tests {
    use crate::icons::IconSettings;
    use crate::shell::inline_edit::InlineEdit;
    use crate::shell::layout::ShellViewport;
    use crate::shell::state::{ShellEffect, ShellEvent, ShellNotice, ShellNoticeKind, ShellState};
    use std::path::PathBuf;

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
    fn a_failed_rename_is_owned_and_a_retry_clears_it() {
        let mut state = state();
        let path = PathBuf::from("/tmp/notes.txt");
        state.transition(ShellEvent::OpenInlineEdit { edit: InlineEdit::rename(path.clone()), path });
        state.transition(ShellEvent::InlineDraft(String::new()));

        let effects = state.transition(ShellEvent::SubmitInline);

        assert_eq!(
            state.notice().map(|notice| notice.kind),
            Some(ShellNoticeKind::Operation),
            "the error lives in the one notice slot, not only in the effect"
        );
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, ShellEffect::Notice(Some(notice)) if notice.message == "Enter a name.")),
            "the view still paints it"
        );

        state.transition(ShellEvent::InlineDraft("renamed.txt".to_owned()));
        let effects = state.transition(ShellEvent::SubmitInline);

        assert_eq!(state.notice(), None, "a successful retry clears the error it owns");
        assert!(effects.contains(&ShellEffect::Notice(None)), "the view is told to clear it");
    }

    #[test]
    fn an_operation_notice_does_not_replace_a_save_error_or_a_startup_warning() {
        let mut state = state();
        state.save_failed("Settings not saved: denied".to_owned());

        let effects = state.operation_notice("Rename refused.".to_owned());

        assert!(effects.is_empty(), "the existing notice stays painted");
        assert_eq!(state.notice().map(|notice| notice.kind), Some(ShellNoticeKind::SaveError));
        assert_eq!(state.notice().map(|notice| notice.message.as_str()), Some("Settings not saved: denied"));

        state.transition(ShellEvent::NoticeChanged(Some(ShellNotice {
            message: "config warning".to_owned(),
            kind: ShellNoticeKind::Startup,
        })));
        let effects = state.operation_notice("Rename refused.".to_owned());
        assert_eq!(effects, []);
        assert_eq!(state.notice().map(|notice| notice.kind), Some(ShellNoticeKind::Startup));
    }
}
