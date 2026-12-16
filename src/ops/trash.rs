//! Trash execution: claim metadata, then move the entry.
//!
//! The info file is written before the entry moves, so an interrupted run
//! leaves at most an orphan info that the next claim skips. A failed move
//! removes the fresh info again. A cross-device move copies first and keeps
//! the info when the source removal only partly succeeds.

use super::{Conflict, Fault, Landing, MoveJob, OpControls, OpEvent, ProgressUnit, TrashJob, check_guard, split};
use crate::fs::trash;
use crate::sys::dir;

pub(super) fn run(
    sink: &super::EventSink,
    devices: &std::sync::Mutex<std::collections::HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &TrashJob,
) -> Result<(), Fault> {
    let (parent_path, name) = split(&job.path)?;
    let parent = dir::open_dir(&parent_path)?;
    check_guard(&parent, &name, job.guard)?;
    job.root.ensure()?;
    let claim = trash::claim(&job.root, &job.path, name.as_os_str())?;
    let target = job.root.files.join(&claim.files_name);
    let mut move_job = MoveJob::new(job.path.clone(), target.clone(), false, Landing::Exact, Conflict::Fail);
    move_job.id = job.id;
    move_job.guard = job.guard;
    match super::r#move::run(sink, devices, controls, &move_job) {
        Ok(()) => {
            (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
            Ok(())
        }
        Err(Fault::Failed(message) | Fault::Partial(message)) if target.exists() => {
            Err(Fault::Partial(format!("{} stays in Trash; couldn't remove the source: {message}", target.display())))
        }
        Err(error) => {
            let _ = trash::remove_info(&job.root, &claim.files_name);
            Err(error)
        }
    }
}
