//! Best-effort drag diagnostics.
//!
//! One line is `"<unix-seconds> <text>\n"`, appended with
//! `O_APPEND|O_CREAT|O_WRONLY` and mode `0o600` so a concurrent writer cannot
//! interleave a line. [`path`] honors `TFM_DND_LOG` and defaults to
//! `/tmp/tfm-dnd.log`.
//!
//! A failure to open or write is swallowed: diagnostics never fail a drag.

use rustix::fs::{Mode, OFlags, open};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The default log file.
pub const DEFAULT_PATH: &str = "/tmp/tfm-dnd.log";

/// The file to append to: `TFM_DND_LOG` when set and non-empty.
#[must_use]
pub fn path() -> PathBuf {
    resolve(std::env::var_os("TFM_DND_LOG"))
}

/// The log path for one environment value.
fn resolve(value: Option<std::ffi::OsString>) -> PathBuf {
    match value {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => PathBuf::from(DEFAULT_PATH),
    }
}

/// Appends one `"<unix-seconds> <text>\n"` line, best effort.
pub fn write(path: &Path, text: &str) {
    // The shared /tmp default is not trusted: never follow a planted symlink
    // and never append to a file another user owns. An explicit path is the
    // user's own choice.
    append(path, path == Path::new(DEFAULT_PATH), text);
}

/// Append one line, refusing an untrusted (`shared`) target it does not own.
fn append(path: &Path, shared: bool, text: &str) {
    let mut flags = OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::CLOEXEC;
    if shared {
        flags |= OFlags::NOFOLLOW;
    }
    let Ok(fd) = open(path, flags, Mode::from_raw_mode(0o600)) else {
        return;
    };
    if shared && !owned_by_me(&fd) {
        return;
    }
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs());
    let mut line = Vec::with_capacity(text.len() + 24);
    line.extend_from_slice(seconds.to_string().as_bytes());
    line.push(b' ');
    line.extend_from_slice(text.as_bytes());
    line.push(b'\n');
    let mut written = 0;
    while written < line.len() {
        let Some(rest) = line.get(written..) else {
            return;
        };
        match rustix::io::write(&fd, rest) {
            Ok(0) => return,
            Ok(count) => written = written.saturating_add(count),
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return,
        }
    }
}

/// Whether the open log file belongs to this user.
fn owned_by_me(fd: &rustix::fd::OwnedFd) -> bool {
    rustix::fs::fstat(fd).is_ok_and(|stat| stat.st_uid == rustix::process::geteuid().as_raw())
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_PATH, append, resolve, write};
    use std::path::PathBuf;

    #[test]
    fn the_environment_overrides_the_default_path() {
        assert_eq!(resolve(None), PathBuf::from(DEFAULT_PATH));
        assert_eq!(resolve(Some(std::ffi::OsString::new())), PathBuf::from(DEFAULT_PATH), "empty means default");
        assert_eq!(resolve(Some("/tmp/other-dnd.log".into())), PathBuf::from("/tmp/other-dnd.log"));
    }

    #[test]
    fn a_shared_target_is_never_followed_through_a_symlink() {
        let root = std::env::temp_dir().join(format!("tfm-dnd-log-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the log directory");
        let target = root.join("target.log");
        let link = root.join("link.log");
        std::fs::write(&target, "").expect("the target");
        std::os::unix::fs::symlink(&target, &link).expect("the link");
        append(&link, true, "refused");
        assert_eq!(std::fs::read_to_string(&target).expect("the target"), "", "a shared open refuses the link");
        append(&link, false, "allowed");
        assert!(
            std::fs::read_to_string(&target).expect("the target").contains("allowed"),
            "an explicit path is the user's own choice"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_written_line_carries_a_timestamp_and_ends_with_a_newline() {
        let root = std::env::temp_dir().join(format!("tfm-dnd-log-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("the log directory");
        let file = root.join("dnd.log");
        write(&file, "offer accepted");
        let contents = std::fs::read_to_string(&file).expect("the log line");
        assert!(contents.ends_with(" offer accepted\n"), "the line keeps its text and newline: {contents:?}");
        assert!(contents.split(' ').next().is_some_and(|seconds| seconds.chars().all(|c| c.is_ascii_digit())));
        let _ = std::fs::remove_dir_all(&root);
    }
}
