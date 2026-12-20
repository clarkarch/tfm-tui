//! Copy execution: bytes, links, and directory trees.
//!
//! The source is always opened through its parent descriptor with `O_NOFOLLOW`
//! unless the job follows the source, so a link swap cannot redirect the read.
//! A same-device pair tries `copy_file_range` first, then `sendfile`, then a
//! buffered loop; a rejection is cached per device pair.
//!
//! ## Kinds
//!
//! A symlink is copied as a link (or followed when the job says so), and a
//! directory is walked. A regular file is streamed. Any other kind (a FIFO,
//! socket, or device node) is never opened: opening a FIFO would block forever
//! and a device can stream without end. A special top-level source fails the
//! job with a message; a special member inside a tree is skipped and the rest
//! of the tree still copies.
//!
//! ## Staging
//!
//! The top-level entry streams into an exact `.tfm-part-<pid>-<hex>` sibling and
//! is renamed into place only when complete. A failure or cancellation removes
//! the temp. Nested members are written directly inside the staged directory.
//!
//! ## Progress
//!
//! One job copies many members. Counters are cumulative over the whole job, so
//! the total grows as members are discovered and the done count never resets
//! when the next member starts.
//!
//! ## Replace
//!
//! A taken exact destination is re-checked and stashed in Trash immediately
//! before the landing. A failed stash aborts and only the temp is removed.

use super::{
    Fault, Landing, OpControls, OpEvent, OpId, ProgressUnit, check_guard, fail, identity_at, land, refuse_descendant,
    remove_temp, split, unique_name,
};
use crate::fs::name::temp_name;
use crate::sys::{dir, file, proc, stat};
use rustix::fd::OwnedFd;
use rustix::fs::{FileType, Mode, OFlags, Stat, openat};
use rustix::io::Errno;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;

/// Range and sendfile chunk.
const RANGE_CHUNK: usize = 4 * 1024 * 1024;

/// Buffered fallback chunk.
const BUFFER_CHUNK: usize = 128 * 1024;

/// Entries one directory page carries.
const PAGE: usize = 256;

struct Plan<'a> {
    id: OpId,
    follow: bool,
    controls: &'a OpControls,
    devices: &'a Mutex<HashMap<(u64, u64), bool>>,
    sink: &'a super::EventSink,
    /// Bytes of every completed member.
    done: u64,
    /// Bytes of every member started, completed or not.
    total: u64,
}

pub(super) fn run(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &super::CopyJob,
) -> Result<(), Fault> {
    let (src_parent_path, src_name) = split(&job.from)?;
    let (dst_parent_path, dst_name) = split(&job.to)?;
    let src_parent = dir::open_dir(&src_parent_path)?;
    let dst_parent = dir::open_dir(&dst_parent_path)?;
    check_guard(&src_parent, &src_name, job.guard)?;
    let metadata = if job.follow {
        stat::stat_at_following(&src_parent, &src_name)?
    } else {
        stat::stat_at(&src_parent, &src_name)?
    };
    if stat::is_dir(&metadata) {
        refuse_descendant(&job.from, &job.to)?;
    }
    let mut plan = Plan { id: job.id, follow: job.follow, controls, devices, sink, done: 0, total: 0 };
    controls.checkpoint()?;
    let final_name = match job.landing {
        Landing::Unique => {
            let Some(base) = dst_name.file_name() else {
                return Err(Fault::Failed(format!("The destination has no name: {}", dst_name.display())));
            };
            unique_name(&dst_parent, base)?
        }
        Landing::Exact => {
            let Some(base) = dst_name.file_name() else {
                return Err(Fault::Failed(format!("The destination has no name: {}", dst_name.display())));
            };
            base.to_os_string()
        }
    };
    let temp = Path::new(&temp_name(&final_name, proc::pid())).to_path_buf();
    let result = stage(&mut plan, &src_parent, &src_name, &dst_parent, &temp, &metadata);
    if let Err(error) = result {
        remove_temp(&dst_parent, &temp);
        return Err(error);
    }
    let final_path = Path::new(&final_name);
    let landed = land(
        &dst_parent,
        &temp,
        final_path,
        &job.to,
        job.landing,
        job.conflict,
        job.trash_root.as_ref(),
        sink,
        job.id,
        controls,
    );
    let final_path = match landed {
        Ok(path) => path,
        Err(error) => {
            remove_temp(&dst_parent, &temp);
            return Err(error);
        }
    };
    if let Ok(identity) = identity_at(&dst_parent, &final_path) {
        (sink)(OpEvent::Landed { id: job.id, path: dst_parent_path.join(&final_path), identity });
    }
    Ok(())
}

fn stage(
    plan: &mut Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    temp: &Path,
    metadata: &Stat,
) -> Result<(), Fault> {
    let file_type = FileType::from_raw_mode(metadata.st_mode);
    if file_type.is_symlink() {
        return stage_link(plan, src_parent, src_name, dst_parent, temp);
    }
    if file_type.is_dir() {
        return stage_dir(plan, src_parent, src_name, dst_parent, temp, metadata);
    }
    if !file_type.is_file() {
        return Err(Fault::Failed(format!("Can't copy a special file: {}", src_name.display())));
    }
    stage_file(plan, src_parent, src_name, dst_parent, temp, metadata)
}

fn stage_link(
    plan: &Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    temp: &Path,
) -> Result<(), Fault> {
    plan.controls.checkpoint()?;
    let target = dir::readlinkat(src_parent, src_name)?;
    dir::symlinkat(Path::new(OsStr::from_bytes(target.as_bytes())), dst_parent, temp)?;
    Ok(())
}

/// Opens one source directory for the walk.
///
/// A no-follow stat said "directory"; this open repeats that decision. A
/// no-follow job refuses a name swapped for a symlink, so the walk cannot read
/// an unrelated tree. A following job keeps following, as its stat did.
fn open_source_dir(follow: bool, parent: &OwnedFd, name: &Path) -> Result<OwnedFd, Fault> {
    let opened = if follow { dir::open_dir_at(parent, name) } else { dir::open_dir_at_nofollow(parent, name) };
    opened.map_err(Fault::from)
}

fn stage_dir(
    plan: &mut Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    temp: &Path,
    metadata: &Stat,
) -> Result<(), Fault> {
    let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
    plan.controls.checkpoint()?;
    dir::mkdir_exclusive_at(dst_parent, temp)?;
    let src_dir = open_source_dir(plan.follow, src_parent, src_name)?;
    let dst_dir = dir::open_dir_at(dst_parent, temp)?;
    let mut stream =
        dir::DirectoryStream::from_fd(src_dir.try_clone().map_err(|error| Fault::Failed(error.to_string()))?);
    let mut page = Vec::new();
    loop {
        page.clear();
        let exhausted = stream.next_page(PAGE, &mut page)?;
        for entry in &page {
            plan.controls.checkpoint()?;
            let child = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            copy_entry(plan, stream.as_fd(), child, &dst_dir, child)?;
        }
        if exhausted {
            break;
        }
    }
    drop(stream);
    copy_xattrs(&src_dir, &dst_dir);
    file::fchmod(&dst_dir, mode)?;
    file::futimens(&dst_dir, metadata)?;
    Ok(())
}

fn stage_file(
    plan: &mut Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    temp: &Path,
    metadata: &Stat,
) -> Result<(), Fault> {
    let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
    plan.controls.checkpoint()?;
    let src = open_source(plan, src_parent, src_name)?;
    let dst = file::create_exclusive_at(dst_parent, temp)?;
    let total = u64::try_from(metadata.st_size).unwrap_or(0);
    begin_member(plan, total);
    let dst_metadata = stat::stat_at(dst_parent, temp)?;
    let pair = (metadata.st_dev, dst_metadata.st_dev);
    let copied = copy_bytes(plan, &src, &dst, pair)?;
    copy_xattrs(&src, &dst);
    file::fchmod(&dst, mode)?;
    file::futimens(&dst, metadata)?;
    file::fsync(&dst)?;
    progress(plan, total.min(copied));
    end_member(plan, copied);
    Ok(())
}

fn copy_entry(
    plan: &mut Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    dst_name: &Path,
) -> Result<(), Fault> {
    plan.controls.checkpoint()?;
    let metadata =
        if plan.follow { stat::stat_at_following(src_parent, src_name)? } else { stat::stat_at(src_parent, src_name)? };
    let file_type = FileType::from_raw_mode(metadata.st_mode);
    if file_type.is_symlink() {
        let target = dir::readlinkat(src_parent, src_name)?;
        dir::symlinkat(Path::new(OsStr::from_bytes(target.as_bytes())), dst_parent, dst_name)?;
        return Ok(());
    }
    if file_type.is_dir() {
        let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
        dir::mkdir_exclusive_at(dst_parent, dst_name)?;
        let src_dir = open_source_dir(plan.follow, src_parent, src_name)?;
        let dst_dir = dir::open_dir_at(dst_parent, dst_name)?;
        let mut stream =
            dir::DirectoryStream::from_fd(src_dir.try_clone().map_err(|error| Fault::Failed(error.to_string()))?);
        let mut page = Vec::new();
        loop {
            page.clear();
            let exhausted = stream.next_page(PAGE, &mut page)?;
            for entry in &page {
                plan.controls.checkpoint()?;
                let child = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
                copy_entry(plan, stream.as_fd(), child, &dst_dir, child)?;
            }
            if exhausted {
                break;
            }
        }
        drop(stream);
        copy_xattrs(&src_dir, &dst_dir);
        file::fchmod(&dst_dir, mode)?;
        file::futimens(&dst_dir, &metadata)?;
        return Ok(());
    }
    if !file_type.is_file() {
        // A FIFO blocks its open forever and a device never ends; the tree
        // keeps every other member instead.
        return Ok(());
    }
    let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
    let src = open_source(plan, src_parent, src_name)?;
    let dst = file::create_exclusive_at(dst_parent, dst_name)?;
    let total = u64::try_from(metadata.st_size).unwrap_or(0);
    begin_member(plan, total);
    let dst_metadata = stat::stat_at(dst_parent, dst_name)?;
    let pair = (metadata.st_dev, dst_metadata.st_dev);
    let copied = copy_bytes(plan, &src, &dst, pair)?;
    copy_xattrs(&src, &dst);
    file::fchmod(&dst, mode)?;
    file::futimens(&dst, &metadata)?;
    // A nested member is staged like a top-level one: sync it before the
    // parent directory is renamed into place.
    file::fsync(&dst)?;
    progress(plan, total.min(copied));
    end_member(plan, copied);
    Ok(())
}

fn open_source(plan: &Plan<'_>, parent: &OwnedFd, name: &Path) -> Result<OwnedFd, Fault> {
    let mut flags = OFlags::RDONLY | OFlags::CLOEXEC;
    if !plan.follow {
        flags |= OFlags::NOFOLLOW;
    }
    openat(parent, name, flags, Mode::empty()).map_err(Fault::from)
}

/// Copies every extended attribute from `src` to `dst`, best effort.
fn copy_xattrs(src: &OwnedFd, dst: &OwnedFd) {
    let Ok(names) = file::flistxattr(src) else {
        return;
    };
    for name in names {
        let Ok(value) = file::fgetxattr(src, &name) else {
            continue;
        };
        let _ = file::fsetxattr(dst, &name, &value);
    }
}

fn copy_bytes(plan: &mut Plan<'_>, src: &OwnedFd, dst: &OwnedFd, pair: (u64, u64)) -> Result<u64, Fault> {
    if pair.0 == pair.1 && cached(plan.devices, pair) {
        match range_copy(plan, src, dst, pair)? {
            Some(copied) => return Ok(copied),
            None => cache(plan.devices, pair, false),
        }
    }
    match send_copy(plan, src, dst)? {
        Some(copied) => Ok(copied),
        None => buffered_copy(plan, src, dst),
    }
}

fn range_copy(plan: &mut Plan<'_>, src: &OwnedFd, dst: &OwnedFd, pair: (u64, u64)) -> Result<Option<u64>, Fault> {
    let mut copied = 0_u64;
    loop {
        plan.controls.checkpoint()?;
        match file::copy_file_range(src, dst, RANGE_CHUNK) {
            Ok(0) => {
                cache(plan.devices, pair, true);
                return Ok(Some(copied));
            }
            Ok(count) => {
                copied = copied.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
                progress(plan, copied);
            }
            Err(_) if copied == 0 => return Ok(None),
            Err(error) => return Err(fail(error)),
        }
    }
}

fn send_copy(plan: &mut Plan<'_>, src: &OwnedFd, dst: &OwnedFd) -> Result<Option<u64>, Fault> {
    let mut copied = 0_u64;
    loop {
        plan.controls.checkpoint()?;
        match file::sendfile(dst, src, RANGE_CHUNK) {
            Ok(0) => return Ok(Some(copied)),
            Ok(count) => {
                copied = copied.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
                progress(plan, copied);
            }
            Err(_) if copied == 0 => return Ok(None),
            Err(error) => return Err(fail(error)),
        }
    }
}

fn buffered_copy(plan: &mut Plan<'_>, src: &OwnedFd, dst: &OwnedFd) -> Result<u64, Fault> {
    let mut buffer = vec![0_u8; BUFFER_CHUNK];
    let mut copied = 0_u64;
    loop {
        plan.controls.checkpoint()?;
        let count = match rustix::io::read(src, &mut buffer) {
            Ok(0) => return Ok(copied),
            Ok(count) => count,
            Err(Errno::INTR) => continue,
            Err(error) => return Err(fail(error)),
        };
        let Some(bytes) = buffer.get(..count) else {
            return Err(fail(Errno::FAULT));
        };
        plan.controls.checkpoint()?;
        file::write_all(dst, bytes)?;
        copied = copied.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        progress(plan, copied);
    }
}

fn cached(devices: &Mutex<HashMap<(u64, u64), bool>>, pair: (u64, u64)) -> bool {
    devices.lock().ok().and_then(|answers| answers.get(&pair).copied()).unwrap_or(true)
}

fn cache(devices: &Mutex<HashMap<(u64, u64), bool>>, pair: (u64, u64), usable: bool) {
    if let Ok(mut answers) = devices.lock() {
        let _ = answers.insert(pair, usable);
    }
}

/// Count one member's declared size into the job total.
fn begin_member(plan: &mut Plan<'_>, size: u64) {
    plan.total = plan.total.saturating_add(size);
}

/// Count one member's delivered bytes into the finished base.
fn end_member(plan: &mut Plan<'_>, copied: u64) {
    plan.done = plan.done.saturating_add(copied);
}

/// Report one member's bytes on top of the finished base.
fn progress(plan: &Plan<'_>, member_copied: u64) {
    let copied = plan.done.saturating_add(member_copied);
    (plan.sink)(OpEvent::Progress { id: plan.id, copied, total: plan.total, unit: ProgressUnit::Bytes });
}

#[cfg(test)]
mod tests {
    use super::open_source_dir;
    use crate::sys::dir;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-copy-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture root");
        root
    }

    #[test]
    fn a_source_directory_swapped_for_a_symlink_is_not_followed() {
        let root = temp_root("swap");
        let outside = root.join("outside");
        std::fs::create_dir(&outside).expect("the outside tree");
        std::fs::write(outside.join("keep"), b"keep").expect("the outside file");
        std::os::unix::fs::symlink(&outside, root.join("child")).expect("the link");
        let root_fd = dir::open_dir(&root).expect("the root opens");

        assert!(
            open_source_dir(false, &root_fd, Path::new("child")).is_err(),
            "a no-follow job refuses a swapped link instead of copying its target"
        );
        assert!(open_source_dir(true, &root_fd, Path::new("child")).is_ok(), "a following job still follows");
        let _ = std::fs::remove_dir_all(&root);
    }
}
