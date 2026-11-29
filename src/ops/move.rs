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
//! - A destination that already exists is refused without `force`.
//! - A cancelled copy keeps the source, even when the last chunk had already
//!   landed. A duplicate is safer than a lost file.
//! - A failed copy keeps the source and whatever partial destination landed.
//! - Only the successful cross-device path deletes the source, through the
//!   normal depth-first delete.

use super::{CopyJob, DeleteJob, Fault, OpControls, OpEvent, ProgressUnit, delete, fail, split};
use crate::sys::{dir, stat};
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
    job: &super::MoveJob,
) -> Result<(), Fault> {
    let transfer = decide(&job.from, &job.to)?;
    if stat::lstat(&job.to).is_ok() && !job.force {
        return Err(Fault::Failed(format!("{} already exists", job.to.display())));
    }
    run_with(sink, devices, controls, job, transfer)
}

/// Runs a move with an explicit transfer, skipping the device probe.
///
/// The decision test and the cancelled-copy test call this directly so they do
/// not depend on the machine's mount layout.
pub(super) fn run_with(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &super::MoveJob,
    transfer: Transfer,
) -> Result<(), Fault> {
    match transfer {
        Transfer::Rename => rename(sink, controls, job),
        Transfer::CopyThenDelete => copy_then_delete(sink, devices, controls, job),
    }
}

/// Compares the source device with the destination's device.
///
/// A missing destination resolves through its parent directory, since that is
/// the device the new name would land on.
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

fn rename(sink: &super::EventSink, controls: &OpControls, job: &super::MoveJob) -> Result<(), Fault> {
    controls.checkpoint()?;
    let (from_parent_path, from_name) = split(&job.from)?;
    let (to_parent_path, to_name) = split(&job.to)?;
    let from_parent = dir::open_dir(&from_parent_path)?;
    let to_parent = dir::open_dir(&to_parent_path)?;
    controls.checkpoint()?;
    dir::rename_at(&from_parent, &from_name, &to_parent, &to_name)?;
    (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
    Ok(())
}

fn copy_then_delete(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &super::MoveJob,
) -> Result<(), Fault> {
    let mut copy_job = CopyJob::new(job.from.clone(), job.to.clone(), job.follow, job.force);
    copy_job.id = job.id;
    super::copy::run(sink, devices, controls, &copy_job)?;
    if controls.cancelled() {
        return Ok(());
    }
    delete::run(sink, controls, &DeleteJob::new(job.from.clone()))
}
