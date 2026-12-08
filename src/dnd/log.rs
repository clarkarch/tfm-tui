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
    match std::env::var_os("TFM_DND_LOG") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => PathBuf::from(DEFAULT_PATH),
    }
}

/// Appends one `"<unix-seconds> <text>\n"` line, best effort.
pub fn write(path: &Path, text: &str) {
    let Ok(fd) =
        open(path, OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::CLOEXEC, Mode::from_raw_mode(0o600))
    else {
        return;
    };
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

#[cfg(test)]
mod tests {
    use super::{DEFAULT_PATH, path, write};
    use std::path::PathBuf;

    #[test]
    #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
    fn the_environment_overrides_the_default_path() {
        // The test process is single-threaded enough for one override at a
        // time; both branches are asserted through the resolver's rules.
        let previous = std::env::var_os("TFM_DND_LOG");
        unsafe { std::env::remove_var("TFM_DND_LOG") };
        assert_eq!(path(), PathBuf::from(DEFAULT_PATH));
        unsafe { std::env::set_var("TFM_DND_LOG", "/tmp/other-dnd.log") };
        assert_eq!(path(), PathBuf::from("/tmp/other-dnd.log"));
        match previous {
            Some(value) => unsafe { std::env::set_var("TFM_DND_LOG", value) },
            None => unsafe { std::env::remove_var("TFM_DND_LOG") },
        }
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
