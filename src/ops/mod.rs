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
mod r#move;
mod restore;
mod sweep;
mod trash;
mod undo;

pub use archive::{ArchiveJob, CompressJob, ExtractJob, ExtractMembers};
pub use command::{CommandMode, CommandOutcome, CommandSpec, run_once, run_once_with_timeout, shell_quote};

/// Whether `inner` is `outer` or sits below it, by path components.
///
/// A component prefix, not a byte prefix: `/a/b` is inside `/a` while `/a/bc`
/// is not.
#[must_use]
pub fn is_within_or_equal(outer: &std::path::Path, inner: &std::path::Path) -> bool {
    inner == outer || inner.starts_with(outer)
}
pub(crate) use delete::remove_tree_at;
pub use undo::{HISTORY_CAP, History, UndoBatch, UndoStep};

use crate::fs::identity::FileId;
use crate::fs::trash::{TrashInfo, TrashRoot};
use crate::notify::model::ProgressControl;
use crate::work::{Priority, WorkPool};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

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
}

impl CopyJob {
    /// Builds a copy job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    pub fn new(from: PathBuf, to: PathBuf, follow: bool, landing: Landing, conflict: Conflict) -> Self {
        Self { id: OpId::new(0), from, to, follow, landing, conflict, guard: Guard::None, trash_root: None }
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
}

impl DeleteJob {
    /// Builds a delete job. [`Engine::submit`] replaces the placeholder id.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { id: OpId::new(0), path, guard: Guard::None }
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
}

impl TrashJob {
    /// Builds a trash job.
    #[must_use]
    pub fn new(path: PathBuf, root: TrashRoot) -> Self {
        Self { id: OpId::new(0), path, root, guard: Guard::None }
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
}

impl RestoreJob {
    /// Builds a restore job.
    #[must_use]
    pub fn new(root: TrashRoot, files_name: PathBuf) -> Self {
        Self { id: OpId::new(0), root, files_name, guard: Guard::None }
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
}

impl CreateJob {
    /// Builds a create job.
    #[must_use]
    pub fn new(path: PathBuf, kind: CreateKind) -> Self {
        Self { id: OpId::new(0), path, kind }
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
}

impl DeleteForeverJob {
    /// Builds a permanent delete job.
    #[must_use]
    pub fn new(path: PathBuf, info: Option<PathBuf>) -> Self {
        Self { id: OpId::new(0), path, info, guard: Guard::None }
    }
}

/// An empty every given trash root.
#[derive(Clone, Debug)]
pub struct EmptyTrashJob {
    /// The id stamped by [`Engine::submit`].
    pub id: OpId,
    /// The roots to empty.
    pub roots: Vec<TrashRoot>,
}

impl EmptyTrashJob {
    /// Builds an empty-trash job.
    #[must_use]
    pub fn new(roots: Vec<TrashRoot>) -> Self {
        Self { id: OpId::new(0), roots }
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
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The work finished.
    Done,
    /// Some work landed and some did not; the report names it.
    Partial(String),
    /// The identity guard no longer matched, so nothing changed.
    Skipped,
    /// A deadline expired.
    TimedOut,
    /// Cancellation stopped the work; a partial result may remain.
    Cancelled,
    /// The work stopped on an error; a partial result may remain.
    Failed(String),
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

/// A worker-side fault: cooperative cancellation or a real error.
#[derive(Debug)]
pub enum Fault {
    /// The job was cancelled.
    Cancelled,
    /// The identity guard no longer matched.
    Skipped,
    /// A deadline expired.
    TimedOut,
    /// Some work landed and some did not.
    Partial(String),
    /// The job failed with a message.
    Failed(String),
}

impl Fault {
    fn from_errno(error: rustix::io::Errno) -> Self {
        Self::Failed(error.to_string())
    }
}

impl From<rustix::io::Errno> for Fault {
    fn from(error: rustix::io::Errno) -> Self {
        Self::from_errno(error)
    }
}

fn fail(error: rustix::io::Errno) -> Fault {
    Fault::from_errno(error)
}

impl Engine {
    /// Spawns an engine with `workers` threads.
    ///
    /// The sink receives every event on a worker thread, so it must not block
    /// on the UI thread.
    #[must_use]
    #[allow(clippy::needless_pass_by_value, reason = "the engine owns the sink and shares it with every worker")]
    pub fn new(workers: usize, sink: EventSink) -> Self {
        let shared = Arc::new(Shared {
            sink,
            controls: Mutex::new(HashMap::new()),
            phases: Mutex::new(HashMap::new()),
            devices: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        });
        let processor_shared = Arc::clone(&shared);
        let pool = WorkPool::new(workers, Arc::new(move |job| process(&processor_shared, job)));
        Self { pool, shared }
    }

    /// Queues `job` and returns its id.
    ///
    /// An engine that already stopped settles the job `Cancelled` right away.
    pub fn submit(&self, mut job: Job, priority: Priority) -> OpHandle {
        let id = OpId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        job.set_id(id);
        let controls = Arc::new(OpControls::default());
        let handle = OpHandle { id, controls: Arc::clone(&controls) };
        if self.pool.phase() == crate::work::PhaseView::Stopped {
            self.settle(id, Outcome::Cancelled);
            return handle;
        }
        if let Ok(mut current) = self.shared.controls.lock() {
            let _ = current.insert(id, controls);
        }
        if let Ok(mut phases) = self.shared.phases.lock() {
            let _ = phases.insert(id, Phase::Pending);
        }
        self.pool.enqueue(job, priority, Duration::ZERO);
        if self.pool.phase() == crate::work::PhaseView::Stopped {
            self.settle_pending(id);
        }
        handle
    }

    /// Asks the job to stop at its next check.
    ///
    /// Reports whether the id was still unsettled.
    pub fn cancel(&self, id: OpId) -> bool {
        let controls = self.shared.controls.lock().ok().and_then(|current| current.get(&id).map(Arc::clone));
        let Some(controls) = controls else {
            return false;
        };
        controls.cancel();
        true
    }

    /// Settles every pending job `Cancelled` and drops it from the queue.
    ///
    /// Running jobs finish normally.
    pub fn clear(&self) {
        let taking = self.take_pending();
        self.pool.clear();
        for id in taking {
            self.settle(id, Outcome::Cancelled);
        }
    }

    /// Settles pending jobs, stops the pool, and joins the workers.
    pub fn shutdown(&mut self) {
        // A paused running job would otherwise hold the worker join forever.
        if let Ok(controls) = self.shared.controls.lock() {
            for control in controls.values() {
                control.cancel();
            }
        }
        let taking = self.take_pending();
        self.pool.shutdown();
        for id in taking {
            self.settle(id, Outcome::Cancelled);
        }
    }

    fn take_pending(&self) -> Vec<OpId> {
        let Ok(mut phases) = self.shared.phases.lock() else {
            return Vec::new();
        };
        let taking: Vec<OpId> =
            phases.iter().filter_map(|(id, phase)| (*phase == Phase::Pending).then_some(*id)).collect();
        for id in &taking {
            let _ = phases.remove(id);
        }
        drop(phases);
        if let Ok(mut controls) = self.shared.controls.lock() {
            for id in &taking {
                let _ = controls.remove(id);
            }
        }
        taking
    }

    fn settle_pending(&self, id: OpId) {
        let Ok(mut phases) = self.shared.phases.lock() else {
            return;
        };
        if phases.get(&id) != Some(&Phase::Pending) {
            return;
        }
        let _ = phases.remove(&id);
        drop(phases);
        if let Ok(mut controls) = self.shared.controls.lock() {
            let _ = controls.remove(&id);
        }
        (self.shared.sink)(OpEvent::Settled { id, outcome: Outcome::Cancelled });
    }

    fn settle(&self, id: OpId, outcome: Outcome) {
        self.shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        self.shared.controls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        (self.shared.sink)(OpEvent::Settled { id, outcome });
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn process(shared: &Arc<Shared>, job: Job) {
    let id = job.id();
    let controls = shared.controls.lock().ok().and_then(|current| current.get(&id).map(Arc::clone));
    let Some(controls) = controls else {
        return;
    };
    let started = shared.phases.lock().is_ok_and(|mut phases| match phases.get_mut(&id) {
        Some(phase) if *phase == Phase::Pending => {
            *phase = Phase::Running;
            true
        }
        _ => false,
    });
    if !started {
        return;
    }
    if controls.cancelled() {
        settle(shared, id, Outcome::Cancelled);
        return;
    }
    (shared.sink)(OpEvent::Started { id });

    let result = match job {
        Job::Copy(job) => copy::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Delete(job) => delete::run(&shared.sink, &controls, &job),
        Job::Move(job) => r#move::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Trash(job) => trash::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Restore(job) => restore::run(&shared.sink, &shared.devices, &controls, &job),
        Job::Create(job) => create::run(&shared.sink, &controls, &job),
        Job::DeleteForever(job) => delete::run_forever(&shared.sink, &controls, &job),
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
        Err(Fault::Partial(message)) => Outcome::Partial(message),
        Err(Fault::Failed(message)) => Outcome::Failed(message),
    };
    settle(shared, id, outcome);
}

fn settle(shared: &Shared, id: OpId, outcome: Outcome) {
    shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
    shared.controls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
    (shared.sink)(OpEvent::Settled { id, outcome });
}

/// Splits a path into its parent directory and its final name.
///
/// An empty parent becomes `.`, so a bare relative name still opens.
fn split(path: &std::path::Path) -> Result<(PathBuf, PathBuf), Fault> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let Some(name) = path.file_name() else {
        return Err(Fault::Failed(format!("The path has no name: {}", path.display())));
    };
    Ok((parent, PathBuf::from(name)))
}

/// The absolute form of `path`, lexical when canonicalize fails.
fn absolute(path: &std::path::Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Refuses a copy or move of a directory into its own subtree.
pub(super) fn refuse_descendant(from: &std::path::Path, to: &std::path::Path) -> Result<(), Fault> {
    let source = crate::sys::path::canonicalize(from).unwrap_or_else(|_| absolute(from));
    let target = match crate::sys::path::canonicalize(to) {
        Ok(target) => target,
        Err(_) => {
            let parent = to
                .parent()
                .map(crate::sys::path::canonicalize)
                .and_then(Result::ok)
                .unwrap_or_else(|| to.parent().map_or_else(|| absolute(to), absolute));
            match to.file_name() {
                Some(name) => parent.join(name),
                None => parent,
            }
        }
    };
    if target == source || target.starts_with(&source) {
        return Err(Fault::Failed(format!("Can't put {} inside {}.", target.display(), source.display())));
    }
    Ok(())
}

/// The identity of `name` below `dirfd`, without following a link.
pub(super) fn identity_at(dirfd: &rustix::fd::OwnedFd, name: &std::path::Path) -> Result<FileId, Fault> {
    #[cfg(target_os = "linux")]
    {
        crate::sys::stat::identity_at(dirfd, name).map_err(Fault::from)
    }
    #[cfg(not(target_os = "linux"))]
    {
        crate::sys::stat::stat_at(dirfd, name).map(|metadata| FileId::from_stat(&metadata)).map_err(Fault::from)
    }
}

/// Captures a guard when the job carries none, and checks one when it does.
pub(super) fn check_guard(dirfd: &rustix::fd::OwnedFd, name: &std::path::Path, guard: Guard) -> Result<(), Fault> {
    match guard {
        Guard::None => Ok(()),
        Guard::Same(identity) => {
            if identity.still_matches_at(dirfd, name) {
                Ok(())
            } else {
                Err(Fault::Skipped)
            }
        }
    }
}

/// Picks the first untaken `(copy)` sibling.
pub(super) fn unique_name(dirfd: &rustix::fd::OwnedFd, name: &std::ffi::OsStr) -> Result<std::ffi::OsString, Fault> {
    if crate::sys::stat::stat_at(dirfd, std::path::Path::new(name)).is_err() {
        return Ok(name.to_os_string());
    }
    for attempt in 1..=10_000_u32 {
        let candidate = crate::fs::name::copy_name(name, attempt);
        if crate::sys::stat::stat_at(dirfd, std::path::Path::new(&candidate)).is_err() {
            return Ok(candidate);
        }
    }
    Err(Fault::Failed(format!("No free name for {}.", name.to_string_lossy())))
}

/// Stashes an existing destination in the Trash before a replace landing.
///
/// A failed stash aborts the caller.
pub(super) fn stash_victim(
    dirfd: &rustix::fd::OwnedFd,
    name: &std::ffi::OsStr,
    original: &std::path::Path,
    root: &TrashRoot,
    sink: &EventSink,
    id: OpId,
    controls: &OpControls,
) -> Result<(), Fault> {
    controls.checkpoint()?;
    root.ensure()?;
    let files = crate::sys::dir::open_dir(&root.files)?;
    let claim = crate::fs::trash::claim(root, original, name)?;
    let claimed = std::path::Path::new(&claim.files_name);
    match r#move::rename_noreplace(dirfd, std::path::Path::new(name), &files, claimed) {
        Ok(()) => {}
        Err(rustix::io::Errno::XDEV) => {
            let mut copy = CopyJob::new(
                original.to_path_buf(),
                root.files.join(&claim.files_name),
                false,
                Landing::Exact,
                Conflict::Fail,
            );
            copy.id = id;
            let devices = Mutex::new(HashMap::new());
            // The stash is one detail of the caller's job, so its internal
            // copy and delete report no landing or progress of their own.
            let quiet: EventSink = Arc::new(|_| {});
            if let Err(error) = copy::run(&quiet, &devices, controls, &copy) {
                // Nothing landed in the trash, so its info is an orphan.
                let _ = crate::fs::trash::remove_info(root, &claim.files_name);
                return Err(error);
            }
            // A failed source delete keeps the complete trash copy and its
            // info: the source may be partial, and the copy is restorable.
            if let Err(error) = delete::run(&quiet, controls, &DeleteJob::new(original.to_path_buf())) {
                (sink)(OpEvent::VictimStashed {
                    id,
                    original: original.to_path_buf(),
                    trashed: root.files.join(&claim.files_name),
                });
                return Err(error);
            }
        }
        Err(error) => {
            let _ = crate::fs::trash::remove_info(root, &claim.files_name);
            return Err(Fault::from(error));
        }
    }
    (sink)(OpEvent::VictimStashed {
        id,
        original: original.to_path_buf(),
        trashed: root.files.join(&claim.files_name),
    });
    crate::sys::file::fsync_dir(&files)?;
    Ok(())
}

/// Lands a temporary name at its destination.
///
/// `replace_root` is required for a `Conflict::Replace` landing.
pub(super) fn land(
    dirfd: &rustix::fd::OwnedFd,
    temp: &std::path::Path,
    name: &std::path::Path,
    original: &std::path::Path,
    landing: Landing,
    conflict: Conflict,
    replace_root: Option<&TrashRoot>,
    sink: &EventSink,
    id: OpId,
    controls: &OpControls,
) -> Result<PathBuf, Fault> {
    let landed_name: PathBuf = match landing {
        Landing::Unique => {
            controls.checkpoint()?;
            match r#move::rename_noreplace(dirfd, temp, dirfd, name) {
                Ok(()) => name.to_owned(),
                Err(rustix::io::Errno::EXIST) => {
                    // Another writer took the name after the unique scan.
                    let base = name.file_name().unwrap_or_else(|| std::ffi::OsStr::new("copy"));
                    let bumped = unique_name(dirfd, base)?;
                    let bumped = PathBuf::from(bumped);
                    r#move::rename_noreplace(dirfd, temp, dirfd, &bumped)?;
                    bumped
                }
                Err(error) => return Err(Fault::from(error)),
            }
        }
        Landing::Exact => {
            if crate::sys::stat::stat_at(dirfd, name).is_ok() {
                match conflict {
                    Conflict::Fail => return Err(Fault::Failed(format!("That name is taken: {}", name.display()))),
                    Conflict::Replace => {
                        let Some(root) = replace_root else {
                            return Err(Fault::Failed("No Trash is available to replace it.".to_owned()));
                        };
                        let Some(base) = name.file_name() else {
                            return Err(Fault::Failed(format!("The destination has no name: {}", name.display())));
                        };
                        stash_victim(dirfd, base, original, root, sink, id, controls)?;
                    }
                }
            }
            controls.checkpoint()?;
            match r#move::rename_noreplace(dirfd, temp, dirfd, name) {
                Ok(()) => {}
                Err(rustix::io::Errno::EXIST) if conflict == Conflict::Replace => {
                    let Some(root) = replace_root else {
                        return Err(Fault::Failed(format!("That name is taken: {}", name.display())));
                    };
                    let Some(base) = name.file_name() else {
                        return Err(Fault::Failed(format!("The destination has no name: {}", name.display())));
                    };
                    stash_victim(dirfd, base, original, root, sink, id, controls)?;
                    r#move::rename_noreplace(dirfd, temp, dirfd, name)?;
                }
                Err(error) => return Err(Fault::from(error)),
            }
            name.to_owned()
        }
    };
    crate::sys::file::fsync_dir(dirfd)?;
    Ok(landed_name)
}

/// Removes a temp file, link, or tree below `dirfd`, best effort.
pub(super) fn remove_temp(dirfd: &rustix::fd::OwnedFd, name: &std::path::Path) {
    let Ok(metadata) = crate::sys::stat::stat_at(dirfd, name) else {
        return;
    };
    if crate::sys::stat::is_dir(&metadata) {
        let _ = remove_tree_at(dirfd, name);
    } else {
        let _ = crate::sys::dir::remove_file_at(dirfd, name);
    }
}

#[cfg(test)]
mod tests;
