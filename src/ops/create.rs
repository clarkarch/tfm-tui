//! Create execution: one exclusive file or folder.
//!
//! The placeholder name is chosen by the caller; an existing name fails rather
//! than replacing it.

use super::{CreateJob, CreateKind, Fault, OpControls, OpEvent, ProgressUnit, split};
use crate::sys::{dir, file};

pub(super) fn run(sink: &super::EventSink, controls: &OpControls, job: &CreateJob) -> Result<(), Fault> {
    let (parent_path, name) = split(&job.path)?;
    let parent = dir::open_dir(&parent_path)?;
    controls.checkpoint()?;
    match job.kind {
        CreateKind::File => {
            let _ = file::create_exclusive_at(&parent, &name)?;
        }
        CreateKind::Folder => dir::mkdir_exclusive_at(&parent, &name)?,
    }
    if let Ok(identity) = super::identity_at(&parent, &name) {
        (sink)(OpEvent::Landed { id: job.id, path: job.path.clone(), identity });
    }
    (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
    Ok(())
}
