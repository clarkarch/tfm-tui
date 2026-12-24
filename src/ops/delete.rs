//! Depth-first delete.
//!
//! One directory descriptor is held per level. Entries are removed with
//! `unlinkat`, and each directory is removed after its children.
//!
//! ## Invariants
//!
//! - A no-follow stat decides "directory", and the descent repeats that
//!   decision with a no-follow open. A name swapped for a symlink in between is
//!   unlinked, never entered, so the link's target is never deleted.
//!
//! ## Pause and progress
//!
//! Every entry passes one checkpoint, so a paused delete stops between
//! entries. Each visited entry increments a member count, and a count event is
//! sent every `PROGRESS_EVERY` entries so a large tree does not wake the UI once
//! per entry.

use super::{DeleteForeverJob, DeleteJob, Fault, OpControls, OpEvent, ProgressUnit, check_guard, split};
use crate::sys::{dir, stat};
use rustix::fd::OwnedFd;
use rustix::fs::FileType;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Visited entries between progress events.
const PROGRESS_EVERY: u64 = 32;

/// Entries one directory page carries.
const PAGE: usize = 256;

pub(super) fn run(sink: &super::EventSink, controls: &OpControls, job: &DeleteJob) -> Result<(), Fault> {
    let (parent_path, name) = split(&job.path)?;
    let parent = dir::open_dir(&parent_path)?;
    check_guard(&parent, &name, job.guard)?;
    let metadata = stat::stat_at(&parent, &name)?;
    // A symlink to a directory is unlinked, not descended: the target stays.
    if FileType::from_raw_mode(metadata.st_mode).is_symlink() || !stat::is_dir(&metadata) {
        controls.checkpoint()?;
        dir::remove_file_at(&parent, &name)?;
        progress(sink, job.id, 1);
        return Ok(());
    }
    let Some(root) = descend_or_unlink(&parent, &name)? else {
        progress(sink, job.id, 1);
        return Ok(());
    };
    let done = AtomicU64::new(0);
    delete_dir(&root, controls, sink, job.id, &done, 0)?;
    drop(root);
    controls.checkpoint()?;
    dir::unlink_dir_at(&parent, &name)?;
    progress(sink, job.id, done.load(Ordering::Relaxed).saturating_add(1));
    Ok(())
}

/// Removes one path permanently, then its sibling info file.
pub(super) fn run_forever(sink: &super::EventSink, controls: &OpControls, job: &DeleteForeverJob) -> Result<(), Fault> {
    let (parent_path, name) = split(&job.path)?;
    let parent = dir::open_dir(&parent_path)?;
    check_guard(&parent, &name, job.guard)?;
    let metadata = stat::stat_at(&parent, &name)?;
    if FileType::from_raw_mode(metadata.st_mode).is_symlink() || !stat::is_dir(&metadata) {
        controls.checkpoint()?;
        dir::remove_file_at(&parent, &name)?;
        progress(sink, job.id, 1);
    } else if let Some(root) = descend_or_unlink(&parent, &name)? {
        let done = AtomicU64::new(0);
        delete_dir(&root, controls, sink, job.id, &done, 0)?;
        drop(root);
        controls.checkpoint()?;
        dir::unlink_dir_at(&parent, &name)?;
        progress(sink, job.id, done.load(Ordering::Relaxed).saturating_add(1));
    } else {
        progress(sink, job.id, 1);
    }
    if let Some(info) = &job.info {
        let Some(info_name) = info.file_name() else {
            return Ok(());
        };
        let info_parent = info.parent().map_or_else(|| parent_path.clone(), Path::to_path_buf);
        let info_dir = match dir::open_dir(&info_parent) {
            Ok(info_dir) => info_dir,
            Err(Errno::NOENT) => return Ok(()),
            Err(error) => {
                return Err(Fault::partial(format!("Deleted, but the Trash info stayed: {error}")));
            }
        };
        match dir::remove_file_at(&info_dir, Path::new(info_name)) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => {
                return Err(Fault::partial(format!("Deleted, but the Trash info stayed: {error}")));
            }
        }
    }
    Ok(())
}

/// Removes one tree below `dirfd` for a caller without a job.
pub(crate) fn remove_tree_at(dirfd: &OwnedFd, name: &Path) -> Result<(), Fault> {
    remove_tree_at_depth(dirfd, name, 0)
}

/// The depth-carrying body of [`remove_tree_at`].
fn remove_tree_at_depth(dirfd: &OwnedFd, name: &Path, depth: usize) -> Result<(), Fault> {
    super::check_depth(depth)?;
    let metadata = stat::stat_at(dirfd, name)?;
    if FileType::from_raw_mode(metadata.st_mode).is_symlink() || !stat::is_dir(&metadata) {
        return dir::remove_file_at(dirfd, name).map_err(Fault::from);
    }
    let Some(child) = descend_or_unlink(dirfd, name)? else {
        return Ok(());
    };
    let mut stream =
        dir::DirectoryStream::from_fd(child.try_clone().map_err(|error| Fault::message(error.to_string()))?);
    let mut page = Vec::new();
    loop {
        page.clear();
        let exhausted = stream.next_page(PAGE, &mut page)?;
        for entry in &page {
            let entry_name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            let is_dir = match entry.file_type() {
                FileType::Directory => true,
                FileType::Unknown => {
                    stat::stat_at(stream.as_fd(), entry_name).is_ok_and(|metadata| stat::is_dir(&metadata))
                }
                _ => false,
            };
            if is_dir {
                remove_tree_at_depth(stream.as_fd(), entry_name, depth.saturating_add(1))?;
            } else {
                dir::remove_file_at(stream.as_fd(), entry_name)?;
            }
        }
        if exhausted {
            break;
        }
    }
    drop(stream);
    drop(child);
    dir::unlink_dir_at(dirfd, name).map_err(Fault::from)
}

/// Opens `name` below `dirfd` to descend it.
///
/// A no-follow stat already said "directory", but the name may have been
/// swapped for a symlink since. The open repeats the decision without
/// following, and a link (or any other non-directory) is unlinked instead of
/// entered, so the link's target is never deleted.
fn descend_or_unlink(dirfd: &OwnedFd, name: &Path) -> Result<Option<OwnedFd>, Fault> {
    match dir::open_dir_at_nofollow(dirfd, name) {
        Ok(child) => Ok(Some(child)),
        // A no-follow directory open reports ELOOP or ENOTDIR for a link.
        Err(Errno::LOOP | Errno::NOTDIR) => {
            dir::remove_file_at(dirfd, name)?;
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn delete_dir(
    dirfd: &OwnedFd,
    controls: &OpControls,
    sink: &super::EventSink,
    id: super::OpId,
    done: &AtomicU64,
    depth: usize,
) -> Result<(), Fault> {
    super::check_depth(depth)?;
    let mut stream =
        dir::DirectoryStream::from_fd(dirfd.try_clone().map_err(|error| Fault::message(error.to_string()))?);
    let mut page = Vec::new();
    loop {
        page.clear();
        let exhausted = stream.next_page(PAGE, &mut page)?;
        for entry in &page {
            controls.checkpoint()?;
            let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            let is_dir = match entry.file_type() {
                FileType::Directory => true,
                FileType::Unknown => stat::stat_at(stream.as_fd(), name).is_ok_and(|metadata| stat::is_dir(&metadata)),
                _ => false,
            };
            if is_dir {
                if let Some(child) = descend_or_unlink(stream.as_fd(), name)? {
                    delete_dir(&child, controls, sink, id, done, depth.saturating_add(1))?;
                    drop(child);
                    dir::unlink_dir_at(stream.as_fd(), name)?;
                }
            } else {
                dir::remove_file_at(stream.as_fd(), name)?;
            }
            let count = done.fetch_add(1, Ordering::Relaxed).saturating_add(1);
            if count.is_multiple_of(PROGRESS_EVERY) {
                progress(sink, id, count);
            }
        }
        if exhausted {
            break;
        }
    }
    Ok(())
}

fn progress(sink: &super::EventSink, id: super::OpId, done: u64) {
    (sink)(OpEvent::Progress { id, copied: done, total: 0, unit: ProgressUnit::Members });
}

#[cfg(test)]
mod tests {
    use super::{descend_or_unlink, run};
    use crate::ops::{DeleteJob, EventSink, OpControls};
    use crate::sys::dir;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-delete-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture root");
        root
    }

    #[test]
    fn a_swapped_symlink_is_unlinked_instead_of_descended() {
        let root = temp_root("swap");
        let outside = root.join("outside");
        std::fs::create_dir(&outside).expect("the outside tree");
        std::fs::write(outside.join("keep"), b"keep").expect("the outside file");
        std::os::unix::fs::symlink(&outside, root.join("child")).expect("the link");
        let root_fd = dir::open_dir(&root).expect("the root opens");

        let opened = descend_or_unlink(&root_fd, Path::new("child")).expect("the swap settles");

        assert!(opened.is_none(), "a link is never entered");
        assert!(!root.join("child").exists(), "the link itself is removed");
        assert_eq!(std::fs::read(outside.join("keep")).expect("the target survives"), b"keep");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_real_directory_is_descended() {
        let root = temp_root("descend");
        std::fs::create_dir(root.join("child")).expect("the child");
        let root_fd = dir::open_dir(&root).expect("the root opens");

        let opened = descend_or_unlink(&root_fd, Path::new("child")).expect("the child opens");

        assert!(opened.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_tree_delete_keeps_a_linked_childs_target() {
        let root = temp_root("tree");
        let tree = root.join("tree");
        let outside = root.join("outside");
        std::fs::create_dir_all(tree.join("sub")).expect("the tree");
        std::fs::write(tree.join("sub/file"), b"x").expect("the tree file");
        std::fs::create_dir(&outside).expect("the outside tree");
        std::fs::write(outside.join("keep"), b"keep").expect("the outside file");
        std::os::unix::fs::symlink(&outside, tree.join("link")).expect("the link");
        let sink: EventSink = Arc::new(|_| {});
        let controls = OpControls::new();

        run(&sink, &controls, &DeleteJob::new(tree.clone())).expect("the tree deletes");

        assert!(!tree.exists(), "the tree is gone");
        assert_eq!(std::fs::read(outside.join("keep")).expect("the target survives"), b"keep");
        let _ = std::fs::remove_dir_all(&root);
    }
}
