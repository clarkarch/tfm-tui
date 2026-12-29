//! Process probes and pipes.
//!
//! APIs: [`read_status_bytes`], [`spawn_piped`], [`set_nonblock`],
//! [`poll_deadline`], [`read_fd_capped`], [`kill_and_wait`].
//!
//! A probe spawns one child process, polls its stdout with a deadline, reads
//! capped output, and kills plus reaps the child on expiry. There is no reader
//! thread and no sleep loop. A blocked `read` is not cancellable, so the caller
//! settles a late result with its generation.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fd::AsFd;
use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl, open};
use rustix::io::{Errno, read};
use rustix::process::{Pid, Signal, getpid, kill_process};
use std::ffi::OsStr;
use std::fmt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::sys::file::read_capped;
use crate::sys::time;

/// Cap for `/proc/self/status`.
pub const STATUS_READ_MAX: usize = 64 * 1024;

/// Chunk size for a capped descriptor read.
const READ_CHUNK: usize = 16 * 1024;

/// Why a process helper failed.
#[derive(Debug)]
pub enum ProcError {
    /// The failing syscall.
    Syscall(Errno),
    /// The failing [`std::process`] call.
    Io(std::io::Error),
}

impl fmt::Display for ProcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syscall(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ProcError {}

impl From<Errno> for ProcError {
    fn from(error: Errno) -> Self {
        Self::Syscall(error)
    }
}

impl From<std::io::Error> for ProcError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Whether [`poll_deadline`] reported data or the deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollOutcome {
    /// The descriptor is readable.
    Ready,
    /// The timeout elapsed first.
    TimedOut,
}

/// How a capped descriptor read stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadState {
    /// The peer closed the descriptor.
    Eof,
    /// The cap is reached and cannot grow further.
    Full,
    /// The descriptor would block; poll and read again.
    WouldBlock,
}

/// Creates an anonymous in-memory file.
///
/// # Errors
///
/// The error of the failing `memfd_create`.
pub fn memfd(name: &str) -> Result<rustix::fd::OwnedFd, Errno> {
    rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC)
}

/// Duplicates `fd`.
///
/// # Errors
///
/// The error of the failing `dup`.
pub fn dup<Fd: AsFd>(fd: Fd) -> Result<rustix::fd::OwnedFd, Errno> {
    rustix::io::dup(fd)
}

/// Kills a whole process group with `SIGKILL`.
///
/// A group that already ended is not an error.
///
/// # Errors
///
/// [`Errno::INVAL`] when the id does not fit a pid, or the error of a kill other
/// than [`Errno::SRCH`].
pub fn kill_group(id: u32) -> Result<(), Errno> {
    let pid = i32::try_from(id).ok().and_then(Pid::from_raw).ok_or(Errno::INVAL)?;
    match rustix::process::kill_process_group(pid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Waits for one child after a group kill.
///
/// # Errors
///
/// The error of the failing wait.
pub fn wait_child(child: &mut Child) -> Result<ExitStatus, ProcError> {
    child.wait().map_err(ProcError::Io)
}

/// The real user id of the process.
///
/// # Errors
///
/// This helper is infallible; it returns the raw numeric id.
#[must_use]
pub fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// The id of this process.
#[must_use]
pub fn pid() -> u32 {
    getpid().as_raw_pid().cast_unsigned()
}

/// Whether `path` is an executable regular file.
#[must_use]
pub fn is_executable(path: &Path) -> bool {
    let is_file = crate::sys::stat::stat(path).is_ok_and(|stat| crate::sys::stat::is_file(&stat));
    is_file && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

/// Finds `name` as an executable on `$PATH`.
#[must_use]
pub fn find_in_path(name: &str) -> Option<std::path::PathBuf> {
    find_in_path_from(name, std::env::var_os("PATH"))
}

/// [`find_in_path`] over an explicit `PATH` value.
#[must_use]
pub fn find_in_path_from(name: &str, path: Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    let path = path?;
    std::env::split_paths(&path).map(|directory| directory.join(name)).find(|candidate| is_executable(candidate))
}

/// Reads `/proc/self/status`, capped at [`STATUS_READ_MAX`].
///
/// # Errors
///
/// The error of the failing open or read.
pub fn read_status_bytes() -> Result<Vec<u8>, Errno> {
    let fd = open("/proc/self/status", OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())?;
    Ok(read_capped(&fd, STATUS_READ_MAX)?.bytes)
}

/// Spawns `program` with piped stdout, and null stderr and stdin.
///
/// This is one of the accepted external processes. The caller owns the child
/// and settles its output with [`poll_deadline`] and [`kill_and_wait`].
///
/// # Errors
///
/// [`ProcError::Io`] when the spawn fails.
pub fn spawn_piped(program: &Path, args: &[&OsStr]) -> Result<Child, ProcError> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(ProcError::Io)
}

/// Sets the nonblocking flag on `fd`.
///
/// # Errors
///
/// The error of the failing `fcntl`.
pub fn set_nonblock<Fd: AsFd>(fd: &Fd) -> Result<(), Errno> {
    let flags = fcntl_getfl(fd)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK)
}

/// One child's captured streams and settlement.
#[derive(Debug)]
pub struct ChildOutput {
    /// The exit status, or `None` when the deadline killed the child.
    pub status: Option<ExitStatus>,
    /// Captured stdout bytes, capped at the caller's limit.
    pub stdout: Vec<u8>,
    /// Captured stderr bytes, capped at the caller's limit.
    pub stderr: Vec<u8>,
    /// Whether the deadline expired.
    pub timed_out: bool,
}

/// Reads a spawned child's piped stdout and stderr until exit or `deadline`.
///
/// The child should own its process group so a deadline kill reaches its
/// children. Draining keeps reading both pipes while the child runs, so a
/// chatty child cannot block on a full pipe, and each stream keeps at most
/// `cap` bytes while the rest is drained.
///
/// # Errors
///
/// [`ProcError::Io`] when the child has no piped stream, or the error of the
/// failing poll, read, or wait.
pub fn collect_output(child: &mut Child, deadline: Duration, cap: usize) -> Result<ChildOutput, ProcError> {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_open = stdout.is_some();
    let err_open = stderr.is_some();
    if let Some(pipe) = &stdout {
        set_nonblock(pipe)?;
    }
    if let Some(pipe) = &stderr {
        set_nonblock(pipe)?;
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut out_done = !out_open;
    let mut err_done = !err_open;
    let started = Instant::now();
    let mut timed_out = false;
    while !out_done || !err_done {
        let elapsed = started.elapsed();
        if elapsed >= deadline {
            timed_out = true;
            break;
        }
        let remaining = deadline.saturating_sub(elapsed);
        let timespec = Timespec::try_from(remaining).map_err(|_| ProcError::Syscall(Errno::INVAL))?;
        let mut out_ready = false;
        let mut err_ready = false;
        {
            let mut descriptors: Vec<PollFd<'_>> = Vec::new();
            if !out_done && let Some(pipe) = &stdout {
                descriptors.push(PollFd::new(pipe, PollFlags::IN));
            }
            if !err_done && let Some(pipe) = &stderr {
                descriptors.push(PollFd::new(pipe, PollFlags::IN));
            }
            let polled = match poll(&mut descriptors, Some(&timespec)) {
                Ok(count) => count,
                Err(Errno::INTR) => continue,
                Err(error) => return Err(ProcError::Syscall(error)),
            };
            if polled == 0 {
                timed_out = true;
                break;
            }
            let ready = |index: usize| {
                descriptors.get(index).map(PollFd::revents).is_some_and(|flags| {
                    flags.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL)
                })
            };
            if !out_done && stdout.is_some() {
                out_ready = ready(0);
                if !err_done && stderr.is_some() {
                    err_ready = ready(1);
                }
            } else if !err_done && stderr.is_some() {
                err_ready = ready(0);
            }
        }
        if out_ready && let Some(pipe) = &stdout {
            out_done = read_pipe_into(pipe, &mut out, cap)?;
        }
        if err_ready && let Some(pipe) = &stderr {
            err_done = read_pipe_into(pipe, &mut err, cap)?;
        }
    }
    let status = if timed_out {
        stop_child_group(child)?;
        None
    } else {
        let mut status = None;
        loop {
            if let Some(exit) = child.try_wait()? {
                status = Some(exit);
                break;
            }
            if started.elapsed() >= deadline {
                timed_out = true;
                stop_child_group(child)?;
                break;
            }
            time::sleep(Duration::from_millis(2))?;
        }
        status
    };
    Ok(ChildOutput { status, stdout: out, stderr: err, timed_out })
}

/// Kills a child's process group and reaps the child itself.
fn stop_child_group(child: &mut Child) -> Result<(), ProcError> {
    let _ = kill_group(child.id());
    let _ = kill_and_wait(child)?;
    Ok(())
}

/// Reads available bytes from a nonblocking pipe, discarding past `cap`.
fn read_pipe_into<Fd: AsFd>(pipe: &Fd, out: &mut Vec<u8>, cap: usize) -> Result<bool, ProcError> {
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        match read(pipe, chunk.as_mut_slice()) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                let room = cap.saturating_sub(out.len());
                if room > 0 {
                    let keep = room.min(count);
                    if let Some(bytes) = chunk.get(..keep) {
                        out.extend_from_slice(bytes);
                    }
                }
            }
            Err(Errno::INTR) => {}
            Err(error) if error == Errno::WOULDBLOCK || error == Errno::AGAIN => return Ok(false),
            Err(error) => return Err(ProcError::Syscall(error)),
        }
    }
}

/// Waits until `fd` is readable or `timeout` elapses.
///
/// A signal restarts the wait, so the remaining time is recomputed, not reused.
///
/// # Errors
///
/// [`Errno::INVAL`] when the duration does not fit a `timespec`, or the error of
/// the failing `poll`.
pub fn poll_deadline<Fd: AsFd>(fd: &Fd, timeout: Duration) -> Result<PollOutcome, Errno> {
    let started = Instant::now();
    let mut remaining = Timespec::try_from(timeout).map_err(|_| Errno::INVAL)?;
    let mut descriptors = [PollFd::new(fd, PollFlags::IN)];
    loop {
        match poll(&mut descriptors, Some(&remaining)) {
            Ok(0) => return Ok(PollOutcome::TimedOut),
            Ok(_) => return Ok(PollOutcome::Ready),
            Err(Errno::INTR) => {
                let elapsed = started.elapsed();
                if elapsed >= timeout {
                    return Ok(PollOutcome::TimedOut);
                }
                remaining = Timespec::try_from(timeout.saturating_sub(elapsed)).map_err(|_| Errno::INVAL)?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// How a deadline-bounded capped read ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitedRead {
    /// EOF or the cap ended the read.
    Complete,
    /// The deadline expired first.
    Expired,
}

/// Read `fd` until EOF, its cap, or the deadline.
///
/// The descriptor must already be nonblocking.
///
/// # Errors
///
/// The error of the failing `poll` or `read`.
pub fn read_until_deadline<Fd: AsFd>(
    fd: &Fd,
    out: &mut Vec<u8>,
    cap: usize,
    deadline: Duration,
) -> Result<LimitedRead, Errno> {
    let started = Instant::now();
    loop {
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(LimitedRead::Expired);
        }
        match poll_deadline(fd, remaining)? {
            PollOutcome::TimedOut => return Ok(LimitedRead::Expired),
            PollOutcome::Ready => match read_fd_capped(fd, out, cap)? {
                ReadState::Eof | ReadState::Full => return Ok(LimitedRead::Complete),
                ReadState::WouldBlock => {}
            },
        }
    }
}

/// Appends readable bytes from `fd` to `out`, stopping at `cap`.
///
/// The descriptor should be nonblocking. [`ReadState::WouldBlock`] means the
/// caller must poll and read again; [`ReadState::Full`] means the cap stopped
/// the read.
///
/// # Errors
///
/// The error of the failing `read`.
pub fn read_fd_capped<Fd: AsFd>(fd: &Fd, out: &mut Vec<u8>, cap: usize) -> Result<ReadState, Errno> {
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        let remaining = cap.saturating_sub(out.len());
        if remaining == 0 {
            return Ok(ReadState::Full);
        }
        let length = chunk.len().min(remaining);
        let Some(target) = chunk.get_mut(..length) else {
            return Err(Errno::FAULT);
        };
        match read(fd, &mut *target) {
            Ok(0) => return Ok(ReadState::Eof),
            Ok(count) => {
                if let Some(bytes) = target.get(..count) {
                    out.extend_from_slice(bytes);
                }
            }
            Err(Errno::INTR) => {}
            Err(Errno::WOULDBLOCK) => return Ok(ReadState::WouldBlock),
            Err(error) => return Err(error),
        }
    }
}

/// Waits until `child` exits or `deadline` elapses.
///
/// A child that is still running at the deadline is killed and reaped, and the
/// answer is `None`.
///
/// # Errors
///
/// The error of the failing `try_wait` or sleep.
pub fn wait_deadline(child: &mut Child, deadline: Duration) -> Result<Option<ExitStatus>, ProcError> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(ProcError::Io)? {
            return Ok(Some(status));
        }
        let elapsed = started.elapsed();
        if elapsed >= deadline {
            let _ = kill_and_wait(child);
            return Ok(None);
        }
        time::sleep(Duration::from_millis(2).min(deadline.saturating_sub(elapsed))).map_err(ProcError::Syscall)?;
    }
}

/// Kills `child` with `SIGKILL` and reaps it.
///
/// A child that already exited is still reaped, because a failed kill with
/// [`Errno::SRCH`] is not an error here.
///
/// # Errors
///
/// [`Errno::INVAL`] when the child id does not fit a pid, the error of a failing
/// kill other than [`Errno::SRCH`], or the error of the failing wait.
pub fn kill_and_wait(child: &mut Child) -> Result<ExitStatus, ProcError> {
    let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or(Errno::INVAL)?;
    match kill_process(pid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(error) => return Err(ProcError::Syscall(error)),
    }
    child.wait().map_err(ProcError::Io)
}

#[cfg(test)]
mod tests {
    use super::{
        PollOutcome, ProcError, ReadState, kill_and_wait, poll_deadline, read_fd_capped, read_status_bytes,
        set_nonblock, spawn_piped, wait_deadline,
    };
    use std::ffi::OsStr;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn read_all<Fd: rustix::fd::AsFd>(fd: &Fd, cap: usize) -> Result<Vec<u8>, ProcError> {
        let mut out = Vec::new();
        loop {
            match poll_deadline(fd, Duration::from_secs(2))? {
                PollOutcome::TimedOut => return Err(ProcError::Syscall(rustix::io::Errno::TIMEDOUT)),
                PollOutcome::Ready => match read_fd_capped(fd, &mut out, cap)? {
                    ReadState::Eof | ReadState::Full => return Ok(out),
                    ReadState::WouldBlock => {}
                },
            }
        }
    }

    #[test]
    fn a_status_read_returns_the_process_name() {
        let status = read_status_bytes().expect("the status should read");
        assert!(status.windows(5).any(|window| window == b"Name:"));
        assert!(status.len() <= super::STATUS_READ_MAX);
    }

    #[test]
    fn collected_output_is_capped_and_drained_while_the_child_runs() {
        let mut child = spawn_piped(Path::new("sh"), &[OsStr::new("-c"), OsStr::new("printf %04000d 0")])
            .expect("the child should spawn");
        let output = super::collect_output(&mut child, Duration::from_secs(5), 16).expect("the capture works");
        assert_eq!(output.stdout.len(), 16);
        assert!(output.status.is_some_and(|status| status.success()));
        assert!(!output.timed_out);
    }

    #[test]
    fn a_wedged_pipe_hits_the_deadline() {
        let (read_end, _write_end) = rustix::pipe::pipe().expect("the pipe should be created");
        let outcome = poll_deadline(&read_end, Duration::from_millis(50)).expect("the poll should run");
        assert_eq!(outcome, PollOutcome::TimedOut);
    }

    #[test]
    fn a_written_pipe_is_ready_and_reads_back() {
        let (read_end, write_end) = rustix::pipe::pipe().expect("the pipe should be created");
        rustix::io::write(&write_end, b"word").expect("the pipe should accept the write");
        set_nonblock(&read_end).expect("the flag should set");

        let outcome = poll_deadline(&read_end, Duration::from_millis(50)).expect("the poll should run");
        assert_eq!(outcome, PollOutcome::Ready);

        let mut out = Vec::new();
        let state = read_fd_capped(&read_end, &mut out, 16).expect("the read should succeed");
        assert!(matches!(state, ReadState::Eof | ReadState::WouldBlock));
        assert_eq!(out, b"word");
    }

    #[test]
    fn a_deadline_read_finishes_at_eof() {
        let (read_end, write_end) = rustix::pipe::pipe().expect("the pipe should be created");
        rustix::io::write(&write_end, b"word").expect("the pipe should accept the write");
        drop(write_end);
        set_nonblock(&read_end).expect("the flag should set");

        let mut out = Vec::new();
        let outcome =
            super::read_until_deadline(&read_end, &mut out, 16, Duration::from_secs(2)).expect("the read should run");
        assert_eq!(outcome, super::LimitedRead::Complete);
        assert_eq!(out, b"word");
    }

    #[test]
    fn a_deadline_read_expires_on_a_wedged_pipe() {
        let (read_end, _write_end) = rustix::pipe::pipe().expect("the pipe should be created");
        set_nonblock(&read_end).expect("the flag should set");

        let mut out = Vec::new();
        let outcome = super::read_until_deadline(&read_end, &mut out, 16, Duration::from_millis(50))
            .expect("the read should run");
        assert_eq!(outcome, super::LimitedRead::Expired);
    }

    #[test]
    fn a_normal_child_output_is_read_whole() {
        let mut child = spawn_piped(Path::new("sh"), &[OsStr::new("-c"), OsStr::new("printf %04000d 0")])
            .expect("the child should spawn");
        let stdout = child.stdout.take().expect("stdout should be piped");
        set_nonblock(&stdout).expect("the flag should set");

        let out = read_all(&stdout, 8192).expect("the read should finish");
        assert_eq!(out.len(), 4000);
        assert!(kill_and_wait(&mut child).expect("the child should be reaped").success());
    }

    #[test]
    fn a_large_child_output_stops_at_the_cap() {
        let mut child = spawn_piped(Path::new("sh"), &[OsStr::new("-c"), OsStr::new("printf %04000d 0")])
            .expect("the child should spawn");
        let stdout = child.stdout.take().expect("stdout should be piped");
        set_nonblock(&stdout).expect("the flag should set");

        let out = read_all(&stdout, 16).expect("the read should finish");
        assert_eq!(out.len(), 16);
        kill_and_wait(&mut child).expect("the child should be reaped");
    }

    #[test]
    fn a_child_that_keeps_running_hits_the_wait_deadline() {
        let mut child = spawn_piped(Path::new("sh"), &[OsStr::new("-c"), OsStr::new("exec sleep 30")])
            .expect("the child should spawn");

        let status = wait_deadline(&mut child, Duration::from_millis(50)).expect("the wait should run");

        assert!(status.is_none(), "the child outlives the deadline");
    }

    #[test]
    fn an_exited_child_wins_the_wait_deadline() {
        let mut child =
            spawn_piped(Path::new("sh"), &[OsStr::new("-c"), OsStr::new("exit 0")]).expect("the child should spawn");

        let status = wait_deadline(&mut child, Duration::from_secs(5)).expect("the wait should run");

        assert!(status.is_some_and(|status| status.success()));
    }

    #[test]
    fn a_path_lookup_finds_an_executable_and_skips_a_missing_name() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("tfm-path-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the directory should create");
        let program = directory.join("tfm-probe");
        std::fs::write(&program, b"#!/bin/sh\n").expect("the probe should write");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("the mode should set");
        let path = Some(directory.clone().into_os_string());
        assert_eq!(super::find_in_path_from("tfm-probe", path.clone()), Some(program));
        assert_eq!(super::find_in_path_from("tfm-absent-probe", path), None);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_non_executable_file_is_not_found() {
        let directory = std::env::temp_dir().join(format!("tfm-path-plain-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the directory should create");
        let file = directory.join("tfm-plain");
        std::fs::write(&file, b"plain").expect("the file should write");
        let path = Some(directory.clone().into_os_string());
        assert_eq!(super::find_in_path_from("tfm-plain", path), None);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn killing_a_sleeping_child_returns_promptly() {
        let mut child =
            spawn_piped(Path::new("sh"), &[OsStr::new("-c"), OsStr::new("sleep 30")]).expect("the child should spawn");
        let started = Instant::now();

        let status = kill_and_wait(&mut child).expect("the child should be reaped");

        assert!(!status.success());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
