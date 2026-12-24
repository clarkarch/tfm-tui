//! Trash execution: claim metadata, then move the entry.
//!
//! The info file is written before the entry moves, so an interrupted run
//! leaves at most an orphan info that the next claim skips. A failed move
//! removes the fresh info again. A cross-device move copies first and keeps
//! the info when the source removal only partly succeeds.

use super::{
    Conflict, Fault, Landing, MoveJob, OpControls, OpEvent, PartialFailure, ProgressUnit, Remaining, TrashJob,
    check_guard, split,
};
use crate::fs::trash;
use crate::sys::dir;
use std::path::Path;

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
    move_job.elevation = job.elevation;
    match super::r#move::run(sink, devices, controls, &move_job) {
        Ok(()) => {
            (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
            Ok(())
        }
        Err(Fault::Failed(failure)) if trashed_entry_present(&target) => {
            let summary = format!("{} stays in Trash; couldn't remove the source: {failure}", target.display());
            let remaining = if failure.is_privilege() { Remaining::SourceRemoval } else { Remaining::None };
            Err(Fault::Partial(Box::new(PartialFailure::from_failure(summary, failure, remaining))))
        }
        Err(Fault::Partial(partial)) if trashed_entry_present(&target) => {
            Err(Fault::Partial(Box::new(PartialFailure {
                message: format!(
                    "{} stays in Trash; couldn't remove the source: {}",
                    target.display(),
                    partial.message
                ),
                ..*partial
            })))
        }
        Err(error) => {
            let _ = trash::remove_info(&job.root, &claim.files_name);
            Err(error)
        }
    }
}

/// Whether the Trash copy of an entry is there, never following a link.
///
/// A trashed dangling symlink is still a trashed entry: its info file must
/// survive, so the presence test is a no-follow stat, not `exists`.
fn trashed_entry_present(path: &Path) -> bool {
    crate::sys::stat::lstat(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::trashed_entry_present;

    #[test]
    fn a_dangling_trashed_link_still_counts_as_present() {
        let root = std::env::temp_dir().join(format!("tfm-trash-present-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the tree");
        let dangling = root.join("dangling");
        std::os::unix::fs::symlink(root.join("missing"), &dangling).expect("the link");

        assert!(!dangling.exists(), "exists follows the link and misses it");
        assert!(trashed_entry_present(&dangling), "the entry itself is there");
        assert!(!trashed_entry_present(&root.join("absent")));

        let _ = std::fs::remove_dir_all(&root);
    }
}
