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
use crate::work::{PhaseView, Priority, WorkPool};
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// The stderr text kept for one failure.
const STDERR_MAX: usize = 8 * 1024;
/// The stdout text kept for Capture.
const STDOUT_MAX: usize = 256 * 1024;

/// Reaper workers: enough that one long-lived child cannot stall the next reap.
const REAP_WORKERS: usize = 4;

/// The process-wide pool that waits detached children out.
///
/// It is a static, so shutdown never joins a worker stuck on a child that
/// outlives tfm.
static REAPER: OnceLock<Arc<WorkPool<Child>>> = OnceLock::new();

fn reaper() -> &'static Arc<WorkPool<Child>> {
    REAPER.get_or_init(|| {
        let processor: Arc<dyn Fn(Child) + Send + Sync> = Arc::new(|mut child: Child| {
            let _ = proc::wait_child(&mut child);
        });
        Arc::new(WorkPool::new(REAP_WORKERS, processor))
    })
}

/// Hands one detached child to the shared reaper pool.
///
/// The pool waits the child out, so the caller returns at once even for a
/// long-lived child.
fn reap_detached(child: Child) {
    let pool = reaper();
    // A pool that could not start takes no job; wait in place rather than
    // dropping the child as a zombie.
    if pool.phase() == PhaseView::Stopped {
        let mut child = child;
        let _ = proc::wait_child(&mut child);
        return;
    }
    pool.enqueue(child, Priority::Backlog, Duration::ZERO);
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
        return Err(Fault::message("The command is empty."));
    }
    let (program, rest) = spec.argv.split_first().ok_or_else(|| Fault::message("The command is empty."))?;
    let mut command = Command::new(program);
    command.args(rest.iter().map(OsString::as_os_str));
    command.current_dir(&spec.directory);
    command.stdin(Stdio::null());
    command.process_group(0);
    // A detached child's output is nobody's: pipes nobody drains would block it
    // on a full buffer, so it gets no output at all.
    if spec.mode == CommandMode::Detached {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    } else {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let mut child = command.spawn().map_err(|error| Fault::message(error.to_string()))?;

    if spec.mode == CommandMode::Detached {
        reap_detached(child);
        (sink)(OpEvent::Progress { id, copied: 1, total: 1, unit: super::ProgressUnit::Members });
        return Ok(());
    }

    // Pipes drained as the child runs: each stream is kept only up to its cap
    // and the rest is read and dropped, so neither the child nor the memory
    // grows without bound.
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Some(pipe) = stdout.as_ref()
        && let Err(error) = proc::set_nonblock(pipe)
    {
        stop_child(&mut child);
        return Err(Fault::message(error.to_string()));
    }
    if let Some(pipe) = stderr.as_ref()
        && let Err(error) = proc::set_nonblock(pipe)
    {
        stop_child(&mut child);
        return Err(Fault::message(error.to_string()));
    }
    let mut out = Vec::new();
    let mut err = Vec::new();

    let started = std::time::Instant::now();
    let status: Option<ExitStatus> = loop {
        if let Err(error) =
            drain(stdout.as_ref(), &mut out, STDOUT_MAX).and_then(|()| drain(stderr.as_ref(), &mut err, STDERR_MAX))
        {
            stop_child(&mut child);
            return Err(error);
        }
        if controls.cancelled() {
            stop_child(&mut child);
            return Err(Fault::Cancelled);
        }
        if started.elapsed() >= spec.timeout {
            stop_child(&mut child);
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
                stop_child(&mut child);
                return Err(Fault::message(error.to_string()));
            }
        }
    };
    // Whatever the child wrote before it exited is still in the pipes.
    if let Err(error) =
        drain(stdout.as_ref(), &mut out, STDOUT_MAX).and_then(|()| drain(stderr.as_ref(), &mut err, STDERR_MAX))
    {
        stop_child(&mut child);
        return Err(error);
    }
    let stdout = String::from_utf8_lossy(&out).into_owned();
    let stderr = String::from_utf8_lossy(&err).into_owned();
    if spec.mode == CommandMode::Capture {
        (sink)(OpEvent::CommandOutput { id, stdout, stderr: stderr.clone() });
    }
    match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => {
            let code = status.code().map_or_else(|| "a signal".to_owned(), |code| format!("exit {code}"));
            let first = stderr.lines().find(|line| !line.trim().is_empty()).unwrap_or("no error text");
            Err(Fault::message(format!("Stopped with {code}: {first}")))
        }
        None => Err(Fault::message("The command did not finish.")),
    }
}

/// Kills the child's process group and reaps the child.
fn stop_child(child: &mut Child) {
    let _ = proc::kill_group(child.id());
    let _ = proc::wait_child(child);
}

/// Drain one child pipe into `out`, keeping at most `cap` bytes.
///
/// Past the cap the bytes are still read and dropped, so the child never
/// blocks on a full pipe and the caller never grows past the cap. A closed or
/// idle pipe ends the drain.
fn drain<Fd: rustix::fd::AsFd>(fd: Option<&Fd>, out: &mut Vec<u8>, cap: usize) -> Result<(), Fault> {
    use crate::sys::proc::ReadState;

    let Some(fd) = fd else {
        return Ok(());
    };
    loop {
        if out.len() >= cap {
            let mut scratch = [0_u8; 8192];
            match rustix::io::read(fd, &mut scratch) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => {}
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(()),
                Err(error) => return Err(Fault::message(error.to_string())),
            }
        } else {
            match proc::read_fd_capped(fd, out, cap) {
                Ok(ReadState::WouldBlock | ReadState::Eof) => return Ok(()),
                Ok(ReadState::Full) => {}
                Err(error) => return Err(Fault::message(error.to_string())),
            }
        }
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
///
/// Valid UTF-8 bytes, including control characters, stay in single quotes.
/// Non-UTF-8 bytes are emitted through `$(printf '\ooo')`, so the returned
/// UTF-8 text still hands the shell the exact original path bytes.
#[must_use]
pub fn shell_quote(value: &OsStr) -> String {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return "''".to_owned();
    }
    let mut out = String::new();
    let mut literal = String::new();
    let mut special = Vec::new();
    let mut at = 0_usize;
    while let Some(rest) = bytes.get(at..)
        && !rest.is_empty()
    {
        let (text, valid) = match std::str::from_utf8(rest) {
            Ok(text) => (text, text.len()),
            Err(error) => {
                let length = error.valid_up_to();
                let text = rest.get(..length).and_then(|slice| std::str::from_utf8(slice).ok()).unwrap_or_default();
                (text, length)
            }
        };
        for character in text.chars() {
            flush_special(&mut out, &mut special);
            literal.push(character);
        }
        at = at.saturating_add(valid);
        if let Some(tail) = bytes.get(at..)
            && !tail.is_empty()
        {
            let invalid = std::str::from_utf8(tail).err().and_then(|error| error.error_len()).unwrap_or(tail.len());
            let bad = tail.get(..invalid).unwrap_or(tail);
            flush_literal(&mut out, &mut literal);
            special.extend_from_slice(bad);
            flush_special(&mut out, &mut special);
            at = at.saturating_add(bad.len());
        }
    }
    flush_literal(&mut out, &mut literal);
    flush_special(&mut out, &mut special);
    out
}

/// Flushes one run of printable text as a single-quoted shell segment.
fn flush_literal(out: &mut String, literal: &mut String) {
    if literal.is_empty() {
        return;
    }
    out.push('\'');
    for character in literal.chars() {
        if character == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(character);
        }
    }
    out.push('\'');
    literal.clear();
}

/// Flushes one run of raw bytes as a quoted printf command substitution.
fn flush_special(out: &mut String, special: &mut Vec<u8>) {
    if special.is_empty() {
        return;
    }
    out.push_str("\"$(printf '");
    for byte in special.drain(..) {
        let _ = write!(out, "\\{byte:03o}");
    }
    out.push_str("')\"");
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
    fn shell_quoting_preserves_non_utf8_and_control_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let raw = OsStr::from_bytes(b"/t/a\xff\nb\x01");
        let quoted = shell_quote(raw);
        let line = format!("printf '%s' {quoted}");
        let output = std::process::Command::new("sh").arg("-c").arg(line).output().expect("the shell runs");
        assert_eq!(output.stdout, b"/t/a\xff\nb\x01");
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
    fn a_huge_captured_output_is_truncated_at_the_cap() {
        use super::{CommandMode, CommandSpec, STDOUT_MAX, run};
        use std::sync::{Arc, Mutex};
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: crate::ops::EventSink = Arc::new(move |event| {
            if let crate::ops::OpEvent::CommandOutput { stdout, .. } = event {
                sink_events.lock().expect("lock").push(stdout.len());
            }
        });
        let controls = crate::ops::OpControls::default();
        // Twice the cap: the child must still be able to finish.
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("head -c 600000 /dev/zero")];
        let spec = CommandSpec::new(
            argv,
            std::path::PathBuf::from("/"),
            CommandMode::Capture,
            std::time::Duration::from_secs(10),
        );

        assert!(run(&sink, &controls, crate::ops::OpId::new(8), &spec).is_ok());
        assert_eq!(events.lock().expect("lock").first(), Some(&STDOUT_MAX), "the kept output stops at the cap");
    }

    #[test]
    fn a_long_detached_child_does_not_delay_the_next_reap() {
        use super::{CommandMode, CommandSpec, run};
        use crate::ops::OpControls;
        use std::sync::Arc;

        let sink: crate::ops::EventSink = Arc::new(|_| {});
        let controls = OpControls::default();
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |value| value.as_nanos());
        let pidfile = std::env::temp_dir().join(format!("tfm-reap-{}-{stamp}", std::process::id()));
        let spec = |line: String| {
            CommandSpec::new(
                vec![OsString::from("sh"), OsString::from("-c"), OsString::from(line)],
                std::path::PathBuf::from("/"),
                CommandMode::Detached,
                std::time::Duration::from_secs(30),
            )
        };
        assert!(run(&sink, &controls, crate::ops::OpId::new(9), &spec("sleep 5".to_owned())).is_ok());
        let short = format!("echo $$ > '{}'; exit 0", pidfile.display());
        assert!(run(&sink, &controls, crate::ops::OpId::new(10), &spec(short)).is_ok());

        let mut pid = None;
        for _ in 0..300 {
            if let Ok(text) = std::fs::read_to_string(&pidfile) {
                pid = Some(text.trim().to_owned());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let pid = pid.expect("the short child wrote its pid");
        let mut zombie = false;
        for _ in 0..300 {
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                let _ = std::fs::remove_file(&pidfile);
                return;
            };
            let state = stat.rsplit_once(')').and_then(|(_, tail)| tail.split_whitespace().next());
            zombie |= matches!(state, Some("Z"));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the short child was never reaped (seen as a zombie: {zombie})");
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
    fn a_huge_captured_stderr_is_truncated_at_the_cap() {
        use super::{CommandMode, CommandSpec, STDERR_MAX, run};
        use std::sync::{Arc, Mutex};
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: crate::ops::EventSink = Arc::new(move |event| {
            if let crate::ops::OpEvent::CommandOutput { stderr, .. } = event {
                sink_events.lock().expect("lock").push(stderr.len());
            }
        });
        let controls = crate::ops::OpControls::default();
        let argv = vec![OsString::from("sh"), OsString::from("-c"), OsString::from("head -c 600000 /dev/zero >&2")];
        let spec = CommandSpec::new(
            argv,
            std::path::PathBuf::from("/"),
            CommandMode::Capture,
            std::time::Duration::from_secs(10),
        );
        assert!(run(&sink, &controls, crate::ops::OpId::new(11), &spec).is_ok());
        assert_eq!(events.lock().expect("lock").first(), Some(&STDERR_MAX));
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
