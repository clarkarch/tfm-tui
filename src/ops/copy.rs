//! Copy execution: bytes, links, and directory trees.
//!
//! The source is always opened through its parent descriptor with `O_NOFOLLOW`
//! unless the job follows the source, so a link swap cannot redirect the read.
//! A same-device pair tries `copy_file_range` first, then `sendfile`, then a
//! buffered loop; a rejection is cached per device pair.

use super::{Fault, OpControls, OpEvent, OpId, ProgressUnit, fail, split};
use crate::sys::{dir, file, stat};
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

#[allow(clippy::struct_excessive_bools, reason = "follow and force are independent flags")]
struct Plan<'a> {
    id: OpId,
    follow: bool,
    force: bool,
    controls: &'a OpControls,
    devices: &'a Mutex<HashMap<(u64, u64), bool>>,
    sink: &'a super::EventSink,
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
    let plan = Plan { id: job.id, follow: job.follow, force: job.force, controls, devices, sink };
    copy_entry(&plan, &src_parent, &src_name, &dst_parent, &dst_name)
}

fn copy_entry(
    plan: &Plan<'_>,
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
        return copy_link(plan, src_parent, src_name, dst_parent, dst_name);
    }
    if file_type.is_dir() {
        return copy_dir(plan, src_parent, src_name, dst_parent, dst_name, &metadata);
    }
    copy_file(plan, src_parent, src_name, dst_parent, dst_name, &metadata)
}

fn copy_link(
    plan: &Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    dst_name: &Path,
) -> Result<(), Fault> {
    let target = dir::readlinkat(src_parent, src_name)?;
    if plan.force {
        match dir::remove_file_at(dst_parent, dst_name) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => return Err(fail(error)),
        }
    }
    dir::symlinkat(Path::new(OsStr::from_bytes(target.as_bytes())), dst_parent, dst_name)?;
    Ok(())
}

fn copy_dir(
    plan: &Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    dst_name: &Path,
    metadata: &Stat,
) -> Result<(), Fault> {
    let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
    match rustix::fs::mkdirat(dst_parent, dst_name, mode) {
        Ok(()) => {}
        Err(Errno::EXIST) if plan.force => {}
        Err(error) => return Err(fail(error)),
    }
    let src_dir = dir::open_dir_at(src_parent, src_name)?;
    let dst_dir = dir::open_dir_at(dst_parent, dst_name)?;

    let mut buffer = Vec::new();
    let mut names = Vec::new();
    dir::read_names(&src_dir, &mut buffer, &mut names)?;
    for entry in &names {
        plan.controls.checkpoint()?;
        let child = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
        copy_entry(plan, &src_dir, child, &dst_dir, child)?;
    }
    copy_xattrs(&src_dir, &dst_dir);
    file::fchmod(&dst_dir, mode)?;
    file::futimens(&dst_dir, metadata)?;
    Ok(())
}

fn copy_file(
    plan: &Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    dst_name: &Path,
    metadata: &Stat,
) -> Result<(), Fault> {
    let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
    let mut src_flags = OFlags::RDONLY | OFlags::CLOEXEC;
    if !plan.follow {
        src_flags |= OFlags::NOFOLLOW;
    }
    let src = openat(src_parent, src_name, src_flags, Mode::empty())?;

    let mut dst_flags = OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC;
    if plan.force {
        dst_flags |= OFlags::TRUNC;
    } else {
        dst_flags |= OFlags::EXCL;
    }
    let dst = openat(dst_parent, dst_name, dst_flags, mode)?;

    let total = u64::try_from(metadata.st_size).unwrap_or(0);
    let dst_metadata = stat::stat_at(dst_parent, dst_name)?;
    let pair = (metadata.st_dev, dst_metadata.st_dev);
    let copied = copy_bytes(plan, &src, &dst, pair, total)?;

    copy_xattrs(&src, &dst);
    file::fchmod(&dst, mode)?;
    file::futimens(&dst, metadata)?;
    progress(plan, total.min(copied), total);
    Ok(())
}

/// Copies every extended attribute from `src` to `dst`, best effort.
///
/// A missing attribute, an unsupported filesystem, or a denied write skips the
/// attribute instead of failing the copy. Metadata is not the payload.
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

fn copy_bytes(plan: &Plan<'_>, src: &OwnedFd, dst: &OwnedFd, pair: (u64, u64), total: u64) -> Result<u64, Fault> {
    if pair.0 == pair.1 && cached(plan.devices, pair) {
        match range_copy(plan, src, dst, pair, total)? {
            Some(copied) => return Ok(copied),
            None => cache(plan.devices, pair, false),
        }
    }
    match send_copy(plan, src, dst, total)? {
        Some(copied) => Ok(copied),
        None => buffered_copy(plan, src, dst, total),
    }
}

fn range_copy(
    plan: &Plan<'_>,
    src: &OwnedFd,
    dst: &OwnedFd,
    pair: (u64, u64),
    total: u64,
) -> Result<Option<u64>, Fault> {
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
                progress(plan, copied, total);
            }
            Err(_) if copied == 0 => return Ok(None),
            Err(error) => return Err(fail(error)),
        }
    }
}

fn send_copy(plan: &Plan<'_>, src: &OwnedFd, dst: &OwnedFd, total: u64) -> Result<Option<u64>, Fault> {
    let mut copied = 0_u64;
    loop {
        plan.controls.checkpoint()?;
        match file::sendfile(dst, src, RANGE_CHUNK) {
            Ok(0) => return Ok(Some(copied)),
            Ok(count) => {
                copied = copied.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
                progress(plan, copied, total);
            }
            Err(_) if copied == 0 => return Ok(None),
            Err(error) => return Err(fail(error)),
        }
    }
}

fn buffered_copy(plan: &Plan<'_>, src: &OwnedFd, dst: &OwnedFd, total: u64) -> Result<u64, Fault> {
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
        progress(plan, copied, total);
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

fn progress(plan: &Plan<'_>, copied: u64, total: u64) {
    (plan.sink)(OpEvent::Progress { id: plan.id, copied, total, unit: ProgressUnit::Bytes });
}
