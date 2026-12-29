//! The file-operation engine: queued copies, deletes, and moves.
//!
//! ## States
//!
//! Every submitted job moves through one private phase:
//!
//! - `Pending` is registered by [`Engine::submit`] and waits in the pool.
//! - `Running` is set by the worker before it does any syscall.
//! - `Settled` is the removal from the phase map, paired with exactly one
//!   [`OpEvent::Settled`].
//!
//! The public result of a settled job is an [`Outcome`]: `Done`, `Cancelled`,
//! or `Failed`.
//!
//! A running job may also sit paused at a checkpoint. Pause is not a phase: the
//! job stays `Running`, its worker waits on the job's pause gate, and finishing
//! or cancelling wakes it.
//!
//! ## Events
//!
//! - `submit` allocates an id, registers its controls and a pending phase, and
//!   enqueues the job.
//! - `pause` and `resume` set and clear the job's pause gate.
//! - `cancel` sets the job's cancel flag and wakes a paused worker; a pending job
//!   then settles `Cancelled` without touching the filesystem.
//! - `clear` settles every pending job `Cancelled` and drops them from the
//!   queue. Running jobs keep going.
//! - `shutdown` cancels running controls, settles pending jobs, then stops the
//!   pool and joins the workers.
//! - The worker emits `Started`, any number of `Progress`, and one `Settled`.
//! - One `Settled` follows every `submit`, including a submit against a stopped
//!   engine.
//!
//! ## Invariants
//!
//! - A job runs on the engine's bounded pool only, never on the UI thread.
//! - Pause and cancel are checked before the first syscall, before every copy
//!   chunk, before every written buffer, and between directory entries.
//! - Cancelling a paused job wakes its worker.
//! - Shutdown cancels a running job before joining, so a paused worker cannot
//!   hang the join.
//! - A cancellation keeps whatever bytes or tree already landed.
//! - A failed child keeps the partial tree and settles the job `Failed`.
//! - The settle path removes the controls and the phase entry.
//! - `copy_file_range` is skipped across devices, and a rejection is cached per
//!   device pair so the pair only pays the failed syscall once.
//! - Copy decisions follow `follow` for the source only: a symlink is copied as
//!   a link unless `follow`, and `Landing::Exact` alone selects no-clobber.
//! - A move renames on one device and copies before deleting on two, keeping
//!   the source when the copy fails or is cancelled.
//! - A file streams into an exact temporary sibling and is renamed into place
//!   only when complete; a failed or cancelled copy removes its temp.
//! - An ancestor copy or move into the source's own subtree fails before any
//!   byte moves.
//! - A destructive or moving job checks its [`Guard`] immediately before the
//!   mutation; a mismatch settles `Skipped`.

#![allow(
    clippy::too_many_arguments,
    clippy::single_match_else,
    clippy::match_same_arms,
    reason = "the engine helpers carry one guard, sink, and control set"
)]

mod archive;
mod command;
mod copy;
mod create;
mod delete;
mod empty_trash;
mod engine;
mod fault;
pub mod journal;
mod landing;
mod r#move;
mod path;
mod privilege;
mod restore;
mod sudo;
mod sweep;
mod trash;
mod undo;

pub use landing::is_within_or_equal;
pub(super) use landing::{land, stash_victim};

pub use archive::{ArchiveJob, CompressJob, ExtractJob, ExtractMembers};
pub use command::{CommandMode, CommandOutcome, CommandSpec, run_once, run_once_with_timeout, shell_quote};
pub(crate) use delete::remove_tree_at;
pub use fault::Fault;
use fault::fail;
#[cfg(test)]
use path::MAX_TREE_DEPTH;
use path::{check_depth, check_guard, identity_at, refuse_descendant, remove_temp, split, unique_name};
pub use privilege::{OpFailure, PartialFailure, PrivilegeError, Remaining};
pub use undo::{HISTORY_CAP, History, HistorySnapshot, UndoBatch, UndoStep};

use crate::fs::identity::FileId;
use crate::fs::trash::{TrashInfo, TrashRoot};
use crate::notify::model::ProgressControl;
use crate::work::WorkPool;
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// A submitted operation identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpId(u64);

impl OpId {
    /// Builds an id from a raw counter value.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw counter value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.raw()
    }

    const fn raw(self) -> u64 {
        self.0
    }
}

/// Where an operation may land its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    /// The exact destination. An existing target is a conflict.
    Exact,
    /// A unique sibling, bumping the name when it is taken.
    Unique,
}

/// What to do with an existing destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Fail with `EEXIST`.
    Fail,
    /// Stash the victim in Trash first, then land.
    Replace,
}

/// Whether a job runs with the effective user's rights or through sudo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Elevation {
    /// Run the fused in-process syscalls.
    #[default]
    Native,
    /// Run through the sudo helper commands.
    Sudo,
}

/// Proof that a path still names the object an operation touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guard {
    /// No identity check.
    None,
    /// The name must still carry this identity.
    Same(FileId),
}

/// Where an event sink is called from.
pub type EventSink = Arc<dyn Fn(OpEvent) + Send + Sync>;

/// A copy job.
#[derive(Clone, Debug)]
pub struct CopyJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The source path.
    pub from: PathBuf,
    /// The destination path.
    pub to: PathBuf,
    /// Follow a source symlink instead of copying it as a link.
    pub follow: bool,
    /// How the result may land.
    pub landing: Landing,
    /// What to do with a taken destination.
    pub conflict: Conflict,
    /// The identity guard.
    pub guard: Guard,
    /// Where a replaced victim is stashed.
    pub trash_root: Option<TrashRoot>,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl CopyJob {
    /// Builds a copy job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    pub fn new(from: PathBuf, to: PathBuf, follow: bool, landing: Landing, conflict: Conflict) -> Self {
        Self {
            id: OpId::new(0),
            from,
            to,
            follow,
            landing,
            conflict,
            guard: Guard::None,
            trash_root: None,
            elevation: Elevation::Native,
        }
    }
}

/// A recursive delete job.
#[derive(Clone, Debug)]
pub struct DeleteJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The path to remove.
    pub path: PathBuf,
    /// The identity guard.
    pub guard: Guard,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl DeleteJob {
    /// Builds a delete job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { id: OpId::new(0), path, guard: Guard::None, elevation: Elevation::Native }
    }
}

/// A move job.
#[derive(Clone, Debug)]
pub struct MoveJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The source path.
    pub from: PathBuf,
    /// The destination path.
    pub to: PathBuf,
    /// Follow a source symlink when the move falls back to a copy.
    pub follow: bool,
    /// How the result may land.
    pub landing: Landing,
    /// What to do with a taken destination.
    pub conflict: Conflict,
    /// The identity guard.
    pub guard: Guard,
    /// Where a replaced victim is stashed.
    pub trash_root: Option<TrashRoot>,
    /// The trash info a restored entry carried, rewritten after a move.
    pub source_info: Option<TrashInfo>,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl MoveJob {
    /// Builds a move job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    pub fn new(from: PathBuf, to: PathBuf, follow: bool, landing: Landing, conflict: Conflict) -> Self {
        Self {
            id: OpId::new(0),
            from,
            to,
            follow,
            landing,
            conflict,
            guard: Guard::None,
            trash_root: None,
            source_info: None,
            elevation: Elevation::Native,
        }
    }
}

/// A move into the Trash.
#[derive(Clone, Debug)]
pub struct TrashJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The source path.
    pub path: PathBuf,
    /// The resolved trash root.
    pub root: TrashRoot,
    /// The identity guard.
    pub guard: Guard,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl TrashJob {
    /// Builds a trash job.
    #[must_use]
    pub fn new(path: PathBuf, root: TrashRoot) -> Self {
        Self { id: OpId::new(0), path, root, guard: Guard::None, elevation: Elevation::Native }
    }
}

/// A move back out of the Trash.
#[derive(Clone, Debug)]
pub struct RestoreJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The trash root.
    pub root: TrashRoot,
    /// The entry name inside the trash `files` directory.
    pub files_name: PathBuf,
    /// The identity guard.
    pub guard: Guard,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl RestoreJob {
    /// Builds a restore job.
    #[must_use]
    pub fn new(root: TrashRoot, files_name: PathBuf) -> Self {
        Self { id: OpId::new(0), root, files_name, guard: Guard::None, elevation: Elevation::Native }
    }
}

/// What a create produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateKind {
    /// A regular file.
    File,
    /// A directory.
    Folder,
}

/// A create job.
#[derive(Clone, Debug)]
pub struct CreateJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The path to create.
    pub path: PathBuf,
    /// Whether the path is a file or a folder.
    pub kind: CreateKind,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl CreateJob {
    /// Builds a create job.
    #[must_use]
    pub fn new(path: PathBuf, kind: CreateKind) -> Self {
        Self { id: OpId::new(0), path, kind, elevation: Elevation::Native }
    }
}

/// A permanent delete job.
#[derive(Clone, Debug)]
pub struct DeleteForeverJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The path to remove.
    pub path: PathBuf,
    /// The sibling info file to remove after the entry.
    pub info: Option<PathBuf>,
    /// The identity guard.
    pub guard: Guard,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl DeleteForeverJob {
    /// Builds a permanent delete job.
    #[must_use]
    pub fn new(path: PathBuf, info: Option<PathBuf>) -> Self {
        Self { id: OpId::new(0), path, info, guard: Guard::None, elevation: Elevation::Native }
    }
}

/// An empty every given trash root.
#[derive(Clone, Debug)]
pub struct EmptyTrashJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The roots to empty.
    pub roots: Vec<TrashRoot>,
    /// The execution elevation.
    pub elevation: Elevation,
}

impl EmptyTrashJob {
    /// Builds an empty-trash job.
    #[must_use]
    pub fn new(roots: Vec<TrashRoot>) -> Self {
        Self { id: OpId::new(0), roots, elevation: Elevation::Native }
    }
}

/// A sweep of crash-orphaned temp names.
#[derive(Clone, Debug)]
pub struct SweepTempsJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The directories to scan.
    pub directories: Vec<PathBuf>,
}

impl SweepTempsJob {
    /// Builds a sweep job.
    #[must_use]
    pub fn new(directories: Vec<PathBuf>) -> Self {
        Self { id: OpId::new(0), directories }
    }
}

/// A custom command job.
#[derive(Clone, Debug)]
pub struct CommandJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The expanded command.
    pub spec: CommandSpec,
}

impl CommandJob {
    /// Builds a command job.
    #[must_use]
    pub fn new(spec: CommandSpec) -> Self {
        Self { id: OpId::new(0), spec }
    }
}

/// One queued operation.
#[derive(Clone, Debug)]
pub enum Job {
    /// Copy bytes from one path to another.
    Copy(CopyJob),
    /// Remove a path depth-first.
    Delete(DeleteJob),
    /// Move or rename one path.
    Move(MoveJob),
    /// Move one path into the Trash.
    Trash(TrashJob),
    /// Move one path back out of the Trash.
    Restore(RestoreJob),
    /// Create a file or folder.
    Create(CreateJob),
    /// Remove a path permanently.
    DeleteForever(DeleteForeverJob),
    /// Empty every trash root.
    EmptyTrash(EmptyTrashJob),
    /// Remove temp leftovers.
    SweepTemps(SweepTempsJob),
    /// Run one custom command.
    Command(CommandJob),
    /// Extract or compress an archive.
    Archive(ArchiveJob),
}

impl Job {
    fn id(&self) -> OpId {
        match self {
            Self::Copy(job) => job.id,
            Self::Delete(job) => job.id,
            Self::Move(job) => job.id,
            Self::Trash(job) => job.id,
            Self::Restore(job) => job.id,
            Self::Create(job) => job.id,
            Self::DeleteForever(job) => job.id,
            Self::EmptyTrash(job) => job.id,
            Self::SweepTemps(job) => job.id,
            Self::Command(job) => job.id,
            Self::Archive(job) => job.id(),
        }
    }

    fn set_id(&mut self, id: OpId) {
        match self {
            Self::Copy(job) => job.id = id,
            Self::Delete(job) => job.id = id,
            Self::Move(job) => job.id = id,
            Self::Trash(job) => job.id = id,
            Self::Restore(job) => job.id = id,
            Self::Create(job) => job.id = id,
            Self::DeleteForever(job) => job.id = id,
            Self::EmptyTrash(job) => job.id = id,
            Self::SweepTemps(job) => job.id = id,
            Self::Command(job) => job.id = id,
            Self::Archive(job) => job.set_id(id),
        }
    }

    /// Sets the execution elevation on the job kinds that can be rerun.
    pub fn set_elevation(&mut self, elevation: Elevation) {
        match self {
            Self::Copy(job) => job.elevation = elevation,
            Self::Delete(job) => job.elevation = elevation,
            Self::Move(job) => job.elevation = elevation,
            Self::Trash(job) => job.elevation = elevation,
            Self::Restore(job) => job.elevation = elevation,
            Self::Create(job) => job.elevation = elevation,
            Self::DeleteForever(job) => job.elevation = elevation,
            Self::EmptyTrash(job) => job.elevation = elevation,
            Self::SweepTemps(_) | Self::Command(_) | Self::Archive(_) => {}
        }
    }

    /// The execution elevation of one job kind, when it has one.
    #[must_use]
    pub const fn elevation(&self) -> Option<Elevation> {
        match self {
            Self::Copy(job) => Some(job.elevation),
            Self::Delete(job) => Some(job.elevation),
            Self::Move(job) => Some(job.elevation),
            Self::Trash(job) => Some(job.elevation),
            Self::Restore(job) => Some(job.elevation),
            Self::Create(job) => Some(job.elevation),
            Self::DeleteForever(job) => Some(job.elevation),
            Self::EmptyTrash(job) => Some(job.elevation),
            Self::SweepTemps(_) | Self::Command(_) | Self::Archive(_) => None,
        }
    }

    /// The identity guard of a job kind that carries one.
    #[must_use]
    pub(crate) const fn guard(&self) -> Guard {
        match self {
            Self::Copy(job) => job.guard,
            Self::Delete(job) => job.guard,
            Self::Move(job) => job.guard,
            Self::Trash(job) => job.guard,
            Self::Restore(job) => job.guard,
            Self::DeleteForever(job) => job.guard,
            Self::Create(_) | Self::EmptyTrash(_) | Self::SweepTemps(_) | Self::Command(_) | Self::Archive(_) => {
                Guard::None
            }
        }
    }
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The work finished.
    Done,
    /// Some work landed and some did not; the report names it.
    Partial(PartialFailure),
    /// The identity guard no longer matched, so nothing changed.
    Skipped,
    /// A deadline expired.
    TimedOut,
    /// Cancellation stopped the work; a partial result may remain.
    Cancelled,
    /// The work stopped on an error; a partial result may remain.
    Failed(OpFailure),
    /// The work changed nothing and can be rerun after authorization.
    NeedsPrivilege(PrivilegeError),
}

/// What a progress count measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressUnit {
    /// Bytes copied.
    Bytes,
    /// Filesystem members visited.
    Members,
}

/// What happened to a job. Only `Settled` closes one job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpEvent {
    /// The job left the queue and started working.
    Started {
        /// The job.
        id: OpId,
    },
    /// Bytes copied so far.
    Progress {
        /// The job.
        id: OpId,
        /// Bytes copied so far.
        copied: u64,
        /// The source size seen before the copy began.
        total: u64,
        /// What the counts measure.
        unit: ProgressUnit,
    },
    /// A replaced victim landed in the Trash.
    VictimStashed {
        /// The job.
        id: OpId,
        /// The path the victim held.
        original: PathBuf,
        /// The trash entry name.
        trashed: PathBuf,
    },
    /// One destination landed with its identity.
    Landed {
        /// The job.
        id: OpId,
        /// The path that now holds the landed entry.
        path: PathBuf,
        /// The identity now at the destination.
        identity: FileId,
    },
    /// A private extraction stage or temp is ready for the shell to land.
    Staged {
        /// The job.
        id: OpId,
        /// The stage directory or the temp file.
        stage: PathBuf,
        /// The final path when the stage is one file member's temp.
        final_path: Option<PathBuf>,
        /// Members delivered to the stage.
        members: u64,
        /// Members the stage skipped or failed.
        skipped: u64,
    },
    /// A command child produced output.
    CommandOutput {
        /// The job.
        id: OpId,
        /// Captured stdout.
        stdout: String,
        /// Captured stderr.
        stderr: String,
    },
    /// The job ended. Exactly one follows every submit.
    Settled {
        /// The job.
        id: OpId,
        /// How it ended.
        outcome: Outcome,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Pending,
    Running,
}

/// A pause gate around one worker's checkpoints.
#[derive(Debug, Default)]
struct PauseGate {
    paused: Mutex<bool>,
    wake: Condvar,
}

impl PauseGate {
    fn pause(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = true;
        }
    }

    fn resume(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = false;
        }
        self.wake.notify_all();
    }

    fn paused(&self) -> bool {
        self.paused.lock().is_ok_and(|paused| *paused)
    }

    fn wait_if_paused(&self, cancel: &AtomicBool) {
        let Ok(mut paused) = self.paused.lock() else {
            return;
        };
        while *paused && !cancel.load(Ordering::Acquire) {
            let Ok(next) = self.wake.wait(paused) else {
                return;
            };
            paused = next;
        }
    }
}

/// The pause and cancel handles for one submitted job.
#[derive(Debug)]
pub struct OpControls {
    cancel: Arc<AtomicBool>,
    gate: PauseGate,
}

impl Default for OpControls {
    fn default() -> Self {
        Self::new()
    }
}

impl OpControls {
    /// Build one idle control set for a caller outside the queue.
    #[must_use]
    pub fn new() -> Self {
        Self { cancel: Arc::new(AtomicBool::new(false)), gate: PauseGate::default() }
    }

    /// Ask the job to pause at its next checkpoint.
    pub fn pause(&self) {
        self.gate.pause();
    }

    /// Resume a paused job and wake its worker.
    pub fn resume(&self) {
        self.gate.resume();
    }

    /// Ask the job to cancel and wake a paused worker.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.gate.resume();
    }

    /// Whether the job is paused.
    #[must_use]
    pub fn paused(&self) -> bool {
        self.gate.paused()
    }

    /// Whether the job was cancelled.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// The cancel flag itself, for a streaming archive reader that checks it
    /// per chunk instead of going through a checkpoint.
    #[must_use]
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    /// An owned handle to the cancel flag, for a stream that outlives one call.
    #[must_use]
    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    fn checkpoint(&self) -> Result<(), Fault> {
        if self.cancelled() {
            return Err(Fault::Cancelled);
        }
        self.gate.wait_if_paused(&self.cancel);
        if self.cancelled() { Err(Fault::Cancelled) } else { Ok(()) }
    }
}

impl ProgressControl for OpControls {
    fn pause(&self) {
        self.pause();
    }

    fn resume(&self) {
        self.resume();
    }

    fn cancel(&self) {
        self.cancel();
    }

    fn paused(&self) -> bool {
        self.paused()
    }
}

/// One submitted job and its controls.
#[derive(Debug, Clone)]
pub struct OpHandle {
    id: OpId,
    controls: Arc<OpControls>,
}

impl OpHandle {
    /// The job id.
    #[must_use]
    pub const fn id(&self) -> OpId {
        self.id
    }

    /// The pause and cancel controls.
    #[must_use]
    pub fn controls(&self) -> Arc<OpControls> {
        Arc::clone(&self.controls)
    }
}

struct Shared {
    sink: EventSink,
    controls: Mutex<HashMap<OpId, Arc<OpControls>>>,
    phases: Mutex<HashMap<OpId, Phase>>,
    devices: Mutex<HashMap<(u64, u64), bool>>,
    next_id: AtomicU64,
    /// Serializes submit and clear/shutdown registration so a job cannot be
    /// queued after a stop or removed while still pending in the queue.
    lifecycle: Mutex<bool>,
}

/// A fixed worker pool deciding where each job stands.
pub struct Engine {
    pool: WorkPool<Job>,
    shared: Arc<Shared>,
}

impl fmt::Debug for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Engine").field("pool", &self.pool).finish_non_exhaustive()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn process(shared: &Arc<Shared>, job: Job) {
    let id = job.id();
    // A poisoned map still holds its data: recovering it is what lets the job
    // settle instead of vanishing with no event.
    let controls = shared.controls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).map(Arc::clone);
    let Some(controls) = controls else {
        return;
    };
    let started = match shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(&id) {
        Some(phase) if *phase == Phase::Pending => {
            *phase = Phase::Running;
            true
        }
        _ => false,
    };
    if !started {
        return;
    }
    if controls.cancelled() {
        settle(shared, id, Outcome::Cancelled);
        return;
    }
    (shared.sink)(OpEvent::Started { id });

    let result = match job {
        Job::Copy(job) if job.elevation == Elevation::Sudo => sudo::run_copy(&shared.sink, &controls, &job),
        Job::Copy(job) => copy::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Delete(job) if job.elevation == Elevation::Sudo => sudo::run_delete(&shared.sink, &controls, &job),
        Job::Delete(job) => delete::run(&shared.sink, &controls, &job),
        Job::Move(job) if job.elevation == Elevation::Sudo => sudo::run_move(&shared.sink, &controls, &job),
        Job::Move(job) => r#move::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Trash(job) if job.elevation == Elevation::Sudo => sudo::run_trash(&shared.sink, &controls, &job),
        Job::Trash(job) => trash::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Restore(job) if job.elevation == Elevation::Sudo => sudo::run_restore(&shared.sink, &controls, &job),
        Job::Restore(job) => restore::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Create(job) if job.elevation == Elevation::Sudo => sudo::run_create(&shared.sink, &controls, &job),
        Job::Create(job) => create::run(&shared.sink, &controls, &job),
        Job::DeleteForever(job) if job.elevation == Elevation::Sudo => {
            sudo::run_delete_forever(&shared.sink, &controls, &job)
        }
        Job::DeleteForever(job) => delete::run_forever(&shared.sink, &controls, &job),
        Job::EmptyTrash(job) if job.elevation == Elevation::Sudo => {
            sudo::run_empty_trash(&shared.sink, &controls, &job)
        }
        Job::EmptyTrash(job) => empty_trash::run(&shared.sink, &controls, &job),
        Job::SweepTemps(job) => sweep::run(&shared.sink, &controls, &job),
        Job::Command(job) => command::run(&shared.sink, &controls, job.id, &job.spec),
        Job::Archive(job) => archive::run(&shared.sink, &controls, &job),
    };
    let outcome = match result {
        Ok(()) if controls.cancelled() => Outcome::Cancelled,
        Ok(()) => Outcome::Done,
        Err(Fault::Cancelled) => Outcome::Cancelled,
        Err(Fault::Skipped) => Outcome::Skipped,
        Err(Fault::TimedOut) => Outcome::TimedOut,
        Err(Fault::Partial(partial)) => Outcome::Partial(*partial),
        Err(Fault::Failed(OpFailure::Privilege(error))) => Outcome::NeedsPrivilege(error),
        Err(Fault::Failed(failure)) => Outcome::Failed(failure),
    };
    settle(shared, id, outcome);
}

fn settle(shared: &Shared, id: OpId, outcome: Outcome) {
    shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
    shared.controls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
    (shared.sink)(OpEvent::Settled { id, outcome });
}

#[cfg(test)]
mod tests;
