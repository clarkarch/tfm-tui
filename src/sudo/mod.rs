//! Sudo capability commands: exact argv shapes and child-boundary parsing.
//!
//! ## States
//!
//! An argv is a pure `Vec<OsString>` built from one path or mode; parsing turns
//! one completed child's stderr or stdout into a typed value. No state lives
//! here beyond the input values.
//!
//! ## Events
//!
//! [`probe_argv`], [`validate_argv`], [`copy_argv`], and the other builders are
//! the only argv constructors. [`helper::parse_stat`] and [`first_stderr_line`]
//! are the only child-output parsers.
//!
//! ## Invariants
//!
//! - Every argv is exact and uses no shell.
//! - Paths that may begin with `-` follow `--` wherever the tool accepts it.
//! - A password is never part of an argv; it travels on stdin only.
//! - The default opener omits `--` because `xdg-open` rejects it under sudo's
//!   reset environment.
//! - Child stderr is classified as a privilege fact in one place.

pub mod auth;
pub mod helper;
pub mod runner;

use crate::ops::{OpFailure, PrivilegeError};
use std::ffi::OsString;
use std::path::Path;

fn words(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(OsString::from).collect()
}

fn push_path(argv: &mut Vec<OsString>, path: &Path) {
    argv.push(path.as_os_str().to_owned());
}

/// `sudo -n true`: probe for a cached credential timestamp.
#[must_use]
pub fn probe_argv() -> Vec<OsString> {
    words(&["sudo", "-n", "true"])
}

/// Alias for [`probe_argv`].
#[must_use]
pub fn cached_probe() -> Vec<OsString> {
    probe_argv()
}

/// `sudo -S -v`: validate one password arriving on stdin.
#[must_use]
pub fn validate_argv() -> Vec<OsString> {
    words(&["sudo", "-S", "-v"])
}

/// Alias for [`validate_argv`].
#[must_use]
pub fn validate_password() -> Vec<OsString> {
    validate_argv()
}

/// `sudo -n mkdir -- PATH`.
#[must_use]
pub fn mkdir_argv(path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "mkdir", "--"]);
    push_path(&mut argv, path);
    argv
}

/// `sudo -n mkdir -p -- PATH`.
#[must_use]
pub fn mkdir_parents_argv(path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "mkdir", "-p", "--"]);
    push_path(&mut argv, path);
    argv
}

/// `sudo -n cp -a -- SOURCE DEST`.
#[must_use]
pub fn copy_argv(source: &Path, destination: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "cp", "-a", "--"]);
    push_path(&mut argv, source);
    push_path(&mut argv, destination);
    argv
}

/// Alias for [`copy_argv`].
#[must_use]
pub fn copy(source: &Path, destination: &Path) -> Vec<OsString> {
    copy_argv(source, destination)
}

/// `sudo -n cp -a -L -- SOURCE DEST`: copy while following source symlinks.
#[must_use]
pub fn copy_follow_argv(source: &Path, destination: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "cp", "-a", "-L", "--"]);
    push_path(&mut argv, source);
    push_path(&mut argv, destination);
    argv
}

/// `sudo -n mv -nT -- SOURCE DEST`.
#[must_use]
pub fn move_noreplace_argv(source: &Path, destination: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "mv", "-nT", "--"]);
    push_path(&mut argv, source);
    push_path(&mut argv, destination);
    argv
}

/// `sudo -n mv -T -- SOURCE DEST`.
#[must_use]
pub fn move_argv(source: &Path, destination: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "mv", "-T", "--"]);
    push_path(&mut argv, source);
    push_path(&mut argv, destination);
    argv
}

/// `sudo -n rm -rf -- PATH`.
#[must_use]
pub fn remove_argv(path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "rm", "-rf", "--"]);
    push_path(&mut argv, path);
    argv
}

/// Alias for [`remove_argv`].
#[must_use]
pub fn delete(path: &Path) -> Vec<OsString> {
    remove_argv(path)
}

/// No-clobber file creation: `sudo -n touch -- PATH`.
///
/// The caller rules out an existing name first; `touch` itself preserves the
/// bytes of a racing file instead of truncating it.
#[must_use]
pub fn create_file_argv(path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "touch", "--"]);
    push_path(&mut argv, path);
    argv
}

/// `sudo -n chmod MODE -- PATH`.
#[must_use]
pub fn chmod_argv(mode: u32, path: &Path) -> Vec<OsString> {
    let text = format!("{mode:04o}");
    let mut argv = words(&["sudo", "-n", "chmod", &text, "--"]);
    push_path(&mut argv, path);
    argv
}

/// `sudo -n -E xdg-open PATH`: the default opener with the user's environment.
///
/// Linux `xdg-open` rejects `--`, so absolute paths are passed directly.
#[must_use]
pub fn open_default_argv(path: &Path) -> Vec<OsString> {
    #[cfg(target_os = "macos")]
    let mut argv = words(&["sudo", "-n", "-E", "open"]);
    #[cfg(target_os = "windows")]
    let mut argv = words(&["sudo", "-n", "-E", "xdg-open"]);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut argv = words(&["sudo", "-n", "-E", "xdg-open"]);
    push_path(&mut argv, path);
    argv
}

/// `sudo -n -E gio launch DESKTOP_FILE PATH`.
#[must_use]
pub fn open_with_argv(desktop_file: &Path, path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n", "-E", "gio", "launch"]);
    push_path(&mut argv, desktop_file);
    push_path(&mut argv, path);
    argv
}

/// `sudo -n EXE --internal-sudo-stat PATH`.
#[must_use]
pub fn stat_helper_argv(executable: &Path, path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n"]);
    push_path(&mut argv, executable);
    argv.push(OsString::from("--internal-sudo-stat"));
    argv.push(OsString::from("--"));
    push_path(&mut argv, path);
    argv
}

/// `sudo -n EXE --internal-sudo-list PATH`: argv shape for the listing helper.
#[must_use]
pub fn list_helper_argv(executable: &Path, path: &Path) -> Vec<OsString> {
    let mut argv = words(&["sudo", "-n"]);
    push_path(&mut argv, executable);
    argv.push(OsString::from("--internal-sudo-list"));
    argv.push(OsString::from("--"));
    push_path(&mut argv, path);
    argv
}

/// Alias for [`chmod_argv`].
#[must_use]
pub fn chmod(mode: u32, path: &Path) -> Vec<OsString> {
    chmod_argv(mode, path)
}

/// Alias for [`open_default_argv`].
#[must_use]
pub fn open_default(path: &Path) -> Vec<OsString> {
    open_default_argv(path)
}

/// Alias for [`open_with_argv`].
#[must_use]
pub fn open_with(desktop_file: &Path, path: &Path) -> Vec<OsString> {
    open_with_argv(desktop_file, path)
}

/// Alias for [`stat_helper_argv`].
#[must_use]
pub fn stat_helper(executable: &Path, path: &Path) -> Vec<OsString> {
    stat_helper_argv(executable, path)
}

/// Alias for [`list_helper_argv`].
#[must_use]
pub fn list_helper(executable: &Path, path: &Path) -> Vec<OsString> {
    list_helper_argv(executable, path)
}

/// The first non-empty stderr line, trimmed for a toast or failure message.
#[must_use]
pub fn first_stderr_line(stderr: &str) -> Option<String> {
    stderr.lines().map(str::trim).find(|line| !line.is_empty()).map(str::to_owned)
}

/// Classifies one sudo child's stderr into a typed operation failure.
#[must_use]
pub fn failure_from_stderr(operation: impl Into<String>, stderr: &str) -> OpFailure {
    let operation = operation.into();
    if let Some(privilege) = PrivilegeError::from_sudo_stderr(operation.clone(), stderr) {
        return OpFailure::Privilege(privilege);
    }
    OpFailure::Message(first_stderr_line(stderr).unwrap_or(operation))
}

#[cfg(test)]
mod tests {
    use super::{
        chmod_argv, copy_argv, create_file_argv, first_stderr_line, list_helper_argv, mkdir_argv, move_argv,
        move_noreplace_argv, open_default_argv, open_with_argv, probe_argv, remove_argv, stat_helper_argv,
        validate_argv,
    };
    use std::ffi::OsString;
    use std::path::Path;

    fn words(argv: Vec<OsString>) -> Vec<String> {
        argv.into_iter().map(|word| word.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn the_probe_and_validation_shapes_are_exact() {
        assert_eq!(words(probe_argv()), ["sudo", "-n", "true"]);
        assert_eq!(words(validate_argv()), ["sudo", "-S", "-v"]);
    }

    #[test]
    fn copy_and_move_shapes_keep_paths_after_the_separator() {
        assert_eq!(
            words(copy_argv(Path::new("-a"), Path::new("/dst"))),
            ["sudo", "-n", "cp", "-a", "--", "-a", "/dst"]
        );
        assert_eq!(words(move_argv(Path::new("/a"), Path::new("/b"))), ["sudo", "-n", "mv", "-T", "--", "/a", "/b"]);
        assert_eq!(
            words(move_noreplace_argv(Path::new("/a"), Path::new("/b"))),
            ["sudo", "-n", "mv", "-nT", "--", "/a", "/b"]
        );
    }

    #[test]
    fn the_delete_create_and_mode_shapes_are_exact() {
        assert_eq!(words(remove_argv(Path::new("/p"))), ["sudo", "-n", "rm", "-rf", "--", "/p"]);
        assert_eq!(words(mkdir_argv(Path::new("/p"))), ["sudo", "-n", "mkdir", "--", "/p"]);
        assert_eq!(words(create_file_argv(Path::new("/p"))), ["sudo", "-n", "touch", "--", "/p"]);
        assert_eq!(words(chmod_argv(0o640, Path::new("/p"))), ["sudo", "-n", "chmod", "0640", "--", "/p"]);
    }

    #[test]
    fn the_open_shapes_follow_the_old_environment_rule() {
        assert_eq!(words(open_default_argv(Path::new("/a b"))), ["sudo", "-n", "-E", "xdg-open", "/a b"]);
        assert_eq!(
            words(open_with_argv(Path::new("/apps/a.desktop"), Path::new("/a"))),
            ["sudo", "-n", "-E", "gio", "launch", "/apps/a.desktop", "/a"]
        );
    }

    #[test]
    fn the_helper_shapes_name_the_hidden_flags() {
        assert_eq!(
            words(stat_helper_argv(Path::new("/bin/tfm"), Path::new("/p"))),
            ["sudo", "-n", "/bin/tfm", "--internal-sudo-stat", "--", "/p"]
        );
        assert_eq!(
            words(list_helper_argv(Path::new("/bin/tfm"), Path::new("/p"))),
            ["sudo", "-n", "/bin/tfm", "--internal-sudo-list", "--", "/p"]
        );
    }

    #[test]
    fn the_first_stderr_line_skips_blank_lines() {
        assert_eq!(first_stderr_line("\n  first \nsecond\n"), Some("first".to_owned()));
        assert_eq!(first_stderr_line("  \n"), None);
    }
}
