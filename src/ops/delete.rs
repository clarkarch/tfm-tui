//! Depth-first delete.
//!
//! One directory descriptor is held per level. Entries are removed with
//! `unlinkat`, and each directory is removed after its children.

use super::{DeleteJob, Fault, cancel_check, split};
use crate::sys::{dir, stat};
use rustix::fd::OwnedFd;
use rustix::fs::FileType;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub(super) fn run(cancel: &AtomicBool, job: &DeleteJob) -> Result<(), Fault> {
    let (parent_path, name) = split(&job.path)?;
    let parent = dir::open_dir(&parent_path)?;
    let metadata = stat::stat_at(&parent, &name)?;
    // A symlink to a directory is unlinked, not descended: the target stays.
    if FileType::from_raw_mode(metadata.st_mode).is_symlink() || !stat::is_dir(&metadata) {
        cancel_check(cancel)?;
        dir::remove_file_at(&parent, &name)?;
        return Ok(());
    }
    let root = dir::open_dir_at(&parent, &name)?;
    delete_dir(&root, cancel)?;
    drop(root);
    cancel_check(cancel)?;
    dir::unlink_dir_at(&parent, &name)?;
    Ok(())
}

fn delete_dir(dirfd: &OwnedFd, cancel: &AtomicBool) -> Result<(), Fault> {
    let mut buffer = Vec::new();
    let mut names = Vec::new();
    dir::read_names(dirfd, &mut buffer, &mut names)?;
    for entry in &names {
        cancel_check(cancel)?;
        let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
        let is_dir = match entry.file_type() {
            FileType::Directory => true,
            FileType::Unknown => stat::stat_at(dirfd, name).is_ok_and(|metadata| stat::is_dir(&metadata)),
            _ => false,
        };
        if is_dir {
            let child = dir::open_dir_at(dirfd, name)?;
            delete_dir(&child, cancel)?;
            drop(child);
            dir::unlink_dir_at(dirfd, name)?;
        } else {
            dir::remove_file_at(dirfd, name)?;
        }
    }
    Ok(())
}
