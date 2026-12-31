//! The default-manager record, transitions, and status copy.
//!
//! ## States
//!
//! [`Answer`] is `Unanswered`, `Accepted`, `Declined`, or `Failed`.
//! [`ManagerRecord`] carries one answer and an optional validated previous
//! handler; it lives in one versioned JSON file at mode `0600`.
//! [`LiveDefault`] is `Handler` (an explicit mimeapps or defaults association),
//! `Fallback` (a mimeinfo.cache fallback), `None`, or `Unknown`.
//!
//! ## Events
//!
//! [`set_default`] probes the live handler, runs `xdg-mime default`, stashes a
//! real previous handler, installs the activator, and records `Accepted`.
//! [`unset_default`] restores the saved handler, removes the owned activator,
//! and records `Declined`. [`forget_answer`] clears only the answer.
//! [`answer_prompt`] runs the Yes/No boot answer through the same path.
//!
//! ## Invariants
//!
//! - Reads are capped; malformed content degrades to `Unanswered` without
//!   inventing a previous handler.
//! - A previous handler is a safe desktop id or absolute `.desktop` path, never
//!   dash-leading or containing control characters.
//! - Explicit `mimeapps.list` and `defaults.list` defaults outrank the
//!   `mimeinfo.cache` fallback; a cache entry for tfm alone is never an
//!   explicit user choice.
//! - `set` records `Failed` on every failure; an activator failure after a
//!   successful MIME change is a warning, never a failure.
//! - `forget` keeps the previous handler.
//! - Status always produces text and never fails.

use super::apps::{AppDirs, AppId, desktop_path_with_data_dirs};
use super::entry::{DESKTOP_ID, DIRECTORY_MIME, DesktopEnvironment, DesktopPaths, build_service_entry, has_marker};
use super::register::{self, RemovalReport};
use super::service::NameOwned;
use crate::json::Json;
use crate::sys;
use crate::update::run::{CommandOutput, CommandRequest, UpdateRunner};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Cap for reading the default-manager record.
pub const RECORD_READ_MAX: usize = 64 * 1024;
/// Cap for reading one association list file.
const MIMEAPPS_READ_MAX: usize = 1024 * 1024;
/// The record format version written by this build.
pub const RECORD_VERSION: usize = 1;
/// Deadline for one `xdg-mime` invocation.
const MIME_TIMEOUT: Duration = Duration::from_secs(10);

/// The user's recorded answer to "Make tfm the default file manager?".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Answer {
    /// No answer was recorded, or the record was malformed.
    #[default]
    Unanswered,
    /// The user accepted and tfm became the default.
    Accepted,
    /// The user declined or restored the previous handler.
    Declined,
    /// The user accepted, but the MIME change failed.
    Failed,
}

impl Answer {
    fn json(self) -> Option<&'static str> {
        match self {
            Self::Unanswered => None,
            Self::Accepted => Some("yes"),
            Self::Declined => Some("no"),
            Self::Failed => Some("failed"),
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "yes" => Self::Accepted,
            "no" => Self::Declined,
            "failed" => Self::Failed,
            _ => Self::Unanswered,
        }
    }

    /// The status word printed by `status`.
    #[must_use]
    pub const fn status_label(self) -> &'static str {
        match self {
            Self::Unanswered => "(none, the prompt will ask)",
            Self::Accepted => "yes",
            Self::Declined => "no",
            Self::Failed => "failed",
        }
    }
}

impl fmt::Display for Answer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.status_label())
    }
}

/// One default-manager record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManagerRecord {
    answer: Answer,
    previous: Option<String>,
}

impl ManagerRecord {
    /// Build one record from its two fields.
    #[must_use]
    pub fn new(answer: Answer, previous: Option<String>) -> Self {
        Self { answer, previous: previous.filter(|value| valid_previous(value)) }
    }

    /// The recorded answer.
    #[must_use]
    pub const fn answer(&self) -> Answer {
        self.answer
    }

    /// The saved previous handler.
    #[must_use]
    pub fn previous(&self) -> Option<&str> {
        self.previous.as_deref()
    }
}

/// Parse one record document.
#[must_use]
pub fn parse_record(text: &str) -> ManagerRecord {
    let Some(root) = Json::parse(text) else {
        return ManagerRecord::default();
    };
    if root.get("version").and_then(Json::as_usize) != Some(RECORD_VERSION) {
        return ManagerRecord::default();
    }
    let answer = root.get("answer").and_then(Json::as_str).map_or(Answer::Unanswered, Answer::parse);
    let previous = root.get("previous").and_then(Json::as_str).filter(|value| valid_previous(value)).map(str::to_owned);
    ManagerRecord { answer, previous }
}

/// Render one record deterministically.
#[must_use]
pub fn render_record(record: &ManagerRecord) -> String {
    let mut members = vec![("version".to_owned(), Json::Integer(RECORD_VERSION))];
    if let Some(answer) = record.answer.json() {
        members.push(("answer".to_owned(), Json::String(answer.to_owned())));
    }
    if let Some(previous) = record.previous.as_deref() {
        members.push(("previous".to_owned(), Json::String(previous.to_owned())));
    }
    Json::Object(members).render()
}

/// Validate one previous desktop handler.
///
/// A safe value is a bare desktop id with desktop-id characters or an absolute
/// `.desktop` path. It is never empty, dash-leading, too long, or containing a
/// control character.
#[must_use]
pub fn valid_previous(value: &str) -> bool {
    if value.is_empty() || value.starts_with('-') || !value.ends_with(".desktop") {
        return false;
    }
    if value.chars().any(char::is_control) {
        return false;
    }
    if value.starts_with('/') {
        return value.len() <= 4096;
    }
    value.len() <= 255
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'@' | b'+' | b'-'))
}

/// Read the record; a missing or malformed file is `Unanswered`.
#[must_use]
pub fn read_record(paths: &DesktopPaths) -> ManagerRecord {
    let Ok(fd) = sys::file::open_read(&paths.record_file()) else {
        return ManagerRecord::default();
    };
    let Ok(read) = sys::file::read_capped(&fd, RECORD_READ_MAX) else {
        return ManagerRecord::default();
    };
    if read.truncated {
        return ManagerRecord::default();
    }
    let Ok(text) = String::from_utf8(read.bytes) else {
        return ManagerRecord::default();
    };
    parse_record(&text)
}

/// Write one record atomically at mode `0600`.
///
/// # Errors
///
/// Return the failing syscall's text.
pub fn write_record(paths: &DesktopPaths, record: &ManagerRecord) -> Result<(), String> {
    let bytes = render_record(record);
    register::write_atomic_mode(&paths.record_file(), bytes.as_bytes(), rustix::fs::Mode::from_raw_mode(0o600))
}

/// Whether the desktop entry exists in any application directory.
#[must_use]
pub fn entry_installed(paths: &DesktopPaths) -> bool {
    let home = paths.home().unwrap_or_else(|| Path::new("/"));
    let dirs = AppDirs { data_home: paths.data_home(), home };
    desktop_path_with_data_dirs(dirs, &AppId::new(DESKTOP_ID), paths.data_dirs()).is_some()
}

/// The live folder handler, split by where its association came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveDefault {
    /// An explicit `mimeapps.list` or `defaults.list` association named it.
    Handler(String),
    /// Only a `mimeinfo.cache` fallback named it.
    Fallback(String),
    /// The tool succeeded and reported no handler.
    None,
    /// The probe could not run or failed.
    Unknown,
}

impl LiveDefault {
    /// The status text for the live handler.
    #[must_use]
    pub fn status_label(&self) -> String {
        match self {
            Self::Handler(handler) if !handler.is_empty() => handler.clone(),
            Self::Fallback(handler) if !handler.is_empty() => {
                format!("none (cache fallback: {handler}, not an explicit choice)")
            }
            Self::Handler(_) | Self::Fallback(_) | Self::None | Self::Unknown => "unknown".to_owned(),
        }
    }

    /// Whether tfm is the explicit, chosen default, never a cache fallback.
    fn is_explicit_tfm(&self) -> bool {
        matches!(self, Self::Handler(handler) if handler == DESKTOP_ID)
    }

    /// Whether tfm is the live handler from either an explicit choice or cache.
    fn is_tfm(&self) -> bool {
        matches!(self, Self::Handler(handler) | Self::Fallback(handler) if handler == DESKTOP_ID)
    }

    /// Whether the live explicit default is something else, or none is set.
    fn is_other_or_none(&self) -> bool {
        match self {
            Self::Handler(handler) => handler != DESKTOP_ID,
            Self::Fallback(_) | Self::None => true,
            Self::Unknown => false,
        }
    }
}

/// Handlers named by explicit `mimeapps.list` and `defaults.list` files.
///
/// The highest-priority file that names any handler wins. Config files are
/// checked in `XDG_CONFIG_HOME` then `XDG_CONFIG_DIRS`, each desktop-specific
/// file before its generic sibling. Data application files follow in the same
/// order before any cache fallback.
fn explicit_handlers(paths: &DesktopPaths) -> Vec<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let config_bases = std::iter::once(paths.config_home()).chain(paths.config_dirs().iter().map(PathBuf::as_path));
    for base in config_bases {
        for desktop in paths.desktops() {
            candidates.push(base.join(format!("{desktop}-mimeapps.list")));
        }
        candidates.push(base.join("mimeapps.list"));
    }
    let data_bases = std::iter::once(paths.data_home()).chain(paths.data_dirs().iter().map(PathBuf::as_path));
    for base in data_bases {
        let applications = base.join("applications");
        for desktop in paths.desktops() {
            candidates.push(applications.join(format!("{desktop}-mimeapps.list")));
        }
        candidates.push(applications.join("mimeapps.list"));
        for desktop in paths.desktops() {
            candidates.push(applications.join(format!("{desktop}-defaults.list")));
        }
        candidates.push(applications.join("defaults.list"));
    }
    for path in candidates {
        let handlers = parse_associations(&path, "[Default Applications]");
        if !handlers.is_empty() {
            return handlers;
        }
    }
    Vec::new()
}

/// Handlers named by `mimeinfo.cache` fallbacks in data-directory order.
fn cache_handlers(paths: &DesktopPaths) -> Vec<String> {
    let mut handlers = Vec::new();
    for base in std::iter::once(paths.data_home()).chain(paths.data_dirs().iter().map(PathBuf::as_path)) {
        let cache = base.join("applications").join("mimeinfo.cache");
        for handler in parse_associations(&cache, "[MIME Cache]") {
            if !handlers.contains(&handler) {
                handlers.push(handler);
            }
        }
    }
    handlers
}

fn parse_associations(path: &Path, section: &str) -> Vec<String> {
    let Ok(fd) = sys::file::open_read(path) else {
        return Vec::new();
    };
    let Ok(read) = sys::file::read_to_string_capped(&fd, MIMEAPPS_READ_MAX) else {
        return Vec::new();
    };
    if read.truncated {
        return Vec::new();
    }
    let mut in_section = false;
    let prefix = format!("{DIRECTORY_MIME}=");
    let mut handlers = Vec::new();
    for line in read.text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == section;
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(value) = line.strip_prefix(&prefix) else {
            continue;
        };
        for handler in value.split(';').map(str::trim).filter(|entry| !entry.is_empty()) {
            if !handlers.iter().any(|known| known == handler) {
                handlers.push(handler.to_owned());
            }
        }
    }
    handlers
}

/// Resolve one explicit default, or the first cache fallback in order.
fn resolve_default(paths: &DesktopPaths) -> LiveDefault {
    if let Some(handler) = explicit_handlers(paths).into_iter().next() {
        return LiveDefault::Handler(handler);
    }
    if let Some(handler) = cache_handlers(paths).into_iter().next() {
        return LiveDefault::Fallback(handler);
    }
    LiveDefault::None
}

/// Resolve the explicit default when one exists, otherwise a cache fallback.
///
/// The `xdg-mime` runner remains the last fallback for an environment without
/// readable association files, and it is treated as an explicit handler.
fn resolve_live(paths: &DesktopPaths, runner: &UpdateRunner) -> LiveDefault {
    let live = resolve_default(paths);
    match &live {
        LiveDefault::Handler(_) | LiveDefault::Fallback(_) | LiveDefault::Unknown => live,
        LiveDefault::None => probe_xdg_mime(runner).unwrap_or(LiveDefault::Unknown),
    }
}

/// The first real non-tfm fallback handler, used to restore a cache default.
fn fallback_previous(paths: &DesktopPaths) -> Option<String> {
    cache_handlers(paths).into_iter().find(|handler| handler != DESKTOP_ID && valid_previous(handler))
}

/// Ask `xdg-mime` when the explicit files and caches are both silent.
fn probe_xdg_mime(runner: &UpdateRunner) -> Option<LiveDefault> {
    let request = CommandRequest::new(
        "xdg-mime",
        vec![
            std::ffi::OsString::from("query"),
            std::ffi::OsString::from("default"),
            std::ffi::OsString::from(DIRECTORY_MIME),
        ],
    )
    .with_timeout(MIME_TIMEOUT);
    match runner.run_command(&request) {
        Ok(output) if output.succeeded() => {
            let text = String::from_utf8_lossy(output.stdout()).trim().to_owned();
            if text.is_empty() { Some(LiveDefault::None) } else { Some(LiveDefault::Handler(text)) }
        }
        Ok(_) | Err(_) => None,
    }
}

fn failure_text(output: &CommandOutput) -> String {
    let stderr = String::from_utf8_lossy(output.stderr()).trim().to_owned();
    if stderr.is_empty() {
        match output.code() {
            Some(code) => format!("exit {code}"),
            None => "unknown failure".to_owned(),
        }
    } else {
        stderr
    }
}

fn run_default(runner: &UpdateRunner, handler: &str) -> Result<(), String> {
    let request = CommandRequest::new(
        "xdg-mime",
        vec![
            std::ffi::OsString::from("default"),
            std::ffi::OsString::from(handler),
            std::ffi::OsString::from(DIRECTORY_MIME),
        ],
    )
    .with_timeout(MIME_TIMEOUT);
    match runner.run_command(&request) {
        Ok(output) if output.succeeded() => Ok(()),
        Ok(output) => Err(failure_text(&output)),
        Err(reason) => Err(reason),
    }
}

/// Whether the startup prompt should offer tfm as the default manager.
///
/// Only an explicit tfm default suppresses the prompt. A cache fallback that
/// merely lists tfm is not an explicit user choice.
#[must_use]
pub fn should_offer(record: &ManagerRecord, entry_installed: bool, live: &LiveDefault) -> bool {
    if !entry_installed || live.is_explicit_tfm() {
        return false;
    }
    matches!(record.answer(), Answer::Unanswered | Answer::Accepted)
}

/// Run the boot check for one environment and runner.
#[must_use]
pub fn prompt_offer(environment: &DesktopEnvironment, runner: &UpdateRunner) -> bool {
    let Ok(paths) = environment.resolve() else {
        return false;
    };
    should_offer(&read_record(&paths), entry_installed(&paths), &resolve_live(&paths, runner))
}

/// The outcome of a successful `set`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetOutcome {
    /// The success sentence.
    pub message: String,
    /// A warning from the activator half, without hiding the MIME success.
    pub activator_warning: Option<String>,
}

/// The result of one boot-prompt answer job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAnswerResult {
    /// Yes ran the complete set.
    Accepted(Result<SetOutcome, String>),
    /// No recorded the declined answer.
    Declined(Result<(), String>),
}

fn record_answer(paths: &DesktopPaths, answer: Answer) -> Result<(), String> {
    let previous = read_record(paths).previous;
    write_record(paths, &ManagerRecord::new(answer, previous))
}

/// Make tfm the default folder handler and install its activator.
///
/// # Errors
///
/// Return the failure sentence; the failure is also recorded as `Failed`.
pub fn set_default(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> Result<SetOutcome, String> {
    let existing = read_record(paths);
    if !entry_installed(paths) {
        let _ = record_answer(paths, Answer::Failed);
        return Err("tfm.desktop isn't installed · reinstall tfm".to_owned());
    }
    let live = resolve_live(paths, runner);
    let previous = match &live {
        LiveDefault::Handler(handler) | LiveDefault::Fallback(handler)
            if handler != DESKTOP_ID && valid_previous(handler) =>
        {
            Some(handler.clone())
        }
        LiveDefault::Handler(_) => existing.previous().map(str::to_owned).or_else(|| fallback_previous(paths)),
        LiveDefault::Fallback(_) | LiveDefault::None | LiveDefault::Unknown => {
            fallback_previous(paths).or_else(|| existing.previous().map(str::to_owned))
        }
    };
    if let Err(reason) = run_default(runner, DESKTOP_ID) {
        let _ = write_record(paths, &ManagerRecord::new(Answer::Failed, existing.previous().map(str::to_owned)));
        return Err(format!("Couldn't set tfm as the default file manager · {reason}"));
    }
    let activator_warning = register::install_service(paths, executable, runner).err();
    write_record(paths, &ManagerRecord::new(Answer::Accepted, previous))?;
    Ok(SetOutcome { message: "tfm is now the default file manager".to_owned(), activator_warning })
}

/// Restore the saved previous default handler and remove tfm's activator.
///
/// # Errors
///
/// Return the failure sentence when no usable previous handler exists, the
/// restore command fails, or the owned activator cannot be removed.
pub fn unset_default(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> Result<String, String> {
    let record = read_record(paths);
    let fallback = resolve_live(paths, runner).is_tfm().then(|| fallback_previous(paths)).flatten();
    let previous = record.previous().map(str::to_owned).or(fallback);
    let Some(previous) = previous else {
        return Err("No previous file manager recorded · unchanged".to_owned());
    };
    if !valid_previous(&previous) {
        return Err("Previous file manager unsafe · unchanged".to_owned());
    }
    if let Err(reason) = run_default(runner, &previous) {
        return Err(format!("Couldn't restore {previous} · {reason}"));
    }
    if remove_owned_service(paths, executable)?.is_some() {
        register::refresh_caches(paths, runner);
    }
    write_record(paths, &ManagerRecord::new(Answer::Declined, Some(previous.clone())))?;
    Ok(format!("{previous} is the default file manager again"))
}

/// Clear only the answer so the prompt asks again, keeping the previous handler.
///
/// # Errors
///
/// Return the record write failure.
pub fn forget_answer(paths: &DesktopPaths) -> Result<(), String> {
    let previous = read_record(paths).previous;
    write_record(paths, &ManagerRecord::new(Answer::Unanswered, previous))
}

/// Whether a service body is tfm's activator.
#[must_use]
pub fn service_owned(bytes: &[u8], executable: &Path) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    if has_marker(text, "[D-BUS Service]") || text == build_service_entry(executable) {
        return true;
    }
    let mut name = false;
    let mut exec = false;
    for line in text.lines() {
        let line = line.trim();
        if line == "Name=org.freedesktop.FileManager1" {
            name = true;
        }
        if let Some(value) = line.strip_prefix("Exec=")
            && value.contains("--filemanager-service")
        {
            exec = true;
        }
    }
    name && exec
}

/// Remove tfm's owned activator, leaving a foreign file alone.
///
/// # Errors
///
/// Return an owned file removal failure.
pub fn remove_owned_service(paths: &DesktopPaths, executable: &Path) -> Result<Option<PathBuf>, String> {
    let path = paths.service_file();
    match register::remove_if_owned(&path, &|bytes| service_owned(bytes, executable)) {
        register::RemoveOutcome::Removed => Ok(Some(path)),
        register::RemoveOutcome::Missing | register::RemoveOutcome::Foreign => Ok(None),
        register::RemoveOutcome::Failed(reason) => Err(format!("couldn't remove {}: {reason}", path.display())),
    }
}

/// Install the `FileManager1` activator independently of the MIME default.
///
/// # Errors
///
/// Return a write failure.
pub fn service_install(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> Result<String, String> {
    let (path, _) = register::install_service(paths, executable, runner)?;
    Ok(format!(
        "FileManager1 service installed; browsers' \"show in folder\" now activates {}\nnote: a running owner (nautilus) keeps the name until it exits",
        path.display()
    ))
}

/// Remove the `FileManager1` activator when it is tfm's.
///
/// # Errors
///
/// Return a removal failure.
pub fn service_remove(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> Result<String, String> {
    let path = paths.service_file();
    let exists = sys::stat::lstat(&path).is_ok();
    if let Some(removed) = remove_owned_service(paths, executable)? {
        register::refresh_caches(paths, runner);
        Ok(format!("FileManager1 service removed: {}", removed.display()))
    } else if exists {
        Ok(format!("FileManager1 service file is not owned; left alone: {}", path.display()))
    } else {
        Ok("FileManager1 service removed".to_owned())
    }
}

/// The result of one boot-prompt answer job for an environment.
#[must_use]
pub fn answer_prompt(
    environment: &DesktopEnvironment,
    executable: &Path,
    runner: &UpdateRunner,
    accepted: bool,
) -> PromptAnswerResult {
    let paths = match environment.resolve() {
        Ok(paths) => paths,
        Err(error) => {
            return if accepted {
                PromptAnswerResult::Accepted(Err(error.to_string()))
            } else {
                PromptAnswerResult::Declined(Err(error.to_string()))
            };
        }
    };
    if accepted {
        PromptAnswerResult::Accepted(set_default(&paths, executable, runner))
    } else {
        PromptAnswerResult::Declined(record_answer(&paths, Answer::Declined))
    }
}

/// Build the status report; it never fails.
#[must_use]
pub fn status_report(paths: &DesktopPaths, runner: &UpdateRunner, name_owned: NameOwned) -> String {
    let live = resolve_live(paths, runner);
    let record = read_record(paths);
    let entry = entry_installed(paths);
    let service = sys::stat::lstat(&paths.service_file()).is_ok();
    let mut lines = vec![
        format!("default file manager for folders: {}", live.status_label()),
        format!("recorded answer: {}", record.answer().status_label()),
        if entry { "desktop entry: installed".to_owned() } else { "desktop entry: MISSING (reinstall tfm)".to_owned() },
        if service {
            "service file: installed".to_owned()
        } else {
            "service file: missing (run service-install)".to_owned()
        },
        format!("name owned: {}", name_owned.label()),
    ];
    if record.answer() == Answer::Accepted && live.is_other_or_none() {
        lines.push(
            "note: recorded \"yes\" is not in effect; run 'tfm default-filemanager set' or pick Yes again".to_owned(),
        );
    }
    if record.answer() == Answer::Failed {
        lines.push(
            "note: the last attempt to make tfm the default failed; run 'tfm default-filemanager set' to retry"
                .to_owned(),
        );
    }
    if service && name_owned == NameOwned::Free {
        lines.push("hint: quit the current owner (nautilus?) so tfm can hold the name".to_owned());
    }
    lines.join("\n")
}

/// Restore a live tfm default, remove owned artifacts, and clear the record.
#[must_use]
pub fn uninstall(paths: &DesktopPaths, executable: &Path, runner: &UpdateRunner) -> RemovalReport {
    let record = read_record(paths);
    let live = resolve_live(paths, runner);
    let mut report = RemovalReport::default();
    if live.is_tfm()
        && let Some(previous) = record.previous().filter(|value| valid_previous(value))
        && let Err(reason) = run_default(runner, previous)
    {
        report.failures.push(format!("couldn't restore {previous}: {reason}"));
    }
    let artifacts = register::remove_artifacts(paths, executable, runner);
    report.removed.extend(artifacts.removed);
    report.failures.extend(artifacts.failures);
    if let Err(reason) = remove_record(paths) {
        report.failures.push(reason);
    }
    report
}

fn remove_record(paths: &DesktopPaths) -> Result<(), String> {
    let path = paths.record_file();
    let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) else {
        return Ok(());
    };
    let Some(name) = path.file_name() else {
        return Ok(());
    };
    match sys::dir::open_dir(parent) {
        Ok(dirfd) => match sys::dir::remove_file_at(&dirfd, Path::new(name)) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
            Err(error) => Err(format!("couldn't remove {}: {error}", path.display())),
        },
        Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(format!("couldn't open {}: {error}", parent.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Answer, LiveDefault, ManagerRecord, PromptAnswerResult, answer_prompt, entry_installed, forget_answer,
        parse_record, prompt_offer, read_record, remove_owned_service, render_record, resolve_live, service_install,
        service_owned, service_remove, set_default, should_offer, status_report, uninstall, unset_default,
        valid_previous, write_record,
    };
    use crate::desktop::entry::{DESKTOP_ID, DesktopEnvironment, DesktopPaths};
    use crate::desktop::service::NameOwned;
    use crate::update::run::{CommandOutput, CommandRequest, UpdateRunner};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Tree {
        root: PathBuf,
        env: DesktopEnvironment,
    }

    impl Tree {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "tfm-manager-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("root");
            let env = DesktopEnvironment {
                xdg_data_home: Some(root.join("data")),
                xdg_state_home: Some(root.join("state")),
                xdg_config_home: Some(root.join("config")),
                xdg_data_dirs: Some(root.join("system-data").into_os_string()),
                xdg_config_dirs: Some(root.join("system-config").into_os_string()),
                current_desktop: None,
                home: Some(root.join("home")),
            };
            Self { root, env }
        }

        fn paths(&self) -> DesktopPaths {
            self.env.resolve().expect("paths")
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn runner_with(
        closure: impl Fn(&[String]) -> Result<CommandOutput, String> + Send + Sync + 'static,
    ) -> UpdateRunner {
        UpdateRunner::with(move |request: &CommandRequest| {
            let mut words = vec![request.program().to_owned()];
            words.extend(request.args().iter().map(|arg| arg.to_string_lossy().into_owned()));
            closure(&words)
        })
    }

    fn ok_runner() -> UpdateRunner {
        runner_with(|_| Ok(CommandOutput::success(Vec::new())))
    }

    fn live_runner(handler: &str) -> UpdateRunner {
        let output = format!("{handler}\n");
        runner_with(move |words| {
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(output.clone().into_bytes()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        })
    }

    fn install_entry(paths: &DesktopPaths) {
        std::fs::create_dir_all(paths.applications_dir()).expect("apps");
        std::fs::write(paths.desktop_entry(), "[Desktop Entry]\nName=tfm\nX-Tfm-Managed=true\n").expect("entry");
    }

    fn write_mimeapps(paths: &DesktopPaths, body: &str) {
        std::fs::create_dir_all(paths.config_home()).expect("config home");
        std::fs::write(paths.mimeapps_list(), body).expect("mimeapps");
    }

    fn write_cache(paths: &DesktopPaths, body: &str) {
        std::fs::create_dir_all(paths.applications_dir()).expect("user apps");
        std::fs::write(paths.applications_dir().join("mimeinfo.cache"), body).expect("cache");
    }

    fn write_defaults(base: &Path, body: &str) {
        let applications = base.join("applications");
        std::fs::create_dir_all(&applications).expect("system apps");
        std::fs::write(applications.join("defaults.list"), body).expect("defaults");
    }

    fn write_system_cache(paths: &DesktopPaths, body: &str) {
        let base = paths.data_dirs().first().expect("system data dir");
        let applications = base.join("applications");
        std::fs::create_dir_all(&applications).expect("system apps");
        std::fs::write(applications.join("mimeinfo.cache"), body).expect("system cache");
    }

    #[test]
    fn record_round_trips_and_malformed_content_degrades() {
        let record = ManagerRecord::new(Answer::Accepted, Some("org.gnome.Nautilus.desktop".to_owned()));
        let text = render_record(&record);
        assert_eq!(text, r#"{"version":1,"answer":"yes","previous":"org.gnome.Nautilus.desktop"}"#);
        assert_eq!(parse_record(&text), record);
        assert_eq!(parse_record("not json"), ManagerRecord::default());
        assert_eq!(parse_record(r#"{"version":2,"answer":"yes"}"#), ManagerRecord::default());
        assert_eq!(
            parse_record(r#"{"version":1,"answer":"yes","previous":"-dash"}"#),
            ManagerRecord::new(Answer::Accepted, None),
            "an invalid previous is dropped"
        );
    }

    #[test]
    fn previous_validation_accepts_ids_and_absolute_paths_only() {
        assert!(valid_previous("org.gnome.Nautilus.desktop"));
        assert!(valid_previous("/usr/share/applications/nautilus.desktop"));
        assert!(valid_previous("/home/u/a b/c.desktop"));
        assert!(!valid_previous(""));
        assert!(!valid_previous("-bad.desktop"));
        assert!(!valid_previous("not-a-desktop"));
        assert!(!valid_previous("org/a.desktop"));
        assert!(!valid_previous("bad\tname.desktop"));
        assert!(!valid_previous("relative/thing.desktop"));
    }

    #[test]
    fn record_writes_at_0600_and_reads_back() {
        let tree = Tree::new("record");
        let paths = tree.paths();
        let record = ManagerRecord::new(Answer::Declined, Some("nautilus.desktop".to_owned()));
        write_record(&paths, &record).expect("write");
        let mode = std::fs::metadata(paths.record_file()).expect("stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(read_record(&paths), record);
    }

    #[test]
    fn forget_keeps_the_previous_handler_and_clears_the_answer() {
        let tree = Tree::new("forget");
        let paths = tree.paths();
        write_record(&paths, &ManagerRecord::new(Answer::Accepted, Some("nautilus.desktop".to_owned())))
            .expect("write");
        forget_answer(&paths).expect("forget");
        let record = read_record(&paths);
        assert_eq!(record.answer(), Answer::Unanswered);
        assert_eq!(record.previous(), Some("nautilus.desktop"));
    }

    #[test]
    fn set_requires_the_entry_and_records_failed() {
        let tree = Tree::new("set-missing");
        let paths = tree.paths();
        let result = set_default(&paths, Path::new("/bin/tfm"), &ok_runner());
        assert!(result.is_err());
        assert_eq!(read_record(&paths).answer(), Answer::Failed);
    }

    #[test]
    fn set_records_the_previous_handler_and_installs_the_activator() {
        let tree = Tree::new("set");
        let paths = tree.paths();
        install_entry(&paths);
        let calls = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let recorded = Arc::clone(&calls);
        let runner = runner_with(move |words| {
            recorded.lock().expect("record").push(words.to_vec());
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(b"org.gnome.Nautilus.desktop\n".to_vec()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        });
        let outcome = set_default(&paths, Path::new("/bin/tfm"), &runner).expect("set");
        assert_eq!(outcome.message, "tfm is now the default file manager");
        assert!(outcome.activator_warning.is_none());
        let record = read_record(&paths);
        assert_eq!(record.answer(), Answer::Accepted);
        assert_eq!(record.previous(), Some("org.gnome.Nautilus.desktop"));
        assert!(paths.service_file().exists());
        let calls = calls.lock().expect("record");
        assert!(calls.iter().any(|words| words == &["xdg-mime", "default", DESKTOP_ID, "inode/directory"]));
    }

    #[test]
    fn set_never_stashes_tfm_itself_as_previous() {
        let tree = Tree::new("set-self");
        let paths = tree.paths();
        install_entry(&paths);
        write_record(&paths, &ManagerRecord::new(Answer::Accepted, Some("nautilus.desktop".to_owned())))
            .expect("write");
        let outcome = set_default(&paths, Path::new("/bin/tfm"), &live_runner(DESKTOP_ID)).expect("set");
        assert!(outcome.activator_warning.is_none());
        assert_eq!(read_record(&paths).previous(), Some("nautilus.desktop"));
    }

    #[test]
    fn a_failed_mime_command_records_failed() {
        let tree = Tree::new("set-fail");
        let paths = tree.paths();
        install_entry(&paths);
        let runner = runner_with(|words| {
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(b"nautilus.desktop\n".to_vec()))
            } else {
                Ok(CommandOutput::failure(Some(3), "mime refused"))
            }
        });
        assert_eq!(
            set_default(&paths, Path::new("/bin/tfm"), &runner),
            Err("Couldn't set tfm as the default file manager · mime refused".to_owned())
        );
        assert_eq!(read_record(&paths).answer(), Answer::Failed);
    }

    #[test]
    fn an_activator_failure_is_a_warning_after_a_successful_mime_change() {
        let tree = Tree::new("set-warning");
        let paths = tree.paths();
        install_entry(&paths);
        std::fs::create_dir_all(paths.service_file()).expect("directory blocks the file write");
        let runner = live_runner("nautilus.desktop");
        let outcome = set_default(&paths, Path::new("/bin/tfm"), &runner).expect("set");
        assert!(outcome.activator_warning.is_some());
        assert_eq!(read_record(&paths).answer(), Answer::Accepted);
    }

    #[test]
    fn unset_restores_previous_removes_service_and_records_declined() {
        let tree = Tree::new("unset");
        let paths = tree.paths();
        install_entry(&paths);
        let calls = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let recorded = Arc::clone(&calls);
        let runner = runner_with(move |words| {
            recorded.lock().expect("record").push(words.to_vec());
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(b"nautilus.desktop\n".to_vec()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        });
        set_default(&paths, Path::new("/bin/tfm"), &runner).expect("set");
        let message = unset_default(&paths, Path::new("/bin/tfm"), &runner).expect("unset");
        assert_eq!(message, "nautilus.desktop is the default file manager again");
        assert!(!paths.service_file().exists());
        assert_eq!(read_record(&paths).answer(), Answer::Declined);
        let calls = calls.lock().expect("record");
        assert!(calls.iter().any(|words| words == &["xdg-mime", "default", "nautilus.desktop", "inode/directory"]));
    }

    #[test]
    fn unset_without_a_previous_handler_fails() {
        let tree = Tree::new("unset-missing");
        let paths = tree.paths();
        let error = unset_default(&paths, Path::new("/bin/tfm"), &ok_runner()).expect_err("missing previous");
        assert_eq!(error, "No previous file manager recorded · unchanged");
    }

    #[test]
    fn service_install_and_remove_are_ownership_guarded() {
        let tree = Tree::new("service");
        let paths = tree.paths();
        let runner = ok_runner();
        let exe = Path::new("/bin/tfm");
        service_install(&paths, exe, &runner).expect("install");
        assert!(service_owned(&std::fs::read(paths.service_file()).expect("bytes"), exe));
        service_remove(&paths, exe, &runner).expect("remove");
        assert!(!paths.service_file().exists());

        std::fs::create_dir_all(paths.service_file().parent().expect("parent")).expect("services dir");
        std::fs::write(
            paths.service_file(),
            "[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec=/usr/bin/nautilus --gapplication-service\n",
        )
        .expect("foreign");
        let message = service_remove(&paths, exe, &runner).expect("remove foreign");
        assert!(message.contains("left alone"));
        assert!(paths.service_file().exists());
        assert!(remove_owned_service(&paths, exe).expect("foreign is not removed").is_none());
    }

    #[test]
    fn offer_rules_cover_every_answer_and_live_state() {
        let accepted = ManagerRecord::new(Answer::Accepted, Some("nautilus.desktop".to_owned()));
        let declined = ManagerRecord::new(Answer::Declined, None);
        let failed = ManagerRecord::new(Answer::Failed, None);
        let unanswered = ManagerRecord::default();
        let other = LiveDefault::Handler("nautilus.desktop".to_owned());
        let tfm = LiveDefault::Handler(DESKTOP_ID.to_owned());
        let cache_tfm = LiveDefault::Fallback(DESKTOP_ID.to_owned());
        assert!(should_offer(&unanswered, true, &other));
        assert!(should_offer(&accepted, true, &other), "stale accepted asks again");
        assert!(!should_offer(&declined, true, &other));
        assert!(!should_offer(&failed, true, &other));
        assert!(!should_offer(&unanswered, false, &other), "entry missing is silent");
        assert!(!should_offer(&unanswered, true, &tfm), "already explicit tfm is silent");
        assert!(should_offer(&unanswered, true, &cache_tfm), "a cache-only tfm does not suppress the offer");
    }

    #[test]
    fn cache_only_tfm_is_not_an_explicit_default_and_does_not_suppress_the_offer() {
        let tree = Tree::new("cache-only");
        let paths = tree.paths();
        install_entry(&paths);
        write_cache(&paths, "[MIME Cache]\ninode/directory=tfm.desktop;\n");
        write_mimeapps(&paths, "[Default Applications]\nx-scheme-handler/http=zen.desktop\n");
        write_system_cache(&paths, "[MIME Cache]\ninode/directory=elio.desktop;kitty-open.desktop;\n");
        let runner = live_runner(DESKTOP_ID);
        assert_eq!(
            resolve_live(&paths, &runner),
            LiveDefault::Fallback(DESKTOP_ID.to_owned()),
            "only the cache lists tfm"
        );
        assert!(prompt_offer(&tree.env, &runner), "cache-only tfm must not suppress the prompt");
        let report = status_report(&paths, &runner, NameOwned::Free);
        assert!(
            report.contains(
                "default file manager for folders: none (cache fallback: tfm.desktop, not an explicit choice)"
            ),
            "{report}"
        );
        assert!(!report.contains("default file manager for folders: tfm.desktop\n"), "{report}");
        write_record(&paths, &ManagerRecord::new(Answer::Accepted, None)).expect("write");
        assert!(prompt_offer(&tree.env, &runner), "a stale accepted record still offers over a cache fallback");
        let message = unset_default(&paths, Path::new("/bin/tfm"), &runner).expect("unset restores the fallback");
        assert_eq!(message, "elio.desktop is the default file manager again");
    }

    #[test]
    fn set_records_the_real_system_cache_fallback_and_unset_restores_it() {
        let tree = Tree::new("cache-set");
        let paths = tree.paths();
        install_entry(&paths);
        write_cache(&paths, "[MIME Cache]\ninode/directory=tfm.desktop;\n");
        write_system_cache(&paths, "[MIME Cache]\ninode/directory=elio.desktop;kitty-open.desktop;\n");
        let calls = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let recorded = Arc::clone(&calls);
        let runner = runner_with(move |words| {
            recorded.lock().expect("record").push(words.to_vec());
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(b"tfm.desktop\n".to_vec()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        });
        set_default(&paths, Path::new("/bin/tfm"), &runner).expect("set");
        assert_eq!(read_record(&paths).previous(), Some("elio.desktop"), "stashes the real fallback");
        let message = unset_default(&paths, Path::new("/bin/tfm"), &runner).expect("unset");
        assert_eq!(message, "elio.desktop is the default file manager again");
        let calls = calls.lock().expect("record");
        assert!(calls.iter().any(|words| words == &["xdg-mime", "default", "tfm.desktop", "inode/directory"]));
        assert!(calls.iter().any(|words| words == &["xdg-mime", "default", "elio.desktop", "inode/directory"]));
    }

    #[test]
    fn explicit_mimeapps_defaults_outrank_cache_fallbacks() {
        let tree = Tree::new("explicit");
        let paths = tree.paths();
        install_entry(&paths);
        write_cache(&paths, "[MIME Cache]\ninode/directory=elio.desktop;\n");
        write_mimeapps(&paths, "[Default Applications]\ninode/directory=tfm.desktop\n");
        assert_eq!(resolve_live(&paths, &ok_runner()), LiveDefault::Handler(DESKTOP_ID.to_owned()));
        assert!(!prompt_offer(&tree.env, &ok_runner()), "explicit tfm suppresses the prompt");

        write_mimeapps(&paths, "[Default Applications]\ninode/directory=nautilus.desktop;\n");
        assert_eq!(resolve_live(&paths, &ok_runner()), LiveDefault::Handler("nautilus.desktop".to_owned()));
        assert!(prompt_offer(&tree.env, &ok_runner()), "another explicit default still offers");

        write_mimeapps(&paths, "[Default Applications]\nx-scheme-handler/http=zen.desktop\n");
        assert_eq!(
            resolve_live(&paths, &ok_runner()),
            LiveDefault::Fallback("elio.desktop".to_owned()),
            "a file without a directory default falls back to the cache"
        );
    }

    #[test]
    fn defaults_list_participates_in_explicit_defaults_before_the_cache() {
        let tree = Tree::new("defaults-list");
        let paths = tree.paths();
        install_entry(&paths);
        write_cache(&paths, "[MIME Cache]\ninode/directory=elio.desktop;\n");
        let system = paths.data_dirs().first().expect("system data dir").clone();
        write_defaults(&system, "[Default Applications]\ninode/directory=nautilus.desktop;\n");
        assert_eq!(resolve_live(&paths, &ok_runner()), LiveDefault::Handler("nautilus.desktop".to_owned()));
    }

    #[test]
    fn desktop_specific_mimeapps_precedes_the_generic_file() {
        let tree = Tree::new("desktop-specific");
        let paths = tree.paths();
        install_entry(&paths);
        write_mimeapps(&paths, "[Default Applications]\ninode/directory=tfm.desktop\n");
        std::fs::write(
            paths.config_home().join("gnome-mimeapps.list"),
            "[Default Applications]\ninode/directory=nautilus.desktop\n",
        )
        .expect("desktop mimeapps");
        let mut env = tree.env.clone();
        env.current_desktop = Some(std::ffi::OsString::from("GNOME"));
        let paths = env.resolve().expect("paths");
        assert_eq!(resolve_live(&paths, &ok_runner()), LiveDefault::Handler("nautilus.desktop".to_owned()));
        assert!(prompt_offer(&env, &ok_runner()), "the desktop file wins and still offers");
    }

    #[test]
    fn prompt_offer_reads_the_injected_tree_not_the_real_one() {
        let tree = Tree::new("offer");
        let paths = tree.paths();
        let other = live_runner("nautilus.desktop");
        assert!(!prompt_offer(&tree.env, &other), "entry missing");
        install_entry(&paths);
        assert!(prompt_offer(&tree.env, &other), "unanswered offers");
        write_record(&paths, &ManagerRecord::new(Answer::Declined, None)).expect("write");
        assert!(!prompt_offer(&tree.env, &other), "declined is silent");
        write_record(&paths, &ManagerRecord::new(Answer::Accepted, None)).expect("write");
        assert!(!prompt_offer(&tree.env, &live_runner(DESKTOP_ID)), "live tfm is silent");
        assert!(prompt_offer(&tree.env, &other), "stale accepted asks again");
    }

    #[test]
    fn answer_prompt_yes_sets_and_no_records_declined() {
        let tree = Tree::new("answer");
        let paths = tree.paths();
        install_entry(&paths);
        let runner = live_runner("nautilus.desktop");
        let accepted = answer_prompt(&tree.env, Path::new("/bin/tfm"), &runner, true);
        match accepted {
            PromptAnswerResult::Accepted(Ok(outcome)) => {
                assert_eq!(outcome.message, "tfm is now the default file manager");
            }
            other => panic!("expected accepted success, got {other:?}"),
        }
        assert_eq!(read_record(&paths).answer(), Answer::Accepted);
        let declined = answer_prompt(&tree.env, Path::new("/bin/tfm"), &runner, false);
        assert_eq!(declined, PromptAnswerResult::Declined(Ok(())));
        assert_eq!(read_record(&paths).answer(), Answer::Declined);
    }

    #[test]
    fn status_prints_every_field_and_the_stale_and_failed_notes() {
        let tree = Tree::new("status");
        let paths = tree.paths();
        install_entry(&paths);
        write_record(&paths, &ManagerRecord::new(Answer::Accepted, Some("nautilus.desktop".to_owned())))
            .expect("write");
        let report = status_report(&paths, &live_runner("other.desktop"), NameOwned::Free);
        assert!(report.contains("default file manager for folders: other.desktop"));
        assert!(report.contains("recorded answer: yes"));
        assert!(report.contains("desktop entry: installed"));
        assert!(report.contains("service file: missing"));
        assert!(report.contains("name owned: no"));
        assert!(report.contains("recorded \"yes\" is not in effect"));

        write_record(&paths, &ManagerRecord::new(Answer::Failed, None)).expect("write");
        let failed = status_report(&paths, &live_runner("other.desktop"), NameOwned::Unknown);
        assert!(failed.contains("recorded answer: failed"));
        assert!(failed.contains("last attempt to make tfm the default failed"));
        assert!(failed.contains("name owned: unknown"));
    }

    #[test]
    fn uninstall_restores_live_tfm_removes_owned_files_and_clears_the_record() {
        let tree = Tree::new("uninstall");
        let paths = tree.paths();
        install_entry(&paths);
        let calls = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let recorded = Arc::clone(&calls);
        let runner = runner_with(move |words| {
            recorded.lock().expect("record").push(words.to_vec());
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(b"tfm.desktop\n".to_vec()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        });
        write_record(&paths, &ManagerRecord::new(Answer::Accepted, Some("nautilus.desktop".to_owned())))
            .expect("write");
        service_install(&paths, Path::new("/bin/tfm"), &runner).expect("service");
        let report = uninstall(&paths, Path::new("/bin/tfm"), &runner);
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(!paths.desktop_entry().exists());
        assert!(!paths.service_file().exists());
        assert!(!paths.record_file().exists());
        let calls = calls.lock().expect("record");
        assert!(calls.iter().any(|words| words == &["xdg-mime", "default", "nautilus.desktop", "inode/directory"]));
    }

    #[test]
    fn entry_presence_checks_extra_xdg_data_dirs() {
        let tree = Tree::new("entry-dirs");
        let extra = tree.root.join("extra");
        std::fs::create_dir_all(extra.join("applications")).expect("extra apps");
        std::fs::write(extra.join("applications").join(DESKTOP_ID), "[Desktop Entry]\nName=tfm\n").expect("entry");
        let mut env = tree.env.clone();
        env.xdg_data_dirs = Some(extra.into_os_string());
        let paths = env.resolve().expect("paths");
        assert!(entry_installed(&paths));
    }
}
