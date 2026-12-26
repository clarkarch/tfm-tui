//! The desktop open hand-off and the shared child reaper.
//!
//! tfm opens directories and files it can render in process. Only a path that
//! leaves tfm reaches the desktop, through this one module. The `TFM_NO_OPEN`
//! gate keeps integration tests from launching real handlers.
//!
//! ## States
//!
//! [`OpenOutcome`] is `Spawned(child)` or `Suppressed`.
//!
//! ## Invariants
//!
//! - Every spawned handler is reaped on the shared pool, or waited out in
//!   place when the pool cannot start.
//! - A suppressed open still settles successfully, so no toast appears.

use super::super::ShellRuntime;
use crate::notify::text::path_name;
use crate::work::{Priority, WorkPool};
use opentui::prelude::App;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Set to suppress the desktop opener. Integration tests set it so pressing
/// Enter on a file does not open a real browser tab per test process.
pub(crate) const NO_OPEN_ENV: &str = "TFM_NO_OPEN";

/// Whether an open settled by spawning the desktop handler or was gated off.
#[derive(Debug)]
pub(in crate::shell::runtime) enum OpenOutcome {
    /// The handler process is running and needs reaping.
    Spawned(std::process::Child),
    /// `TFM_NO_OPEN` is set; nothing was started.
    Suppressed,
}

/// Start one program detached, unless the test gate is on.
pub(in crate::shell::runtime) fn launch_detached(
    program: &str,
    args: &[std::ffi::OsString],
) -> std::io::Result<OpenOutcome> {
    if std::env::var_os(NO_OPEN_ENV).is_some_and(|value| value != "0") {
        return Ok(OpenOutcome::Suppressed);
    }
    let child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(OpenOutcome::Spawned(child))
}

/// The platform's default file opener and the arguments for one path.
///
/// Linux desktops share `xdg-open`; macOS uses `open`; Windows goes through
/// `cmd /C start` with an empty title so a quoted path is not read as one.
#[cfg(target_os = "macos")]
fn opener_argument(argument: &std::ffi::OsStr) -> (&'static str, Vec<std::ffi::OsString>) {
    ("open", vec![argument.to_owned()])
}

#[cfg(target_os = "windows")]
fn opener_argument(argument: &std::ffi::OsStr) -> (&'static str, Vec<std::ffi::OsString>) {
    (
        "cmd",
        vec![
            std::ffi::OsString::from("/C"),
            std::ffi::OsString::from("start"),
            std::ffi::OsString::from(""),
            argument.to_owned(),
        ],
    )
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn opener_argument(argument: &std::ffi::OsStr) -> (&'static str, Vec<std::ffi::OsString>) {
    ("xdg-open", vec![argument.to_owned()])
}

fn opener(path: &Path) -> (&'static str, Vec<std::ffi::OsString>) {
    opener_argument(path.as_os_str())
}

/// Reaper workers: enough that one long-lived child cannot stall the next
/// reap, mirroring the detached command reaper in `ops::command`.
const REAP_WORKERS: usize = 4;

impl ShellRuntime {
    /// Opens one path with the desktop default application.
    ///
    /// This is the one system hand-off for Open, so a tfm-owned viewer can
    /// claim a file before it runs. The `Open With Default App` menu row calls it
    /// directly, which keeps the system handler reachable for a file tfm opens
    /// itself.
    pub(in crate::shell::runtime) fn open_in_default_app(&mut self, app: &App, path: &Path) {
        let unreadable = match crate::sys::stat::readable(path) {
            Ok(readable) => !readable,
            Err(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM) => true,
            Err(_) => false,
        };
        if unreadable {
            self.request_privileged_open(app, path);
            return;
        }
        let (program, args) = opener(path);
        match launch_detached(program, &args) {
            Ok(OpenOutcome::Spawned(child)) => {
                // The desktop handler is the visible outcome. One shared reaper
                // worker waits children out so none becomes a zombie.
                self.reap_child(child);
                self.push_success(app, &format!("Launching {}.", path_name(path)));
            }
            // A gated open still settles successfully, so no toast appears.
            Ok(OpenOutcome::Suppressed) => {}
            Err(error) => {
                self.push_error(app, &format!("Couldn't open {}: {error}.", path_name(path)));
            }
        }
    }

    /// Open one URL with the desktop default handler, with no success toast.
    pub(in crate::shell::runtime) fn open_url(&mut self, app: &App, url: &str) {
        let (program, args) = opener_argument(std::ffi::OsStr::new(url));
        match launch_detached(program, &args) {
            Ok(OpenOutcome::Spawned(child)) => self.reap_child(child),
            Ok(OpenOutcome::Suppressed) => {}
            Err(error) => self.push_error(app, &format!("Couldn't open {url}: {error}.")),
        }
    }

    /// The one shared worker that reaps detached children.
    pub(in crate::shell::runtime) fn child_reaper(&mut self) -> Option<&WorkPool<std::process::Child>> {
        if self.reaper.is_none() {
            let processor: Arc<dyn Fn(std::process::Child) + Send + Sync> =
                Arc::new(|mut child: std::process::Child| {
                    let _ = child.wait();
                });
            self.reaper = WorkPool::try_new(REAP_WORKERS, processor).ok();
        }
        self.reaper.as_ref()
    }

    /// Reap one launched child, on the pool or in place.
    pub(in crate::shell::runtime) fn reap_child(&mut self, child: std::process::Child) {
        if let Some(reaper) = self.child_reaper() {
            reaper.enqueue(child, Priority::Backlog, Duration::ZERO);
        } else {
            // No worker can start, so waiting here is the only way left to reap
            // the child instead of leaking a zombie. This path needs a failed
            // thread spawn to be reached.
            let mut child = child;
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NO_OPEN_ENV, OpenOutcome, launch_detached};
    use std::sync::Mutex;

    static ENV: Mutex<()> = Mutex::new(());

    #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
    fn with_gate<T>(value: Option<&str>, run: impl FnOnce() -> T) -> T {
        let _guard = ENV.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match value {
            Some(value) => unsafe { std::env::set_var(NO_OPEN_ENV, value) },
            None => unsafe { std::env::remove_var(NO_OPEN_ENV) },
        }
        run()
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn the_default_opener_is_the_platform_one() {
        let (program, args) = super::opener(std::path::Path::new("/tmp/x"));
        assert_eq!(program, "xdg-open");
        assert_eq!(args, vec![std::ffi::OsString::from("/tmp/x")]);
        let (program, args) = super::opener_argument(std::ffi::OsStr::new("https://github.com/clarkarch/tfm-tui"));
        assert_eq!(program, "xdg-open");
        assert_eq!(args, vec![std::ffi::OsString::from("https://github.com/clarkarch/tfm-tui")]);
    }

    #[test]
    fn the_gate_suppresses_the_handler_and_still_succeeds() {
        let outcome = with_gate(Some("1"), || launch_detached("definitely-not-an-opener", &[]))
            .expect("the gated open succeeds without a process");
        assert!(matches!(outcome, OpenOutcome::Suppressed));
    }

    #[test]
    fn the_ungated_path_still_spawns_and_reaps() {
        let outcome = with_gate(None, || launch_detached("true", &[])).expect("the probe process starts");
        let OpenOutcome::Spawned(mut child) = outcome else {
            panic!("the ungated open must spawn");
        };
        assert!(child.wait().is_ok());
    }
}
