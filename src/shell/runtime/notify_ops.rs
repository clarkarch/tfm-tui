//! Operation submission, batch progress, and outcome toasts.
//!
//! ## States
//!
//! - `Clipboard` holds paths marked for copy or move.
//! - `Batch` owns one user operation's jobs, counters, failures, and its
//!   delayed progress toast.
//! - `BatchControl` fans pause, resume, and cancel out to every job.
//!
//! ## Invariants
//!
//! - A progress toast starts only after the operation ran 400 ms.
//! - A settled batch always pushes one plain outcome toast.
//! - A cancelled batch sends no desktop notice.
//! - Byte counters accumulate per job, so one job's total is never counted as
//!   another job's progress.
//! - A partial failure names the first surviving path.
//! - The batch drops when its last job settles.

#![allow(clippy::indexing_slicing, reason = "path lists are checked non-empty before indexing")]

use super::{RuntimeEvent, ShellRuntime};
use crate::fs::location::Location;
use crate::notify::model::ProgressControl;
use crate::notify::text::{items, path_name};
use crate::notify::{
    DesktopOutcome, Level, ProgressEvent, ProgressOutcome, ProgressStart, ProgressUnit, ToastDraft, ToastId,
};
use crate::ops::{
    Conflict, CopyJob, CreateJob, CreateKind as OpCreateKind, DeleteJob, Guard, Job, Landing, MoveJob, OpControls,
    OpEvent, OpHandle, OpId, Outcome, RestoreJob, TrashJob, UndoStep,
};
use crate::shell::inline_edit::{CreateKind, InlineEdit};
use crate::shell::state::ShellEvent;
use crate::sys;
use crate::work::Priority;
use opentui::app::TimerId;
use opentui::prelude::{App, Cx};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Where the browser currently points for operation guarantees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OperationPlace {
    Real,
    Virtual,
    Trash,
}
#[derive(Debug)]
pub(super) struct Clipboard {
    paths: Vec<PathBuf>,
    moving: bool,
    generation: u64,
}

impl Clipboard {
    pub(super) fn len(&self) -> usize {
        self.paths.len()
    }
}

/// The controls every job in one batch shares.
#[derive(Debug, Default)]
struct BatchControl {
    jobs: Mutex<Vec<Arc<OpControls>>>,
    paused: AtomicBool,
}

impl BatchControl {
    fn push(&self, controls: Arc<OpControls>) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(controls);
        }
    }
}

impl ProgressControl for BatchControl {
    fn pause(&self) {
        self.paused.store(true, Ordering::Release);
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                job.pause();
            }
        }
    }

    fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                job.resume();
            }
        }
    }

    fn cancel(&self) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                job.cancel();
            }
        }
    }

    fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
}

/// What owns one batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BatchKind {
    /// A fresh user operation with undo registration.
    User,
    /// An undo replay that registers redo.
    Undo,
    /// A redo replay that registers undo.
    Redo,
}

/// What owns one batch's landed entries for undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum LandingPolicy {
    /// A transfer: moves register `MoveLanded`, copies `CopyLanded`.
    #[default]
    Transfer,
    /// An archive landing: every landed entry is removed on undo.
    Extracted,
    /// A created archive: it is removed on undo.
    Compressed,
}

/// One private directory or temp an archive operation owns.
#[derive(Debug, Clone)]
pub(super) enum StageSource {
    /// A stage directory, renamed to the kept shape on a partial landing.
    Stage(PathBuf),
    /// One file member's temp sibling in the destination.
    Temp(PathBuf),
}

/// The per-batch facts an archive operation adds.
#[derive(Debug, Clone, Default)]
pub(super) struct BatchTag {
    /// How landed entries become undo steps.
    pub(super) policy: LandingPolicy,
    /// The stages or temps the batch cleans up.
    pub(super) stages: Vec<StageSource>,
    /// Extras the final summary appends, such as skipped member counts.
    pub(super) notes: Vec<String>,
    /// Whether the inactive pane must refresh too after the batch settles.
    pub(super) refresh_other: bool,
}

impl BatchTag {
    /// A tag for a batch that lands an extraction.
    pub(super) const fn extracted(stages: Vec<StageSource>) -> Self {
        Self { policy: LandingPolicy::Extracted, stages, notes: Vec::new(), refresh_other: false }
    }

    /// A tag for a batch that created one archive.
    pub(super) const fn compressed() -> Self {
        Self { policy: LandingPolicy::Compressed, stages: Vec::new(), notes: Vec::new(), refresh_other: false }
    }

    /// A tag for a cross-pane transfer that refreshes both panes.
    pub(super) const fn cross_pane() -> Self {
        Self { policy: LandingPolicy::Transfer, stages: Vec::new(), notes: Vec::new(), refresh_other: true }
    }
}

/// The staged inputs of one extraction prelude, waiting to land.
#[derive(Debug)]
pub(super) struct ExtractBatch {
    /// Where the stage entries land.
    pub(super) destination: PathBuf,
    /// Each staged path, with the final path for a temp file member.
    pub(super) sources: Vec<(PathBuf, Option<PathBuf>)>,
    /// Members delivered to every stage.
    pub(super) members: u64,
    /// Members skipped or failed across every stage.
    pub(super) skipped: u64,
}

/// How one prepared entry lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryMode {
    /// Land only when still free.
    Exact,
    /// Stash the victim first.
    Replace,
    /// Land at a fresh `(copy)` name.
    Unique,
    /// Ask the user.
    Pending,
    /// Drop the entry.
    Skip,
}

/// One prepared transfer entry.
#[derive(Debug, Clone)]
pub(super) struct PreparedEntry {
    pub(super) from: PathBuf,
    pub(super) to: PathBuf,
    pub(super) mode: EntryMode,
}

/// The collision answer scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names, reason = "the suffixed name is the batch-wide scope")]
pub(super) enum ConflictPolicy {
    /// Replace the rest.
    ReplaceAll,
    /// Keep both for the rest.
    KeepBothAll,
    /// Skip the rest.
    SkipAll,
}

/// A transfer waiting on collision answers.
#[derive(Debug)]
pub(super) struct TransferPrep {
    pub(super) verb: String,
    pub(super) label: String,
    pub(super) unit: ProgressUnit,
    pub(super) moving: bool,
    pub(super) destination: PathBuf,
    pub(super) entries: Vec<PreparedEntry>,
    pub(super) current: usize,
    pub(super) policy: Option<ConflictPolicy>,
    pub(super) claimed: Vec<PathBuf>,
    pub(super) tag: BatchTag,
}

/// A rename waiting on one collision answer.
#[derive(Debug)]
pub(super) struct RenamePrep {
    pub(super) from: PathBuf,
    pub(super) to: PathBuf,
    pub(super) destination: PathBuf,
}

/// One pending collision interaction.
#[derive(Debug)]
pub(super) enum PendingConflict {
    /// A paste or duplicate.
    Transfer(TransferPrep),
    /// A rename.
    Rename(RenamePrep),
}
/// One running user operation.
#[allow(clippy::struct_excessive_bools, reason = "moving and cancelled are independent batch facts")]
pub(super) struct Batch {
    verb: String,
    label: String,
    unit: ProgressUnit,
    moving: bool,
    kind: BatchKind,
    destination: PathBuf,
    total: usize,
    settled: usize,
    cancelled: bool,
    done: u64,
    total_units: u64,
    toast: Option<ToastId>,
    timer: Option<TimerId>,
    generation: u64,
    control: Arc<BatchControl>,
    handles: HashMap<OpId, OpHandle>,
    paths: HashMap<OpId, PathBuf>,
    planned: Vec<PathBuf>,
    history_generation: u64,
    /// The fork epoch captured by the undo that started this replay.
    redo_epoch: u64,
    /// The replay epoch captured when a fresh batch was submitted.
    replay_epoch: u64,
    job_totals: HashMap<OpId, u64>,
    job_done: HashMap<OpId, u64>,
    successes: Vec<PathBuf>,
    pub(super) undo_rename: bool,
    pub(super) undo_create: bool,
    failures: Vec<(PathBuf, String)>,
    restore: bool,
    trash: bool,
    no_undo: bool,
    landed_order: Vec<(OpId, PathBuf, crate::fs::identity::FileId)>,
    /// Each job's planned inverse, paired by job index.
    pub(super) replay: Vec<(OpId, UndoStep)>,
    warnings: Vec<String>,
    stashes: Vec<(PathBuf, PathBuf)>,
    clipboard_generation: Option<u64>,
    /// The drop staging directory this batch removes when it finishes.
    pub(super) staging: Option<PathBuf>,
    /// The landing policy and the stages this batch owns.
    pub(super) tag: BatchTag,
    /// An extraction prelude settles its progress but pushes no summary.
    quiet: bool,
    /// The staged inputs of an extraction prelude.
    pub(super) extract: Option<ExtractBatch>,
}

impl Batch {
    /// Cancel the delayed progress toast timer, when one is armed.
    pub(super) fn cancel_timer(&mut self, app: &App) {
        if let Some(timer) = self.timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Pause every job in the batch.
    #[cfg(test)]
    pub(super) fn pause(&self) {
        self.control.pause();
    }

    /// Resume every job in the batch.
    #[cfg(test)]
    pub(super) fn resume(&self) {
        self.control.resume();
    }

    /// The progress counters, for direct invariant checks.
    #[cfg(test)]
    pub(super) const fn units(&self) -> (u64, u64) {
        (self.done, self.total_units)
    }

    /// Any live job id, for direct progress checks.
    #[cfg(test)]
    pub(super) fn any_handle(&self) -> Option<OpId> {
        self.handles.keys().next().copied()
    }
}

impl ShellRuntime {
    /// Cancel every running batch, as the progress toast cancel control does.
    #[cfg(test)]
    pub(super) fn cancel_all_batches(&mut self) {
        for batch in self.batches.values() {
            batch.control.cancel();
        }
    }

    /// Trash outside the Trash, or delete forever inside it.
    pub(super) fn trash_or_delete(&mut self, cx: &mut Cx<'_>) {
        if self.refuse_archive_write(cx.app(), "Trash") {
            return;
        }
        match self.operation_place() {
            OperationPlace::Trash => self.delete_forever_selection(cx),
            OperationPlace::Virtual => self.push_info(cx.app(), "Can't trash: this place is read-only."),
            OperationPlace::Real => self.trash_selection(cx.app()),
        }
    }

    pub(super) fn mark_clipboard(&mut self, app: &App, moving: bool) {
        if self.refuse_archive_write(app, if moving { "Cut" } else { "Copy" }) {
            return;
        }
        let paths = self.operation_paths(app);
        if paths.is_empty() {
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let count = paths.len();
        let verb = if moving { "Cut" } else { "Copied" };
        self.next_clipboard = self.next_clipboard.wrapping_add(1);
        let generation = self.next_clipboard;
        self.clipboard = Some(Clipboard { paths, moving, generation });
        self.push_info(app, &format!("{verb} {}; press ctrl+v to paste.", items(count)));
    }

    /// Paste the marked paths into the open folder.
    pub(super) fn paste_clipboard(&mut self, app: &App) {
        if self.refuse_archive_write(app, "Paste") {
            return;
        }
        if !self.require_real(app, "Paste") {
            return;
        }
        let Some(clipboard) = self.clipboard.as_ref() else {
            self.push_info(app, "Can't paste: copy or cut a selection first.");
            return;
        };
        let Some(destination) = self.directory() else {
            self.push_info(app, "Can't paste: open a folder first.");
            return;
        };
        let moving = clipboard.moving;
        let sources = clipboard.paths.clone();
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let Some(name) = from.file_name().map(ToOwned::to_owned) else {
                continue;
            };
            let target = destination.join(name);
            entries.push((from, target));
        }
        if entries.is_empty() {
            self.push_info(app, "Can't paste: the copied items have no names.");
            return;
        }
        self.start_batch(
            app,
            if moving { "Moving" } else { "Copying" },
            if moving { "Move" } else { "Copy" },
            if moving { ProgressUnit::Members } else { ProgressUnit::Bytes },
            moving,
            destination,
            entries,
            BatchTag::default(),
        );
    }

    /// Copy or move the active selection into the other pane's folder.
    ///
    /// The shared transfer path carries the conflict dialog, progress, and undo;
    /// only the destination differs from a paste. Virtual, archive, and Trash
    /// sources or destinations are refused with one notice.
    pub(super) fn transfer_to_other_pane(&mut self, app: &App, moving: bool) {
        let verb = if moving { "Move" } else { "Copy" };
        if !self.layout.split_visible() {
            self.push_info(app, &format!("Can't {verb}: turn on dual pane first."));
            return;
        }
        if self.refuse_archive_write(app, verb) || !self.require_real(app, verb) {
            return;
        }
        let other = self.active_side().other();
        let destination = match self.pane(other).tabs.browser().location() {
            Location::Directory(path) if !self.is_trash_path(path) => path.clone(),
            Location::Directory(_) => {
                self.push_info(app, &format!("Can't {verb}: the other pane is in the Trash."));
                return;
            }
            Location::Recent | Location::Starred | Location::Archive { .. } => {
                self.push_info(app, &format!("Can't {verb}: the other pane is not a folder."));
                return;
            }
        };
        let sources = self.operation_paths(app);
        if sources.is_empty() {
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            if moving
                && (from == destination
                    || from.parent() == Some(destination.as_path())
                    || crate::ops::is_within_or_equal(&from, &destination))
            {
                continue;
            }
            let Some(name) = from.file_name().map(ToOwned::to_owned) else {
                continue;
            };
            entries.push((from, destination.join(name)));
        }
        if entries.is_empty() {
            self.push_info(app, "Nothing to do: the selection is already in that folder.");
            return;
        }
        self.start_batch(
            app,
            if moving { "Moving" } else { "Copying" },
            if moving { "Move" } else { "Copy" },
            if moving { ProgressUnit::Members } else { ProgressUnit::Bytes },
            moving,
            destination,
            entries,
            BatchTag::cross_pane(),
        );
    }

    /// Copy the selection beside itself with duplicate names.
    pub(super) fn duplicate_selection(&mut self, app: &App) {
        if self.refuse_archive_write(app, "Duplicate") {
            return;
        }
        if !self.require_real(app, "Duplicate") {
            return;
        }
        let sources = self.operation_paths(app);
        if sources.is_empty() {
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let (Some(parent), Some(name)) = (from.parent(), from.file_name()) else {
                continue;
            };
            let target = parent.join(name);
            let target = unique_path(&target, "copy");
            entries.push((from, target));
        }
        let destination = entries.first().and_then(|(_, path)| path.parent().map(Path::to_path_buf));
        let Some(destination) = destination else {
            self.push_info(app, "Can't duplicate: the selection has no destination folder.");
            return;
        };
        self.start_batch(
            app,
            "Copying",
            "Duplicate",
            ProgressUnit::Bytes,
            false,
            destination,
            entries,
            BatchTag::default(),
        );
    }

    /// Move the selection to the user Trash.
    pub(super) fn trash_selection(&mut self, app: &App) {
        if self.operation_place() == OperationPlace::Virtual {
            self.push_info(app, "Can't trash: Recent and Starred are read-only.");
            return;
        }
        let sources = self.operation_paths(app);
        self.trash_paths(app, sources, None);
    }

    /// Move explicit sources to the user Trash.
    pub(super) fn trash_paths(&mut self, app: &App, sources: Vec<PathBuf>, staging: Option<PathBuf>) {
        let mut staging = staging;
        if sources.is_empty() {
            if let Some(staging) = staging.take() {
                remove_staging(&staging);
            }
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let Some(environment) = self.places_environment.as_ref() else {
            if let Some(staging) = staging.take() {
                remove_staging(&staging);
            }
            self.push_error(app, "Couldn't trash: the home folder is not set.");
            return;
        };
        let data_home = environment.data_home().to_path_buf();
        let home = environment.home().to_path_buf();
        let table = sys::mounts::MountTable::read().unwrap_or_default();
        let mut batches: Vec<(crate::fs::trash::TrashRoot, PathBuf)> = Vec::new();
        for from in sources {
            let place = crate::fs::trash::resolve_place(&home, &table, &from);
            if matches!(place, crate::fs::trash::TrashPlace::Network) {
                self.push_error(app, &format!("Couldn't trash {}: it is on a network drive.", path_name(&from)));
                continue;
            }
            let root = crate::fs::trash::resolve_root(&data_home, &place);
            batches.push((root, from));
        }
        if batches.is_empty() {
            if let Some(staging) = staging.take() {
                remove_staging(&staging);
            }
            return;
        }
        let destination =
            batches.first().map_or_else(|| data_home.join("Trash").join("files"), |(root, _)| root.files.clone());
        let history_generation = self.undo_history.fork();
        let replay_epoch = self.undo_history.replay_epoch();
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
        let mut batch = Batch {
            verb: "Deleting".to_owned(),
            label: "Trash".to_owned(),
            unit: ProgressUnit::Members,
            moving: true,
            kind: BatchKind::User,
            destination,
            total: batches.len(),
            settled: 0,
            cancelled: false,
            done: 0,
            total_units: u64::try_from(batches.len()).unwrap_or(u64::MAX),
            toast: None,
            timer: None,
            generation,
            control: Arc::clone(&control),
            handles: HashMap::new(),
            paths: HashMap::new(),
            planned: Vec::new(),
            history_generation,
            redo_epoch: 0,
            replay_epoch,
            job_totals: HashMap::new(),
            job_done: HashMap::new(),
            successes: Vec::new(),
            undo_rename: false,
            undo_create: false,
            restore: false,
            trash: true,
            no_undo: false,
            landed_order: Vec::new(),
            replay: Vec::new(),
            clipboard_generation: None,
            staging,
            tag: BatchTag::default(),
            quiet: false,
            extract: None,
            failures: Vec::new(),
            warnings: Vec::new(),
            stashes: Vec::new(),
        };
        for (root, from) in batches {
            let handle = self.ops.submit(Job::Trash(TrashJob::new(from.clone(), root)), Priority::Visible(0));
            control.push(handle.controls());
            batch.paths.insert(handle.id(), from);
            batch.handles.insert(handle.id(), handle);
        }
        batch.timer = Some(timer);
        self.batches.insert(batch_id, batch);
    }

    /// Move a dropped payload into one destination folder.
    pub(super) fn move_into(&mut self, app: &App, destination: PathBuf, payload: &crate::dnd::Payload) {
        self.drop_into(app, destination, payload, true);
    }

    /// Copy a dropped payload into one destination folder.
    pub(super) fn copy_into(&mut self, app: &App, destination: PathBuf, payload: &crate::dnd::Payload) {
        self.drop_into(app, destination, payload, false);
    }

    /// Submit one self-drop as a move or a copy batch, after the shared guards.
    ///
    /// A move skips a source already directly in the destination and one that
    /// contains it: neither can land as a move, and both read as "already here"
    /// rather than as the ops ancestor failure. A copy keeps both, so a
    /// duplicate and a nested copy are still possible.
    fn drop_into(&mut self, app: &App, destination: PathBuf, payload: &crate::dnd::Payload, moving: bool) {
        let is_dir = sys::stat::lstat(&destination).is_ok_and(|stat| sys::stat::is_dir(&stat));
        if !is_dir {
            self.push_info(app, "Can't drop: the target is not a folder.");
            return;
        }
        let Some((home, data_home)) = self
            .places_environment
            .as_ref()
            .map(|environment| (environment.home().to_path_buf(), environment.data_home().to_path_buf()))
        else {
            self.push_error(app, "Couldn't move: the home folder is not set.");
            return;
        };
        let table = sys::mounts::MountTable::read().unwrap_or_default();
        if crate::fs::trash::is_in_trash_files(&home, &data_home, &table, &destination) {
            self.push_info(app, "Can't move into the Trash: choose a folder outside it.");
            return;
        }
        let mut entries = Vec::new();
        for from in payload.paths() {
            if moving
                && (from == destination
                    || from.parent() == Some(destination.as_path())
                    || crate::ops::is_within_or_equal(&from, &destination))
            {
                continue;
            }
            let Some(name) = from.file_name().map(ToOwned::to_owned) else {
                continue;
            };
            entries.push((from, destination.join(name)));
        }
        if entries.is_empty() {
            self.push_info(app, "Nothing to do: the selection is already in this folder.");
            return;
        }
        if moving {
            self.start_batch(
                app,
                "Moving",
                "Move",
                ProgressUnit::Members,
                true,
                destination,
                entries,
                BatchTag::default(),
            );
        } else {
            self.start_batch(
                app,
                "Copying",
                "Copy",
                ProgressUnit::Bytes,
                false,
                destination,
                entries,
                BatchTag::default(),
            );
        }
    }

    /// Submit one already-resolved drop as a copy batch.
    ///
    /// The staging directory, when there is one, moves into the batch so only
    /// its last settle removes it.
    pub(super) fn drop_paths(
        &mut self,
        app: &App,
        destination: PathBuf,
        entries: Vec<(PathBuf, PathBuf)>,
        staging: Option<PathBuf>,
    ) {
        let prepared =
            entries.into_iter().map(|(from, to)| PreparedEntry { from, to, mode: EntryMode::Exact }).collect();
        self.submit_batch_inner(
            app,
            "Copying",
            "Drop",
            ProgressUnit::Bytes,
            false,
            destination,
            prepared,
            staging,
            BatchTag::default(),
        );
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one batch carries its labels, unit, mode, destination, and entries"
    )]
    pub(super) fn start_batch(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        destination: PathBuf,
        entries: Vec<(PathBuf, PathBuf)>,
        tag: BatchTag,
    ) {
        let mut claimed: Vec<PathBuf> = self.batches.values().flat_map(|batch| batch.planned.iter().cloned()).collect();
        if let Some(PendingConflict::Transfer(prep)) = &self.pending_entries {
            claimed.extend(prep.claimed.iter().cloned());
            claimed.extend(prep.entries.iter().map(|entry| entry.to.clone()));
        }
        let mut prepared = Vec::with_capacity(entries.len());
        for (from, to) in entries {
            let (to, mode) = if !moving && from == to {
                let fresh = unique_path_claimed(&from, &claimed);
                claimed.push(fresh.clone());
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
    pub(super) fn open_next_conflict(&mut self, app: &App) {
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
    pub(super) fn answer_conflict(&mut self, cx: &mut Cx<'_>, choice: crate::shell::dialog::ConflictChoice) {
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
            prep.claimed.push(entry.to.clone());
        }
        entry.mode = mode;
    }

    fn submit_batch_with_rename(&mut self, app: &App, prep: RenamePrep, mode: EntryMode) {
        let mut entry = PreparedEntry { from: prep.from, to: prep.to, mode };
        if mode == EntryMode::Unique {
            entry.to = unique_path(&entry.to, "copy");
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
    pub(super) fn submit_batch(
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
        self.submit_batch_inner(app, verb, label, unit, moving, destination, entries, None, tag);
    }

    #[allow(clippy::too_many_arguments, reason = "one batch carries its label, unit, mode, destination, and entries")]
    fn submit_batch_inner(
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
    ) {
        let notes = std::mem::take(&mut tag.notes);
        let history_generation = self.undo_history.fork();
        let replay_epoch = self.undo_history.replay_epoch();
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
        let clipboard_generation = self.clipboard.as_ref().map(|clipboard| clipboard.generation);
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
            clipboard_generation,
            staging,
            tag,
            quiet: false,
            extract: None,
            failures: Vec::new(),
            warnings: Vec::new(),
            stashes: Vec::new(),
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
                Job::Move(MoveJob::new(from.clone(), to, false, landing, conflict))
            } else {
                Job::Copy(CopyJob::new(from.clone(), to, false, landing, conflict))
            };
            if mode == EntryMode::Replace {
                match &mut job {
                    Job::Move(job) => job.trash_root.clone_from(&trash_root),
                    Job::Copy(job) => job.trash_root.clone_from(&trash_root),
                    _ => {}
                }
            }
            let handle = self.ops.submit(job, Priority::Visible(0));
            control.push(handle.controls());
            batch.paths.insert(handle.id(), from);
            batch.handles.insert(handle.id(), handle);
        }
        batch.timer = Some(timer);
        self.batches.insert(batch_id, batch);
    }

    /// Submit prepared jobs as one batch.
    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one batch carries its label, unit, mode, jobs, and undo inputs"
    )]
    pub(super) fn start_job_batch(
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
        };
        for (index, (job, from, to)) in jobs.into_iter().enumerate() {
            batch.planned.push(to);
            let handle = self.ops.submit(job, Priority::Visible(0));
            control.push(handle.controls());
            if let Some(step) = plan.get(index) {
                batch.replay.push((handle.id(), step.clone()));
            }
            batch.paths.insert(handle.id(), from);
            batch.handles.insert(handle.id(), handle);
        }
        batch.timer = Some(timer);
        self.batches.insert(batch_id, batch);
    }

    /// Handle one operation event.
    pub(super) fn handle_op(&mut self, app: &App, event: &OpEvent) {
        match event {
            OpEvent::Progress { id, copied, total, unit } => {
                if !self.command_jobs.contains_key(id) {
                    self.batch_progress(app, *id, *copied, *total, *unit);
                }
            }
            OpEvent::Settled { id, outcome } => {
                if self.command_jobs.contains_key(id) {
                    self.command_settled(app, *id, outcome.clone());
                } else if self.pending_create.as_ref().is_some_and(|(create_id, _, _)| create_id == id) {
                    self.create_settled(app, *id, outcome.clone());
                } else {
                    self.batch_settled(app, *id, outcome.clone());
                }
            }
            OpEvent::CommandOutput { id, stdout, stderr } => {
                if let Some(label) = self.command_jobs.get(id).cloned() {
                    let body = if stdout.trim().is_empty() { stderr.clone() } else { stdout.clone() };
                    self.push_command_output(app, &label, body.trim_end());
                }
            }
            OpEvent::Landed { id, path, identity } => {
                if let Some(batch_id) = id_batch(&self.batches, *id).ok()
                    && let Some(batch) = self.batches.get_mut(&batch_id)
                {
                    batch.landed_order.push((*id, path.clone(), *identity));
                }
            }
            OpEvent::Staged { id, stage, final_path, members, skipped } => {
                if let Some(batch_id) = id_batch(&self.batches, *id).ok()
                    && let Some(batch) = self.batches.get_mut(&batch_id)
                    && let Some(extract) = &mut batch.extract
                {
                    extract.sources.push((stage.clone(), final_path.clone()));
                    extract.members = extract.members.saturating_add(*members);
                    extract.skipped = extract.skipped.saturating_add(*skipped);
                }
            }
            OpEvent::Started { .. } => {}
            OpEvent::VictimStashed { id, original, trashed } => {
                if let Some(batch) =
                    self.batches.values_mut().find(|batch| batch.handles.values().any(|handle| handle.id() == *id))
                {
                    batch.stashes.push((original.clone(), trashed.clone()));
                }
            }
        }
    }

    fn command_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some(label) = self.command_jobs.remove(&id) else {
            return;
        };
        match outcome {
            Outcome::Done => self.push_success(app, &format!("Ran '{label}'.")),
            Outcome::Cancelled => self.push_info(app, &format!("Cancelled '{label}'.")),
            Outcome::TimedOut => {
                self.push_error(app, &format!("'{label}' timed out and was stopped."));
            }
            Outcome::Skipped => self.push_info(app, &format!("'{label}' was skipped.")),
            Outcome::Partial(message) | Outcome::Failed(message) => {
                self.push_error(app, &format!("Couldn't run '{label}': {}", ended(&message)));
            }
        }
    }

    /// Start the delayed progress toast for one batch.
    pub(super) fn handle_op_toast_due(&mut self, app: &App, batch_id: u64, generation: u64) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        if batch.generation != generation || batch.toast.is_some() {
            return;
        }
        batch.timer = None;
        let total = (batch.total_units > 0).then_some(batch.total_units);
        let (toast, effects) = self.notify.progress_started(ProgressStart {
            verb: batch.verb.clone(),
            unit: batch.unit,
            total,
            control: {
                #[allow(
                    clippy::as_conversions,
                    reason = "one batch control coerces to the trait object the API stores"
                )]
                let control = Arc::clone(&batch.control) as Arc<dyn ProgressControl>;
                control
            },
            width,
            height,
            measure: &measure,
        });
        batch.toast = Some(toast);
        // Paint the starting count too, so the bar always names its total even
        // before the first member settles.
        let effects = {
            let mut next = effects;
            next.extend(self.notify.progress(toast, ProgressEvent::Counted { done: batch.done, total }, &measure));
            next
        };
        self.apply_toast_effects(app, effects);
    }

    #[allow(clippy::needless_pass_by_value, reason = "one settled outcome owns its message")]
    fn create_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some((_, placeholder, kind)) = self.pending_create.take_if(|(create_id, _, _)| *create_id == id) else {
            return;
        };
        match outcome {
            Outcome::Done => {
                // The placeholder is new on disk, so the projection must read it
                // before the row can carry the editor.
                self.apply_browser_event(app, crate::browser::Event::Refresh);
                let edit = InlineEdit::create(
                    placeholder.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf),
                    kind,
                    placeholder.clone(),
                    placeholder.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
                );
                for effect in self.state.transition(ShellEvent::OpenInlineEdit { edit, path: placeholder }) {
                    self.apply_effect(app, effect);
                }
            }
            _ => self.push_error(app, "Couldn't create the item."),
        }
    }

    pub(super) fn batch_progress(
        &mut self,
        app: &App,
        id: OpId,
        copied: u64,
        total: u64,
        op_unit: crate::ops::ProgressUnit,
    ) {
        let measure = |text: &str| super::super::label::width_of(app, text);
        let unit = match op_unit {
            crate::ops::ProgressUnit::Bytes => ProgressUnit::Bytes,
            crate::ops::ProgressUnit::Members => ProgressUnit::Members,
        };
        let Some(batch_id) = id_batch(&self.batches, id).ok() else {
            return;
        };
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        // A member batch already totals its members and counts each once when
        // it settles, so a job's own progress (bytes or a repeated member)
        // must not count it again.
        if unit != batch.unit || batch.unit == ProgressUnit::Members {
            return;
        }
        let previous_total = batch.job_totals.get(&id).copied().unwrap_or(0);
        if total > previous_total {
            batch.total_units = batch.total_units.saturating_add(total - previous_total);
            batch.job_totals.insert(id, total);
        }
        let previous = batch.job_done.get(&id).copied().unwrap_or(0);
        if copied > previous {
            batch.done = batch.done.saturating_add(copied - previous);
            batch.job_done.insert(id, copied);
        }
        if let Some(toast) = batch.toast {
            let done = batch.done;
            let total = (batch.total_units > 0).then_some(batch.total_units);
            let effects = self.notify.progress(toast, ProgressEvent::Counted { done, total }, &measure);
            self.apply_toast_effects(app, effects);
        }
    }

    fn batch_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some(batch_id) = self.batches.iter().find(|(_, batch)| batch.handles.contains_key(&id)).map(|(id, _)| *id)
        else {
            return;
        };
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        batch.handles.remove(&id);
        batch.settled = batch.settled.saturating_add(1);
        let path = batch.paths.get(&id).cloned().unwrap_or_default();
        // Select where the job actually landed. A unique landing differs from
        // the planned source path, and only the landing exists after refresh.
        let kept = batch
            .landed_order
            .iter()
            .rev()
            .find(|(landed_id, ..)| *landed_id == id)
            .map_or_else(|| path.clone(), |(_, landed, _)| landed.clone());
        match outcome {
            Outcome::Done => {
                batch.successes.push(kept);
                if batch.unit == ProgressUnit::Members {
                    batch.done = batch.done.saturating_add(1);
                }
            }
            Outcome::Cancelled => batch.cancelled = true,
            Outcome::Skipped => {}
            Outcome::Partial(message) => {
                batch.successes.push(kept);
                batch.warnings.push(message);
            }
            Outcome::TimedOut => batch.failures.push((path, "It took too long and was stopped.".to_owned())),
            Outcome::Failed(error) => {
                batch.failures.push((path, error));
            }
        }
        if batch.settled < batch.total {
            return;
        }
        let landing = if batch.extract.is_some() && !batch.cancelled && batch.failures.is_empty() {
            batch.quiet = true;
            batch.extract.take()
        } else {
            None
        };
        self.finish_batch(app, batch_id);
        if let Some(extract) = landing {
            self.begin_landing(app, extract);
        }
    }

    #[allow(clippy::too_many_lines, reason = "one settlement derives the toast, history, and progress together")]
    fn finish_batch(&mut self, app: &App, batch_id: u64) {
        let Some(mut batch) = self.batches.remove(&batch_id) else {
            return;
        };
        if let Some(staging) = batch.staging.take() {
            remove_staging(&staging);
        }
        // A prelude that never handed its stages to a landing batch cleans
        // them here, so a cancel or a failed extraction leaves nothing.
        if let Some(extract) = batch.extract.take() {
            let stages = extract
                .sources
                .into_iter()
                .map(|(path, final_path)| match final_path {
                    Some(_) => StageSource::Temp(path),
                    None => StageSource::Stage(path),
                })
                .collect();
            let _ = clean_stages(stages, false);
        }
        // A partial archive landing keeps its stage so no extracted member is
        // lost; a cancel or a clean finish removes it. A kept stage carries the
        // shape the sweep never removes.
        let keep_stages =
            !batch.cancelled && !batch.failures.is_empty() && batch.tag.policy == LandingPolicy::Extracted;
        let kept_stages = clean_stages(std::mem::take(&mut batch.tag.stages), keep_stages);
        if !batch.no_undo {
            match batch.kind {
                BatchKind::User => {
                    let mut steps = Vec::new();
                    let mut stashes = std::mem::take(&mut batch.stashes);
                    for (id, path, identity) in &batch.landed_order {
                        // A replaced entry records its stash before the landing. Undo walks the
                        // steps backwards, so the copy is deleted before the victim returns to
                        // the same name.
                        if let Some(index) = stashes.iter().position(|(original, _)| original == path) {
                            let (original, trashed) = stashes.remove(index);
                            if let Ok(stat) = sys::stat::lstat(&trashed) {
                                steps.push(UndoStep::VictimStashed {
                                    trash_name: trashed,
                                    original,
                                    identity: crate::fs::identity::FileId::from_stat(&stat),
                                });
                            }
                        }
                        let source = batch.paths.get(id).cloned().unwrap_or_default();
                        let step = if matches!(batch.tag.policy, LandingPolicy::Extracted | LandingPolicy::Compressed) {
                            UndoStep::Extracted { path: path.clone(), identity: *identity }
                        } else if batch.restore {
                            UndoStep::Restored { original: path.clone(), trash_name: source, identity: *identity }
                        } else if batch.trash {
                            UndoStep::Trashed { original: source, trash_name: path.clone(), identity: *identity }
                        } else if batch.undo_create {
                            let kind = match sys::stat::lstat(path) {
                                Ok(stat) if sys::stat::is_dir(&stat) => OpCreateKind::Folder,
                                _ => OpCreateKind::File,
                            };
                            UndoStep::Created { path: path.clone(), identity: *identity, kind }
                        } else if batch.undo_rename {
                            UndoStep::Renamed { from: source, to: path.clone(), identity: *identity }
                        } else if batch.moving {
                            UndoStep::MoveLanded { from: source, to: path.clone(), identity: *identity }
                        } else {
                            let source_identity = sys::stat::lstat(&source)
                                .ok()
                                .map(|stat| crate::fs::identity::FileId::from_stat(&stat));
                            UndoStep::CopyLanded {
                                from: source,
                                path: path.clone(),
                                identity: *identity,
                                source_identity,
                            }
                        };
                        steps.push(step);
                    }
                    // A stash whose landing never happened still restores.
                    for (original, trashed) in &stashes {
                        if let Ok(stat) = sys::stat::lstat(trashed) {
                            steps.push(UndoStep::VictimStashed {
                                trash_name: trashed.clone(),
                                original: original.clone(),
                                identity: crate::fs::identity::FileId::from_stat(&stat),
                            });
                        }
                    }
                    if !steps.is_empty() {
                        let _ = self.undo_history.register_at(
                            batch.history_generation,
                            crate::ops::UndoBatch::new(steps),
                            batch.replay_epoch,
                        );
                    }
                }
                BatchKind::Undo | BatchKind::Redo => {
                    // The replay plan survives even when no entry landed, so a
                    // fully failed replay can still register its inverse. A landing
                    // refreshes the planned path and identity with what settled.
                    let landed: HashMap<OpId, (PathBuf, crate::fs::identity::FileId)> = batch
                        .landed_order
                        .iter()
                        .map(|(id, path, identity)| (*id, (path.clone(), *identity)))
                        .collect();
                    let mut replay: Vec<UndoStep> = batch
                        .replay
                        .iter()
                        .filter_map(|(id, planned)| {
                            if batch.cancelled && !landed.contains_key(id) {
                                return None;
                            }
                            Some(match landed.get(id) {
                                Some((path, identity)) => {
                                    if batch.kind == BatchKind::Undo {
                                        refresh_undo_plan(planned.clone(), path.clone(), *identity)
                                    } else {
                                        refresh_step(planned.clone(), path.clone(), *identity)
                                    }
                                }
                                None => planned.clone(),
                            })
                        })
                        .collect();
                    // An archive step has no redo: it is dropped from the redo
                    // plan, and the plan and jobs stay in lockstep because the
                    // redo dispatch skips it too.
                    replay.retain(|step| !matches!(step, UndoStep::Extracted { .. }));
                    if batch.kind == BatchKind::Undo {
                        replay.reverse();
                        let _ = self.undo_history.register_redo(
                            batch.history_generation,
                            crate::ops::UndoBatch::new(replay),
                            batch.redo_epoch,
                        );
                    } else {
                        let _ =
                            self.undo_history.register(batch.history_generation, crate::ops::UndoBatch::new(replay));
                    }
                }
            }
        }
        // A settled batch reloads the projection and carries the selection to the
        // landed destinations, including the survivors of a cancel.
        if !batch.successes.is_empty() {
            let landed = batch.successes.clone();
            self.apply_browser_event(app, crate::browser::Event::Refresh);
            self.apply_browser_event(app, crate::browser::Event::SetSelection(landed));
            if batch.tag.refresh_other {
                let other = self.active_side().other();
                self.in_pane(app, other, true, |this| {
                    this.apply_browser_event(app, crate::browser::Event::Refresh);
                });
            }
        }
        if let Some(timer) = batch.timer.take() {
            app.cancel_timer(timer);
        }
        let (width, height) = (app.size().0, app.size().1);
        let measure = |text: &str| super::super::label::width_of(app, text);
        let progress_outcome = if batch.cancelled {
            ProgressOutcome::Cancelled
        } else if batch.failures.is_empty() {
            ProgressOutcome::Done
        } else {
            ProgressOutcome::Failed
        };
        if let Some(toast) = batch.toast {
            let effects = self.notify.progress(toast, ProgressEvent::Settled(progress_outcome), &measure);
            self.apply_toast_effects(app, effects);
        }
        let succeeded = batch.successes.len();
        let failed = batch.failures.len();
        let total = batch.total;
        let (done, base) = match batch.label.as_str() {
            "Move" => ("Moved", "move"),
            "Copy" => ("Copied", "copy"),
            "Duplicate" => ("Duplicated", "duplicate"),
            "Trash" => ("Trashed", "trash"),
            "Drop" => ("Dropped", "drop"),
            "Rename" => ("Renamed", "rename"),
            "Create" => ("Created", "create"),
            "Undo" => ("Undid", "undo"),
            "Redo" => ("Redid", "redo"),
            "Extract" => ("Extracted", "extract"),
            "Compress" => ("Compressed", "compress"),
            "Delete forever" => ("Deleted", "delete"),
            "Empty Trash" => ("Emptied", "empty"),
            "Restore" => ("Restored", "restore"),
            _ => ("Done", "finish"),
        };
        let (level, outcome, text) = if batch.cancelled {
            (
                Level::Info,
                DesktopOutcome::Cancelled,
                format!("Cancelled {}; kept {succeeded} of {}.", batch.verb.to_lowercase(), items(total)),
            )
        } else if failed == 0 {
            let warning = batch.warnings.first().cloned().unwrap_or_default();
            let mut text = format!("{done} {}", items(succeeded));
            if !batch.destination.as_os_str().is_empty() {
                let _ = write!(text, " to {}", path_name(&batch.destination));
            }
            if !warning.is_empty() {
                let _ = write!(text, "; {warning}");
            }
            (if batch.warnings.is_empty() { Level::Success } else { Level::Info }, DesktopOutcome::Done, ended(&text))
        } else {
            let mut text = format!("Couldn't {base}: kept {succeeded} of {}", items(total));
            if let Some(path) = batch.successes.first() {
                let _ = write!(text, "; {} stays", path_name(path));
            }
            let (failed_path, error) =
                batch.failures.first().cloned().unwrap_or_else(|| (PathBuf::new(), String::new()));
            if failed_path.as_os_str().is_empty() {
                let _ = write!(text, "; {error}");
            } else {
                let _ = write!(text, "; {}: {error}", path_name(&failed_path));
            }
            if let Some(stage) = kept_stages.first() {
                let _ = write!(text, "; files kept at {}", path_name(stage));
            }
            (Level::Error, DesktopOutcome::Failed, ended(&text))
        };
        if !batch.quiet {
            let draft = ToastDraft::sentence(level, text).with_outcome(outcome);
            let effects = self.notify.push(draft, width, height, &measure);
            self.apply_toast_effects(app, effects);
        }
        if succeeded == total
            && batch.tag.policy == LandingPolicy::Transfer
            && batch.moving
            && self
                .clipboard
                .as_ref()
                .is_some_and(|clipboard| clipboard.moving && Some(clipboard.generation) == batch.clipboard_generation)
        {
            self.clipboard = None;
        }
    }

    pub(super) fn operation_paths(&mut self, app: &App) -> Vec<PathBuf> {
        self.seed_file_focus_for_operation(app);
        let selected: Vec<PathBuf> = self.active_pane_mut().tabs.browser().selection().iter().cloned().collect();
        if !selected.is_empty() {
            return selected;
        }
        match self.active_pane_mut().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => vec![path.clone()],
            crate::browser::Focus::None => Vec::new(),
        }
    }

    fn seed_file_focus_for_operation(&mut self, app: &App) {
        if matches!(self.active_pane_mut().tabs.browser().focus(), crate::browser::Focus::None) {
            self.apply_browser_event(app, crate::browser::Event::FocusFirst);
        }
    }

    pub(super) fn directory(&self) -> Option<PathBuf> {
        match self.active_pane().tabs.browser().location() {
            Location::Directory(path) => Some(path.clone()),
            Location::Recent | Location::Starred | Location::Archive { .. } => None,
        }
    }

    /// Refuse one mutating action inside an archive with one visible notice.
    ///
    /// This is the third read-only layer: the typed location has no writable
    /// path, member entries are synthetic and `ReadOnly`, and every mutating
    /// entry point asks here first.
    pub(super) fn refuse_archive_write(&mut self, app: &App, action: &str) -> bool {
        if self.active_pane_mut().tabs.browser().location().is_archive().is_none() {
            return false;
        }
        self.push_info(
            app,
            &format!(
                "Can't {}: archive items are read-only; extract the archive to change them.",
                action.to_lowercase()
            ),
        );
        true
    }

    /// Apply one interface style to the mounted stack and the card geometry.
    pub(super) fn apply_toast_ui_style(&mut self, app: &App, ui_style: crate::config::UiStyle) {
        self.toasts.apply_ui_style(ui_style);
        let measure = |text: &str| super::super::label::width_of(app, text);
        let effects = self.notify.set_border(super::super::notify_view::toast_border(ui_style), &measure);
        self.apply_toast_effects(app, effects);
    }

    /// Push one Style B sentence at the given level.
    fn push_sentence(&mut self, app: &App, level: Level, text: &str, outcome: Option<DesktopOutcome>) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let mut draft = ToastDraft::sentence(level, text);
        if let Some(outcome) = outcome {
            draft = draft.with_outcome(outcome);
        }
        let effects = self.notify.push(draft, width, height, &measure);
        self.apply_toast_effects(app, effects);
    }

    pub(super) fn push_info(&mut self, app: &App, text: &str) {
        self.push_sentence(app, Level::Info, text, None);
    }

    pub(super) fn push_error(&mut self, app: &App, text: &str) {
        self.push_sentence(app, Level::Error, text, Some(DesktopOutcome::Failed));
    }

    pub(super) fn push_success(&mut self, app: &App, text: &str) {
        self.push_sentence(app, Level::Success, text, Some(DesktopOutcome::Done));
    }

    /// Push command output: the documented exception keeps the command label
    /// as a title and the output as its body.
    fn push_command_output(&mut self, app: &App, label: &str, output: &str) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let effects = self.notify.push(ToastDraft::new(Level::Info, label, output), width, height, &measure);
        self.apply_toast_effects(app, effects);
    }
}

/// End one sentence with exactly one trailing period.
pub(super) fn ended(text: &str) -> String {
    let text = text.trim_end();
    format!("{}.", text.strip_suffix('.').unwrap_or(text))
}

/// Remove or keep a batch's staged inputs, returning the kept stage paths.
pub(super) fn clean_stages(stages: Vec<StageSource>, keep: bool) -> Vec<PathBuf> {
    let mut kept = Vec::new();
    for source in stages {
        match source {
            StageSource::Stage(path) => {
                if keep && !crate::fs::archive::extract::stage_is_empty(&path) {
                    kept.push(crate::fs::archive::extract::keep_stage(&path));
                } else {
                    remove_staging(&path);
                }
            }
            StageSource::Temp(path) => remove_path(&path),
        }
    }
    kept
}

pub(super) fn remove_path(path: &Path) {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let Ok(directory) = sys::dir::open_dir(parent) else {
        return;
    };
    let _ = sys::dir::remove_file_at(&directory, Path::new(name));
}

pub(super) fn remove_staging(staging: &Path) {
    let (Some(parent), Some(name)) = (staging.parent(), staging.file_name()) else {
        return;
    };
    let Ok(directory) = sys::dir::open_dir(parent) else {
        return;
    };
    let _ = crate::ops::remove_tree_at(&directory, Path::new(name));
}

fn refresh_undo_plan(planned: UndoStep, path: PathBuf, identity: crate::fs::identity::FileId) -> UndoStep {
    match planned {
        UndoStep::CopyLanded { from, source_identity, .. } => {
            UndoStep::CopyLanded { from, path, identity, source_identity }
        }
        UndoStep::Created { kind, .. } => UndoStep::Created { path, identity, kind },
        UndoStep::MoveLanded { to, .. } => UndoStep::MoveLanded { from: path, to, identity },
        UndoStep::Renamed { to, .. } => UndoStep::Renamed { from: path, to, identity },
        UndoStep::Trashed { original, .. } => UndoStep::Trashed { original, trash_name: path, identity },
        UndoStep::Restored { original, .. } => UndoStep::Restored { original, trash_name: path, identity },
        UndoStep::VictimStashed { original, .. } => UndoStep::VictimStashed { trash_name: path, original, identity },
        UndoStep::Extracted { .. } => UndoStep::Extracted { path, identity },
    }
}

/// Rebuilds a planned undo step with the path and identity it actually
/// landed while redoing: the landing is the new destination.
fn refresh_step(planned: UndoStep, path: PathBuf, identity: crate::fs::identity::FileId) -> UndoStep {
    match planned {
        UndoStep::CopyLanded { from, source_identity, .. } => {
            UndoStep::CopyLanded { from, path, identity, source_identity }
        }
        UndoStep::Created { kind, .. } => UndoStep::Created { path, identity, kind },
        UndoStep::MoveLanded { from, .. } => UndoStep::MoveLanded { from, to: path, identity },
        UndoStep::Renamed { from, .. } => UndoStep::Renamed { from, to: path, identity },
        UndoStep::Trashed { original, .. } => UndoStep::Trashed { original, trash_name: path, identity },
        UndoStep::Restored { original, trash_name, .. } => UndoStep::Restored { original, trash_name, identity },
        UndoStep::VictimStashed { original, .. } => UndoStep::VictimStashed { trash_name: path, original, identity },
        UndoStep::Extracted { .. } => UndoStep::Extracted { path, identity },
    }
}

fn id_batch(batches: &HashMap<u64, Batch>, id: OpId) -> Result<u64, ()> {
    batches
        .iter()
        .find(|(_, batch)| batch.handles.contains_key(&id) || batch.paths.contains_key(&id))
        .map(|(batch, _)| *batch)
        .ok_or(())
}

pub(super) fn unique_path_claimed(path: &Path, claimed: &[PathBuf]) -> PathBuf {
    if sys::stat::lstat(path).is_err() && !claimed.iter().any(|candidate| candidate == path) {
        return path.to_owned();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().unwrap_or_else(|| OsStr::new(""));
    for index in 1.. {
        let candidate = parent.join(crate::fs::name::copy_name(name, index));
        if sys::stat::lstat(&candidate).is_err() && !claimed.iter().any(|claimed| claimed == &candidate) {
            return candidate;
        }
    }
    path.to_owned()
}

pub(super) fn unique_path(path: &Path, _kind: &str) -> PathBuf {
    unique_path_claimed(path, &[])
}

impl ShellRuntime {
    /// Classify the current location once for action guards.
    pub(super) fn operation_place(&self) -> OperationPlace {
        match self.active_pane().tabs.browser().location() {
            // An archive is read-only like a virtual place: no operation may
            // target a synthetic member URI.
            Location::Recent | Location::Starred | Location::Archive { .. } => OperationPlace::Virtual,
            Location::Directory(path) if self.is_trash_path(path) => OperationPlace::Trash,
            Location::Directory(_) => OperationPlace::Real,
        }
    }

    fn require_real(&mut self, app: &App, verb: &str) -> bool {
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
    pub(super) fn delete_forever_selection(&mut self, cx: &mut Cx<'_>) {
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
        let body = if paths.len() == 1 {
            format!("'{}' can't be recovered.", paths[0].display())
        } else {
            format!("{} can't be recovered.", items(paths.len()))
        };
        self.open_confirm(
            cx,
            "Delete forever?",
            &body,
            crate::shell::dialog::Consequence::Destructive,
            "Delete",
            super::dialogs::DialogFollowup::DeleteForever(paths),
        );
    }

    /// Confirm and empty the Trash.
    pub(super) fn empty_trash_confirm(&mut self, cx: &mut Cx<'_>) {
        let body = self.places_environment.as_ref().map_or_else(String::new, |environment| {
            let table = sys::mounts::MountTable::read().unwrap_or_default();
            let roots = crate::fs::trash::all_roots(environment.home(), environment.data_home(), &table);
            format!("This removes {} from every Trash.", items(crate::fs::trash::count_entries(&roots)))
        });
        self.open_confirm(
            cx,
            "Empty Trash?",
            &body,
            crate::shell::dialog::Consequence::Destructive,
            "Empty",
            super::dialogs::DialogFollowup::EmptyTrash,
        );
    }

    /// Restore the trashed selection.
    pub(super) fn restore_selection(&mut self, cx: &mut Cx<'_>) {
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
    pub(super) fn rename_selection(&mut self, cx: &mut Cx<'_>) {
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
    pub(super) fn create_inline(&mut self, cx: &mut Cx<'_>, kind: CreateKind) {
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
        let base = match kind {
            CreateKind::File => "Untitled.txt",
            CreateKind::Folder => "Untitled folder",
        };
        // A quick second press while the placeholder or its job is pending
        // reuses the editor already running, so a stray placeholder can never
        // be orphaned.
        if self.pending_create.is_some() {
            return;
        }
        if self.state.inline_edit().is_some() {
            if self.state.inline_edit().and_then(InlineEdit::placeholder).is_some() {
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
        self.pending_create = Some((handle.id(), candidate, kind));
    }

    /// Opens the rename editor.
    pub(super) fn open_inline_rename(&mut self, cx: &mut Cx<'_>, path: PathBuf) {
        let edit = InlineEdit::rename(path.clone());
        self.open_inline(cx, edit, path);
    }

    fn open_inline(&mut self, cx: &mut Cx<'_>, edit: InlineEdit, path: PathBuf) {
        for effect in self.state.transition(ShellEvent::OpenInlineEdit { edit, path }) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Undo one batch.
    pub(super) fn undo_batch(&mut self, cx: &mut Cx<'_>) {
        let Some((batch, redo_epoch)) = self.undo_history.undo() else {
            self.push_info(cx.app(), "Nothing to undo.");
            return;
        };
        let generation = self.undo_history.generation();
        let mut jobs = Vec::new();
        // The redo plan stays in lockstep with `jobs`: a step with no resolved
        // root pushes neither, so the plan index always names the same twin.
        let mut pending = Vec::new();
        for step in batch.steps.into_iter().rev() {
            match &step {
                UndoStep::CopyLanded { path, identity, .. }
                | UndoStep::Created { path, identity, .. }
                | UndoStep::Extracted { path, identity } => {
                    jobs.push(Self::delete_job(path.clone(), *identity));
                }
                UndoStep::MoveLanded { from, to, identity } | UndoStep::Renamed { from, to, identity } => {
                    jobs.push(Self::move_job(to.clone(), from.clone(), *identity, false));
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
        self.finish_replay(cx, "Undo", jobs, &pending, generation, BatchKind::Undo, redo_epoch);
    }

    /// Redo one batch.
    pub(super) fn redo_batch(&mut self, cx: &mut Cx<'_>) {
        let Some(batch) = self.undo_history.redo() else {
            self.push_info(cx.app(), "Nothing to redo.");
            return;
        };
        let generation = self.undo_history.generation();
        let mut jobs = Vec::new();
        // The new undo plan stays in lockstep with `jobs`: a step with no
        // resolved root pushes neither, so a skipped step cannot shift the
        // refreshed twin for every later job.
        let mut pending = Vec::new();
        for step in batch.steps {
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
                    jobs.push(Self::move_job(from.clone(), to.clone(), *identity, false));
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
        self.finish_replay(cx, "Redo", jobs, &pending, generation, BatchKind::Redo, 0);
    }

    fn delete_job(path: PathBuf, identity: crate::fs::identity::FileId) -> (Job, PathBuf, PathBuf) {
        let mut job = DeleteJob::new(path.clone());
        job.guard = Guard::Same(identity);
        (Job::Delete(job), path.clone(), path)
    }

    fn move_job(
        from: PathBuf,
        to: PathBuf,
        identity: crate::fs::identity::FileId,
        force: bool,
    ) -> (Job, PathBuf, PathBuf) {
        let _ = force;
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
        generation: u64,
        kind: BatchKind,
        redo_epoch: u64,
    ) {
        if jobs.is_empty() {
            self.push_info(cx.app(), "Nothing to replay: no step can be undone.");
            return;
        }
        let count = jobs.len();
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
            batch.history_generation = generation;
            batch.redo_epoch = redo_epoch;
        }
        let steps = if count == 1 { "1 step".to_owned() } else { format!("{count} steps") };
        let gerund = if label == "Undo" { "Undoing" } else { "Redoing" };
        self.push_success(cx.app(), &format!("{gerund} {steps}."));
    }
}
