//! Depth-first delete.
//!
//! One directory descriptor is held per level. Entries are removed with
//! `unlinkat`, and each directory is removed after its children.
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
    let root = dir::open_dir_at(&parent, &name)?;
    let done = AtomicU64::new(0);
    delete_dir(&root, controls, sink, job.id, &done)?;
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
    } else {
        let root = dir::open_dir_at(&parent, &name)?;
        let done = AtomicU64::new(0);
        delete_dir(&root, controls, sink, job.id, &done)?;
        drop(root);
        controls.checkpoint()?;
        dir::unlink_dir_at(&parent, &name)?;
        progress(sink, job.id, done.load(Ordering::Relaxed).saturating_add(1));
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
                return Err(Fault::Partial(format!("Deleted, but the Trash info stayed: {error}")));
            }
        };
        match dir::remove_file_at(&info_dir, Path::new(info_name)) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => {
                return Err(Fault::Partial(format!("Deleted, but the Trash info stayed: {error}")));
            }
        }
    }
    Ok(())
}

/// Removes one tree below `dirfd` for a caller without a job.
pub(crate) fn remove_tree_at(dirfd: &OwnedFd, name: &Path) -> Result<(), Fault> {
    let metadata = stat::stat_at(dirfd, name)?;
    if FileType::from_raw_mode(metadata.st_mode).is_symlink() || !stat::is_dir(&metadata) {
        return dir::remove_file_at(dirfd, name).map_err(Fault::from);
    }
    let child = dir::open_dir_at(dirfd, name)?;
    let mut stream =
        dir::DirectoryStream::from_fd(child.try_clone().map_err(|error| Fault::Failed(error.to_string()))?);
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
                remove_tree_at(stream.as_fd(), entry_name)?;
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

fn delete_dir(
    dirfd: &OwnedFd,
    controls: &OpControls,
    sink: &super::EventSink,
    id: super::OpId,
    done: &AtomicU64,
) -> Result<(), Fault> {
    let mut stream =
        dir::DirectoryStream::from_fd(dirfd.try_clone().map_err(|error| Fault::Failed(error.to_string()))?);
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
                let child = dir::open_dir_at(stream.as_fd(), name)?;
                delete_dir(&child, controls, sink, id, done)?;
                drop(child);
                dir::unlink_dir_at(stream.as_fd(), name)?;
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
