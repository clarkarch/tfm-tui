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
//! - A timeout is distinct from a decode failure, so only the latter retries
//!   at zero seconds.
//! - A successful run returns the first frame's PNG bytes, capped at 16 MiB.

use super::ThumbnailBox;
use crate::sys::proc::{self, PollOutcome, ReadState};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The default deadline for one extraction.
pub const VIDEO_DEADLINE: Duration = Duration::from_secs(10);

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
        if is_executable(&path) {
            return Some(path);
        }
    }
    let path = path?;
    std::env::split_paths(&path).map(|directory| directory.join("ffmpeg")).find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// The exact argument list for one extraction at `seconds`.
#[must_use]
pub fn video_argv(path: &Path, target: ThumbnailBox, seconds: u8) -> Vec<OsString> {
    let scale = format!("scale={}:{}:force_original_aspect_ratio=decrease", target.width(), target.height());
    ["-hide_banner", "-loglevel", "error", "-nostdin", "-ss", &seconds.to_string(), "-i"]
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
/// Tries one second in and retries the opening frame after a decode failure,
/// but not after a timeout.
///
/// # Errors
///
/// Return [`VideoError`] when `ffmpeg` is missing, times out, or fails both
/// attempts.
pub fn extract(ffmpeg: &Path, path: &Path, target: ThumbnailBox, deadline: Duration) -> Result<Vec<u8>, VideoError> {
    match run(ffmpeg, path, target, 1, deadline) {
        Err(VideoError::Failed) => run(ffmpeg, path, target, 0, deadline),
        other => other,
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
    let mut expired = false;
    loop {
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            expired = true;
            break;
        }
        match proc::poll_deadline(&stdout, remaining) {
            Ok(PollOutcome::TimedOut) => {
                expired = true;
                break;
            }
            Ok(PollOutcome::Ready) => match proc::read_fd_capped(&stdout, &mut bytes, FRAME_MAX) {
                Ok(ReadState::Eof | ReadState::Full) => break,
                Ok(ReadState::WouldBlock) => {}
                Err(_) => {
                    let _ = proc::kill_and_wait(&mut child);
                    return Err(VideoError::Failed);
                }
            },
            Err(_) => {
                let _ = proc::kill_and_wait(&mut child);
                return Err(VideoError::Failed);
            }
        }
    }
    if expired {
        let _ = proc::kill_and_wait(&mut child);
        return Err(VideoError::Timeout);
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
        assert!(text.contains(&"-ss".to_owned()));
        assert!(text.contains(&"1".to_owned()));
        assert!(text.contains(&"clip.mp4".to_owned()));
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
}
