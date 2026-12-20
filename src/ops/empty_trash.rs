//! Empty every trash root, including orphan info files.
//!
//! Entries are removed first and their info second, so a half-done empty leaves
//! the surviving entry restorable. One failed entry does not stop the rest; the
//! job settles `Partial` when something was removed and `Failed` when nothing
//! could be.

use super::{EmptyTrashJob, Fault, OpControls, OpEvent, ProgressUnit, delete};
use crate::sys::{dir, file};
use rustix::fd::OwnedFd;
use rustix::fs::FileType;
use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

/// Entries one directory page carries.
const PAGE: usize = 256;

pub(super) fn run(sink: &super::EventSink, controls: &OpControls, job: &EmptyTrashJob) -> Result<(), Fault> {
    let mut removed = 0_u64;
    let mut first_error: Option<String> = None;
    for root in &job.roots {
        controls.checkpoint()?;
        if let Err(error) = root.ensure() {
            first_error.get_or_insert_with(|| format!("{}: {error}", root.files.display()));
            continue;
        }
        let files = match dir::open_dir(&root.files) {
            Ok(files) => files,
            Err(error) => {
                first_error.get_or_insert_with(|| format!("{}: {error}", root.files.display()));
                continue;
            }
        };
        let info = match dir::open_dir(&root.info) {
            Ok(info) => info,
            Err(error) => {
                first_error.get_or_insert_with(|| format!("{}: {error}", root.info.display()));
                continue;
            }
        };
        let mut survivors = Vec::new();
        match empty_files(&files, controls, sink, job.id, &mut removed, &mut first_error, &mut survivors) {
            Ok(()) | Err(Fault::Skipped | Fault::TimedOut) => {}
            Err(Fault::Cancelled) => return Err(Fault::Cancelled),
            Err(Fault::Failed(message) | Fault::Partial(message)) => {
                first_error.get_or_insert(message);
            }
        }
        let _ = empty_info(&survivors, &info, controls, sink, job.id, &mut removed, &mut first_error);
    }
    match first_error {
        Some(message) if removed == 0 => Err(Fault::Failed(message)),
        Some(message) => Err(Fault::Partial(format!("Removed {removed} items. {message}"))),
        None => Ok(()),
    }
}

fn empty_files(
    files: &OwnedFd,
    controls: &OpControls,
    sink: &super::EventSink,
    id: super::OpId,
    removed: &mut u64,
    first_error: &mut Option<String>,
    survivors: &mut Vec<std::ffi::OsString>,
) -> Result<(), Fault> {
    let mut stream =
        dir::DirectoryStream::from_fd(files.try_clone().map_err(|error| Fault::Failed(error.to_string()))?);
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
                Err(Fault::Failed(message)) => {
                    first_error.get_or_insert(message);
                    survivors.push(std::ffi::OsString::from_vec(entry.name().to_bytes().to_vec()));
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
/// A surviving entry keeps its info so it stays restorable.
fn empty_info(
    survivors: &[std::ffi::OsString],
    info: &OwnedFd,
    controls: &OpControls,
    sink: &super::EventSink,
    id: super::OpId,
    removed: &mut u64,
    first_error: &mut Option<String>,
) -> Result<(), Fault> {
    let survivors: std::collections::HashSet<&[u8]> = survivors.iter().map(|name| name.as_bytes()).collect();
    let mut buffer = Vec::new();
    let mut names = Vec::new();
    dir::read_names(info, &mut buffer, &mut names)?;
    for entry in &names {
        controls.checkpoint()?;
        let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
        let Some(stem) = entry.name().to_bytes().strip_suffix(b".trashinfo") else {
            continue;
        };
        if survivors.contains(stem) {
            continue;
        }
        match file::open_at(info, name) {
            Ok(fd) => drop(fd),
            Err(_) => continue,
        }
        match dir::remove_file_at(info, name) {
            Ok(()) => {
                *removed = 1_u64.saturating_add(*removed);
                progress(sink, id, *removed);
            }
            Err(error) => {
                first_error.get_or_insert_with(|| error.to_string());
            }
        }
    }
    Ok(())
}

fn progress(sink: &super::EventSink, id: super::OpId, done: u64) {
    (sink)(OpEvent::Progress { id, copied: done, total: 0, unit: ProgressUnit::Members });
}
