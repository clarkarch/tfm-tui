//! Video frame extraction through the system `ffmpeg`.
//!
//! `ffmpeg` is the one spawned helper: the crates cannot decode video. Discovery
//! checks `$TFM_FFMPEG` first and then `PATH`. Every run carries a hard deadline
//! and a killed child on expiry.
//!
//! ## Invariants
//!
//! - A run never waits longer than its deadline, including its wait for a
//!   child permit.
//! - The child's stdout is nonblocking and polled against the remaining
//!   deadline, so no reader thread exists per frame; a frame at the cap drains
//!   the rest of stdout before the exit wait.
//! - One request makes one attempt: a failed decode is not retried on the same
//!   slot, because a retry doubles the worker's blockage for no new evidence.
//! - At most [`VIDEO_CHILDREN_MAX`] `ffmpeg` children run at once, so a screen
//!   of videos cannot saturate every thumbnail worker.
//! - The child runs in its own process group, and every failure or timeout
//!   kills the group and reaps the child.
//! - A successful run returns the first frame's PNG bytes, capped at 16 MiB.
//! - Only keyframes decode, so the returned frame is a full frame and can be
//!   earlier than the seek point.

use super::ThumbnailBox;
use crate::sys::proc;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The default deadline for one extraction.
pub const VIDEO_DEADLINE: Duration = Duration::from_secs(10);

/// How many `ffmpeg` children may run at once across the process.
pub const VIDEO_CHILDREN_MAX: usize = 2;

/// The frame output cap.
pub(crate) const FRAME_MAX: usize = 16 * 1024 * 1024;

/// Why one video extraction failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoError {
    /// No usable `ffmpeg` was found.
    Unavailable,
    /// The child exceeded its deadline and was killed.
    Timeout,
    /// The child failed or produced nothing.
    Failed,
}

impl VideoError {
    /// The short reason for diagnostics.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Unavailable => "ffmpeg is unavailable",
            Self::Timeout => "ffmpeg timed out",
            Self::Failed => "ffmpeg produced no frame",
        }
    }
}

/// Find a usable `ffmpeg`, preferring `$TFM_FFMPEG`.
#[must_use]
pub fn find_ffmpeg() -> Option<PathBuf> {
    find_ffmpeg_from(std::env::var_os("TFM_FFMPEG"), std::env::var_os("PATH"))
}

/// Discover `ffmpeg` from explicit environment values.
#[must_use]
pub fn find_ffmpeg_from(configured: Option<OsString>, path: Option<OsString>) -> Option<PathBuf> {
    if let Some(configured) = configured {
        let path = PathBuf::from(configured);
        if proc::is_executable(&path) {
            return Some(path);
        }
    }
    proc::find_in_path_from("ffmpeg", path)
}

/// The exact argument list for one extraction at `seconds`.
#[must_use]
pub fn video_argv(path: &Path, target: ThumbnailBox, seconds: u8) -> Vec<OsString> {
    let scale = format!("scale={}:{}:force_original_aspect_ratio=decrease", target.width(), target.height());
    ["-hide_banner", "-loglevel", "error", "-nostdin", "-ss", &seconds.to_string(), "-skip_frame", "nokey", "-i"]
        .into_iter()
        .map(OsString::from)
        .chain(std::iter::once(path.as_os_str().to_owned()))
        .chain(
            ["-frames:v", "1", "-an", "-vf"]
                .into_iter()
                .map(OsString::from)
                .chain(std::iter::once(OsString::from(scale)))
                .chain(["-f", "image2pipe", "-vcodec", "png", "pipe:1"].into_iter().map(OsString::from)),
        )
        .collect()
}

/// Extract one representative PNG frame.
///
/// Makes one attempt: a failed decode is not retried on the same slot, so the
/// worker is blocked at most one deadline. At most [`VIDEO_CHILDREN_MAX`]
/// children run at once.
///
/// # Errors
///
/// Return [`VideoError`] when `ffmpeg` is missing, times out, or fails.
pub fn extract(ffmpeg: &Path, path: &Path, target: ThumbnailBox, deadline: Duration) -> Result<Vec<u8>, VideoError> {
    let started = Instant::now();
    let _permit = Children::shared().acquire_until(deadline).ok_or(VideoError::Timeout)?;
    let remaining = deadline.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(VideoError::Timeout);
    }
    run(ffmpeg, path, target, 1, remaining)
}

/// A counting bound on concurrent `ffmpeg` children.
#[derive(Debug)]
struct Children {
    free: Mutex<usize>,
    released: Condvar,
    bound: usize,
}

impl Children {
    fn new(bound: usize) -> Arc<Self> {
        let bound = bound.max(1);
        Arc::new(Self { free: Mutex::new(bound), released: Condvar::new(), bound })
    }

    fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<Children>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(|| Self::new(VIDEO_CHILDREN_MAX)))
    }

    /// Take one child slot, waiting while none is free.
    #[cfg(test)]
    fn acquire(self: &Arc<Self>) -> ChildrenPermit {
        let mut free = self.free.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while *free == 0 {
            free = self.released.wait(free).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *free = free.saturating_sub(1);
        ChildrenPermit { children: Arc::clone(self) }
    }

    /// Take one child slot, waiting no longer than `deadline`.
    fn acquire_until(self: &Arc<Self>, deadline: Duration) -> Option<ChildrenPermit> {
        let started = Instant::now();
        let mut free = self.free.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if *free > 0 {
                *free = free.saturating_sub(1);
                return Some(ChildrenPermit { children: Arc::clone(self) });
            }
            let remaining = deadline.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return None;
            }
            let (next, timeout) =
                self.released.wait_timeout(free, remaining).unwrap_or_else(std::sync::PoisonError::into_inner);
            free = next;
            if timeout.timed_out() && *free == 0 {
                return None;
            }
        }
    }
}

/// One held child slot, released on drop.
#[derive(Debug)]
struct ChildrenPermit {
    children: Arc<Children>,
}

impl Drop for ChildrenPermit {
    fn drop(&mut self) {
        let mut free = self.children.free.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *free = free.saturating_add(1).min(self.children.bound);
        drop(free);
        self.children.released.notify_one();
    }
}

fn run(
    ffmpeg: &Path,
    path: &Path,
    target: ThumbnailBox,
    seconds: u8,
    deadline: Duration,
) -> Result<Vec<u8>, VideoError> {
    let argv = video_argv(path, target, seconds);
    let mut command = Command::new(ffmpeg);
    command.args(&argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
    let mut child = command.spawn().map_err(|_| VideoError::Unavailable)?;
    let Some(stdout) = child.stdout.take() else {
        stop_child(&mut child);
        return Err(VideoError::Failed);
    };
    if proc::set_nonblock(&stdout).is_err() {
        drop(stdout);
        stop_child(&mut child);
        return Err(VideoError::Failed);
    }

    let started = Instant::now();
    let mut bytes = Vec::new();
    match proc::read_until_deadline(&stdout, &mut bytes, FRAME_MAX, deadline) {
        Ok(proc::LimitedRead::Complete) => {}
        Ok(proc::LimitedRead::Expired) => {
            drop(stdout);
            stop_child(&mut child);
            return Err(VideoError::Timeout);
        }
        Err(_) => {
            drop(stdout);
            stop_child(&mut child);
            return Err(VideoError::Failed);
        }
    }
    // Once the cap is full the frame is complete enough: drain the rest of
    // the pipe so a large frame cannot fill it and stall the child past the
    // deadline.
    if bytes.len() >= FRAME_MAX {
        let remaining = deadline.saturating_sub(started.elapsed());
        if !drain_stdout(&stdout, remaining) {
            drop(stdout);
            stop_child(&mut child);
            return Err(VideoError::Timeout);
        }
    }
    drop(stdout);
    let remaining = deadline.saturating_sub(started.elapsed());
    match wait_child_deadline(&mut child, remaining) {
        Ok(Some(status)) if status.success() && !bytes.is_empty() => Ok(bytes),
        Ok(None) => Err(VideoError::Timeout),
        _ => Err(VideoError::Failed),
    }
}

/// Discard the remaining pipe bytes until EOF or `deadline`.
fn drain_stdout<F: rustix::fd::AsFd>(stdout: &F, deadline: Duration) -> bool {
    let started = Instant::now();
    let mut scratch = Vec::new();
    loop {
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return false;
        }
        match proc::poll_deadline(stdout, remaining) {
            Ok(proc::PollOutcome::Ready) => {
                scratch.clear();
                match proc::read_fd_capped(stdout, &mut scratch, 64 * 1024) {
                    Ok(proc::ReadState::Eof) => return true,
                    Ok(proc::ReadState::Full | proc::ReadState::WouldBlock) => {}
                    Err(_) => return false,
                }
            }
            Ok(proc::PollOutcome::TimedOut) | Err(_) => return false,
        }
    }
}

/// Kills the child's process group and reaps the child.
fn stop_child(child: &mut Child) {
    let _ = proc::kill_group(child.id());
    let _ = proc::kill_and_wait(child);
}

/// Waits until the child exits or `deadline` elapses, then kills its group.
fn wait_child_deadline(child: &mut Child, deadline: Duration) -> Result<Option<ExitStatus>, ()> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) => {}
            Err(_) => {
                stop_child(child);
                return Ok(None);
            }
        }
        let elapsed = started.elapsed();
        if elapsed >= deadline {
            stop_child(child);
            return Ok(None);
        }
        let _ = crate::sys::time::sleep(Duration::from_millis(2).min(deadline.saturating_sub(elapsed)));
    }
}

#[cfg(test)]
mod tests {
    use super::{Children, FRAME_MAX, VideoError, extract, find_ffmpeg_from, video_argv};
    use crate::thumbs::ThumbnailBox;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    #[test]
    fn the_argv_carries_the_seek_bounds_and_scale() {
        let argv = video_argv(Path::new("clip.mp4"), ThumbnailBox::clamped(16, 9), 1);
        let text: Vec<String> = argv.iter().map(|item| item.to_string_lossy().into_owned()).collect();
        let input = text.iter().position(|item| item == "clip.mp4").expect("the input path is present");
        let seek = text.iter().position(|item| item == "-ss").expect("the seek is present");
        let skip = text.iter().position(|item| item == "-skip_frame").expect("the keyframe filter is present");
        assert!(seek < input, "the seek is an input option");
        assert_eq!(text.get(seek + 1).map(String::as_str), Some("1"));
        assert!(skip < input, "the keyframe filter is an input option");
        assert_eq!(text.get(skip + 1).map(String::as_str), Some("nokey"));
        assert!(text.iter().any(|item| item.starts_with("scale=16:9")));
        assert_eq!(text.last().map(String::as_str), Some("pipe:1"));
    }

    #[test]
    fn a_missing_binary_is_unavailable() {
        assert_eq!(
            extract(
                Path::new("tfm-no-such-ffmpeg"),
                Path::new("clip.mp4"),
                ThumbnailBox::clamped(4, 4),
                Duration::from_secs(1)
            ),
            Err(VideoError::Unavailable)
        );
    }

    #[test]
    fn a_wedged_child_is_killed_at_the_deadline() {
        let script = std::env::temp_dir().join(format!("tfm-wedged-ffmpeg-{}.sh", std::process::id()));
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").expect("the script writes");
        let _ = std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755));
        let outcome = extract(&script, Path::new("clip.mp4"), ThumbnailBox::clamped(4, 4), Duration::from_millis(120));
        let _ = std::fs::remove_file(&script);
        assert_eq!(outcome, Err(VideoError::Timeout));
    }

    #[test]
    fn a_frame_on_stdout_is_returned_before_the_deadline() {
        let script = std::env::temp_dir().join(format!("tfm-frame-ffmpeg-{}.sh", std::process::id()));
        std::fs::write(&script, "#!/bin/sh\nprintf frame\n").expect("the script writes");
        let _ = std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755));
        let outcome = extract(&script, Path::new("clip.mp4"), ThumbnailBox::clamped(4, 4), Duration::from_secs(5));
        let _ = std::fs::remove_file(&script);
        assert_eq!(outcome, Ok(b"frame".to_vec()));
    }

    #[test]
    fn discovery_prefers_the_configured_override() {
        let script = std::env::temp_dir().join(format!("tfm-found-ffmpeg-{}.sh", std::process::id()));
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("the script writes");
        let _ = std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755));

        assert_eq!(find_ffmpeg_from(Some(script.clone().into_os_string()), None), Some(PathBuf::from(&script)));
        assert_eq!(find_ffmpeg_from(Some(PathBuf::from("/definitely/missing").into_os_string()), None), None);
        let _ = std::fs::remove_file(&script);
    }

    #[test]
    fn a_failed_extraction_is_not_retried_on_the_same_slot() {
        let tag = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos())
        );
        let script = std::env::temp_dir().join(format!("tfm-fail-ffmpeg-{tag}.sh"));
        let counter = std::env::temp_dir().join(format!("tfm-fail-count-{tag}"));
        std::fs::write(&script, format!("#!/bin/sh\necho x >> '{}'\nexit 1\n", counter.display()))
            .expect("the script writes");
        let _ = std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755));

        let outcome = extract(&script, Path::new("clip.mp4"), ThumbnailBox::clamped(4, 4), Duration::from_secs(2));
        let calls = std::fs::read_to_string(&counter).unwrap_or_default().lines().count();
        let _ = std::fs::remove_file(&script);
        let _ = std::fs::remove_file(&counter);
        assert_eq!(outcome, Err(VideoError::Failed));
        assert_eq!(calls, 1, "one request runs ffmpeg once");
    }

    #[test]
    fn the_child_bound_blocks_a_permit_past_the_cap() {
        let children = Children::new(2);
        let first = children.acquire();
        let second = children.acquire();
        let (sender, receiver) = std::sync::mpsc::channel();
        let waiting = std::sync::Arc::clone(&children);
        let worker = std::thread::spawn(move || {
            let _third = waiting.acquire();
            let _ = sender.send(());
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err(), "the third child waits for a free slot");
        drop(first);
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok(), "a released slot unblocks it");
        drop(second);
        let _ = worker.join();
    }

    #[test]
    fn waiting_for_a_permit_respects_the_deadline() {
        let children = Children::new(1);
        let _held = children.acquire();
        let started = Instant::now();
        assert!(children.acquire_until(Duration::from_millis(50)).is_none(), "the permit wait times out");
        assert!(started.elapsed() < Duration::from_secs(1), "the blocked permit wait is bounded by the deadline");
    }

    #[test]
    fn a_large_frame_is_drained_before_waiting_for_the_child() {
        let script = std::env::temp_dir().join(format!("tfm-large-frame-ffmpeg-{}.sh", std::process::id()));
        std::fs::write(&script, format!("#!/bin/sh\nhead -c {} /dev/zero\n", FRAME_MAX + 4096))
            .expect("the script writes");
        let _ = std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755));
        let outcome = extract(&script, Path::new("clip.mp4"), ThumbnailBox::clamped(4, 4), Duration::from_secs(2));
        let _ = std::fs::remove_file(&script);
        let frame = outcome.expect("a frame over the cap drains instead of timing out");
        assert_eq!(frame.len(), FRAME_MAX);
    }
}
