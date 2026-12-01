//! Inline edit painting and submit.

use super::ShellRuntime;
use super::notify_ops::unique_path;
use super::notify_ops::{PendingConflict, RenamePrep};
use crate::shell::inline_edit::InlineEdit;
use crate::shell::state::ShellEvent;
use opentui::prelude::App;

impl ShellRuntime {
    pub(super) fn apply_inline_edit(&mut self, cx: &mut opentui::prelude::Cx<'_>, event: ShellEvent) {
        for effect in self.state.transition(event) {
            self.apply_effect(cx.app(), effect);
        }
    }

    pub(super) fn sync_inline(&mut self, app: &App) {
        let Some(edit) = self.state.inline_edit().cloned() else {
            self.inline_view.hide();
            return;
        };
        let resolved = self.published_theme;
        let viewport = app.size();
        self.inline_view.sync(app, &edit, &resolved, viewport);
    }

    pub(super) fn hide_inline(&mut self) {
        self.inline_view.hide();
    }

    pub(super) fn cancel_inline_effect(&mut self, app: &App, placeholder: &std::path::Path) {
        let identity =
            crate::sys::stat::lstat(placeholder).ok().map(|stat| crate::fs::identity::FileId::from_stat(&stat));
        let mut job = crate::ops::DeleteJob::new(placeholder.to_path_buf());
        if let Some(identity) = identity {
            job.guard = crate::ops::Guard::Same(identity);
        }
        let _ = self.ops.submit(crate::ops::Job::Delete(job), crate::work::Priority::Visible(0));
        self.apply_browser_event(app, crate::browser::Event::Refresh);
    }

    pub(super) fn submit_inline_effect(&mut self, app: &App, edit: &InlineEdit, target: Option<std::path::PathBuf>) {
        let Some(target) = target else {
            self.apply_browser_event(app, crate::browser::Event::Refresh);
            return;
        };
        if let Some(placeholder) = edit.placeholder() {
            let mut target = target;
            if target != *placeholder && crate::sys::stat::lstat(&target).is_ok() {
                target = unique_path(&target, "create");
            }
            let batch_id = self.next_batch;
            self.submit_batch(
                app,
                "Moving",
                "Create",
                crate::notify::ProgressUnit::Members,
                true,
                target.parent().map_or_else(|| std::path::PathBuf::from("."), std::path::Path::to_path_buf),
                vec![(placeholder.clone(), target)],
                None,
            );
            if let Some(batch) = self.batches.get_mut(&batch_id) {
                batch.undo_create = true;
            }
        } else if let Some(from) = edit.rename_path()
            && from != &target
        {
            let destination =
                target.parent().map_or_else(|| std::path::PathBuf::from("."), std::path::Path::to_path_buf);
            if crate::sys::stat::lstat(&target).is_ok() {
                let name = target.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                self.pending_entries =
                    Some(PendingConflict::Rename(RenamePrep { from: from.clone(), to: target, destination }));
                for effect in
                    self.state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::conflict(&name, false)))
                {
                    self.apply_effect(app, effect);
                }
            } else {
                let batch_id = self.next_batch;
                self.submit_batch(
                    app,
                    "Moving",
                    "Rename",
                    crate::notify::ProgressUnit::Members,
                    true,
                    destination,
                    vec![(from.clone(), target)],
                    None,
                );
                if let Some(batch) = self.batches.get_mut(&batch_id) {
                    batch.undo_rename = true;
                }
            }
        } else {
            self.apply_browser_event(app, crate::browser::Event::Refresh);
        }
    }
}
