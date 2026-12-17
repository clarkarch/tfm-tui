//! The capped file reader with binary detection and one privileged fallback.
//!
//! ## States
//!
//! A read is `Unopened`, `Open` (one caller-owned descriptor), `Denied` (the
//! open needs privilege), or `Settled`.
//!
//! ## Invariants
//!
//! - An `archive://` member is never opened.
//! - Only `ACCESS` or `PERM` tries the privileged read, and only once.
//! - The head is capped and decoded lossily.
//! - A NUL byte in the probe prefix is binary; an empty head is empty.
//! - A failed privileged read returns the original quiet reason.

use super::{BINARY_PROBE, ContentKey, PreviewContent, TextHead, is_markdown, media_kind};
use crate::sys::file::read_capped;
use rustix::io::Errno;
use std::path::Path;

/// One quiet, non-interactive privileged read.
///
/// The real implementation runs `sudo -n`, which never prompts. Tests inject a
/// fake so a denied open can be exercised without privilege.
pub trait PrivilegedRead {
    /// Read at most `cap` bytes, or return `None` when privilege is unavailable.
    fn read(&self, path: &Path, cap: usize) -> Option<Vec<u8>>;
}

/// The production privileged read: `sudo -n -- cat PATH`.
///
/// This is one accepted external process: opening a file the effective user
/// cannot read is a kernel-enforced capability that no in-process code can
/// provide without privilege escalation of its own.
#[derive(Debug, Clone, Copy, Default)]
pub struct SudoRead;

impl PrivilegedRead for SudoRead {
    fn read(&self, path: &Path, cap: usize) -> Option<Vec<u8>> {
        use std::process::{Command, Stdio};
        let child = Command::new("sudo")
            .arg("-n")
            .arg("--")
            .arg("cat")
            .arg("--")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut child = child;
        let stdout = child.stdout.take()?;
        let result = read_capped(&stdout, cap).ok();
        drop(stdout);
        let status = child.wait().ok()?;
        if !status.success() {
            return None;
        }
        result.map(|read| read.bytes)
    }
}

/// Read one file into a settled preview answer and its content key.
///
/// The key comes from one `stat` that follows a final link; a failed stat
/// still yields a path-only key so the runtime can match the settle.
pub fn read_file(path: &Path, cap: usize, privileged: &dyn PrivilegedRead) -> (ContentKey, PreviewContent) {
    if crate::fs::archive::scheme::is_archive_address(path) {
        return (
            ContentKey::unstat(path, cap),
            PreviewContent::Unreadable { reason: "Archive members aren't previewed here.".to_owned() },
        );
    }
    // Follow a final link: the key names the content this preview shows.
    let stat = match crate::sys::stat::stat(path) {
        Ok(stat) => stat,
        Err(error) => {
            return (ContentKey::unstat(path, cap), PreviewContent::Unreadable { reason: quiet_reason(error) });
        }
    };
    let key = ContentKey::from_stat(path, &stat, cap);
    if crate::sys::stat::is_dir(&stat) {
        return (key, PreviewContent::Unreadable { reason: "This is a folder.".to_owned() });
    }
    if u64::try_from(stat.st_size).unwrap_or(0) == 0 {
        return (key, PreviewContent::Empty);
    }
    if media_kind(path).is_some() {
        return (key, PreviewContent::Image);
    }
    if !super::is_text_like(path) {
        return (key, PreviewContent::Binary);
    }
    let bytes = match open_head(path, cap, privileged) {
        Ok(read) => read,
        Err(reason) => return (key, PreviewContent::Unreadable { reason }),
    };
    let (bytes, truncated) = bytes;
    if bytes.is_empty() {
        return (key, PreviewContent::Empty);
    }
    let probe = bytes.len().min(BINARY_PROBE);
    if bytes.get(..probe).is_some_and(|head| head.contains(&0)) {
        return (key, PreviewContent::Binary);
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if is_markdown(path) {
        (key, PreviewContent::Markdown { text, truncated })
    } else {
        (key, PreviewContent::Text { head: TextHead { text, truncated } })
    }
}

/// Open and read the capped head, trying the privileged read only on denial.
fn open_head(path: &Path, cap: usize, privileged: &dyn PrivilegedRead) -> Result<(Vec<u8>, bool), String> {
    match crate::sys::file::open_read(path) {
        Ok(fd) => {
            let read = read_capped(&fd, cap).map_err(quiet_reason)?;
            Ok((read.bytes, read.truncated))
        }
        Err(Errno::ACCESS | Errno::PERM) => match privileged.read(path, cap) {
            Some(bytes) => {
                let truncated = bytes.len() >= cap;
                Ok((bytes, truncated))
            }
            None => Err("Permission denied.".to_owned()),
        },
        Err(error) => Err(quiet_reason(error)),
    }
}

/// One short, non-technical reason for a failed read.
fn quiet_reason(error: Errno) -> String {
    let reason = match error {
        Errno::ACCESS | Errno::PERM => "Permission denied",
        Errno::NOENT => "The file is gone",
        Errno::ISDIR => "This is a folder",
        Errno::LOOP => "The link loops",
        Errno::NAMETOOLONG => "The name is too long",
        Errno::NOTDIR => "The path is incomplete",
        _ => "The file can't be read",
    };
    format!("{reason}.")
}
