//! Operation submission, batch progress, and outcome toasts.
//!
//! ## States
//!
//! - `Clipboard` holds paths and their copy or cut mode.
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
//! - Only a settled internal cut clears the internal clipboard; a settled
//!   external paste leaves it live.
//!
//! ## Layout
//!
//! - [`batch`]: the batch, conflict, and clipboard types.
//! - [`transfer`]: clipboard, pane transfer, duplicate, trash, and drop entry
//!   points, plus the toast helpers.
//! - [`submission`]: preparing entries, asking about collisions, and starting
//!   the jobs.
//! - [`settlement`]: progress events, per-job outcomes, and finishing a batch.
//! - [`landing`]: stage cleanup, unique names, and undo-plan refresh.
//! - [`commands`]: inline create and rename, trash actions, and undo/redo.

mod batch;
mod commands;
mod landing;
mod retry;
mod settlement;
mod submission;
mod transfer;

pub(super) use batch::{
    Batch, BatchKind, BatchTag, Clipboard, ExtractBatch, OperationPlace, PendingConflict, PendingCreate, RenamePrep,
    StageSource,
};
pub(super) use landing::{clean_stages, ended, remove_staging, unique_path};
