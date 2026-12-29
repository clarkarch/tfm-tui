//! The log file: path resolution, a hardened open, rotation, and appends.
//!
//! Path precedence is `TFM_LOG_FILE` (when set and non-empty), then
//! `$XDG_STATE_HOME/tfm/tfm.log`, then `$HOME/.local/state/tfm/tfm.log`. An
//! explicit override is trusted as given. A relative `XDG_STATE_HOME` is
//! ignored with a reported warning, matching the config path resolver.
//!
//! The shared default locations are opened with `O_NOFOLLOW` and an owner
//! check, so a planted final symlink or another user's file is refused, while
//! a symlinked parent directory creation follows the user's own layout. Every
//! open uses `O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC` at mode `0600`.
//!
//! Rotation happens once, at open: a file over [`ROTATION_LIMIT`] is renamed to
//! `tfm.log.1` (replacing the old one) and a fresh file is created. Two files at
//! most, and no extra syscall per line.

use crate::sys::dir;
use rustix::fd::OwnedFd;
use rustix::fs::{Mode, OFlags, fstat, open, rename};
use rustix::io::Errno;
use std::env;
use std::fmt;
use std::path::{Path, PathBuf};

/// The file name inside the state directory.
pub const FILE_NAME: &str = "tfm.log";

/// The size at which the file rotates, 5 MiB.
pub const ROTATION_LIMIT: u64 = 5 * 1024 * 1024;

/// The environment values that select the log path.
///
/// Production reads these from the process. Tests build the snapshot directly
/// so they never depend on the machine's real paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// The explicit path from `TFM_LOG_FILE`.
    pub tfm_log_file: Option<PathBuf>,
    /// The XDG state base directory.
    pub xdg_state_home: Option<PathBuf>,
    /// The user's home directory.
    pub home: Option<PathBuf>,
}

impl Environment {
    /// Read the current process environment.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            tfm_log_file: env::var_os("TFM_LOG_FILE").map(PathBuf::from),
            xdg_state_home: env::var_os("XDG_STATE_HOME").map(PathBuf::from),
            home: env::var_os("HOME").map(PathBuf::from),
        }
    }
}

/// Where a resolved log path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `TFM_LOG_FILE` named it; the user owns that choice.
    Explicit,
    /// The XDG or home state directory named it; it is shared with others.
    Default,
}

impl Origin {
    /// Whether an open must refuse symlinks and foreign owners.
    #[must_use]
    pub const fn is_shared(self) -> bool {
        matches!(self, Self::Default)
    }
}

/// One selected log file and its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogPath {
    /// The selected file.
    pub path: PathBuf,
    /// What selected it.
    pub origin: Origin,
}

/// The resolved path, plus a relative XDG base that was ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution {
    /// The selected file, or none when no base exists.
    pub path: Option<LogPath>,
    /// `XDG_STATE_HOME` when it was relative and therefore ignored.
    pub ignored_relative_xdg: Option<PathBuf>,
}

/// Resolve the log path from one environment snapshot.
#[must_use]
pub fn resolve(environment: &Environment) -> Resolution {
    if let Some(explicit) = environment.tfm_log_file.as_deref().filter(|path| !path.as_os_str().is_empty()) {
        return Resolution {
            path: Some(LogPath { path: explicit.to_owned(), origin: Origin::Explicit }),
            ignored_relative_xdg: None,
        };
    }

    let mut ignored_relative_xdg = None;
    if let Some(base) = environment.xdg_state_home.as_deref().filter(|path| !path.as_os_str().is_empty()) {
        if base.is_absolute() {
            return Resolution {
                path: Some(LogPath { path: base.join("tfm").join(FILE_NAME), origin: Origin::Default }),
                ignored_relative_xdg,
            };
        }
        ignored_relative_xdg = Some(base.to_owned());
    }

    if let Some(home) = environment.home.as_deref().filter(|path| !path.as_os_str().is_empty()) {
        return Resolution {
            path: Some(LogPath {
                path: home.join(".local").join("state").join("tfm").join(FILE_NAME),
                origin: Origin::Default,
            }),
            ignored_relative_xdg,
        };
    }

    Resolution { path: None, ignored_relative_xdg }
}

/// Why the file stays closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// No path resolved.
    NoPath,
    /// A file or directory call failed.
    Io(Errno),
    /// The shared file belongs to another user.
    NotOwned,
}

impl fmt::Display for OpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPath => formatter.write_str("no log path"),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::NotOwned => formatter.write_str("the log file belongs to another user"),
        }
    }
}

/// One open append descriptor.
#[derive(Debug)]
pub struct LogFile {
    fd: OwnedFd,
    path: PathBuf,
}

impl LogFile {
    /// Open `path` for appending, creating its parents and rotating once when
    /// it is over the limit.
    ///
    /// `shared` refuses a symlink and a file another user owns.
    ///
    /// # Errors
    ///
    /// Return [`OpenError`] when a directory or file call fails or the shared
    /// owner check refuses.
    pub fn open(path: &Path, shared: bool) -> Result<Self, OpenError> {
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            dir::create_dir_all_at_following(&rustix::fs::CWD, parent).map_err(OpenError::Io)?;
        }
        let mut fd = open_fd(path, shared)?;
        if file_size(&fd)? > ROTATION_LIMIT {
            drop(fd);
            rotate(path)?;
            fd = open_fd(path, shared)?;
        }
        Ok(Self { fd, path: path.to_owned() })
    }

    /// The open file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one entry and its newline, retrying short writes.
    ///
    /// # Errors
    ///
    /// Return [`OpenError::Io`] on a write failure or a write that stops
    /// making progress.
    pub fn append_line(&mut self, text: &str) -> Result<(), OpenError> {
        let mut record = Vec::with_capacity(text.len() + 1);
        record.extend_from_slice(text.as_bytes());
        record.push(b'\n');
        let mut written = 0;
        while written < record.len() {
            let rest = record.get(written..).unwrap_or_default();
            match rustix::io::write(&self.fd, rest) {
                Ok(0) => return Err(OpenError::Io(Errno::IO)),
                Ok(count) => written = written.saturating_add(count),
                Err(Errno::INTR) => {}
                Err(error) => return Err(OpenError::Io(error)),
            }
        }
        Ok(())
    }
}

/// Open one descriptor with the logging flags and the shared checks.
fn open_fd(path: &Path, shared: bool) -> Result<OwnedFd, OpenError> {
    let mut flags = OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::CLOEXEC;
    if shared {
        flags |= OFlags::NOFOLLOW;
    }
    let fd = open(path, flags, Mode::from_raw_mode(0o600)).map_err(OpenError::Io)?;
    if shared && !owned_by_me(&fd) {
        return Err(OpenError::NotOwned);
    }
    Ok(fd)
}

/// The current size of the open file.
fn file_size(fd: &OwnedFd) -> Result<u64, OpenError> {
    fstat(fd).map(|stat| u64::try_from(stat.st_size).unwrap_or(0)).map_err(OpenError::Io)
}

/// Whether the open file belongs to this user.
fn owned_by_me(fd: &OwnedFd) -> bool {
    fstat(fd).is_ok_and(|stat| stat.st_uid == rustix::process::geteuid().as_raw())
}

/// Move the oversized file aside so the next open starts fresh.
fn rotate(path: &Path) -> Result<(), OpenError> {
    match rename(path, backup_path(path)) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(OpenError::Io(error)),
    }
}

/// The one kept backup: the full path with `.1` appended.
fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::{Environment, LogFile, OpenError, Origin, ROTATION_LIMIT, backup_path, resolve};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn environment() -> Environment {
        Environment {
            tfm_log_file: Some(PathBuf::from("/explicit.log")),
            xdg_state_home: Some(PathBuf::from("/xdg/state")),
            home: Some(PathBuf::from("/home/example")),
        }
    }

    /// A unique directory per test so parallel tests never share one.
    fn temp_root(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-log-file-{name}-{}-{token}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the test root");
        root
    }

    #[test]
    fn the_explicit_path_wins_over_every_base() {
        let path = resolve(&environment()).path.expect("a path");
        assert_eq!(path.path, PathBuf::from("/explicit.log"));
        assert_eq!(path.origin, Origin::Explicit);
    }

    #[test]
    fn an_empty_explicit_path_is_ignored() {
        let mut environment = environment();
        environment.tfm_log_file = Some(PathBuf::new());
        let resolution = resolve(&environment);
        assert_eq!(resolution.path.expect("a path").path, PathBuf::from("/xdg/state/tfm/tfm.log"));
    }

    #[test]
    fn the_xdg_state_directory_wins_over_home() {
        let mut environment = environment();
        environment.tfm_log_file = None;
        let resolution = resolve(&environment);
        let path = resolution.path.expect("a path");
        assert_eq!(path.path, PathBuf::from("/xdg/state/tfm/tfm.log"));
        assert_eq!(path.origin, Origin::Default);
    }

    #[test]
    fn home_is_the_fallback() {
        let mut environment = environment();
        environment.tfm_log_file = None;
        environment.xdg_state_home = None;
        let resolution = resolve(&environment);
        assert_eq!(resolution.path.expect("a path").path, PathBuf::from("/home/example/.local/state/tfm/tfm.log"));
    }

    #[test]
    fn a_relative_xdg_base_is_ignored_with_a_warning() {
        let mut environment = environment();
        environment.tfm_log_file = None;
        environment.xdg_state_home = Some(PathBuf::from("relative/state"));
        let resolution = resolve(&environment);
        assert_eq!(resolution.path.expect("a path").path, PathBuf::from("/home/example/.local/state/tfm/tfm.log"));
        assert_eq!(resolution.ignored_relative_xdg, Some(PathBuf::from("relative/state")));
    }

    #[test]
    fn no_base_means_no_path() {
        let resolution = resolve(&Environment::default());
        assert_eq!(resolution.path, None);
        assert_eq!(resolution.ignored_relative_xdg, None);
    }

    #[test]
    fn a_shared_target_is_never_followed_through_a_symlink() {
        let root = temp_root("symlink");
        let target = root.join("target.log");
        let link = root.join("link.log");
        std::fs::write(&target, "").expect("the target");
        std::os::unix::fs::symlink(&target, &link).expect("the link");

        assert!(matches!(LogFile::open(&link, true), Err(OpenError::Io(_))), "a shared open refuses the link");
        assert_eq!(std::fs::read_to_string(&target).expect("the target"), "");

        let mut explicit = LogFile::open(&link, false).expect("an explicit path follows the link");
        explicit.append_line("allowed").expect("the write");
        assert!(
            std::fs::read_to_string(&target).expect("the target").contains("allowed"),
            "an explicit path is the user's own choice"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_symlinked_parent_directory_is_followed() {
        let root = temp_root("symlink-parent");
        let real = root.join("real-state");
        std::fs::create_dir(&real).expect("the real parent");
        std::os::unix::fs::symlink(&real, root.join("state")).expect("the parent link");
        let path = root.join("state").join("tfm").join("tfm.log");

        let mut file = LogFile::open(&path, true).expect("the shared file follows the parent link");
        file.append_line("through the link").expect("the write");

        let written = std::fs::read_to_string(real.join("tfm").join("tfm.log")).expect("the real file");
        assert_eq!(written, "through the link\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_owned_shared_file_is_accepted() {
        let root = temp_root("owned");
        let path = root.join("tfm.log");
        let file = LogFile::open(&path, true).expect("a fresh file is ours");
        assert_eq!(file.path(), path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_oversized_file_rotates_once_and_starts_fresh() {
        let root = temp_root("rotate");
        let path = root.join("tfm.log");
        let oversized = usize::try_from(ROTATION_LIMIT).expect("the limit fits") + 1;
        std::fs::write(&path, vec![b'x'; oversized]).expect("the oversized file");

        let mut file = LogFile::open(&path, false).expect("the rotation open");
        assert_eq!(
            std::fs::metadata(backup_path(&path)).expect("the backup").len(),
            u64::try_from(oversized).expect("size")
        );
        file.append_line("after rotation").expect("the write");
        assert_eq!(std::fs::read_to_string(&path).expect("the fresh file"), "after rotation\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_small_file_is_appended_not_rotated() {
        let root = temp_root("append");
        let path = root.join("tfm.log");
        std::fs::write(&path, "before\n").expect("the first line");
        let mut file = LogFile::open(&path, false).expect("the append open");
        file.append_line("after").expect("the write");
        assert_eq!(std::fs::read_to_string(&path).expect("the file"), "before\nafter\n");
        assert!(!backup_path(&path).exists(), "no rotation under the limit");
        let _ = std::fs::remove_dir_all(root);
    }
}
