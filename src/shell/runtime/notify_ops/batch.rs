//! Batch and conflict types: the state one user operation owns.

use crate::desktop::clipboard::ClipboardMode;
use crate::notify::{ProgressControl, ProgressUnit, ToastId};
use crate::ops::{Job, OpControls, OpHandle, OpId, UndoStep};
use crate::panes::tabs::TabId;
use crate::shell::inline_edit::CreateKind;
use opentui::app::TimerId;
use opentui::prelude::App;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Where the browser currently points for operation guarantees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell::runtime) enum OperationPlace {
    Real,
    Virtual,
    Trash,
}
#[derive(Debug, Clone)]
pub(in crate::shell::runtime) struct Clipboard {
    pub(in crate::shell::runtime) paths: Vec<PathBuf>,
    pub(in crate::shell::runtime) mode: ClipboardMode,
    pub(in crate::shell::runtime) generation: u64,
}

impl Clipboard {
    pub(in crate::shell::runtime) fn len(&self) -> usize {
        self.paths.len()
    }

    pub(in crate::shell::runtime) const fn moving(&self) -> bool {
        matches!(self.mode, ClipboardMode::Cut)
    }
}

/// Whether a settled batch clears the internal clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::shell::runtime) enum ClipboardSettle {
    /// Clear the internal clipboard when it still holds the matching cut.
    #[default]
    ClearInternal,
    /// Leave the internal clipboard alone, as an external paste does.
    Keep,
}

/// The controls every job in one batch shares.
#[derive(Debug, Default)]
pub(in crate::shell::runtime) struct BatchControl {
    jobs: Mutex<Vec<Arc<OpControls>>>,
    paused: AtomicBool,
}

impl BatchControl {
    pub(in crate::shell::runtime) fn push(&self, controls: Arc<OpControls>) {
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
pub(in crate::shell::runtime) enum BatchKind {
    /// A fresh user operation with undo registration.
    User,
    /// An undo replay that registers redo.
    Undo,
    /// A redo replay that registers undo.
    Redo,
}

/// What owns one batch's landed entries for undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::shell::runtime) enum LandingPolicy {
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
pub(in crate::shell::runtime) enum StageSource {
    /// A stage directory, renamed to the kept shape on a partial landing.
    Stage(PathBuf),
    /// One file member's temp sibling in the destination.
    Temp(PathBuf),
}

/// The per-batch facts an archive operation adds.
#[derive(Debug, Clone, Default)]
pub(in crate::shell::runtime) struct BatchTag {
    /// How landed entries become undo steps.
    pub(in crate::shell::runtime) policy: LandingPolicy,
    /// The stages or temps the batch cleans up.
    pub(in crate::shell::runtime) stages: Vec<StageSource>,
    /// Extras the final summary appends, such as skipped member counts.
    pub(in crate::shell::runtime) notes: Vec<String>,
    /// Whether the inactive pane must refresh too after the batch settles.
    pub(in crate::shell::runtime) refresh_other: bool,
    /// Whether settling clears the internal clipboard.
    pub(in crate::shell::runtime) clipboard_settle: ClipboardSettle,
}

impl BatchTag {
    /// A tag for a batch that lands an extraction.
    pub(in crate::shell::runtime) const fn extracted(stages: Vec<StageSource>) -> Self {
        Self {
            policy: LandingPolicy::Extracted,
            stages,
            notes: Vec::new(),
            refresh_other: false,
            clipboard_settle: ClipboardSettle::ClearInternal,
        }
    }

    /// A tag for a batch that created one archive.
    pub(in crate::shell::runtime) const fn compressed() -> Self {
        Self {
            policy: LandingPolicy::Compressed,
            stages: Vec::new(),
            notes: Vec::new(),
            refresh_other: false,
            clipboard_settle: ClipboardSettle::ClearInternal,
        }
    }

    /// A tag for a cross-pane transfer that refreshes both panes.
    pub(in crate::shell::runtime) const fn cross_pane() -> Self {
        Self {
            policy: LandingPolicy::Transfer,
            stages: Vec::new(),
            notes: Vec::new(),
            refresh_other: true,
            clipboard_settle: ClipboardSettle::ClearInternal,
        }
    }

    /// A tag for a paste from the system clipboard; it leaves the internal
    /// clipboard live.
    pub(in crate::shell::runtime) const fn external_paste() -> Self {
        Self {
            policy: LandingPolicy::Transfer,
            stages: Vec::new(),
            notes: Vec::new(),
            refresh_other: false,
            clipboard_settle: ClipboardSettle::Keep,
        }
    }
}

/// The staged inputs of one extraction prelude, waiting to land.
#[derive(Debug)]
pub(in crate::shell::runtime) struct ExtractBatch {
    /// Where the stage entries land.
    pub(in crate::shell::runtime) destination: PathBuf,
    /// Each staged path, with the final path for a temp file member.
    pub(in crate::shell::runtime) sources: Vec<(PathBuf, Option<PathBuf>)>,
    /// Members skipped or failed across every stage.
    pub(in crate::shell::runtime) skipped: u64,
}

/// How one prepared entry lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell::runtime) enum EntryMode {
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
pub(in crate::shell::runtime) struct PreparedEntry {
    pub(in crate::shell::runtime) from: PathBuf,
    pub(in crate::shell::runtime) to: PathBuf,
    pub(in crate::shell::runtime) mode: EntryMode,
}

/// The collision answer scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names, reason = "the suffixed name is the batch-wide scope")]
pub(in crate::shell::runtime) enum ConflictPolicy {
    /// Replace the rest.
    ReplaceAll,
    /// Keep both for the rest.
    KeepBothAll,
    /// Skip the rest.
    SkipAll,
}

/// One batch submission waiting for the open conflict to finish.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "moving and rename are independent submission facts")]
pub(in crate::shell::runtime) struct QueuedBatch {
    pub(in crate::shell::runtime) verb: String,
    pub(in crate::shell::runtime) label: String,
    pub(in crate::shell::runtime) unit: ProgressUnit,
    pub(in crate::shell::runtime) moving: bool,
    pub(in crate::shell::runtime) destination: PathBuf,
    pub(in crate::shell::runtime) entries: Vec<(PathBuf, PathBuf)>,
    pub(in crate::shell::runtime) tag: BatchTag,
    pub(in crate::shell::runtime) undo_rename: bool,
}

/// A transfer waiting on collision answers.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "moving and rename are independent submission facts")]
pub(in crate::shell::runtime) struct TransferPrep {
    pub(in crate::shell::runtime) verb: String,
    pub(in crate::shell::runtime) label: String,
    pub(in crate::shell::runtime) unit: ProgressUnit,
    pub(in crate::shell::runtime) moving: bool,
    pub(in crate::shell::runtime) destination: PathBuf,
    pub(in crate::shell::runtime) entries: Vec<PreparedEntry>,
    pub(in crate::shell::runtime) current: usize,
    pub(in crate::shell::runtime) policy: Option<ConflictPolicy>,
    pub(in crate::shell::runtime) claimed: HashSet<PathBuf>,
    pub(in crate::shell::runtime) tag: BatchTag,
    pub(in crate::shell::runtime) queued: Vec<QueuedBatch>,
    pub(in crate::shell::runtime) undo_rename: bool,
}

/// A rename waiting on one collision answer.
#[derive(Debug)]
pub(in crate::shell::runtime) struct RenamePrep {
    pub(in crate::shell::runtime) from: PathBuf,
    pub(in crate::shell::runtime) to: PathBuf,
    pub(in crate::shell::runtime) destination: PathBuf,
    pub(in crate::shell::runtime) queued: Vec<QueuedBatch>,
}

/// One pending collision interaction.
#[derive(Debug)]
pub(in crate::shell::runtime) enum PendingConflict {
    /// A paste or duplicate.
    Transfer(TransferPrep),
    /// A rename.
    Rename(RenamePrep),
}

impl PendingConflict {
    /// The queue of batches waiting behind this conflict.
    pub(in crate::shell::runtime) fn queued_mut(&mut self) -> &mut Vec<QueuedBatch> {
        match self {
            Self::Transfer(prep) => &mut prep.queued,
            Self::Rename(prep) => &mut prep.queued,
        }
    }
}

/// One pending inline create, tied to the pane, tab, and folder that started it.
#[derive(Debug, Clone)]
pub(in crate::shell::runtime) struct PendingCreate {
    pub(in crate::shell::runtime) id: OpId,
    pub(in crate::shell::runtime) pane_generation: u64,
    pub(in crate::shell::runtime) tab_id: TabId,
    pub(in crate::shell::runtime) location: PathBuf,
    pub(in crate::shell::runtime) placeholder: PathBuf,
    pub(in crate::shell::runtime) kind: CreateKind,
}
/// The explicit privilege-retry state of one batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::shell::runtime) enum RetryState {
    /// No privilege failure has been seen.
    Native,
    /// At least one entry needs privilege; the gate owns this batch as waiter.
    AwaitingAuth {
        /// The label shown while waiting.
        label: String,
    },
    /// Authorized entries are resubmitted with sudo elevation.
    Retrying,
    /// Authorization was denied; remaining native failures report normally.
    Denied,
}

/// One prepared job specification kept for one retryable entry.
#[derive(Debug, Clone)]
pub(in crate::shell::runtime) struct PreparedJob {
    /// The original job specification.
    pub(in crate::shell::runtime) job: Job,
    /// The source path for messages and selection.
    pub(in crate::shell::runtime) from: PathBuf,
    /// The planned destination path.
    pub(in crate::shell::runtime) to: PathBuf,
    /// The replay-plan index, for undo and redo batches.
    pub(in crate::shell::runtime) replay_index: Option<usize>,
    /// Whether the landing already counted as a success (a partial retry).
    pub(in crate::shell::runtime) partial_success: bool,
}

/// One entry waiting for the batch retry.
#[derive(Debug, Clone)]
pub(in crate::shell::runtime) struct RetryEntry {
    /// The preserved job specification.
    pub(in crate::shell::runtime) template: PreparedJob,
}

/// One running user operation.
#[allow(clippy::struct_excessive_bools, reason = "moving and cancelled are independent batch facts")]
pub(in crate::shell::runtime) struct Batch {
    pub(in crate::shell::runtime) verb: String,
    pub(in crate::shell::runtime) label: String,
    pub(in crate::shell::runtime) unit: ProgressUnit,
    pub(in crate::shell::runtime) moving: bool,
    pub(in crate::shell::runtime) kind: BatchKind,
    pub(in crate::shell::runtime) destination: PathBuf,
    pub(in crate::shell::runtime) total: usize,
    pub(in crate::shell::runtime) settled: usize,
    pub(in crate::shell::runtime) cancelled: bool,
    pub(in crate::shell::runtime) done: u64,
    pub(in crate::shell::runtime) total_units: u64,
    pub(in crate::shell::runtime) toast: Option<ToastId>,
    pub(in crate::shell::runtime) timer: Option<TimerId>,
    pub(in crate::shell::runtime) generation: u64,
    pub(in crate::shell::runtime) control: Arc<BatchControl>,
    pub(in crate::shell::runtime) handles: HashMap<OpId, OpHandle>,
    pub(in crate::shell::runtime) paths: HashMap<OpId, PathBuf>,
    pub(in crate::shell::runtime) planned: Vec<PathBuf>,
    /// The operation label carried into the undo journal.
    pub(in crate::shell::runtime) history_label: String,
    /// The original timestamp for a replayed batch, or `None` for a fresh one.
    pub(in crate::shell::runtime) history_at: Option<u64>,
    pub(in crate::shell::runtime) history_generation: u64,
    /// The fork epoch captured by the undo that started this replay.
    pub(in crate::shell::runtime) redo_epoch: u64,
    /// The replay epoch captured when a fresh batch was submitted.
    pub(in crate::shell::runtime) replay_epoch: u64,
    pub(in crate::shell::runtime) job_totals: HashMap<OpId, u64>,
    pub(in crate::shell::runtime) job_done: HashMap<OpId, u64>,
    pub(in crate::shell::runtime) successes: Vec<PathBuf>,
    pub(in crate::shell::runtime) undo_rename: bool,
    pub(in crate::shell::runtime) undo_create: bool,
    pub(in crate::shell::runtime) failures: Vec<(PathBuf, String)>,
    pub(in crate::shell::runtime) restore: bool,
    pub(in crate::shell::runtime) trash: bool,
    pub(in crate::shell::runtime) no_undo: bool,
    pub(in crate::shell::runtime) landed_order: Vec<(OpId, PathBuf, crate::fs::identity::FileId)>,
    /// Each job's planned inverse, paired by job index.
    pub(in crate::shell::runtime) replay: Vec<(OpId, UndoStep)>,
    pub(in crate::shell::runtime) warnings: Vec<String>,
    pub(in crate::shell::runtime) skipped: HashSet<OpId>,
    pub(in crate::shell::runtime) stashes: Vec<(PathBuf, PathBuf)>,
    pub(in crate::shell::runtime) clipboard_generation: Option<u64>,
    /// The drop staging directory this batch removes when it finishes.
    pub(in crate::shell::runtime) staging: Option<PathBuf>,
    /// The landing policy and the stages this batch owns.
    pub(in crate::shell::runtime) tag: BatchTag,
    /// An extraction prelude settles its progress but pushes no summary.
    pub(in crate::shell::runtime) quiet: bool,
    /// The staged inputs of an extraction prelude.
    pub(in crate::shell::runtime) extract: Option<ExtractBatch>,
    /// The privilege retry state.
    pub(in crate::shell::runtime) retry: RetryState,
    /// Each live job's preserved prepared specification.
    pub(in crate::shell::runtime) templates: HashMap<OpId, PreparedJob>,
    /// Entries waiting for authorization or resubmission.
    pub(in crate::shell::runtime) retry_pending: Vec<RetryEntry>,
}

impl Batch {
    /// Cancel every job in the batch.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn cancel(&self) {
        self.control.cancel();
    }

    /// Cancel the delayed progress toast timer, when one is armed.
    pub(in crate::shell::runtime) fn cancel_timer(&mut self, app: &App) {
        if let Some(timer) = self.timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Pause every job in the batch.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn pause(&self) {
        self.control.pause();
    }

    /// Resume every job in the batch.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn resume(&self) {
        self.control.resume();
    }

    /// The progress counters, for direct invariant checks.
    #[cfg(test)]
    pub(in crate::shell::runtime) const fn units(&self) -> (u64, u64) {
        (self.done, self.total_units)
    }

    /// Any live job id, for direct progress checks.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn any_handle(&self) -> Option<OpId> {
        self.handles.keys().next().copied()
    }
}
