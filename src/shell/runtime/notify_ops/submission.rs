//! Batch and conflict submission: preparing entries and starting their jobs.

use super::super::{RuntimeEvent, ShellRuntime};
use super::batch::{
    Batch, BatchControl, BatchKind, BatchTag, ClipboardSettle, ConflictPolicy, EntryMode, PendingConflict,
    PreparedEntry, PreparedJob, RenamePrep, RetryState, TransferPrep,
};
use super::landing::{clean_stages, unique_path, unique_path_claimed};
use crate::notify::ProgressUnit;
use crate::ops::{Conflict, CopyJob, Job, Landing, MoveJob, UndoStep};
use crate::shell::state::ShellEvent;
use crate::sys;
use crate::work::Priority;
use opentui::app::TimerId;
use opentui::prelude::App;
use opentui::prelude::Cx;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Why a batch submission was refused before it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell::runtime) enum SubmitError {
    /// No entry would have been submitted, so the batch could never settle.
    Empty,
}

/// The shared preamble every new batch owns.
struct BatchSetup {
    batch_id: u64,
    generation: u64,
    control: Arc<BatchControl>,
    timer: TimerId,
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("a batch needs at least one entry"),
        }
    }
}

impl std::error::Error for SubmitError {}

impl ShellRuntime {
    fn begin_batch(&mut self, app: &App) -> BatchSetup {
        let batch_id = self.next_batch;
        self.next_batch = self.next_batch.wrapping_add(1);
        let control = Arc::new(BatchControl::default());
        let generation = 1;
        let timer = {
            let proxy = self.proxy.clone();
            app.set_timeout(Duration::from_millis(400), move |_| {
                let _ = proxy.send(RuntimeEvent::OpToastDue { batch: batch_id, generation });
            })
        };
        BatchSetup { batch_id, generation, control, timer }
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one batch carries its labels, unit, mode, destination, and entries"
    )]
    pub(in crate::shell::runtime) fn start_batch(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        destination: PathBuf,
        entries: Vec<(PathBuf, PathBuf)>,
        mut tag: BatchTag,
    ) {
        // One conflict owns the pending slot. A second submission would
        // overwrite it and orphan the first prep's stages and entries.
        if self.pending_entries.is_some() {
            let _ = clean_stages(std::mem::take(&mut tag.stages), false);
            self.push_info(app, "Finish the open conflict first.");
            return;
        }
        let mut claimed: HashSet<PathBuf> =
            self.batches.values().flat_map(|batch| batch.planned.iter().cloned()).collect();
        if let Some(PendingConflict::Transfer(prep)) = &self.pending_entries {
            claimed.extend(prep.claimed.iter().cloned());
            claimed.extend(prep.entries.iter().map(|entry| entry.to.clone()));
        }
        let mut prepared = Vec::with_capacity(entries.len());
        for (from, to) in entries {
            let (to, mode) = if !moving && from == to {
                let fresh = unique_path_claimed(&from, &claimed);
                claimed.insert(fresh.clone());
                (fresh, EntryMode::Unique)
            } else if sys::stat::lstat(&to).is_ok() {
                (to, EntryMode::Pending)
            } else {
                (to, EntryMode::Exact)
            };
            prepared.push(PreparedEntry { from, to, mode });
        }
        if prepared.iter().any(|entry| entry.mode == EntryMode::Pending) {
            self.pending_entries = Some(PendingConflict::Transfer(TransferPrep {
                verb: verb.to_owned(),
                label: label.to_owned(),
                unit,
                moving,
                destination,
                entries: prepared,
                current: 0,
                policy: None,
                claimed,
                tag,
            }));
            self.open_next_conflict(app);
            return;
        }
        self.submit_prepared(app, verb, label, unit, moving, destination, prepared, tag);
    }

    /// Opens the next collision, or submits when none remain.
    pub(in crate::shell::runtime) fn open_next_conflict(&mut self, app: &App) {
        let next = match self.pending_entries.as_ref() {
            Some(PendingConflict::Transfer(prep)) => prep
                .entries
                .iter()
                .enumerate()
                .skip(prep.current)
                .find(|(_, entry)| entry.mode == EntryMode::Pending)
                .map(|(index, _)| index),
            Some(PendingConflict::Rename(_)) | None => None,
        };
        match next {
            None => {
                let Some(PendingConflict::Transfer(prep)) = self.pending_entries.take() else {
                    return;
                };
                self.submit_prepared(
                    app,
                    &prep.verb,
                    &prep.label,
                    prep.unit,
                    prep.moving,
                    prep.destination,
                    prep.entries,
                    prep.tag,
                );
            }
            Some(index) => {
                let (name, more) = match self.pending_entries.as_mut() {
                    Some(PendingConflict::Transfer(prep)) => {
                        prep.current = index;
                        let Some(entry) = prep.entries.get(index) else {
                            return;
                        };
                        let name =
                            entry.to.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                        let more = prep.entries.iter().skip(index + 1).any(|entry| entry.mode == EntryMode::Pending);
                        (name, more)
                    }
                    Some(PendingConflict::Rename(_)) | None => return,
                };
                for effect in
                    self.state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::conflict(&name, more)))
                {
                    self.apply_effect(app, effect);
                }
            }
        }
    }

    /// Applies one collision answer to the current entry.
    pub(in crate::shell::runtime) fn answer_conflict(
        &mut self,
        cx: &mut Cx<'_>,
        choice: crate::shell::dialog::ConflictChoice,
    ) {
        use crate::shell::dialog::ConflictChoice;
        let app = cx.app();
        let Some(pending) = self.pending_entries.take() else {
            return;
        };
        self.close_dialog(cx);
        match pending {
            PendingConflict::Rename(prep) => match choice {
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.apply_browser_event(app, crate::browser::Event::Refresh);
                }
                ConflictChoice::Replace | ConflictChoice::ReplaceAll => {
                    self.submit_batch_with_rename(app, prep, EntryMode::Replace);
                }
                ConflictChoice::KeepBoth | ConflictChoice::KeepBothAll => {
                    self.submit_batch_with_rename(app, prep, EntryMode::Unique);
                }
            },
            PendingConflict::Transfer(mut prep) => {
                let policy = match choice {
                    ConflictChoice::ReplaceAll => Some(ConflictPolicy::ReplaceAll),
                    ConflictChoice::KeepBothAll => Some(ConflictPolicy::KeepBothAll),
                    ConflictChoice::SkipAll => Some(ConflictPolicy::SkipAll),
                    ConflictChoice::Replace | ConflictChoice::KeepBoth | ConflictChoice::Skip => None,
                };
                if let Some(policy) = policy {
                    prep.policy = Some(policy);
                }
                Self::apply_conflict_policy(&mut prep, choice);
                self.pending_entries = Some(PendingConflict::Transfer(prep));
                self.open_next_conflict(app);
            }
        }
    }

    fn clipboard_generation_for(&self, settle: ClipboardSettle) -> Option<u64> {
        match settle {
            ClipboardSettle::ClearInternal => {
                self.clipboard.as_ref().filter(|clipboard| clipboard.moving()).map(|clipboard| clipboard.generation)
            }
            ClipboardSettle::Keep => None,
        }
    }

    fn apply_conflict_policy(prep: &mut TransferPrep, choice: crate::shell::dialog::ConflictChoice) {
        use crate::shell::dialog::ConflictChoice;
        if let Some(policy) = prep.policy {
            for index in prep.current..prep.entries.len() {
                let Some(entry) = prep.entries.get(index) else {
                    continue;
                };
                if entry.mode != EntryMode::Pending {
                    continue;
                }
                let mode = match policy {
                    ConflictPolicy::ReplaceAll => EntryMode::Replace,
                    ConflictPolicy::KeepBothAll => EntryMode::Unique,
                    ConflictPolicy::SkipAll => EntryMode::Skip,
                };
                Self::apply_entry_mode(prep, index, mode);
            }
            prep.current = prep.entries.len();
            return;
        }
        let Some(entry) = prep.entries.get(prep.current) else {
            return;
        };
        if entry.mode != EntryMode::Pending {
            return;
        }
        let mode = match choice {
            ConflictChoice::Replace | ConflictChoice::ReplaceAll => EntryMode::Replace,
            ConflictChoice::KeepBoth | ConflictChoice::KeepBothAll => EntryMode::Unique,
            ConflictChoice::Skip | ConflictChoice::SkipAll => EntryMode::Skip,
        };
        Self::apply_entry_mode(prep, prep.current, mode);
    }

    fn apply_entry_mode(prep: &mut TransferPrep, index: usize, mode: EntryMode) {
        let Some(entry) = prep.entries.get_mut(index) else {
            return;
        };
        if mode == EntryMode::Unique {
            entry.to = unique_path_claimed(&entry.to, &prep.claimed);
            prep.claimed.insert(entry.to.clone());
        }
        entry.mode = mode;
    }

    fn submit_batch_with_rename(&mut self, app: &App, prep: RenamePrep, mode: EntryMode) {
        let mut entry = PreparedEntry { from: prep.from, to: prep.to, mode };
        if mode == EntryMode::Unique {
            entry.to = unique_path(&entry.to);
        }
        let batch_id = self.next_batch;
        self.submit_prepared(
            app,
            "Moving",
            "Rename",
            ProgressUnit::Members,
            true,
            prep.destination,
            vec![entry],
            BatchTag::default(),
        );
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            batch.undo_rename = true;
        }
    }

    /// Converts a simple entry list to one mode and submits it.
    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one batch carries its labels, unit, mode, destination, and entries"
    )]
    pub(in crate::shell::runtime) fn submit_batch(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        destination: PathBuf,
        entries: Vec<(PathBuf, PathBuf)>,
        answer: Option<crate::shell::dialog::ConflictChoice>,
    ) {
        use crate::shell::dialog::ConflictChoice;
        let mode = match answer {
            Some(ConflictChoice::Replace | ConflictChoice::ReplaceAll) => EntryMode::Replace,
            Some(ConflictChoice::KeepBoth | ConflictChoice::KeepBothAll) => EntryMode::Unique,
            Some(ConflictChoice::Skip | ConflictChoice::SkipAll) => EntryMode::Skip,
            None => EntryMode::Exact,
        };
        let entries = entries.into_iter().map(|(from, to)| PreparedEntry { from, to, mode }).collect();
        self.submit_prepared(app, verb, label, unit, moving, destination, entries, BatchTag::default());
    }

    #[allow(clippy::too_many_arguments, reason = "one batch carries its label, unit, mode, destination, and entries")]
    fn submit_prepared(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        destination: PathBuf,
        entries: Vec<PreparedEntry>,
        mut tag: BatchTag,
    ) {
        let entries: Vec<PreparedEntry> = entries.into_iter().filter(|entry| entry.mode != EntryMode::Skip).collect();
        if entries.is_empty() {
            // Every entry was skipped, so nothing lands and no stage may be
            // left behind.
            let _ = clean_stages(std::mem::take(&mut tag.stages), false);
            self.push_info(app, "Nothing to do: every item was skipped.");
            return;
        }
        let _ = self.submit_batch_inner(app, verb, label, unit, moving, destination, entries, None, tag);
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "one batch carries its label, unit, mode, destination, and entries"
    )]
    pub(in crate::shell::runtime) fn submit_batch_inner(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        destination: PathBuf,
        entries: Vec<PreparedEntry>,
        staging: Option<PathBuf>,
        mut tag: BatchTag,
    ) -> Result<(), SubmitError> {
        if entries.is_empty() {
            // Nothing would be submitted, so the batch would arm a toast that
            // can never settle. Clean the stages instead of leaking them.
            let _ = clean_stages(std::mem::take(&mut tag.stages), false);
            return Err(SubmitError::Empty);
        }
        let notes = std::mem::take(&mut tag.notes);
        let history_generation = self.undo_history.fork();
        let replay_epoch = self.undo_history.replay_epoch();
        let setup = self.begin_batch(app);
        let control = Arc::clone(&setup.control);
        let generation = setup.generation;
        let mut batch = Batch {
            verb: verb.to_owned(),
            label: label.to_owned(),
            unit,
            moving,
            kind: BatchKind::User,
            destination,
            total: entries.len(),
            settled: 0,
            cancelled: false,
            done: 0,
            total_units: if unit == ProgressUnit::Members {
                u64::try_from(entries.len()).unwrap_or(u64::MAX)
            } else {
                0
            },
            toast: None,
            timer: None,
            generation,
            control: Arc::clone(&control),
            handles: HashMap::new(),
            paths: HashMap::new(),
            planned: Vec::new(),
            history_label: label.to_owned(),
            history_at: None,
            history_generation,
            redo_epoch: 0,
            replay_epoch,
            job_totals: HashMap::new(),
            job_done: HashMap::new(),
            successes: Vec::new(),
            undo_rename: false,
            undo_create: false,
            restore: false,
            trash: false,
            no_undo: false,
            landed_order: Vec::new(),
            replay: Vec::new(),
            clipboard_generation: self.clipboard_generation_for(tag.clipboard_settle),
            staging,
            tag,
            quiet: false,
            extract: None,
            failures: Vec::new(),
            warnings: Vec::new(),
            stashes: Vec::new(),
            retry: RetryState::Native,
            templates: HashMap::new(),
            retry_pending: Vec::new(),
        };
        batch.warnings.extend(notes);
        let trash_root = self
            .places_environment
            .as_ref()
            .map(|environment| crate::fs::trash::TrashRoot::home(environment.data_home()));
        for entry in entries {
            let PreparedEntry { from, to, mode } = entry;
            batch.planned.push(to.clone());
            let (landing, conflict) = match mode {
                EntryMode::Unique => (Landing::Unique, Conflict::Fail),
                EntryMode::Replace => (Landing::Exact, Conflict::Replace),
                EntryMode::Exact | EntryMode::Pending | EntryMode::Skip => (Landing::Exact, Conflict::Fail),
            };
            let mut job = if moving {
                Job::Move(MoveJob::new(from.clone(), to.clone(), false, landing, conflict))
            } else {
                Job::Copy(CopyJob::new(from.clone(), to.clone(), false, landing, conflict))
            };
            if mode == EntryMode::Replace {
                match &mut job {
                    Job::Move(job) => job.trash_root.clone_from(&trash_root),
                    Job::Copy(job) => job.trash_root.clone_from(&trash_root),
                    _ => {}
                }
            }
            let template = job.clone();
            let handle = self.ops.submit(job, Priority::Visible(0));
            control.push(handle.controls());
            batch.paths.insert(handle.id(), from.clone());
            batch.templates.insert(
                handle.id(),
                PreparedJob { job: template, from, to, replay_index: None, partial_success: false },
            );
            batch.handles.insert(handle.id(), handle);
        }
        batch.timer = Some(setup.timer);
        self.batches.insert(setup.batch_id, batch);
        Ok(())
    }

    /// Submit prepared jobs as one batch.
    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one batch carries its label, unit, mode, jobs, and undo inputs"
    )]
    pub(in crate::shell::runtime) fn start_job_batch(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        jobs: Vec<(Job, PathBuf, PathBuf)>,
        plan: &[UndoStep],
        restore: bool,
        no_undo: bool,
        kind: BatchKind,
        fork_history: bool,
    ) {
        if jobs.is_empty() {
            return;
        }
        let history_generation = if fork_history { self.undo_history.fork() } else { self.undo_history.generation() };
        let replay_epoch = self.undo_history.replay_epoch();
        let setup = self.begin_batch(app);
        let control = Arc::clone(&setup.control);
        let generation = setup.generation;
        let mut batch = Batch {
            verb: verb.to_owned(),
            label: label.to_owned(),
            unit,
            moving,
            kind,
            destination: PathBuf::new(),
            total: jobs.len(),
            settled: 0,
            cancelled: false,
            done: 0,
            total_units: if unit == ProgressUnit::Members { u64::try_from(jobs.len()).unwrap_or(u64::MAX) } else { 0 },
            toast: None,
            timer: None,
            generation,
            control: Arc::clone(&control),
            handles: HashMap::new(),
            paths: HashMap::new(),
            planned: Vec::new(),
            history_label: label.to_owned(),
            history_at: None,
            history_generation,
            redo_epoch: 0,
            replay_epoch,
            job_totals: HashMap::new(),
            job_done: HashMap::new(),
            successes: Vec::new(),
            undo_rename: false,
            undo_create: false,
            restore,
            trash: false,
            no_undo,
            landed_order: Vec::new(),
            replay: Vec::new(),
            clipboard_generation: None,
            staging: None,
            tag: BatchTag::default(),
            quiet: false,
            extract: None,
            failures: Vec::new(),
            warnings: Vec::new(),
            stashes: Vec::new(),
            retry: RetryState::Native,
            templates: HashMap::new(),
            retry_pending: Vec::new(),
        };
        for (index, (job, from, to)) in jobs.into_iter().enumerate() {
            batch.planned.push(to.clone());
            let template = job.clone();
            let handle = self.ops.submit(job, Priority::Visible(0));
            setup.control.push(handle.controls());
            let replay_index = plan.get(index).map(|step| {
                batch.replay.push((handle.id(), step.clone()));
                index
            });
            batch.paths.insert(handle.id(), from.clone());
            batch
                .templates
                .insert(handle.id(), PreparedJob { job: template, from, to, replay_index, partial_success: false });
            batch.handles.insert(handle.id(), handle);
        }
        self.batches.insert(setup.batch_id, batch);
    }
}

#[cfg(test)]
mod tests {
    use super::{BatchTag, PendingConflict, RenamePrep, SubmitError};
    use crate::notify::ProgressUnit;
    use opentui::testing::TestApp;
    use std::path::PathBuf;

    #[test]
    fn a_second_conflict_is_refused_instead_of_overwriting_the_first() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        let mut runtime = runtime.borrow_mut();
        let first = PathBuf::from("/first");
        runtime.pending_entries = Some(PendingConflict::Rename(RenamePrep {
            from: first.clone(),
            to: first.clone(),
            destination: tree.root.clone(),
        }));

        runtime.start_batch(
            &app,
            "Copying",
            "Copy",
            ProgressUnit::Bytes,
            false,
            tree.root.clone(),
            vec![(tree.root.join("a"), tree.root.join("b"))],
            BatchTag::default(),
        );

        match &runtime.pending_entries {
            Some(PendingConflict::Rename(prep)) => assert_eq!(prep.from, first, "the first conflict keeps the slot"),
            _ => panic!("the first conflict must not be overwritten"),
        }
        assert!(runtime.batches.is_empty(), "the refused submission started nothing");
    }

    #[test]
    fn an_empty_batch_is_refused_instead_of_arming_an_unsettleable_toast() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        let mut runtime = runtime.borrow_mut();

        let result = runtime.submit_batch_inner(
            &app,
            "Copying",
            "Copy",
            ProgressUnit::Bytes,
            false,
            tree.root.clone(),
            Vec::new(),
            None,
            BatchTag::default(),
        );

        assert_eq!(result, Err(SubmitError::Empty), "an empty entry list is refused");
        assert!(runtime.batches.is_empty(), "no batch was armed");
    }
}
