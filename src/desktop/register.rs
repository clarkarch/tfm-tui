//! Atomic desktop artifact writes, guarded removal, and cache refresh.
//!
//! ## States
//!
//! One install settles as an [`InstallReport`] listing the installed entry and
//! the files whose bytes changed. One removal settles as a [`RemovalReport`]
//! with every removed path and every failure.
//!
//! ## Events
//!
//! [`install`] writes the managed entry and both icons. [`remove_artifacts`]
//! deletes the entry, icons, and activator only when each is owned.
//! [`install_service`] writes the activator alone; [`remove_artifacts`] and
//! [`remove_if_owned`] remove it alongside the other owned files.
//!
//! ## Invariants
//!
//! - Every write is atomic and mode `0644`; equal bytes are skipped.
//! - Cache refresh runs only after a changed write or removal, and only as a
//!   best effort through the injected command runner.
//! - A desktop entry is owned only when it carries `X-Tfm-Managed=true`; an
//!   icon is owned only when its bytes match the embedded icon; the activator
//!   ownership rule lives in [`super::default_manager`].
//! - A foreign file is left alone rather than treated as a failure.

use super::default_manager;
use super::entry::{DesktopPaths, ICON_BYTES, build_desktop_entry, build_service_entry, has_marker};
use crate::fs::name;
use crate::sys;
use crate::update::run::{CommandRequest, UpdateRunner};
use rustix::fs::Mode;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Mode for generated desktop files.
const FILE_MODE: Mode = Mode::from_raw_mode(0o644);
/// Cap for reading a generated text artifact.
const ARTIFACT_READ_MAX: usize = 1024 * 1024;
/// Deadline for one optional cache tool.
const CACHE_TIMEOUT: Duration = Duration::from_secs(15);

/// What one desktop registration changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    /// The installed desktop entry path.
    pub entry: PathBuf,
    /// Files whose bytes were written.
    pub changed: Vec<PathBuf>,
}

/// What one removal changed or could not remove.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemovalReport {
    /// Paths actually removed.
    pub removed: Vec<PathBuf>,
    /// Human-readable failures for owned artifacts.
    pub failures: Vec<String>,
}

/// The fate of one guarded file removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveOutcome {
    /// The owned file was removed.
    Removed,
    /// No file existed.
    Missing,
    /// The file existed but was not ours.
    Foreign,
    /// An owned file could not be read or removed.
    Failed(String),
}

/// Write `bytes` to `path` atomically at mode `0644`.
///
/// # Errors
///
/// Return the failing syscall's text when a directory or file call fails.
pub(crate) fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic_mode(path, bytes, FILE_MODE)
}

/// Write `bytes` to `path` atomically with an explicit mode.
///
/// # Errors
///
/// Return the failing syscall's text when a directory or file call fails.
pub(crate) fn write_atomic_mode(path: &Path, bytes: &[u8], mode: Mode) -> Result<(), String> {
    let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) else {
        return Err("the target has no parent directory".to_owned());
    };
    let Some(file_name) = path.file_name() else {
        return Err("the target has no file name".to_owned());
    };
    sys::dir::create_dir_all_at_following(&rustix::fs::CWD, parent).map_err(|error| error.to_string())?;
    let dirfd = sys::dir::open_dir(parent).map_err(|error| error.to_string())?;
    let temp = name::temp_name(file_name, sys::proc::pid());
    sys::file::write_atomic_vectored_with(&dirfd, Path::new(&temp), Path::new(file_name), &[bytes], mode)
        .map_err(|error| error.to_string())
}

/// Write `bytes` only when the file's current bytes differ.
///
/// Returns whether a write happened.
///
/// # Errors
///
/// Return a read or atomic-write failure.
pub fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    if let Ok(existing) = read_bytes(path) {
        if existing == bytes {
            return Ok(false);
        }
    } else if sys::stat::lstat(path).is_ok() {
        // Present but unreadable: writing over it is still the intent.
    }
    write_atomic_file(path, bytes)?;
    Ok(true)
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let fd = sys::file::open_read(path).map_err(|error| error.to_string())?;
    let read = sys::file::read_capped(&fd, ARTIFACT_READ_MAX).map_err(|error| error.to_string())?;
    if read.truncated {
        return Err("the file is too large".to_owned());
    }
    Ok(read.bytes)
}

/// Remove one file only when `owned` accepts its bytes.
#[must_use]
pub fn remove_if_owned(path: &Path, owned: &dyn Fn(&[u8]) -> bool) -> RemoveOutcome {
    let Ok(bytes) = read_bytes(path) else {
        return match sys::stat::lstat(path) {
            Ok(_) => RemoveOutcome::Failed(format!("couldn't read {}", path.display())),
            Err(error) if error == rustix::io::Errno::NOENT => RemoveOutcome::Missing,
            Err(error) => RemoveOutcome::Failed(error.to_string()),
        };
    };
    if !owned(&bytes) {
        return RemoveOutcome::Foreign;
    }
    let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) else {
        return RemoveOutcome::Failed("the target has no parent directory".to_owned());
    };
    let Some(file_name) = path.file_name() else {
        return RemoveOutcome::Failed("the target has no file name".to_owned());
    };
    let dirfd = match sys::dir::open_dir(parent) {
        Ok(dirfd) => dirfd,
        Err(error) => return RemoveOutcome::Failed(error.to_string()),
    };
    match sys::dir::remove_file_at(&dirfd, Path::new(file_name)) {
        Ok(()) => RemoveOutcome::Removed,
        Err(rustix::io::Errno::NOENT) => RemoveOutcome::Missing,
        Err(error) => RemoveOutcome::Failed(error.to_string()),
    }
}

fn record_outcome(report: &mut RemovalReport, path: &Path, outcome: RemoveOutcome) {
    match outcome {
        RemoveOutcome::Removed => report.removed.push(path.to_path_buf()),
        RemoveOutcome::Failed(reason) => report.failures.push(format!("couldn't remove {}: {reason}", path.display())),
        RemoveOutcome::Missing | RemoveOutcome::Foreign => {}
    }
}

/// Install the desktop entry and both icons.
///
/// # Errors
///
/// Return an error when the executable path is relative or an owned artifact
/// could not be written.
pub fn install(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> Result<InstallReport, String> {
    if !executable.is_absolute() {
        return Err("the executable path must be absolute".to_owned());
    }
    let entry = build_desktop_entry(executable);
    let mut changed = Vec::new();
    if write_if_changed(&paths.desktop_entry(), entry.as_bytes())? {
        changed.push(paths.desktop_entry());
    }
    if write_if_changed(&paths.hicolor_icon(), ICON_BYTES)? {
        changed.push(paths.hicolor_icon());
    }
    if write_if_changed(&paths.bare_icon(), ICON_BYTES)? {
        changed.push(paths.bare_icon());
    }
    if !changed.is_empty() {
        refresh_caches(paths, runner);
    }
    Ok(InstallReport { entry: paths.desktop_entry(), changed })
}

/// Remove every owned artifact: entry, icons, and activator.
///
/// Foreign files stay in place.
#[must_use]
pub fn remove_artifacts(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> RemovalReport {
    let mut report = RemovalReport::default();
    let entry = remove_if_owned(&paths.desktop_entry(), &|bytes| {
        std::str::from_utf8(bytes).is_ok_and(|text| has_marker(text, "[Desktop Entry]"))
    });
    record_outcome(&mut report, &paths.desktop_entry(), entry);
    let hicolor = remove_if_owned(&paths.hicolor_icon(), &|bytes| bytes == ICON_BYTES);
    record_outcome(&mut report, &paths.hicolor_icon(), hicolor);
    let bare = remove_if_owned(&paths.bare_icon(), &|bytes| bytes == ICON_BYTES);
    record_outcome(&mut report, &paths.bare_icon(), bare);
    let service = default_manager::remove_owned_service(paths, executable);
    match service {
        Ok(Some(path)) => report.removed.push(path),
        Ok(None) => {}
        Err(reason) => report.failures.push(reason),
    }
    if !report.removed.is_empty() {
        refresh_caches(paths, runner);
    }
    report
}

/// Write the managed `FileManager1` activator.
///
/// Returns the service path and whether the bytes changed.
///
/// # Errors
///
/// Return a write failure or a relative executable path.
pub fn install_service(
    paths: &DesktopPaths,
    executable: &Path,
    runner: &UpdateRunner,
) -> Result<(PathBuf, bool), String> {
    if !executable.is_absolute() {
        return Err("the executable path must be absolute".to_owned());
    }
    let path = paths.service_file();
    let body = build_service_entry(executable);
    let changed = write_if_changed(&path, body.as_bytes())?;
    if changed {
        refresh_caches(paths, runner);
    }
    Ok((path, changed))
}

/// Best-effort desktop database and icon cache refresh.
pub fn refresh_caches(paths: &DesktopPaths, runner: &UpdateRunner) {
    let _ = runner.run_command(
        &CommandRequest::new("update-desktop-database", vec![paths.applications_dir().into_os_string()])
            .with_timeout(CACHE_TIMEOUT),
    );
    let _ = runner.run_command(
        &CommandRequest::new(
            "gtk-update-icon-cache",
            vec![
                std::ffi::OsString::from("-f"),
                std::ffi::OsString::from("-t"),
                paths.icon_theme_dir().into_os_string(),
            ],
        )
        .with_timeout(CACHE_TIMEOUT),
    );
}

#[cfg(test)]
mod tests {
    use super::{
        RemoveOutcome, install, install_service, refresh_caches, remove_artifacts, remove_if_owned, write_if_changed,
    };
    use crate::desktop::entry::{
        DesktopEnvironment, DesktopPaths, ICON_BYTES, build_desktop_entry, build_service_entry,
    };
    use crate::update::run::{CommandOutput, CommandRequest, UpdateRunner};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Tree {
        root: PathBuf,
    }

    impl Tree {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "tfm-register-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("the test root");
            Self { root }
        }

        fn paths(&self) -> DesktopPaths {
            DesktopEnvironment {
                xdg_data_home: Some(self.root.join("data")),
                xdg_state_home: Some(self.root.join("state")),
                xdg_config_home: Some(self.root.join("config")),
                xdg_data_dirs: None,
                xdg_config_dirs: None,
                current_desktop: None,
                home: Some(self.root.join("home")),
            }
            .resolve()
            .expect("the test environment resolves")
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn recording_runner(calls: Arc<Mutex<Vec<Vec<String>>>>) -> UpdateRunner {
        UpdateRunner::with(move |request: &CommandRequest| {
            let mut words = vec![request.program().to_owned()];
            words.extend(request.args().iter().map(|arg| arg.to_string_lossy().into_owned()));
            calls.lock().expect("record").push(words);
            Ok(CommandOutput::success(Vec::new()))
        })
    }

    #[test]
    fn install_writes_mode_0644_is_idempotent_and_refreshes_once() {
        let tree = Tree::new("install");
        let paths = tree.paths();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let runner = recording_runner(Arc::clone(&calls));
        let exe = Path::new("/opt/tfm bin/tfm");

        let first = install(&paths, exe, &runner).expect("the first install");
        assert_eq!(first.entry, paths.desktop_entry());
        assert_eq!(first.changed.len(), 3);
        let entry = std::fs::read_to_string(paths.desktop_entry()).expect("the entry exists");
        assert_eq!(entry, build_desktop_entry(exe));
        let mode = std::fs::metadata(paths.desktop_entry()).expect("stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        assert_eq!(std::fs::read(paths.hicolor_icon()).expect("icon"), ICON_BYTES);
        assert_eq!(std::fs::read(paths.bare_icon()).expect("bare icon"), ICON_BYTES);
        let calls_after_first = calls.lock().expect("record").clone();
        assert_eq!(calls_after_first.len(), 2, "one desktop database and one icon cache refresh");

        let second = install(&paths, exe, &runner).expect("the second install");
        assert!(second.changed.is_empty(), "equal bytes skip every write");
        assert_eq!(calls.lock().expect("record").len(), 2, "equal bytes skip the refresh");
    }

    #[test]
    fn install_rejects_a_relative_executable() {
        let tree = Tree::new("relative");
        let paths = tree.paths();
        let runner = UpdateRunner::with(|_| Ok(CommandOutput::success(Vec::new())));
        assert!(install(&paths, Path::new("tfm"), &runner).is_err());
        assert!(install_service(&paths, Path::new("tfm"), &runner).is_err());
    }

    #[test]
    fn removal_deletes_only_owned_entry_icons_and_service() {
        let tree = Tree::new("owned");
        let paths = tree.paths();
        let runner = UpdateRunner::with(|_| Ok(CommandOutput::success(Vec::new())));
        let exe = Path::new("/opt/tfm");
        install(&paths, exe, &runner).expect("install");
        install_service(&paths, exe, &runner).expect("service");

        let removed = remove_artifacts(&paths, exe, &runner);
        assert!(removed.failures.is_empty(), "{:?}", removed.failures);
        assert_eq!(removed.removed.len(), 4);
        assert!(!paths.desktop_entry().exists());
        assert!(!paths.hicolor_icon().exists());
        assert!(!paths.bare_icon().exists());
        assert!(!paths.service_file().exists());
    }

    #[test]
    fn foreign_files_stay_while_owned_ones_go() {
        let tree = Tree::new("foreign");
        let paths = tree.paths();
        let runner = UpdateRunner::with(|_| Ok(CommandOutput::success(Vec::new())));
        let exe = Path::new("/opt/tfm");
        std::fs::create_dir_all(paths.applications_dir()).expect("apps dir");
        std::fs::write(paths.desktop_entry(), "[Desktop Entry]\nName=Hand\n").expect("hand entry");
        std::fs::create_dir_all(paths.hicolor_icon().parent().expect("parent")).expect("icon dir");
        std::fs::write(paths.hicolor_icon(), b"<svg>foreign</svg>").expect("foreign icon");

        let removed = remove_artifacts(&paths, exe, &runner);
        assert_eq!(removed.failures.len(), 0);
        assert_eq!(removed.removed.len(), 0);
        assert!(paths.desktop_entry().exists(), "no marker means foreign");
        assert!(paths.hicolor_icon().exists(), "different bytes mean foreign");
    }

    #[test]
    fn remove_if_owned_reports_missing_foreign_and_removed() {
        let tree = Tree::new("outcomes");
        let path = tree.root.join("file");
        assert_eq!(remove_if_owned(&path, &|_| true), RemoveOutcome::Missing);
        std::fs::write(&path, b"foreign").expect("file");
        assert_eq!(remove_if_owned(&path, &|bytes| bytes == b"owned"), RemoveOutcome::Foreign);
        assert_eq!(remove_if_owned(&path, &|bytes| bytes == b"foreign"), RemoveOutcome::Removed);
    }

    #[test]
    fn write_if_changed_round_trips_and_skips_equal_bytes() {
        let tree = Tree::new("write");
        let path = tree.root.join("nested").join("file");
        assert!(write_if_changed(&path, b"one").expect("first write"));
        assert!(!write_if_changed(&path, b"one").expect("equal write"));
        assert!(write_if_changed(&path, b"two").expect("changed write"));
        assert_eq!(std::fs::read(&path).expect("file"), b"two");
    }

    #[test]
    fn service_install_writes_the_managed_body_and_is_idempotent() {
        let tree = Tree::new("service");
        let paths = tree.paths();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let runner = recording_runner(calls);
        let exe = Path::new("/opt/tfm bin/tfm");
        let (path, changed) = install_service(&paths, exe, &runner).expect("service");
        assert!(changed);
        assert_eq!(path, paths.service_file());
        assert_eq!(std::fs::read_to_string(&path).expect("body"), build_service_entry(exe));
        let (_, changed) = install_service(&paths, exe, &runner).expect("again");
        assert!(!changed);
    }

    #[test]
    fn refresh_is_best_effort_with_missing_tools() {
        let tree = Tree::new("refresh");
        let paths = tree.paths();
        let runner = UpdateRunner::with(|_| Err("missing tool".to_owned()));
        refresh_caches(&paths, &runner);
    }
}
