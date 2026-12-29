//! Inline create and rename, trash actions, and undo/redo replay.

use super::super::ShellRuntime;
use super::batch::{BatchKind, OperationPlace};
use crate::fs::location::Location;
use crate::notify::ProgressUnit;
use crate::notify::text::items;
use crate::ops::{
    Conflict, CopyJob, CreateJob, CreateKind as OpCreateKind, DeleteJob, Guard, Job, Landing, MoveJob, RestoreJob,
    TrashJob, UndoStep,
};
use crate::shell::inline_edit::{CreateKind, InlineEdit};
use crate::shell::state::ShellEvent;
use crate::sys;
use crate::work::Priority;
use opentui::prelude::{App, Cx};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

impl ShellRuntime {
    /// Classify the current location once for action guards.
    pub(in crate::shell::runtime) fn operation_place(&self) -> OperationPlace {
        match self.active_pane().tabs.browser().location() {
            // An archive is read-only like a virtual place: no operation may
            // target a synthetic member URI.
            Location::Recent | Location::Starred | Location::Archive { .. } => OperationPlace::Virtual,
            Location::Directory(path) if self.is_trash_path(path) => OperationPlace::Trash,
            Location::Directory(_) => OperationPlace::Real,
        }
    }

    pub(in crate::shell::runtime) fn require_real(&mut self, app: &App, verb: &str) -> bool {
        if self.operation_place() == OperationPlace::Real {
            return true;
        }
        let verb = verb.to_lowercase();
        let text = if self.operation_place() == OperationPlace::Trash {
            format!("Can't {verb}: leave the Trash first.")
        } else {
            format!("Can't {verb}: open a folder first.")
        };
        self.push_info(app, &text);
        false
    }

    /// Confirm and start a permanent delete for the selection.
    pub(in crate::shell::runtime) fn delete_forever_selection(&mut self, cx: &mut Cx<'_>) {
        if self.refuse_archive_write(cx.app(), "Delete") {
            return;
        }
        if self.operation_place() != OperationPlace::Trash {
            self.push_info(cx.app(), "Can't delete permanently: open the Trash first.");
            return;
        }
        let paths = self.operation_paths(cx.app());
        if paths.is_empty() {
            self.push_info(cx.app(), "Select a file or folder first.");
            return;
        }
        let body = if let [only] = paths.as_slice() {
            format!("'{}' can't be recovered.", only.display())
        } else {
            format!("{} can't be recovered.", items(paths.len()))
        };
        self.open_confirm(
            cx,
            "Delete forever?",
            &body,
            "Delete",
            super::super::dialogs::DialogFollowup::DeleteForever(paths),
        );
    }

    /// Confirm and empty the Trash.
    pub(in crate::shell::runtime) fn empty_trash_confirm(&mut self, cx: &mut Cx<'_>) {
        let body = self.places_environment.as_ref().map_or_else(String::new, |environment| {
            let table = sys::mounts::MountTable::read().unwrap_or_default();
            let roots = crate::fs::trash::all_roots(environment.home(), environment.data_home(), &table);
            format!("This removes {} from every Trash.", items(crate::fs::trash::count_entries(&roots)))
        });
        self.open_confirm(cx, "Empty Trash?", &body, "Empty", super::super::dialogs::DialogFollowup::EmptyTrash);
    }

    /// Restore the trashed selection.
    pub(in crate::shell::runtime) fn restore_selection(&mut self, cx: &mut Cx<'_>) {
        if self.operation_place() != OperationPlace::Trash {
            self.push_info(cx.app(), "Can't restore: open the Trash first.");
            return;
        }
        let paths = self.operation_paths(cx.app());
        if paths.is_empty() {
            self.push_info(cx.app(), "Select a trashed item first.");
            return;
        }
        self.restore_entries(cx, paths);
    }

    /// Rename one item or open the bulk dialog for a multi-selection.
    ///
    /// In the Trash this restores instead. A rename there moves the payload
    /// without its `.trashinfo` record, which breaks restore, so the key layer
    /// and the context menu must both reach this one rule.
    pub(in crate::shell::runtime) fn rename_selection(&mut self, cx: &mut Cx<'_>) {
        if self.operation_place() == OperationPlace::Trash {
            self.restore_selection(cx);
            return;
        }
        if self.refuse_archive_write(cx.app(), "Rename") {
            return;
        }
        if self.operation_place() == OperationPlace::Virtual {
            self.push_info(cx.app(), "Can't rename: Recent and Starred are read-only.");
            return;
        }
        let paths = self.operation_paths(cx.app());
        if paths.is_empty() {
            self.push_info(cx.app(), "Select a file or folder first.");
            return;
        }
        if paths.len() > 1 {
            self.open_bulk_rename(cx, paths);
        } else if let Some(path) = paths.first() {
            self.open_inline_rename(cx, path.clone());
        }
    }

    /// Starts inline creation with a unique placeholder.
    pub(in crate::shell::runtime) fn create_inline(&mut self, cx: &mut Cx<'_>, kind: CreateKind) {
        if self.refuse_archive_write(cx.app(), "Create") {
            return;
        }
        if !self.require_real(cx.app(), "Create") {
            return;
        }
        let Some(parent) = self.directory() else {
            self.push_info(cx.app(), "Can't create: open a folder first.");
            return;
        };
        let pane_generation = self.active_pane().pane_generation;
        let tab_id = self.active_pane().tabs.active().id();
        if self.pending_create.iter().any(|create| create.pane_generation == pane_generation) {
            self.push_info(cx.app(), "Finish creating the current item first.");
            return;
        }
        let base = match kind {
            CreateKind::File => "Untitled.txt",
            CreateKind::Folder => "Untitled folder",
        };
        if self.state.inline_edit().is_some() {
            if self.state.inline_edit().and_then(InlineEdit::placeholder).is_some() {
                self.push_info(cx.app(), "Finish creating the current item first.");
                return;
            }
            self.cancel_inline(cx.app());
        }
        let mut candidate = parent.join(base);
        let mut index = 1_u32;
        while sys::stat::lstat(&candidate).is_ok() {
            candidate = parent.join(crate::fs::name::copy_name(OsStr::new(base), index));
            index = index.saturating_add(1);
        }
        let job = CreateJob::new(
            candidate.clone(),
            match kind {
                CreateKind::File => OpCreateKind::File,
                CreateKind::Folder => OpCreateKind::Folder,
            },
        );
        let handle = self.ops.submit(Job::Create(job), Priority::Visible(0));
        self.pending_create.push(crate::shell::runtime::notify_ops::PendingCreate {
            id: handle.id(),
            pane_generation,
            tab_id,
            location: parent,
            placeholder: candidate,
            kind,
        });
    }

    /// Opens the rename editor.
    pub(in crate::shell::runtime) fn open_inline_rename(&mut self, cx: &mut Cx<'_>, path: PathBuf) {
        let edit = InlineEdit::rename(path.clone());
        self.open_inline(cx, edit, path);
    }

    fn open_inline(&mut self, cx: &mut Cx<'_>, edit: InlineEdit, path: PathBuf) {
        for effect in self.state.transition(ShellEvent::OpenInlineEdit { edit, path }) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Undo one batch.
    pub(in crate::shell::runtime) fn undo_batch(&mut self, cx: &mut Cx<'_>) {
        let Some((batch, redo_epoch)) = self.undo_history.undo() else {
            self.push_info(cx.app(), "Nothing to undo.");
            return;
        };
        let crate::ops::UndoBatch { label: history_label, at: history_at, steps: batch } = batch;
        let generation = self.undo_history.generation();
        // Peek before consuming: a batch whose every step fails to resolve a
        // root would build no job, so it must go back on the history instead of
        // vanishing.
        let can_build = batch.iter().any(|step| match step {
            UndoStep::Trashed { trash_name, .. } | UndoStep::VictimStashed { trash_name, .. } => {
                Self::trash_root_of(trash_name).is_some()
            }
            UndoStep::Restored { original, .. } => self.root_for(original).is_some(),
            _ => true,
        });
        if !can_build {
            let replay_epoch = self.undo_history.replay_epoch();
            let _ = self.undo_history.register_at(
                generation,
                crate::ops::UndoBatch::recorded(history_label, history_at, batch),
                replay_epoch,
            );
            self.push_info(cx.app(), "Nothing to undo: no step can be replayed.");
            return;
        }
        let mut jobs = Vec::new();
        // The redo plan stays in lockstep with `jobs`: a step with no resolved
        // root pushes neither, so the plan index always names the same twin.
        let mut pending = Vec::new();
        for step in batch.into_iter().rev() {
            match &step {
                UndoStep::CopyLanded { path, identity, .. }
                | UndoStep::Created { path, identity, .. }
                | UndoStep::Extracted { path, identity } => {
                    jobs.push(Self::delete_job(path.clone(), *identity));
                }
                UndoStep::MoveLanded { from, to, identity } | UndoStep::Renamed { from, to, identity } => {
                    jobs.push(Self::move_job(to.clone(), from.clone(), *identity));
                }
                UndoStep::Trashed { trash_name, identity, .. }
                | UndoStep::VictimStashed { trash_name, original: _, identity } => {
                    let Some((root, name)) = Self::trash_root_of(trash_name) else {
                        continue;
                    };
                    let mut job = RestoreJob::new(root, name);
                    job.guard = Guard::Same(*identity);
                    jobs.push((Job::Restore(job), trash_name.clone(), trash_name.clone()));
                }
                UndoStep::Restored { original, identity, .. } => {
                    let Some(root) = self.root_for(original) else {
                        continue;
                    };
                    let mut job = TrashJob::new(original.clone(), root);
                    job.guard = Guard::Same(*identity);
                    jobs.push((Job::Trash(job), original.clone(), original.clone()));
                }
            }
            pending.push(step);
        }
        self.finish_replay(
            cx,
            "Undo",
            jobs,
            &pending,
            history_label,
            history_at,
            generation,
            BatchKind::Undo,
            redo_epoch,
        );
    }

    /// Redo one batch.
    pub(in crate::shell::runtime) fn redo_batch(&mut self, cx: &mut Cx<'_>) {
        let Some(batch) = self.undo_history.redo() else {
            self.push_info(cx.app(), "Nothing to redo.");
            return;
        };
        let crate::ops::UndoBatch { label: history_label, at: history_at, steps: batch } = batch;
        let generation = self.undo_history.generation();
        // Peek before consuming, as in undo: a plan with no buildable job is
        // kept on the redo stack.
        let can_build = batch.iter().any(|step| match step {
            UndoStep::Trashed { original, .. } | UndoStep::VictimStashed { original, .. } => {
                self.root_for(original).is_some()
            }
            UndoStep::Restored { trash_name, .. } => Self::trash_root_of(trash_name).is_some(),
            UndoStep::Extracted { .. } => false,
            _ => true,
        });
        if !can_build {
            let fork_epoch = self.undo_history.fork_epoch();
            let _ = self.undo_history.register_redo(
                generation,
                crate::ops::UndoBatch::recorded(history_label, history_at, batch),
                fork_epoch,
            );
            self.push_info(cx.app(), "Nothing to redo: no step can be replayed.");
            return;
        }
        let mut jobs = Vec::new();
        // The new undo plan stays in lockstep with `jobs`: a step with no
        // resolved root pushes neither, so a skipped step cannot shift the
        // refreshed twin for every later job.
        let mut pending = Vec::new();
        for step in batch {
            match &step {
                UndoStep::CopyLanded { from, path, identity: _, source_identity } => {
                    // Undo restored the victim first, so redo replaces it again.
                    let mut job = CopyJob::new(from.clone(), path.clone(), false, Landing::Exact, Conflict::Replace);
                    job.guard = source_identity.map_or(Guard::None, Guard::Same);
                    job.trash_root = self
                        .places_environment
                        .as_ref()
                        .map(|environment| crate::fs::trash::TrashRoot::home(environment.data_home()));
                    jobs.push((Job::Copy(job), path.clone(), path.clone()));
                }
                UndoStep::Created { path, kind, .. } => {
                    jobs.push((Job::Create(CreateJob::new(path.clone(), *kind)), path.clone(), path.clone()));
                }
                UndoStep::MoveLanded { from, to, identity } | UndoStep::Renamed { from, to, identity } => {
                    jobs.push(Self::move_job(from.clone(), to.clone(), *identity));
                }
                // A redo of a trash (or of a stashed replacement victim) trashes
                // again through the trash writer, so its info file is recreated.
                UndoStep::Trashed { original, identity, .. } | UndoStep::VictimStashed { original, identity, .. } => {
                    let Some(root) = self.root_for(original) else {
                        continue;
                    };
                    let mut job = TrashJob::new(original.clone(), root);
                    job.guard = Guard::Same(*identity);
                    jobs.push((Job::Trash(job), original.clone(), original.clone()));
                }
                UndoStep::Extracted { .. } => continue,
                UndoStep::Restored { original, trash_name, identity } => {
                    let Some((root, name)) = Self::trash_root_of(trash_name) else {
                        continue;
                    };
                    let mut job = RestoreJob::new(root, name);
                    job.guard = Guard::Same(*identity);
                    jobs.push((Job::Restore(job), trash_name.clone(), original.clone()));
                }
            }
            pending.push(step);
        }
        self.finish_replay(cx, "Redo", jobs, &pending, history_label, history_at, generation, BatchKind::Redo, 0);
    }

    fn delete_job(path: PathBuf, identity: crate::fs::identity::FileId) -> (Job, PathBuf, PathBuf) {
        let mut job = DeleteJob::new(path.clone());
        job.guard = Guard::Same(identity);
        (Job::Delete(job), path.clone(), path)
    }

    fn move_job(from: PathBuf, to: PathBuf, identity: crate::fs::identity::FileId) -> (Job, PathBuf, PathBuf) {
        let mut job = MoveJob::new(from.clone(), to.clone(), false, Landing::Unique, Conflict::Fail);
        job.guard = Guard::Same(identity);
        (Job::Move(job), from, to)
    }

    fn trash_root_of(trash_path: &Path) -> Option<(crate::fs::trash::TrashRoot, PathBuf)> {
        let files = trash_path.parent()?.to_path_buf();
        let info = files.parent()?.join("info");
        let name = trash_path.file_name().map(PathBuf::from)?;
        Some((crate::fs::trash::TrashRoot { files, info }, name))
    }

    fn root_for(&self, original: &Path) -> Option<crate::fs::trash::TrashRoot> {
        let environment = self.places_environment.as_ref()?;
        let table = sys::mounts::MountTable::read().unwrap_or_default();
        let place = crate::fs::trash::resolve_place(environment.home(), &table, original);
        Some(crate::fs::trash::resolve_root(environment.data_home(), &place))
    }

    #[allow(clippy::too_many_arguments, reason = "one replay carries its batch, steps, epoch, and label")]
    fn finish_replay(
        &mut self,
        cx: &mut Cx<'_>,
        label: &str,
        jobs: Vec<(Job, PathBuf, PathBuf)>,
        pending: &[UndoStep],
        history_label: String,
        history_at: u64,
        generation: u64,
        kind: BatchKind,
        redo_epoch: u64,
    ) {
        if jobs.is_empty() {
            self.push_info(cx.app(), "Nothing to replay: no step can be undone.");
            return;
        }
        let batch_id = self.next_batch;
        self.start_job_batch(
            cx.app(),
            label,
            label,
            ProgressUnit::Members,
            true,
            jobs,
            pending,
            false,
            false,
            kind,
            false,
        );
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            batch.history_label = history_label;
            batch.history_at = Some(history_at);
            batch.history_generation = generation;
            batch.redo_epoch = redo_epoch;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::browser::{Event as BrowserEvent, Phase};
    use crate::config::{ContextMenuSettings, MenuSurface};
    use crate::fs::location::Location;
    use crate::fs::trash::TrashRoot;
    use crate::keys::action::Action;
    use crate::keys::config::KeyConfig;
    use crate::shell::context_menu::{Build, ContextMenu, MenuTargets};
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::state::ShellEvent;
    use opentui::testing::TestApp;
    use std::time::Duration;

    #[test]
    fn the_context_menu_rename_restores_a_trashed_item_instead_of_renaming_it() {
        let app = TestApp::new(120, 24);
        let tree = super::super::super::tests::TempTree::new();
        let trash = TrashRoot::home(tree.places().data_home());
        std::fs::create_dir_all(&trash.files).expect("the trash files directory");
        std::fs::create_dir_all(&trash.info).expect("the trash info directory");
        let entry = trash.files.join("victim.txt");
        std::fs::write(&entry, b"x").expect("the trashed payload writes");
        let runtime = super::super::super::tests::thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(trash.files.clone()), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || matches!(
                runtime.borrow().active_pane().tabs.browser().phase(),
                Phase::Ready { .. }
            )),
            "the Trash lists"
        );
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: entry.clone() });

        let document = ContextMenuSettings::default();
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![entry.clone()]),
            clicked: Some(entry),
            clicked_dir: false,
            title: "victim.txt".to_owned(),
            anchor: (4, 4),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let opening = runtime.borrow_mut().state.transition(ShellEvent::OpenContextMenu { menu });
        for effect in opening {
            runtime.borrow_mut().apply_effect(&app, effect);
        }

        app.proxy().send(RuntimeEvent::Action(Action::Rename)).expect("the action sends");
        app.advance(Duration::from_millis(120));

        assert!(runtime.borrow().state.inline_edit().is_none(), "a Trash item is restored, never renamed in place");
        let toasts: Vec<String> =
            runtime.borrow().notify.model().toasts().iter().map(|toast| toast.message().to_owned()).collect();
        assert!(
            toasts.iter().any(|toast| toast.contains("no Trash record")),
            "the restore path handled the item: {toasts:?}"
        );
    }
}
