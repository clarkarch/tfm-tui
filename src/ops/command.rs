//! Custom-command execution.
//!
//! The expansion and tokenization live in `config::context_menu`; this module
//! runs the built argv on the serial operation queue, captures output for the
//! Capture mode, and kills plus reaps the child on cancel or timeout.
//!
//! ## Invariants
//!
//! - A child is always reaped.
//! - A cancel and a timeout both kill and reap.
//! - Only Capture keeps the output; Background drops it after deriving the first
//!   stderr line on failure.

use super::{Fault, OpControls, OpEvent, OpId};
use crate::sys::file::File;
use crate::sys::{file, proc};
use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The stderr text kept for one failure.
const STDERR_MAX: usize = 8 * 1024;
/// The stdout text kept for Capture.
const STDOUT_MAX: usize = 256 * 1024;
fn reaper() -> &'static Mutex<crate::work::WorkPool<Child>> {
    static REAPER: OnceLock<Mutex<crate::work::WorkPool<Child>>> = OnceLock::new();
    REAPER.get_or_init(|| {
        Mutex::new(crate::work::WorkPool::new(
            1,
            Arc::new(|mut child: Child| {
                let _ = proc::wait_child(&mut child);
            }),
        ))
    })
}

/// How a command was launched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMode {
    /// Wait for exit and report status.
    Background,
    /// Wait, capture output, and report it.
    Capture,
    /// Report the start and do not wait.
    Detached,
}

/// One expanded command ready to run.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    /// The argv, already expanded and quoted.
    pub argv: Vec<OsString>,
    /// The working directory.
    pub directory: std::path::PathBuf,
    /// The run mode.
    pub mode: CommandMode,
    /// The timeout.
    pub timeout: Duration,
}

impl CommandSpec {
    /// Builds a spec.
    #[must_use]
    pub fn new(argv: Vec<OsString>, directory: std::path::PathBuf, mode: CommandMode, timeout: Duration) -> Self {
        Self { argv, directory, mode, timeout }
    }
}

/// The result of one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutcome {
    /// Captured stdout.
    pub stdout: String,
    /// Captured stderr.
    pub stderr: String,
}

pub(super) fn run(sink: &super::EventSink, controls: &OpControls, id: OpId, spec: &CommandSpec) -> Result<(), Fault> {
    if spec.argv.is_empty() {
        return Err(Fault::Failed("The command is empty.".to_owned()));
    }
    let (program, rest) = spec.argv.split_first().ok_or_else(|| Fault::Failed("The command is empty.".to_owned()))?;
    let out_fd = proc::memfd("tfm-stdout").map_err(|error| Fault::Failed(error.to_string()))?;
    let err_fd = proc::memfd("tfm-stderr").map_err(|error| Fault::Failed(error.to_string()))?;
    let out_child = proc::dup(&out_fd).map_err(|error| Fault::Failed(error.to_string()))?;
    let err_child = proc::dup(&err_fd).map_err(|error| Fault::Failed(error.to_string()))?;
    let mut command = Command::new(program);
    command.args(rest.iter().map(OsString::as_os_str));
    command.current_dir(&spec.directory);
    command.stdin(Stdio::null());
    command.stdout(Stdio::from(File::from(out_child)));
    command.stderr(Stdio::from(File::from(err_child)));
    command.process_group(0);
    let mut child = command.spawn().map_err(|error| Fault::Failed(error.to_string()))?;

    if spec.mode == CommandMode::Detached {
        if let Ok(reaper) = reaper().lock() {
            reaper.enqueue(child, crate::work::Priority::Visible(0), Duration::ZERO);
        } else {
            let _ = proc::kill_group(child.id());
        }
        (sink)(OpEvent::Progress { id, copied: 1, total: 1, unit: super::ProgressUnit::Members });
        return Ok(());
    }

    let started = std::time::Instant::now();
    let status: Option<ExitStatus> = loop {
        if controls.cancelled() {
            let _ = proc::kill_group(child.id());
            let _ = proc::wait_child(&mut child);
            return Err(Fault::Cancelled);
        }
        if started.elapsed() >= spec.timeout {
            let _ = proc::kill_group(child.id());
            let _ = proc::wait_child(&mut child);
            return Err(Fault::TimedOut);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let _ = crate::sys::time::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                // A failed poll must not orphan the child: kill the group and
                // reap it, exactly like the cancel and timeout arms.
                let _ = proc::kill_group(child.id());
                let _ = proc::wait_child(&mut child);
                return Err(Fault::Failed(error.to_string()));
            }
        }
    };
    let _ = rustix::fs::seek(&out_fd, rustix::fs::SeekFrom::Start(0));
    let _ = rustix::fs::seek(&err_fd, rustix::fs::SeekFrom::Start(0));
    let stdout = String::from_utf8_lossy(
        &file::read_capped(&out_fd, STDOUT_MAX).map_err(|error| Fault::Failed(error.to_string()))?.bytes,
    )
    .into_owned();
    let mut stderr_bytes =
        file::read_capped(&err_fd, STDERR_MAX).map_err(|error| Fault::Failed(error.to_string()))?.bytes;
    stderr_bytes.truncate(STDERR_MAX);
    let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
    if spec.mode == CommandMode::Capture {
        (sink)(OpEvent::CommandOutput { id, stdout, stderr: stderr.clone() });
    }
    match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => {
            let code = status.code().map_or_else(|| "a signal".to_owned(), |code| format!("exit {code}"));
            let first = stderr.lines().find(|line| !line.trim().is_empty()).unwrap_or("no error text");
            Err(Fault::Failed(format!("Stopped with {code}: {first}")))
        }
        None => Err(Fault::Failed("The command did not finish.".to_owned())),
    }
}

/// Runs one argv synchronously for a dialog preview test.
#[must_use]
pub fn run_once(argv: &[OsString], directory: &Path) -> CommandOutcome {
    run_once_with_timeout(argv, directory, Duration::from_secs(30))
}

/// Runs one argv with a deadline, killing and reaping the child on expiry.
#[must_use]
pub fn run_once_with_timeout(argv: &[OsString], directory: &Path, timeout: Duration) -> CommandOutcome {
    let Some((program, rest)) = argv.split_first() else {
        return CommandOutcome { stdout: String::new(), stderr: "The command is empty.".to_owned() };
    };
    let Ok(out_fd) = proc::memfd("tfm-stdout") else {
        return CommandOutcome { stdout: String::new(), stderr: "Couldn't read the output.".to_owned() };
    };
    let Ok(err_fd) = proc::memfd("tfm-stderr") else {
        return CommandOutcome { stdout: String::new(), stderr: "Couldn't read the error output.".to_owned() };
    };
    let (Ok(out_child), Ok(err_child)) = (proc::dup(&out_fd), proc::dup(&err_fd)) else {
        return CommandOutcome { stdout: String::new(), stderr: "Couldn't open the output.".to_owned() };
    };
    let mut cmd = Command::new(program);
    cmd.args(rest.iter().map(OsString::as_os_str)).current_dir(directory);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::from(File::from(out_child)));
    cmd.stderr(Stdio::from(File::from(err_child)));
    cmd.process_group(0);
    let Ok(mut child) = cmd.spawn() else {
        return CommandOutcome { stdout: String::new(), stderr: "The command did not start.".to_owned() };
    };
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = proc::kill_group(child.id());
                let _ = proc::wait_child(&mut child);
                break None;
            }
            Ok(None) => {
                let _ = crate::sys::time::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = proc::kill_group(child.id());
                let _ = proc::wait_child(&mut child);
                return CommandOutcome { stdout: String::new(), stderr: error.to_string() };
            }
        }
    };
    let _ = rustix::fs::seek(&out_fd, rustix::fs::SeekFrom::Start(0));
    let _ = rustix::fs::seek(&err_fd, rustix::fs::SeekFrom::Start(0));
    let stdout = file::read_capped(&out_fd, STDOUT_MAX).map_or_else(
        |error| format!("Couldn't read the output: {error}"),
        |read| String::from_utf8_lossy(&read.bytes).into_owned(),
    );
    let stderr = file::read_capped(&err_fd, STDERR_MAX).map_or_else(
        |error| format!("Couldn't read the error output: {error}"),
        |read| String::from_utf8_lossy(&read.bytes).into_owned(),
    );
    if status.is_none() {
        return CommandOutcome { stdout, stderr: format!("Timed out after {} ms.", timeout.as_millis()) };
    }
    CommandOutcome { stdout, stderr }
}

/// Quotes one argument as a POSIX shell word.
#[must_use]
pub fn shell_quote(value: &OsStr) -> String {
    let text = value.to_string_lossy();
    let mut out = String::from("'");
    for character in text.chars() {
        if character == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(character);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::{CommandMode, CommandSpec, run_once, shell_quote};
    use std::ffi::{OsStr, OsString};
    use std::path::Path;

    #[test]
    fn shell_quoting_survives_a_quote() {
        assert_eq!(shell_quote(OsStr::new("a'b")), "'a'\\''b'");
    }

    #[test]
    fn a_captured_command_reports_stdout() {
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("printf hello")];
        let outcome = run_once(&argv, Path::new("/"));
        assert_eq!(outcome.stdout, "hello");
    }

    #[test]
    fn a_failed_command_reports_stderr() {
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("printf boom >&2; exit 3")];
        let outcome = run_once(&argv, Path::new("/"));
        assert_eq!(outcome.stderr, "boom");
    }

    #[test]
    fn a_wedged_preview_is_killed_at_the_deadline() {
        use super::run_once_with_timeout;
        use std::time::{Duration, Instant};
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("sleep 5")];
        let started = Instant::now();
        let outcome = run_once_with_timeout(&argv, Path::new("/"), Duration::from_millis(80));
        assert!(started.elapsed() < Duration::from_secs(2), "the child is killed at the deadline");
        assert!(outcome.stderr.contains("Timed out"), "{}", outcome.stderr);
    }

    #[test]
    fn a_large_captured_output_is_capped_not_deadlocked() {
        use super::{CommandMode, CommandSpec, run};
        use std::sync::{Arc, Mutex};
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: crate::ops::EventSink = Arc::new(move |event| {
            if let crate::ops::OpEvent::CommandOutput { stdout, .. } = event {
                sink_events.lock().expect("lock").push(stdout.len());
            }
        });
        let controls = crate::ops::OpControls::default();
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("head -c 200000 /dev/zero")];
        let spec = CommandSpec::new(
            argv,
            std::path::PathBuf::from("/"),
            CommandMode::Capture,
            std::time::Duration::from_secs(5),
        );
        assert!(run(&sink, &controls, crate::ops::OpId::new(1), &spec).is_ok());
        assert!(events.lock().expect("lock").first().is_some_and(|len| *len > 100_000));
    }

    #[test]
    fn a_sleeping_child_times_out_and_is_killed() {
        use super::{CommandMode, CommandSpec, run};
        use crate::ops::OpControls;
        use std::sync::Arc;
        let sink: crate::ops::EventSink = Arc::new(|_| {});
        let controls = OpControls::default();
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("sleep 30")];
        let spec = CommandSpec::new(
            argv,
            std::path::PathBuf::from("/"),
            CommandMode::Background,
            std::time::Duration::from_millis(100),
        );
        let started = std::time::Instant::now();
        assert!(matches!(run(&sink, &controls, crate::ops::OpId::new(2), &spec), Err(crate::ops::Fault::TimedOut)));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn a_cancelled_child_is_reaped() {
        use super::{CommandMode, CommandSpec, run};
        use crate::ops::OpControls;
        use std::sync::Arc;
        let sink: crate::ops::EventSink = Arc::new(|_| {});
        let controls = OpControls::default();
        controls.cancel();
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("sleep 30")];
        let spec = CommandSpec::new(
            argv,
            std::path::PathBuf::from("/"),
            CommandMode::Background,
            std::time::Duration::from_secs(30),
        );
        assert!(matches!(run(&sink, &controls, crate::ops::OpId::new(3), &spec), Err(crate::ops::Fault::Cancelled)));
    }

    #[test]
    fn a_timeout_kills_the_whole_process_group() {
        use super::{CommandMode, CommandSpec, run};
        use crate::ops::OpControls;
        use std::sync::Arc;
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |value| value.as_nanos());
        let pidfile = std::env::temp_dir().join(format!("tfm-cmd-group-{}-{stamp}", std::process::id()));
        let line = format!("sleep 30 & echo $! > '{}'; wait", pidfile.display());
        let sink: crate::ops::EventSink = Arc::new(|_| {});
        let controls = OpControls::default();
        let spec = CommandSpec::new(
            vec![OsString::from("sh"), OsString::from("-c"), OsString::from(line)],
            std::path::PathBuf::from("/"),
            CommandMode::Background,
            std::time::Duration::from_millis(100),
        );
        assert!(matches!(run(&sink, &controls, crate::ops::OpId::new(4), &spec), Err(crate::ops::Fault::TimedOut)));
        let pid = std::fs::read_to_string(&pidfile).expect("the child pid").trim().to_owned();
        let _ = std::fs::remove_file(&pidfile);
        // The reaped shell is gone; the group kill must have taken its sleep too.
        // A zombie still counts as dead: a bare container init may not reap it.
        for _ in 0..100 {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
            let alive = stat.is_ok_and(|stat| {
                let state = stat.rsplit_once(')').and_then(|(_, tail)| tail.split_whitespace().next());
                !matches!(state, Some("Z" | "X") | None)
            });
            if !alive {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the grandchild {pid} survived the group kill");
    }

    #[test]
    fn a_detached_child_does_not_block_the_return() {
        use super::{CommandMode, CommandSpec, run};
        use crate::ops::OpControls;
        use std::sync::Arc;
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |value| value.as_nanos());
        let marker = std::env::temp_dir().join(format!("tfm-cmd-detached-{}-{stamp}", std::process::id()));
        let line = format!("sleep 1; touch '{}'", marker.display());
        let sink: crate::ops::EventSink = Arc::new(|_| {});
        let controls = OpControls::default();
        let spec = CommandSpec::new(
            vec![OsString::from("sh"), OsString::from("-c"), OsString::from(line)],
            std::path::PathBuf::from("/"),
            CommandMode::Detached,
            std::time::Duration::from_secs(30),
        );
        let started = std::time::Instant::now();
        assert!(run(&sink, &controls, crate::ops::OpId::new(5), &spec).is_ok());
        // A blocking wait would take the whole second; only the spawn is on the
        // caller, so half a second still fails a regression under load.
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        for _ in 0..300 {
            if marker.exists() {
                let _ = std::fs::remove_file(&marker);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the detached marker never appeared");
    }

    #[test]
    fn a_spec_carries_its_mode() {
        let spec = CommandSpec::new(
            Vec::new(),
            std::path::PathBuf::from("/"),
            CommandMode::Background,
            std::time::Duration::from_secs(1),
        );
        assert_eq!(spec.mode, CommandMode::Background);
    }
}
