//! Blocking update check and installer runs with an injected command seam.
//!
//! ## States
//!
//! One check settles as [`CheckOutcome::Latest`] or [`CheckOutcome::Unknown`].
//! One install settles as `Ok(())` with the installer staged at mode `0700`,
//! or as an error string. The production command runner spawns `curl` and
//! `sh`; tests inject their own runner so they never touch the network.
//!
//! ## Events
//!
//! - [`UpdateRunner::check`] reads the latest-release redirect and parses its
//!   `vX.Y.Z` tag.
//! - [`UpdateRunner::install`] downloads the published installer, validates
//!   its `#!` line, stages it with mode `0700`, runs it, and removes the
//!   temporary script.
//!
//! ## Invariants
//!
//! - A check always runs the command seam, with the 4-second curl timeout.
//! - The production runner bounds each command by a host deadline and an
//!   output cap and kills its process group on expiry.
//! - A malformed redirect or tag settles as `Unknown`.
//! - An installer script must start with `#!` before it runs.
//! - The staged script is mode `0700` and is removed on every outcome.
//! - The installer receives `--version vX.Y.Z --dir <running exe directory>`.

use super::{CheckOutcome, INSTALL_SCRIPT_URL, RELEASES_LATEST_URL, Version, extract_tag};
use crate::sys::{dir, file, proc};
use rustix::fs::Mode;
use std::ffi::OsString;
use std::fmt;
use std::time::Duration;

/// The curl timeout for the release redirect check.
const CHECK_TIMEOUT_SECONDS: &str = "4";
/// The mode of one staged installer script.
const SCRIPT_MODE: Mode = Mode::from_raw_mode(0o700);
/// Host-side deadline for the 4-second redirect check.
const CHECK_DEADLINE: Duration = Duration::from_secs(5);
/// Host-side deadline for one installer download or install run.
const INSTALL_DEADLINE: Duration = Duration::from_secs(120);
/// Maximum bytes kept from either stream of one command.
const OUTPUT_CAP: usize = 1024 * 1024;

/// One external command invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRequest {
    program: String,
    args: Vec<OsString>,
    timeout: Duration,
    output_cap: usize,
}

impl CommandRequest {
    /// Build one command request.
    #[must_use]
    pub fn new(program: impl Into<String>, args: Vec<OsString>) -> Self {
        Self { program: program.into(), args, timeout: INSTALL_DEADLINE, output_cap: OUTPUT_CAP }
    }

    /// Set the command deadline.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[cfg(test)]
    fn with_output_cap(mut self, output_cap: usize) -> Self {
        self.output_cap = output_cap;
        self
    }

    /// The program name.
    #[must_use]
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The argument list.
    #[must_use]
    pub fn args(&self) -> &[OsString] {
        &self.args
    }
}

/// The captured result of one external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: Option<i32>,
}

impl CommandOutput {
    /// Build a successful output with stdout bytes.
    #[must_use]
    pub fn success(stdout: impl Into<Vec<u8>>) -> Self {
        Self { success: true, stdout: stdout.into(), stderr: Vec::new(), code: Some(0) }
    }

    /// Build a failed output.
    #[must_use]
    pub fn failure(code: Option<i32>, stderr: impl Into<Vec<u8>>) -> Self {
        Self { success: false, stdout: Vec::new(), stderr: stderr.into(), code }
    }

    /// Whether the command exited successfully.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        self.success
    }

    /// The captured stdout bytes.
    #[must_use]
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    /// The captured stderr bytes.
    #[must_use]
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }

    /// The exit code, when one exists.
    #[must_use]
    pub const fn code(&self) -> Option<i32> {
        self.code
    }
}

type Runner = std::sync::Arc<dyn Fn(&CommandRequest) -> Result<CommandOutput, String> + Send + Sync>;

/// One command runner seam.
#[derive(Clone)]
pub struct UpdateRunner {
    run: Runner,
}

impl fmt::Debug for UpdateRunner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("UpdateRunner").finish_non_exhaustive()
    }
}

impl Default for UpdateRunner {
    fn default() -> Self {
        Self::system()
    }
}

impl UpdateRunner {
    /// Build the production runner that spawns each request.
    #[must_use]
    pub fn system() -> Self {
        Self::with(|request| {
            let output = run_system(request)?;
            if output.timed_out {
                return Err("The command timed out.".to_owned());
            }
            let code = output.status.and_then(|status| status.code());
            Ok(CommandOutput {
                success: output.status.is_some_and(|status| status.success()),
                stdout: output.stdout,
                stderr: output.stderr,
                code,
            })
        })
    }

    /// Build a runner around one injected command closure.
    #[must_use]
    pub fn with(run: impl Fn(&CommandRequest) -> Result<CommandOutput, String> + Send + Sync + 'static) -> Self {
        Self { run: std::sync::Arc::new(run) }
    }

    /// Run one generic command request through the injected seam.
    ///
    /// # Errors
    ///
    /// Return the runner's spawn or deadline failure text.
    pub fn run_command(&self, request: &CommandRequest) -> Result<CommandOutput, String> {
        (self.run)(request)
    }

    /// Run one check and return its parsed outcome.
    #[must_use]
    pub fn check(&self) -> CheckOutcome {
        let request = check_request();
        let Ok(output) = (self.run)(&request) else {
            return CheckOutcome::Unknown;
        };
        if !output.success {
            return CheckOutcome::Unknown;
        }
        let Ok(redirect) = std::str::from_utf8(&output.stdout) else {
            return CheckOutcome::Unknown;
        };
        let Some(tag) = extract_tag(redirect) else {
            return CheckOutcome::Unknown;
        };
        Version::parse_tag(tag).map_or(CheckOutcome::Unknown, CheckOutcome::Latest)
    }

    /// Confirm a specific published tag exists before installing it.
    #[must_use]
    pub fn tag_exists(&self, version: &Version) -> bool {
        let url = format!("https://github.com/clarkarch/tfm-tui/releases/tag/v{version}");
        let request = CommandRequest::new(
            "curl",
            vec![
                OsString::from("-sS"),
                OsString::from("-f"),
                OsString::from("-L"),
                OsString::from("--max-time"),
                OsString::from(CHECK_TIMEOUT_SECONDS),
                OsString::from("-o"),
                OsString::from("/dev/null"),
                OsString::from("-w"),
                OsString::from("%{http_code}"),
                OsString::from(url),
            ],
        )
        .with_timeout(CHECK_DEADLINE);
        (self.run)(&request).is_ok_and(|output| output.success && output.stdout().trim_ascii() == &b"200"[..])
    }

    /// Download, stage, and run the installer for one release.
    ///
    /// # Errors
    ///
    /// Return the failure text when the download, script validation, staging,
    /// command run, or installer exit fails.
    pub fn install(&self, generation: u64, latest: &Version) -> Result<(), String> {
        let download = check_command(
            self.run.as_ref(),
            &CommandRequest::new(
                "curl",
                vec![
                    OsString::from("-sS"),
                    OsString::from("-f"),
                    OsString::from("-L"),
                    OsString::from(INSTALL_SCRIPT_URL),
                ],
            ),
        )?;
        let script = download.stdout().to_vec();
        validate_script(&script)?;
        let staged = stage_script(generation, &script)?;
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let directory = exe.parent().ok_or_else(|| "The running executable has no directory.".to_owned())?;
        let request = CommandRequest::new(
            "sh",
            vec![
                staged.path().as_os_str().to_owned(),
                OsString::from("--version"),
                OsString::from(format!("v{latest}")),
                OsString::from("--dir"),
                directory.as_os_str().to_owned(),
            ],
        );
        let output = check_command(self.run.as_ref(), &request)?;
        if output.success { Ok(()) } else { Err(command_failure(&output)) }
    }
}

fn check_request() -> CommandRequest {
    CommandRequest::new(
        "curl",
        vec![
            OsString::from("-sS"),
            OsString::from("--max-time"),
            OsString::from(CHECK_TIMEOUT_SECONDS),
            OsString::from("-o"),
            OsString::from("/dev/null"),
            OsString::from("-w"),
            OsString::from("%{redirect_url}"),
            OsString::from(RELEASES_LATEST_URL),
        ],
    )
    .with_timeout(CHECK_DEADLINE)
}

/// Run one external command in its own process group with bounded time and output.
fn run_system(request: &CommandRequest) -> Result<proc::ChildOutput, String> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut command = std::process::Command::new(request.program());
    command.args(request.args()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    match proc::collect_output(&mut child, request.timeout, request.output_cap) {
        Ok(output) => Ok(output),
        Err(error) => {
            let _ = proc::kill_group(child.id());
            let _ = proc::kill_and_wait(&mut child);
            Err(error.to_string())
        }
    }
}

fn check_command(
    run: &(dyn Fn(&CommandRequest) -> Result<CommandOutput, String> + Send + Sync),
    request: &CommandRequest,
) -> Result<CommandOutput, String> {
    match run(request) {
        Ok(output) if output.success => Ok(output),
        Ok(output) => Err(command_failure(&output)),
        Err(reason) => Err(reason),
    }
}

fn command_failure(output: &CommandOutput) -> String {
    let stderr = String::from_utf8_lossy(output.stderr()).trim().to_owned();
    if !stderr.is_empty() {
        return stderr;
    }
    match output.code() {
        Some(code) => format!("The command exited with status {code}."),
        None => "The command failed.".to_owned(),
    }
}

fn validate_script(script: &[u8]) -> Result<(), String> {
    if script.starts_with(b"#!") { Ok(()) } else { Err("The installer script has no #! line.".to_owned()) }
}

struct StagedScript {
    dirfd: rustix::fd::OwnedFd,
    name: std::path::PathBuf,
    path: std::path::PathBuf,
}

impl StagedScript {
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for StagedScript {
    fn drop(&mut self) {
        let _ = dir::remove_file_at(&self.dirfd, &self.name);
    }
}

fn stage_script(generation: u64, script: &[u8]) -> Result<StagedScript, String> {
    let directory = std::env::temp_dir();
    let dirfd = dir::open_dir(&directory).map_err(|error| error.to_string())?;
    let pid = proc::pid();
    let mut claimed = None;
    for attempt in 0..100_u32 {
        let name = std::path::PathBuf::from(format!("tfm-update-{pid}-{generation}-{attempt}.sh"));
        match file::create_exclusive_at_with(&dirfd, &name, SCRIPT_MODE) {
            Ok(fd) => {
                if let Err(error) = file::write_all(&fd, script).and_then(|()| file::fchmod(&fd, SCRIPT_MODE)) {
                    let _ = dir::remove_file_at(&dirfd, &name);
                    return Err(error.to_string());
                }
                claimed = Some(name);
                break;
            }
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    let Some(name) = claimed else {
        return Err("Couldn't stage the installer script.".to_owned());
    };
    let path = directory.join(&name);
    Ok(StagedScript { dirfd, name, path })
}

#[cfg(test)]
mod tests {
    use super::{CommandOutput, CommandRequest, UpdateRunner};
    use crate::update::{CheckOutcome, INSTALL_SCRIPT_URL, Version};
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn is_curl(request: &CommandRequest) -> bool {
        request.program() == "curl"
    }

    fn check_runner(stdout: &str) -> UpdateRunner {
        let stdout = stdout.to_owned();
        UpdateRunner::with(move |request| {
            assert!(is_curl(request));
            assert!(request.args().iter().any(|arg| arg == "--max-time"));
            assert!(request.args().iter().any(|arg| arg == "4"));
            Ok(CommandOutput::success(stdout.clone().into_bytes()))
        })
    }

    #[test]
    fn the_system_runner_caps_output_and_times_out_in_its_process_group() {
        let request = CommandRequest::new("sh", vec![OsString::from("-c"), OsString::from("printf %0200d 0")])
            .with_timeout(Duration::from_secs(5))
            .with_output_cap(16);
        let output = super::run_system(&request).expect("the command should run");
        assert_eq!(output.stdout.len(), 16, "the output cap bounds captured stdout");

        let hanging = CommandRequest::new("sh", vec![OsString::from("-c"), OsString::from("sleep 30 & wait")])
            .with_timeout(Duration::from_millis(60))
            .with_output_cap(64);
        let started = std::time::Instant::now();
        let output = super::run_system(&hanging).expect("the command should run");
        assert!(output.timed_out, "the host deadline fired");
        assert!(started.elapsed() < Duration::from_secs(2), "the child group was killed promptly");
    }

    #[test]
    fn a_valid_redirect_parses_to_a_release_version() {
        let outcome = check_runner("https://github.com/clarkarch/tfm-tui/releases/tag/v2.1.0").check();
        assert_eq!(outcome, CheckOutcome::Latest(Version::new(2, 1, 0)));
    }

    #[test]
    fn a_requested_tag_is_confirmed_by_the_release_page_status() {
        let found = UpdateRunner::with(|request| {
            assert!(request.args().iter().any(|arg| arg.to_string_lossy().contains("/releases/tag/v2.1.0")));
            Ok(CommandOutput::success(b"200".to_vec()))
        });
        assert!(found.tag_exists(&Version::new(2, 1, 0)));
        let missing = UpdateRunner::with(|_| Ok(CommandOutput::success(b"404".to_vec())));
        assert!(!missing.tag_exists(&Version::new(9, 9, 9)));
        let failed = UpdateRunner::with(|_| Ok(CommandOutput::failure(Some(22), "not found")));
        assert!(!failed.tag_exists(&Version::new(9, 9, 9)));
    }

    #[test]
    fn malformed_and_failed_checks_settle_unknown() {
        assert_eq!(check_runner("https://example.com/").check(), CheckOutcome::Unknown);
        assert_eq!(
            check_runner("https://github.com/clarkarch/tfm-tui/releases/tag/nope").check(),
            CheckOutcome::Unknown
        );
        let failed = UpdateRunner::with(|_| Ok(CommandOutput::failure(Some(28), "timeout")));
        assert_eq!(failed.check(), CheckOutcome::Unknown);
        let missing = UpdateRunner::with(|_| Err("curl missing".to_owned()));
        assert_eq!(missing.check(), CheckOutcome::Unknown);
    }

    #[test]
    fn an_installer_without_a_shebang_is_rejected_before_it_runs() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = Arc::clone(&calls);
        let runner = UpdateRunner::with(move |request| {
            recorded.lock().expect("record").push(request.program().to_owned());
            if request.program() == "curl" {
                assert!(request.args().iter().any(|arg| arg == INSTALL_SCRIPT_URL));
                Ok(CommandOutput::success(b"plain text".to_vec()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        });
        let outcome = runner.install(1, &Version::new(2, 1, 0));
        assert!(outcome.is_err(), "the script has no #! line");
        assert_eq!(*calls.lock().expect("record"), vec!["curl".to_owned()]);
    }

    #[test]
    fn the_installer_is_staged_at_0700_and_run_with_version_and_exe_directory() {
        let calls = Arc::new(Mutex::new(Vec::<Vec<OsString>>::new()));
        let recorded = Arc::clone(&calls);
        let runner = UpdateRunner::with(move |request| {
            if request.program() == "curl" {
                return Ok(CommandOutput::success(b"#!/bin/sh\necho ok\n".to_vec()));
            }
            assert_eq!(request.program(), "sh");
            let script = request.args().first().cloned().expect("the script path is the first argument");
            let metadata = std::fs::metadata(&script).expect("the staged script exists while sh runs");
            assert_eq!(metadata.permissions().mode() & 0o777, 0o700, "the script is staged at 0700");
            recorded.lock().expect("record").push(request.args().to_vec());
            Ok(CommandOutput::success(Vec::new()))
        });
        runner.install(7, &Version::new(2, 1, 0)).expect("the install succeeds");
        let calls = calls.lock().expect("record");
        let args = calls.first().expect("one sh call");
        assert_eq!(args.get(1), Some(&OsString::from("--version")));
        assert_eq!(args.get(2), Some(&OsString::from("v2.1.0")));
        assert_eq!(args.get(3), Some(&OsString::from("--dir")));
        let exe_dir = std::env::current_exe().expect("exe").parent().expect("parent").as_os_str().to_owned();
        assert_eq!(args.get(4), Some(&exe_dir));
        let script = std::path::PathBuf::from(args.first().expect("script path"));
        assert!(!script.exists(), "the temporary script is removed after the run");
    }

    #[test]
    fn an_installer_failure_reports_its_stderr() {
        let runner = UpdateRunner::with(move |request| {
            if request.program() == "curl" {
                Ok(CommandOutput::success(b"#!/bin/sh\n".to_vec()))
            } else {
                Ok(CommandOutput::failure(Some(3), "download broke"))
            }
        });
        assert_eq!(runner.install(1, &Version::new(2, 1, 0)), Err("download broke".to_owned()));
    }
}
