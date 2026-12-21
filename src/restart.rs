//! The restart command: one validated executable and its arguments.
//!
//! ## Invariant
//!
//! Only an executable, absolute path yields a [`Plan`], and [`exec`] never
//! returns on success: it replaces the process image.

use crate::sys::proc::is_executable;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// One validated restart command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    exe: PathBuf,
    args: Vec<OsString>,
}

/// Why a restart cannot be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartError {
    /// The executable path is missing, relative, or not executable.
    NotExecutable {
        /// The refused path.
        path: PathBuf,
    },
}

impl std::fmt::Display for RestartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotExecutable { path } => {
                write!(formatter, "Can't restart: '{}' isn't executable.", crate::fs::path_display::encode_path(path))
            }
        }
    }
}

impl std::error::Error for RestartError {}

impl Plan {
    /// Validate `exe` and keep it with every argument.
    ///
    /// # Errors
    ///
    /// [`RestartError::NotExecutable`] when `exe` is not an executable regular
    /// file reached by an absolute path.
    pub fn new(exe: PathBuf, args: impl IntoIterator<Item = OsString>) -> Result<Self, RestartError> {
        if !exe.is_absolute() || !is_executable(&exe) {
            return Err(RestartError::NotExecutable { path: exe });
        }
        Ok(Self { exe, args: args.into_iter().collect() })
    }

    /// The executable to run.
    #[must_use]
    pub fn exe(&self) -> &Path {
        &self.exe
    }

    /// The arguments, without the program name.
    #[must_use]
    pub fn args(&self) -> &[OsString] {
        &self.args
    }
}

/// Replace this process with `plan`, keeping the pid, process group, and
/// controlling terminal. Returns only on failure, with the reason.
#[must_use]
pub fn exec(plan: &Plan) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(plan.exe()).args(plan.args()).exec()
}

#[cfg(test)]
mod tests {
    use super::{Plan, RestartError};
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDirectory {
        path: PathBuf,
    }

    impl TempDirectory {
        fn new() -> Self {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-restart-{}-{sequence}", std::process::id()));
            std::fs::create_dir_all(&path).expect("the test directory should be created");
            Self { path }
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn current_exe() -> PathBuf {
        std::env::current_exe().expect("the test binary has a path")
    }

    #[test]
    fn a_plan_keeps_the_exe_and_every_argument() {
        let exe = current_exe();
        let plan = Plan::new(exe.clone(), vec![OsString::from("--config"), OsString::from("tfm.toml")])
            .expect("the test binary is executable");
        assert_eq!(plan.exe(), exe.as_path());
        assert_eq!(plan.args(), [OsString::from("--config"), OsString::from("tfm.toml")]);
    }

    #[test]
    fn an_empty_argument_list_is_kept() {
        let plan = Plan::new(current_exe(), Vec::<OsString>::new()).expect("the test binary is executable");
        assert_eq!(plan.args().len(), 0);
    }

    #[test]
    fn a_missing_path_is_refused() {
        let directory = TempDirectory::new();
        let path = directory.path.join("missing");
        assert_eq!(Plan::new(path.clone(), Vec::new()).err(), Some(RestartError::NotExecutable { path }));
    }

    #[test]
    fn a_non_executable_file_is_refused() {
        let directory = TempDirectory::new();
        let path = directory.path.join("plain.txt");
        std::fs::write(&path, b"text").expect("the plain file should be written");
        assert_eq!(Plan::new(path.clone(), Vec::new()).err(), Some(RestartError::NotExecutable { path }));
    }

    #[test]
    fn an_executable_regular_file_yields_a_plan() {
        let exe = current_exe();
        assert!(exe.is_absolute(), "the test binary path is absolute");
        assert!(Plan::new(exe, Vec::new()).is_ok());
    }
}
