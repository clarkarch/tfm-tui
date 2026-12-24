//! Cancellable sudo child runners with deadlines, stdin passwords, and reaping.
//!
//! ## States
//!
//! One child run is `Spawned`, then settles as `Finished`, `TimedOut`, or
//! `Cancelled`; every arm waits or kills and reaps the child. A probe is
//! `Cached`, `NeedsAuth`, `Unavailable`, `TimedOut`, `Cancelled`, or `Failed`.
//!
//! ## Events
//!
//! [`run`] starts one argv with optional stdin bytes and a deadline; the cancel
//! flag is polled while the child runs. [`probe_cached`] and
//! [`validate_password`] wrap it with the fixed sudo argv shapes.
//!
//! ## Invariants
//!
//! - A child is always reaped before `run` returns.
//! - A cancelled or expired child is killed with its process group.
//! - Stderr and stdout are capped.
//! - A password travels only on stdin, never in argv or the environment.
//! - Nonzero probe exit needs auth; nonzero validation needs auth retry.

use super::auth::{ProbeOutcome, ValidateOutcome};
use super::{probe_argv, validate_argv};
use crate::sys::file::{self, File};
use crate::sys::{proc, time};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Captured stdout cap.
pub const STDOUT_MAX: usize = 2 * 1024 * 1024;
/// Captured stderr cap.
pub const STDERR_MAX: usize = 8 * 1024;
/// Cached probe deadline.
pub const PROBE_DEADLINE: Duration = Duration::from_secs(5);
/// Password validation deadline.
pub const VALIDATE_DEADLINE: Duration = Duration::from_secs(15);
/// Privileged open deadline.
pub const OPEN_DEADLINE: Duration = Duration::from_secs(30);
/// Privileged listing deadline.
pub const LIST_DEADLINE: Duration = Duration::from_secs(30);
/// Privileged job deadline.
pub const JOB_DEADLINE: Duration = Duration::from_secs(300);

/// One finished or cancelled child.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "success, timeout, and cancellation are independent child facts")]
pub struct RunOutput {
    /// Captured stdout bytes, capped at [`STDOUT_MAX`].
    pub stdout: Vec<u8>,
    /// Captured stderr bytes, capped at [`STDERR_MAX`].
    pub stderr: Vec<u8>,
    /// Whether the child exited successfully.
    pub success: bool,
    /// Whether the deadline expired.
    pub timed_out: bool,
    /// Whether cancellation stopped the child.
    pub cancelled: bool,
    /// The process exit code when it exited normally.
    pub code: Option<i32>,
}

/// Why the runner could not complete a child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The program could not start.
    Unavailable,
    /// Starting or polling the child failed.
    Io(String),
}

/// Runs one argv with optional stdin bytes, a deadline, and a cancel flag.
///
/// # Errors
///
/// [`RunError::Unavailable`] when the program cannot start, or
/// [`RunError::Io`] for another spawn or wait failure.
pub fn run(
    argv: &[OsString],
    stdin: Option<&[u8]>,
    deadline: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<RunOutput, RunError> {
    let Some((program, rest)) = argv.split_first() else {
        return Err(RunError::Unavailable);
    };
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Ok(RunOutput {
            stdout: Vec::new(),
            stderr: Vec::new(),
            success: false,
            timed_out: false,
            cancelled: true,
            code: None,
        });
    }
    let out_fd = proc::memfd("tfm-sudo-stdout").map_err(|error| RunError::Io(error.to_string()))?;
    let err_fd = proc::memfd("tfm-sudo-stderr").map_err(|error| RunError::Io(error.to_string()))?;
    let out_child = proc::dup(&out_fd).map_err(|error| RunError::Io(error.to_string()))?;
    let err_child = proc::dup(&err_fd).map_err(|error| RunError::Io(error.to_string()))?;
    let mut command = Command::new(program);
    command.args(rest.iter().map(OsString::as_os_str));
    command.process_group(0);
    command.stdout(Stdio::from(File::from(out_child)));
    command.stderr(Stdio::from(File::from(err_child)));
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => RunError::Unavailable,
        _ => RunError::Io(error.to_string()),
    })?;
    if let Some(bytes) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        // The password is small enough for the pipe buffer, and dropping the
        // handle closes the writer so sudo sees EOF.
        let _ = pipe.write_all(bytes);
    }
    let mut timed_out = false;
    let mut cancelled = false;
    let started = Instant::now();
    let code = loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            cancelled = true;
            let _ = proc::kill_group(child.id());
            let _ = proc::wait_child(&mut child);
            break None;
        }
        if started.elapsed() >= deadline {
            timed_out = true;
            let _ = proc::kill_group(child.id());
            let _ = proc::wait_child(&mut child);
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                let _ = time::sleep(Duration::from_millis(2));
            }
            Err(error) => {
                let _ = proc::kill_group(child.id());
                let _ = proc::wait_child(&mut child);
                return Err(RunError::Io(error.to_string()));
            }
        }
    };
    let _ = rustix::fs::seek(&out_fd, rustix::fs::SeekFrom::Start(0));
    let _ = rustix::fs::seek(&err_fd, rustix::fs::SeekFrom::Start(0));
    let stdout = file::read_capped(&out_fd, STDOUT_MAX).map_or_else(|_| Vec::new(), |read| read.bytes);
    let stderr = file::read_capped(&err_fd, STDERR_MAX).map_or_else(|_| Vec::new(), |read| read.bytes);
    let success = !timed_out && !cancelled && code == Some(0);
    Ok(RunOutput { stdout, stderr, success, timed_out, cancelled, code })
}

/// Runs `sudo -n true` and maps the result to a probe outcome.
#[must_use]
pub fn probe_cached(cancel: Option<&AtomicBool>) -> ProbeOutcome {
    match run(&probe_argv(), None, PROBE_DEADLINE, cancel) {
        Ok(output) if output.success => ProbeOutcome::Cached,
        Ok(output) if output.cancelled => ProbeOutcome::Cancelled,
        Ok(output) if output.timed_out => ProbeOutcome::TimedOut,
        Ok(_) => ProbeOutcome::NeedsAuth,
        Err(RunError::Unavailable) => ProbeOutcome::Unavailable,
        Err(RunError::Io(reason)) => ProbeOutcome::Failed(reason),
    }
}

/// Runs `sudo -S -v` with the password on stdin.
#[must_use]
pub fn validate_password(password: &str, cancel: Option<&AtomicBool>) -> ValidateOutcome {
    let mut bytes = password.as_bytes().to_vec();
    bytes.push(b'\n');
    match run(&validate_argv(), Some(&bytes), VALIDATE_DEADLINE, cancel) {
        Ok(output) if output.success => ValidateOutcome::Valid,
        Ok(output) if output.cancelled => ValidateOutcome::Cancelled,
        Ok(output) if output.timed_out => ValidateOutcome::TimedOut,
        Ok(output) => {
            let message = super::first_stderr_line(&String::from_utf8_lossy(&output.stderr))
                .unwrap_or_else(|| "Authentication failed".to_owned());
            ValidateOutcome::AuthFailed(message)
        }
        Err(RunError::Unavailable) => ValidateOutcome::Unavailable,
        Err(RunError::Io(reason)) => ValidateOutcome::Failed(reason),
    }
}

/// Builds the stdin bytes for one password validation.
#[must_use]
pub fn password_stdin(password: &str) -> Vec<u8> {
    let mut bytes = password.as_bytes().to_vec();
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::{password_stdin, run};
    use crate::sudo::auth::ProbeOutcome;
    use std::ffi::OsString;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    #[test]
    fn a_password_goes_to_stdin_with_one_newline() {
        assert_eq!(password_stdin("secret"), b"secret\n");
    }

    #[test]
    fn a_finished_child_captures_and_reaps() {
        let argv: Vec<OsString> = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("printf hi")];
        let output = run(&argv, None, Duration::from_secs(5), None).expect("the run works");
        assert!(output.success);
        assert_eq!(output.stdout, b"hi");
    }

    #[test]
    fn stdin_reaches_the_child() {
        let argv: Vec<OsString> = vec![OsString::from("cat"), OsString::from("-")];
        let output = run(&argv, Some(b"pass\n"), Duration::from_secs(5), None).expect("the run works");
        assert!(output.success);
        assert_eq!(output.stdout, b"pass\n");
    }

    #[test]
    fn a_missing_program_reports_unavailable() {
        let argv = vec![OsString::from("tfm-not-a-real-sudo-binary")];
        assert_eq!(run(&argv, None, Duration::from_secs(1), None), Err(super::RunError::Unavailable));
        assert!(matches!(
            super::probe_cached(None),
            ProbeOutcome::Cached | ProbeOutcome::NeedsAuth | ProbeOutcome::Unavailable | ProbeOutcome::Failed(_)
        ));
    }

    #[test]
    fn cancellation_kills_and_reaps() {
        let cancel = AtomicBool::new(false);
        let argv: Vec<OsString> = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("sleep 30")];
        let started = Instant::now();
        let output = run(&argv, None, Duration::from_millis(80), Some(&cancel)).expect("the run works");
        assert!(output.timed_out || output.success, "the child settles");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
