//! Move execution: one rename, or a copy followed by a source delete.
//!
//! ## Decision
//!
//! Both sides are statted first. A matching `st_dev` renames the entry, which
//! keeps every inode and byte and costs one syscall. A different device cannot
//! rename, so the copy engine runs and the source is deleted only after the copy
//! returned `Ok`.
//!
//! ## Invariants
//!
//! - A destination that already exists is a conflict; `Conflict::Replace`
//!   stashes it first.
//! - A cancelled copy keeps the source, even when the last chunk had already
//!   landed. A duplicate is safer than a lost file.
//! - A complete destination is kept when the source delete fails; the job
//!   settles `Partial`.
//! - A directory move into its own subtree fails before any byte moves.

use super::{
    Conflict, CopyJob, Fault, Landing, MoveJob, OpControls, OpEvent, ProgressUnit, check_guard, delete, fail,
    identity_at, refuse_descendant, rename_noreplace, split, stash_victim, unique_name,
};
use crate::sys::{dir, stat};
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// How a move runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transfer {
    /// Same device: one `renameat`.
    Rename,
    /// Different devices: copy the entry, then delete the source.
    CopyThenDelete,
}

/// Picks the transfer from the two device ids.
pub(super) fn choose(from_dev: u64, to_dev: u64) -> Transfer {
    if from_dev == to_dev { Transfer::Rename } else { Transfer::CopyThenDelete }
}

pub(super) fn run(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &MoveJob,
) -> Result<(), Fault> {
    if job.from == job.to {
        let (parent, name) = split(&job.from)?;
        let dirfd = dir::open_dir(&parent)?;
        check_guard(&dirfd, &name, job.guard)?;
        if let Ok(identity) = identity_at(&dirfd, &name) {
            (sink)(OpEvent::Landed { id: job.id, path: job.to.clone(), identity });
        }
        (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
        return Ok(());
    }
    let metadata = stat::lstat(&job.from)?;
    if stat::is_dir(&metadata) {
        refuse_descendant(&job.from, &job.to)?;
    }
    let transfer = decide(&job.from, &job.to)?;
    run_with(sink, devices, controls, job, transfer)
}

pub(super) fn run_with(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &MoveJob,
    transfer: Transfer,
) -> Result<(), Fault> {
    match transfer {
        Transfer::Rename => rename(sink, controls, job),
        Transfer::CopyThenDelete => copy_then_delete(sink, devices, controls, job),
    }
}

fn decide(from: &Path, to: &Path) -> Result<Transfer, Fault> {
    let from_dev = stat::lstat(from)?.st_dev;
    let to_dev = match stat::lstat(to) {
        Ok(metadata) => metadata.st_dev,
        Err(Errno::NOENT) => {
            let (parent, _) = split(to)?;
            stat::lstat(&parent)?.st_dev
        }
        Err(error) => return Err(fail(error)),
    };
    Ok(choose(from_dev, to_dev))
}

fn rename(sink: &super::EventSink, controls: &OpControls, job: &MoveJob) -> Result<(), Fault> {
    let (from_parent_path, from_name) = split(&job.from)?;
    let (to_parent_path, to_name) = split(&job.to)?;
    let from_parent = dir::open_dir(&from_parent_path)?;
    let to_parent = dir::open_dir(&to_parent_path)?;
    check_guard(&from_parent, &from_name, job.guard)?;
    let Some(base) = to_name.file_name() else {
        return Err(Fault::Failed(format!("no name in {}", to_name.display())));
    };
    let final_name = match job.landing {
        Landing::Unique => unique_name(&to_parent, base)?,
        Landing::Exact => base.to_os_string(),
    };
    if stat::stat_at(&to_parent, Path::new(&final_name)).is_ok() {
        match job.conflict {
            Conflict::Fail => return Err(Fault::Failed(format!("{} already exists", final_name.to_string_lossy()))),
            Conflict::Replace => {
                let Some(root) = job.trash_root.as_ref() else {
                    return Err(Fault::Failed("no trash root for a replace landing".to_owned()));
                };
                stash_victim(&to_parent, &final_name, &job.to, root, sink, job.id, controls)?;
            }
        }
    }
    controls.checkpoint()?;
    match rename_noreplace(&from_parent, &from_name, &to_parent, Path::new(&final_name)) {
        Ok(()) => {}
        Err(Fault::Failed(_)) if job.conflict == Conflict::Replace => {
            let Some(root) = job.trash_root.as_ref() else {
                return Err(Fault::Failed(format!("{} already exists", final_name.to_string_lossy())));
            };
            stash_victim(&to_parent, &final_name, &job.to, root, sink, job.id, controls)?;
            rename_noreplace(&from_parent, &from_name, &to_parent, Path::new(&final_name))?;
        }
        Err(error) => return Err(error),
    }
    crate::sys::file::fsync_dir(&to_parent)?;
    if let Ok(identity) = identity_at(&to_parent, Path::new(&final_name)) {
        (sink)(OpEvent::Landed { id: job.id, path: job.to.clone(), identity });
    }
    (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
    Ok(())
}

fn copy_then_delete(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &MoveJob,
) -> Result<(), Fault> {
    let mut copy_job = CopyJob::new(job.from.clone(), job.to.clone(), job.follow, job.landing, job.conflict);
    copy_job.id = job.id;
    copy_job.guard = job.guard;
    copy_job.trash_root.clone_from(&job.trash_root);
    super::copy::run(sink, devices, controls, &copy_job)?;
    if controls.cancelled() {
        return Ok(());
    }
    // The destination is complete; a failed source delete keeps it.
    let (parent_path, name) = split(&job.from)?;
    let parent = dir::open_dir(&parent_path)?;
    check_guard(&parent, &name, job.guard)?;
    match delete::run(sink, controls, &super::DeleteJob::new(job.from.clone())) {
        Ok(()) | Err(Fault::Cancelled | Fault::Skipped) => Ok(()),
        Err(Fault::Failed(message) | Fault::Partial(message)) => {
            Err(Fault::Partial(format!("{} stays; source removal failed: {message}", job.to.display())))
        }
        Err(Fault::TimedOut) => Err(Fault::TimedOut),
    }
}

/// The helper a caller uses to open both parents before a rename.
pub(super) fn _open_pair(from: &Path, to: &Path) -> Result<(OwnedFd, OwnedFd), Fault> {
    let (from_parent, _) = split(from)?;
    let (to_parent, _) = split(to)?;
    Ok((dir::open_dir(&from_parent)?, dir::open_dir(&to_parent)?))
}
