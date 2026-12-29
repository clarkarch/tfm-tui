//! Empty every trash root, including orphan info files.
//!
//! Entries are removed first and their info second, so a half-done empty leaves
//! the surviving entry restorable. One failed entry does not stop the rest; the
//! job settles `Partial` when something was removed and `Failed` when nothing
//! could be.

use super::{EmptyTrashJob, Fault, OpControls, OpEvent, ProgressUnit, delete};
use crate::sys::{dir, stat};
use rustix::fd::OwnedFd;
use rustix::fs::FileType;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Entries one directory page carries.
const PAGE: usize = 256;

pub(super) fn run(sink: &super::EventSink, controls: &OpControls, job: &EmptyTrashJob) -> Result<(), Fault> {
    let mut removed = 0_u64;
    let mut first_failure: Option<super::OpFailure> = None;
    for root in &job.roots {
        controls.checkpoint()?;
        if let Err(error) = root.ensure() {
            first_failure
                .get_or_insert_with(|| super::OpFailure::Message(format!("{}: {error}", root.files.display())));
            continue;
        }
        let files = match dir::open_dir(&root.files) {
            Ok(files) => files,
            Err(error) => {
                first_failure
                    .get_or_insert_with(|| super::OpFailure::Message(format!("{}: {error}", root.files.display())));
                continue;
            }
        };
        let info = match dir::open_dir(&root.info) {
            Ok(info) => Some(info),
            Err(error) => {
                first_failure
                    .get_or_insert_with(|| super::OpFailure::Message(format!("{}: {error}", root.info.display())));
                None
            }
        };
        match empty_files(&files, controls, sink, job.id, &mut removed, &mut first_failure) {
            Ok(()) | Err(Fault::Skipped | Fault::TimedOut) => {}
            Err(Fault::Cancelled) => return Err(Fault::Cancelled),
            Err(Fault::Failed(failure)) => {
                first_failure.get_or_insert(failure);
            }
            Err(Fault::Partial(partial)) => {
                first_failure.get_or_insert(partial.failure);
            }
        }
        if let Some(info) = info {
            match empty_info(&files, &info, controls, sink, job.id, &mut removed, &mut first_failure) {
                Ok(()) => {}
                Err(Fault::Cancelled) => return Err(Fault::Cancelled),
                Err(Fault::Failed(failure)) => {
                    first_failure.get_or_insert(failure);
                }
                Err(Fault::Partial(partial)) => {
                    first_failure.get_or_insert(partial.failure);
                }
                Err(Fault::Skipped | Fault::TimedOut) => {}
            }
        }
    }
    match first_failure {
        Some(failure) if removed == 0 => Err(Fault::Failed(failure)),
        Some(failure) => {
            let message = format!("Removed {removed} items. {}", failure.text());
            Err(Fault::Partial(Box::new(super::PartialFailure::from_failure(message, failure, super::Remaining::None))))
        }
        None => Ok(()),
    }
}

fn empty_files(
    files: &OwnedFd,
    controls: &OpControls,
    sink: &super::EventSink,
    id: super::OpId,
    removed: &mut u64,
    first_failure: &mut Option<super::OpFailure>,
) -> Result<(), Fault> {
    let mut stream =
        dir::DirectoryStream::from_fd(files.try_clone().map_err(|error| Fault::message(error.to_string()))?);
    let mut page = Vec::new();
    loop {
        page.clear();
        let exhausted = stream.next_page(PAGE, &mut page)?;
        for entry in &page {
            controls.checkpoint()?;
            let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            let result = match entry.file_type() {
                FileType::Directory => delete::remove_tree_at(stream.as_fd(), name),
                _ => dir::remove_file_at(stream.as_fd(), name).map_err(Fault::from),
            };
            match result {
                Ok(()) => {
                    *removed = 1_u64.saturating_add(*removed);
                    progress(sink, id, *removed);
                }
                Err(Fault::Failed(failure)) => {
                    first_failure.get_or_insert(failure);
                }
                Err(error) => return Err(error),
            }
        }
        if exhausted {
            break;
        }
    }
    Ok(())
}

/// Removes the info of every entry that really left, plus every orphan info.
///
/// `files` is the truth: an info is removed only when its sibling entry is gone
/// from `files`. An entry the walk never reached (an early stop) or failed to
/// remove keeps its info, so it stays restorable.
fn empty_info(
    files: &OwnedFd,
    info: &OwnedFd,
    controls: &OpControls,
    sink: &super::EventSink,
    id: super::OpId,
    removed: &mut u64,
    first_failure: &mut Option<super::OpFailure>,
) -> Result<(), Fault> {
    let mut buffer = Vec::new();
    let mut names = Vec::new();
    dir::read_names(info, &mut buffer, &mut names)?;
    for entry in &names {
        controls.checkpoint()?;
        let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
        let Some(stem) = entry.name().to_bytes().strip_suffix(b".trashinfo") else {
            continue;
        };
        // Any answer but "no such entry" keeps the info: a still-present entry
        // is not an orphan, and an unreadable directory must not cost restore
        // metadata.
        match stat::stat_at(files, Path::new(OsStr::from_bytes(stem))) {
            Err(Errno::NOENT) => {}
            _ => continue,
        }
        match dir::remove_file_at(info, name) {
            Ok(()) => {
                *removed = 1_u64.saturating_add(*removed);
                progress(sink, id, *removed);
            }
            Err(Errno::NOENT) => {}
            Err(error) => {
                first_failure.get_or_insert_with(|| super::OpFailure::Message(error.to_string()));
            }
        }
    }
    Ok(())
}

fn progress(sink: &super::EventSink, id: super::OpId, done: u64) {
    (sink)(OpEvent::Progress { id, copied: done, total: 0, unit: ProgressUnit::Members });
}

#[cfg(test)]
mod tests {
    use super::empty_info;
    use crate::ops::{EventSink, OpControls, OpEvent, OpId};
    use crate::sys::dir;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-empty-trash-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// The state after an early stop: an entry the walk never reached, with its
    /// info, and a real orphan info. Only the orphan may lose its info.
    #[test]
    fn an_entry_the_walk_did_not_reach_keeps_its_file_and_info() {
        let tree = TempTree::new();
        let files_path = tree.root.join("files");
        let info_path = tree.root.join("info");
        std::fs::create_dir_all(&files_path).expect("the files directory should be created");
        std::fs::create_dir_all(&info_path).expect("the info directory should be created");
        std::fs::write(files_path.join("unprocessed"), b"data").expect("the entry should be written");
        std::fs::write(info_path.join("unprocessed.trashinfo"), "[Trash Info]\n").expect("the info should be written");
        std::fs::write(info_path.join("orphan.trashinfo"), "[Trash Info]\n").expect("the orphan should be written");

        let files = dir::open_dir(&files_path).expect("the files directory should open");
        let info = dir::open_dir(&info_path).expect("the info directory should open");
        let controls = OpControls::new();
        let sink: EventSink = Arc::new(|_: OpEvent| {});
        let mut removed = 0;
        let mut first_failure: Option<crate::ops::OpFailure> = None;
        empty_info(&files, &info, &controls, &sink, OpId::new(1), &mut removed, &mut first_failure)
            .expect("the info pass should complete");

        assert!(files_path.join("unprocessed").exists(), "the entry was never touched");
        assert!(
            info_path.join("unprocessed.trashinfo").exists(),
            "an entry still on disk must keep its info to stay restorable"
        );
        assert!(!info_path.join("orphan.trashinfo").exists(), "an orphan info is still removed");
        assert_eq!(removed, 1);
        assert!(first_failure.is_none());
    }
}
