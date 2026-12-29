//! Restore execution: read the info, create parents, land uniquely, remove info.
//!
//! Restore reuses the move engine so a cross-device restore still copies first
//! and deletes only after a complete destination. The info is removed only after
//! the destination lands; a failed restore keeps it.

use super::{Conflict, Fault, Landing, MoveJob, OpControls, OpEvent, ProgressUnit, RestoreJob, check_guard, split};
use crate::fs::trash;
use crate::sys::{dir, stat};
use std::path::Path;

pub(super) fn run(
    sink: &super::EventSink,
    devices: &std::sync::Mutex<std::collections::HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &RestoreJob,
) -> Result<(), Fault> {
    let files = dir::open_dir(&job.root.files)?;
    check_guard(&files, &job.files_name, job.guard)?;
    let info = trash::read_info(&job.root, job.files_name.as_os_str())?;
    let original = info.original().map_err(|()| Fault::message("The Trash record is damaged."))?;
    let (parent_path, name) = split(&original)?;
    let root = dir::open_dir(Path::new("/"))?;
    dir::create_dir_all_at_following(&root, &parent_path)?;
    let _parent = dir::open_dir(&parent_path)?;
    let metadata = stat::stat_at(&files, &job.files_name)?;
    let mut move_job =
        MoveJob::new(job.root.files.join(&job.files_name), original.clone(), false, Landing::Unique, Conflict::Fail);
    move_job.id = job.id;
    move_job.guard = job.guard;
    move_job.elevation = job.elevation;
    // Directories could otherwise be restored into their own subtree.
    if stat::is_dir(&metadata) {
        let target = parent_path.join(&name);
        super::refuse_descendant(&job.root.files.join(&job.files_name), &target)?;
    }
    super::r#move::run(sink, devices, controls, &move_job)?;
    // The payload already landed; a stale info cleanup is a warning, not a
    // failed restore.
    if let Err(error) = trash::remove_info(&job.root, job.files_name.as_os_str())
        && error != rustix::io::Errno::NOENT
    {
        (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
        return Err(Fault::partial(format!("Restored {}, but its Trash info stayed: {error}", original.display())));
    }
    (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
    Ok(())
}
