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
        self.sync_file_view(app);
        let moved = self.reveal_inline();
        if moved {
            self.sync_file_view(app);
        }
        self.focus_inline();
    }

    /// Bring the edited entry back if it scrolled out of view.
    fn reveal_inline(&mut self) -> bool {
        let Some(path) = self.state.inline_path().map(std::path::Path::to_path_buf) else {
            return false;
        };
        let index = self
            .active_pane()
            .tabs
            .browser()
            .visible_entries()
            .iter()
            .position(|entry| entry.path == path)
            .and_then(|index| u32::try_from(index).ok());
        let Some(index) = index else {
            return false;
        };
        match self.active_pane_mut().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane_mut().grid.reveal(index),
            crate::browser::ViewMode::List => self.active_pane_mut().list.reveal(index),
        }
    }

    /// Focus the mounted row editor, if its entry is on screen.
    pub(super) fn focus_inline(&mut self) -> bool {
        let path = self.state.inline_path().map(std::path::Path::to_path_buf);
        // The pool can still hold the previous location's rows for a frame, so
        // a mount only counts while the path is in the live listing.
        let present = path.as_deref().is_some_and(|path| {
            let in_location = match self.active_pane_mut().tabs.browser().location() {
                crate::fs::location::Location::Directory(directory) => path.parent() == Some(directory.as_path()),
                _ => true,
            };
            in_location
                && self.active_pane_mut().tabs.browser().visible_entries().iter().any(|entry| entry.path == path)
        });
        let focused = present
            && match self.active_pane_mut().tabs.browser().preferences().view {
                crate::browser::ViewMode::Grid => self.active_pane_mut().grid.focus_inline(path.as_deref()),
                crate::browser::ViewMode::List => self.active_pane_mut().list.focus_inline(path.as_deref()),
            };
        self.view.focus_adapter().set_inline_focused(focused);
        focused
    }

    /// Copy the focused row editor's selection.
    pub(super) fn copy_inline(&mut self, app: &App) {
        let path = self.state.inline_path().map(std::path::Path::to_path_buf);
        let selected = match self.active_pane_mut().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane_mut().grid.inline_selection(path.as_deref()),
            crate::browser::ViewMode::List => self.active_pane_mut().list.inline_selection(path.as_deref()),
        };
        if let Some(text) = selected {
            app.copy_to_clipboard(&text);
        }
    }

    pub(super) fn hide_inline(&mut self, app: &App) {
        self.view.focus_adapter().set_inline_focused(false);
        self.sync_file_view(app);
    }

    /// Cancel an open inline editor, dropping a create placeholder once.
    pub(super) fn cancel_inline(&mut self, app: &App) {
        if self.state.inline_edit().is_none() {
            return;
        }
        for effect in self.state.transition(ShellEvent::CancelInline) {
            self.apply_effect(app, effect);
        }
    }

    /// Settle the editor before the location changes.
    ///
    /// A rename commits so its outcome cannot chase an invisible row; a create
    /// cancels and releases its placeholder. A rejected name is cancelled
    /// instead of following the navigation.
    pub(super) fn settle_inline_before_navigation(&mut self, app: &App) {
        let Some(edit) = self.state.inline_edit().cloned() else {
            return;
        };
        if edit.placeholder().is_some() {
            self.cancel_inline(app);
            return;
        }
        for effect in self.state.transition(ShellEvent::SubmitInline) {
            self.apply_effect(app, effect);
        }
        self.cancel_inline(app);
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
                target = unique_path(&target);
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
                if self.pending_entries.is_some() {
                    // One conflict owns the pending slot; queue this rename
                    // behind it instead of dropping the submitted rename.
                    self.queue_conflict_rename(from.clone(), target, destination);
                    return;
                }
                let name = target.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                self.pending_entries = Some(PendingConflict::Rename(RenamePrep {
                    from: from.clone(),
                    to: target,
                    destination,
                    queued: Vec::new(),
                }));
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
