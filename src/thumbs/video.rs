//! Video frame extraction through the system `ffmpeg`.
//!
//! `ffmpeg` is the one spawned helper: the crates cannot decode video. Discovery
//! checks `$TFM_FFMPEG` first and then `PATH`. Every run carries a hard deadline
//! and a killed child on expiry.
//!
//! ## Invariants
//!
//! - A run never waits longer than its deadline.
//! - The child's stdout is nonblocking and polled against the remaining
//!   deadline, so no reader thread exists per frame.
//! - One request makes one attempt: a failed decode is not retried on the same
//!   slot, because a retry doubles the worker's blockage for no new evidence.
//! - At most [`VIDEO_CHILDREN_MAX`] `ffmpeg` children run at once, so a screen
//!   of videos cannot saturate every thumbnail worker.
//! - A successful run returns the first frame's PNG bytes, capped at 16 MiB.
//! - Only keyframes decode, so the returned frame is a full frame and can be
//!   earlier than the seek point.

use super::ThumbnailBox;
use crate::sys::proc;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The default deadline for one extraction.
pub const VIDEO_DEADLINE: Duration = Duration::from_secs(10);

/// How many `ffmpeg` children may run at once across the process.
pub const VIDEO_CHILDREN_MAX: usize = 2;

/// The frame output cap.
const FRAME_MAX: usize = 16 * 1024 * 1024;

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
    let _permit = Children::shared().acquire();
    run(ffmpeg, path, target, 1, deadline)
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
    fn acquire(self: &Arc<Self>) -> ChildrenPermit {
        let Ok(mut free) = self.free.lock() else {
            return ChildrenPermit { children: Arc::clone(self) };
        };
        while *free == 0 {
            match self.released.wait(free) {
                Ok(next) => free = next,
                Err(poisoned) => free = poisoned.into_inner(),
            }
        }
        *free = free.saturating_sub(1);
        ChildrenPermit { children: Arc::clone(self) }
    }
}

/// One held child slot, released on drop.
#[derive(Debug)]
struct ChildrenPermit {
    children: Arc<Children>,
}

impl Drop for ChildrenPermit {
    fn drop(&mut self) {
        if let Ok(mut free) = self.children.free.lock() {
            *free = free.saturating_add(1).min(self.children.bound);
        }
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
    let arg_refs: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
    let mut child = proc::spawn_piped(ffmpeg, &arg_refs).map_err(|_| VideoError::Unavailable)?;
    let Some(stdout) = child.stdout.take() else {
        let _ = proc::kill_and_wait(&mut child);
        return Err(VideoError::Failed);
    };
    if proc::set_nonblock(&stdout).is_err() {
        let _ = proc::kill_and_wait(&mut child);
        return Err(VideoError::Failed);
    }

    let started = Instant::now();
    let mut bytes = Vec::new();
    match proc::read_until_deadline(&stdout, &mut bytes, FRAME_MAX, deadline) {
        Ok(proc::LimitedRead::Complete) => {}
        Ok(proc::LimitedRead::Expired) => {
            let _ = proc::kill_and_wait(&mut child);
            return Err(VideoError::Timeout);
        }
        Err(_) => {
            let _ = proc::kill_and_wait(&mut child);
            return Err(VideoError::Failed);
        }
    }
    let remaining = deadline.saturating_sub(started.elapsed());
    match proc::wait_deadline(&mut child, remaining) {
        Ok(Some(status)) if status.success() && !bytes.is_empty() => Ok(bytes),
        Ok(None) => Err(VideoError::Timeout),
        _ => Err(VideoError::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::{VideoError, extract, find_ffmpeg_from, video_argv};
    use crate::thumbs::ThumbnailBox;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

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
        let children = super::Children::new(2);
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
}
