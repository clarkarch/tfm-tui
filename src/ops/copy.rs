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
//! when the next member starts. Byte events are distance-coalesced by the
//! progress gate: the first report and every report that reaches the current
//! total are always emitted, with spaced reports in between, so a chunk-heavy
//! copy does not flood the sink. Delete, trash, archive, and member-unit jobs
//! keep their own coarse progress and do not use this gate.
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

/// Smallest aggregate-byte distance between two spaced progress events.
///
/// The floor keeps small or unknown-total jobs from emitting an event per
/// chunk even when the percentage spacing would be tiny.
const PROGRESS_MIN_STEP: u64 = 256 * 1024;

/// The current total is divided by this to set the spacing: at most one event
/// per 0.5% of the bytes started, on top of the first and terminal events.
const PROGRESS_TOTAL_DIVISOR: u64 = 200;

/// Entries one directory page carries.
const PAGE: usize = 256;

/// Coalesces the byte-progress events of one copy job.
///
/// The first report always emits. Later reports emit once their cumulative
/// bytes advance by at least the spacing, except a report that reaches the
/// declared total, which always emits so a member or job settles at a full
/// bar. Spacing is the larger of 0.5% of the current total and
/// [`PROGRESS_MIN_STEP`]. The rule uses cumulative bytes only, never the
/// clock, so a copy emits the same events in tests and on a machine.
#[derive(Debug, Default)]
struct ProgressGate {
    /// Aggregate bytes of the last emitted report; `None` before the first.
    last: Option<u64>,
}

impl ProgressGate {
    /// Build a gate with no emitted report yet.
    fn new() -> Self {
        Self::default()
    }

    /// Minimum aggregate-byte distance between two spaced reports.
    ///
    /// A total of zero falls back to the fixed floor instead of dividing by a
    /// meaningless percentage.
    fn spacing(total: u64) -> u64 {
        (total / PROGRESS_TOTAL_DIVISOR).max(PROGRESS_MIN_STEP)
    }

    /// Record one report and return whether it must reach the sink.
    ///
    /// `copied` is the job-wide cumulative byte count and `total` the bytes of
    /// every member started so far.
    fn offer(&mut self, copied: u64, total: u64) -> bool {
        let terminal = total > 0 && copied >= total;
        let spaced = match self.last {
            None => true,
            Some(last) => copied.saturating_sub(last) >= Self::spacing(total),
        };
        if !spaced && !terminal {
            return false;
        }
        self.last = Some(copied);
        true
    }
}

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
    /// Coalesces byte events by cumulative distance.
    progress: ProgressGate,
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
    let mut plan = Plan {
        id: job.id,
        follow: job.follow,
        controls,
        devices,
        sink,
        done: 0,
        total: 0,
        progress: ProgressGate::new(),
    };
    controls.checkpoint()?;
    let Some(base) = dst_name.file_name() else {
        return Err(Fault::message(format!("The destination has no name: {}", dst_name.display())));
    };
    let final_name = match job.landing {
        Landing::Unique => unique_name(&dst_parent, base)?,
        Landing::Exact => base.to_os_string(),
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
        base,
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
        return stage_dir(plan, src_parent, src_name, dst_parent, temp, metadata, 0);
    }
    if !file_type.is_file() {
        return Err(Fault::message(format!("Can't copy a special file: {}", src_name.display())));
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

/// Opens one freshly made destination directory and proves it is that one.
///
/// The exclusive `mkdir` and this open are separate calls, so a writer in the
/// destination could replace the new directory with a symlink between them.
/// A no-follow open rejects the link, and the identity check rejects a
/// different real directory swapped in under the same name.
fn open_destination_dir(parent: &OwnedFd, name: &Path) -> Result<OwnedFd, Fault> {
    let fd = dir::open_dir_at_nofollow(parent, name)?;
    let named = identity_at(parent, name)?;
    let opened = rustix::fs::fstat(&fd).map_err(Fault::from)?;
    if !named.matches(&opened) {
        return Err(Fault::from(Errno::EXIST));
    }
    Ok(fd)
}

fn stage_dir(
    plan: &mut Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    temp: &Path,
    metadata: &Stat,
    depth: usize,
) -> Result<(), Fault> {
    super::check_depth(depth)?;
    let mode = Mode::from_raw_mode(metadata.st_mode & 0o7777);
    plan.controls.checkpoint()?;
    dir::mkdir_exclusive_at(dst_parent, temp)?;
    let (src_dir, dst_dir) = walk_dir(plan, src_parent, src_name, dst_parent, temp, depth)?;
    copy_xattrs(&src_dir, &dst_dir);
    file::fchmod(&dst_dir, mode)?;
    file::futimens(&dst_dir, metadata)?;
    Ok(())
}

/// Walks one source directory into one destination directory.
///
/// Both descriptors are returned so the caller applies xattrs and metadata
/// once the whole subtree landed.
fn walk_dir(
    plan: &mut Plan<'_>,
    src_parent: &OwnedFd,
    src_name: &Path,
    dst_parent: &OwnedFd,
    dst_name: &Path,
    depth: usize,
) -> Result<(OwnedFd, OwnedFd), Fault> {
    let src_dir = open_source_dir(plan.follow, src_parent, src_name)?;
    let dst_dir = open_destination_dir(dst_parent, dst_name)?;
    let mut stream =
        dir::DirectoryStream::from_fd(src_dir.try_clone().map_err(|error| Fault::message(error.to_string()))?);
    let mut page = Vec::new();
    loop {
        page.clear();
        let exhausted = stream.next_page(PAGE, &mut page)?;
        for entry in &page {
            plan.controls.checkpoint()?;
            let child = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            copy_entry(plan, stream.as_fd(), child, &dst_dir, child, depth.saturating_add(1))?;
        }
        if exhausted {
            break;
        }
    }
    drop(stream);
    Ok((src_dir, dst_dir))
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
    let src = open_source(plan.follow, src_parent, src_name)?;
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
    depth: usize,
) -> Result<(), Fault> {
    super::check_depth(depth)?;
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
        let (src_dir, dst_dir) = walk_dir(plan, src_parent, src_name, dst_parent, dst_name, depth)?;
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
    let src = open_source(plan.follow, src_parent, src_name)?;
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

/// Opens one regular source file, never blocking on a swapped-in special file.
///
/// A no-follow source reuses the syscall layer's regular-file open. A following
/// source opens non-blocking itself and checks the opened kind, because the
/// stat that said "regular file" may describe a different entry by now.
fn open_source(follow: bool, parent: &OwnedFd, name: &Path) -> Result<OwnedFd, Fault> {
    if !follow {
        return file::open_regular_at_nofollow(parent, name).map_err(Fault::from);
    }
    let fd = openat(parent, name, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK, Mode::empty())
        .map_err(Fault::from)?;
    let metadata = rustix::fs::fstat(&fd).map_err(Fault::from)?;
    if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile {
        return Err(Fault::message(format!("{} is no longer a regular file.", name.display())));
    }
    Ok(fd)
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
    buffered_copy_with_chunk(plan, src, dst, BUFFER_CHUNK)
}

/// The buffered loop with an explicit read chunk.
///
/// Production always passes [`BUFFER_CHUNK`]; the smaller chunk is a
/// deterministic test seam for the progress coalescing contract, mirroring
/// the directory buffer's `_with_minimum` test entry points.
fn buffered_copy_with_chunk(plan: &mut Plan<'_>, src: &OwnedFd, dst: &OwnedFd, chunk: usize) -> Result<u64, Fault> {
    let mut buffer = vec![0_u8; chunk];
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
///
/// The gate drops reports that are neither the first, nor spaced by the
/// current percentage/floor, nor the terminal report at the current total.
fn progress(plan: &mut Plan<'_>, member_copied: u64) {
    let copied = plan.done.saturating_add(member_copied);
    let total = plan.total;
    if !plan.progress.offer(copied, total) {
        return;
    }
    (plan.sink)(OpEvent::Progress { id: plan.id, copied, total, unit: ProgressUnit::Bytes });
}

#[cfg(test)]
mod tests {
    use super::open_source_dir;
    use super::{PROGRESS_TOTAL_DIVISOR, Plan, ProgressGate, buffered_copy_with_chunk, progress};
    use crate::ops::{EventSink, OpControls, OpEvent, OpId, ProgressUnit};
    use crate::sys::dir;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// The `(copied, total)` byte events a copy emitted.
    #[derive(Default)]
    struct ProgressLog {
        events: Mutex<Vec<(u64, u64)>>,
    }

    impl ProgressLog {
        fn events(&self) -> Vec<(u64, u64)> {
            self.events.lock().expect("the progress log lock").clone()
        }
    }

    /// Build a sink that records every byte-progress event for assertions.
    fn counting_sink() -> (Arc<ProgressLog>, EventSink) {
        let log = Arc::new(ProgressLog::default());
        let captured = Arc::clone(&log);
        let sink: EventSink = Arc::new(move |event| {
            if let OpEvent::Progress { copied, total, unit: ProgressUnit::Bytes, .. } = event
                && let Ok(mut events) = captured.events.lock()
            {
                events.push((copied, total));
            }
        });
        (log, sink)
    }

    /// Build a plan whose job total is fixed at `total` for a direct loop test.
    fn test_plan<'a>(
        controls: &'a OpControls,
        devices: &'a Mutex<HashMap<(u64, u64), bool>>,
        sink: &'a EventSink,
        total: u64,
    ) -> Plan<'a> {
        Plan { id: OpId::new(1), follow: false, controls, devices, sink, done: 0, total, progress: ProgressGate::new() }
    }

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-copy-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture root");
        root
    }

    #[test]
    fn a_source_swapped_for_a_fifo_is_never_opened() {
        use super::open_source;
        use rustix::fs::{Mode, OFlags};

        let root = temp_root("fifo");
        let fifo = root.join("fifo");
        rustix::fs::mknodat(rustix::fs::CWD, &fifo, rustix::fs::FileType::Fifo, Mode::RWXU, 0).expect("the fifo");
        // A writer that connects only keeps a regressed blocking open from
        // hanging the suite forever.
        let path = fifo.clone();
        let writer = std::thread::spawn(move || {
            for _ in 0..100 {
                match rustix::fs::open(path.as_path(), OFlags::WRONLY | OFlags::NONBLOCK, Mode::empty()) {
                    Ok(fd) => {
                        let _ = rustix::io::write(&fd, b"x");
                        return;
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
        });
        let root_fd = dir::open_dir(&root).expect("the root opens");

        assert!(open_source(false, &root_fd, Path::new("fifo")).is_err(), "a fifo is refused");
        assert!(open_source(true, &root_fd, Path::new("fifo")).is_err(), "even a following open refuses it");

        let _ = writer.join();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_destination_directory_swapped_after_its_mkdir_is_refused() {
        use super::open_destination_dir;

        let root = temp_root("dst-swap");
        std::fs::create_dir(root.join("outside")).expect("the outside tree");
        let root_fd = dir::open_dir(&root).expect("the root opens");
        dir::mkdir_exclusive_at(&root_fd, Path::new("stage")).expect("the fresh stage");

        std::fs::rename(root.join("stage"), root.join("moved")).expect("the swap");
        std::os::unix::fs::symlink(root.join("outside"), root.join("stage")).expect("the link");

        assert!(
            open_destination_dir(&root_fd, Path::new("stage")).is_err(),
            "a swapped link is never opened as the destination"
        );
        let _ = std::fs::remove_dir_all(&root);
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

    #[test]
    fn the_progress_gate_emits_first_spaced_and_terminal_reports() {
        let mut gate = ProgressGate::new();
        // The first report emits even when it is below the spacing floor.
        assert!(gate.offer(1, 1_000_000), "the first report always emits");
        let spacing = ProgressGate::spacing(1_000_000);
        assert!(!gate.offer(2, 1_000_000), "a tiny advance is throttled");
        assert!(gate.offer(1 + spacing, 1_000_000), "an advance past the spacing emits");

        // Reaching the declared total forces a terminal without spacing.
        let mut gate = ProgressGate::new();
        assert!(gate.offer(10, 1_000_000));
        assert!(gate.offer(1_000_000, 1_000_000), "the terminal report is forced");

        // A zero total uses the floor and never divides by a percentage.
        let mut gate = ProgressGate::new();
        assert!(gate.offer(0, 0), "an empty job still emits its first report");
        assert!(!gate.offer(0, 0), "an unchanged empty report is throttled");
    }

    #[test]
    fn a_large_copy_coalesces_progress_far_below_its_chunk_count() {
        const TOTAL: u64 = 64 * 1024 * 1024;
        // A fine-grained chunk stream stands in for many small copy chunks.
        // The gate keys off cumulative bytes, so its bound is independent of
        // how often the copy loop reports.
        const CHUNK: u64 = 4 * 1024;

        let controls = OpControls::new();
        let devices = Mutex::new(HashMap::new());
        let (log, sink) = counting_sink();
        let mut plan = test_plan(&controls, &devices, &sink, TOTAL);

        let chunks = TOTAL / CHUNK;
        let mut copied = 0_u64;
        while copied < TOTAL {
            copied = copied.saturating_add(CHUNK).min(TOTAL);
            progress(&mut plan, copied);
        }
        // The file wrapper reports the final member bytes once after the loop.
        progress(&mut plan, TOTAL);

        let events = log.events();
        assert!(events.len() >= 2, "the copy starts and ends with progress");
        assert_eq!(events.first().map(|(copied, _)| *copied), Some(CHUNK), "the first chunk reports immediately");
        assert_eq!(events.last().map(|(copied, _)| *copied), Some(TOTAL), "the last event carries the total");
        assert!(events.iter().all(|(copied, total)| *copied <= TOTAL && *total == TOTAL));
        assert!(events.windows(2).all(|pair| pair[0].0 <= pair[1].0), "the done count never decreases");

        let cap = usize::try_from(PROGRESS_TOTAL_DIVISOR).expect("the divisor fits a usize") + 5;
        assert!(events.len() <= cap, "{} events stay near the 0.5% bound of {cap}", events.len());
        let chunk_count = usize::try_from(chunks).expect("the chunk count fits a usize");
        assert!(
            events.len() < chunk_count / 40,
            "{} events should be far fewer than {chunk_count} chunks",
            events.len()
        );
    }

    #[test]
    fn a_real_small_chunk_copy_emits_far_fewer_events_than_chunks() {
        const TOTAL: u64 = 64 * 1024 * 1024;
        const SMALL_CHUNK: usize = 4 * 1024;
        let root = temp_root("progress-small-chunk");
        let source = root.join("source");
        let payload = vec![0xa5_u8; usize::try_from(TOTAL).expect("64 MiB fits a usize")];
        std::fs::write(&source, &payload).expect("the 64 MiB source writes");
        let src = crate::sys::file::open_read(&source).expect("the source opens");
        let destination = root.join("destination");
        let dst = crate::sys::file::open_write_new(&destination).expect("the destination opens");

        let controls = OpControls::new();
        let devices = Mutex::new(HashMap::new());
        let (log, sink) = counting_sink();
        let mut plan = test_plan(&controls, &devices, &sink, TOTAL);

        let copied =
            buffered_copy_with_chunk(&mut plan, &src, &dst, SMALL_CHUNK).expect("the small-chunk copy succeeds");
        assert_eq!(copied, TOTAL);
        drop(dst);
        assert_eq!(std::fs::read(&destination).expect("the destination reads"), payload);

        let events = log.events();
        let chunks =
            usize::try_from(TOTAL / u64::try_from(SMALL_CHUNK).expect("chunk fits")).expect("chunk count fits a usize");
        assert_eq!(chunks, 16_384, "64 MiB over 4 KiB is 16384 chunks");
        assert_eq!(events.first().map(|(copied, _)| *copied), Some(u64::try_from(SMALL_CHUNK).expect("chunk")));
        assert_eq!(events.last().map(|(copied, _)| *copied), Some(TOTAL));
        assert!(events.len() < chunks / 40, "{} events should be far fewer than {chunks} chunks", events.len());
        let _ = std::fs::remove_dir_all(&root);
    }
}
