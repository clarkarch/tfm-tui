//! One diagnostic sink for the log file and the `OpenTUI` console overlay.
//!
//! ## States
//!
//! [`Sink`] owns one [`Level`] and one `Target`:
//!
//! - `Target::Disabled`: nothing is open. This is the initial state and the
//!   state at `Level::Off`.
//! - `Target::File { file }`: one append descriptor is open.
//! - `Target::Unavailable { reason }`: the open failed once, so later lines
//!   never retry it.
//!
//! ## Events
//!
//! - `Configure { level, path }`: startup sets both at once.
//! - `SetLevel(level)`: a settings change. It opens the file on the first move
//!   out of `Off` and closes it at `Off`.
//! - `Write { level, tag, message }`: one entry.
//!
//! ## Invariants
//!
//! - At most one file descriptor is open.
//! - [`Level`] alone decides whether an entry is kept.
//! - An allowed entry always reaches the console, and reaches the file only
//!   while the target is `File`.
//! - Open and write failures never panic and are reported once, by moving to
//!   `Unavailable`.
//!
//! The global `SINK` is the one shared instance: every thread and the panic
//! hook must reach it, and each lock covers one entry.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub mod file;
pub mod line;

/// How much detail the sink keeps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Level {
    /// Keep nothing.
    #[default]
    Off,
    /// Keep errors.
    Error,
    /// Keep warnings and errors.
    Warn,
    /// Keep information, warnings, and errors.
    Info,
    /// Keep everything.
    Debug,
}

impl Level {
    /// Whether an entry at `entry` passes this level.
    ///
    /// The match is exhaustive over the entry level, so a new level cannot
    /// compare wrong through a numeric cast.
    #[must_use]
    pub const fn allows(self, entry: Self) -> bool {
        match entry {
            Self::Off => false,
            Self::Error => !matches!(self, Self::Off),
            Self::Warn => matches!(self, Self::Warn | Self::Info | Self::Debug),
            Self::Info => matches!(self, Self::Info | Self::Debug),
            Self::Debug => matches!(self, Self::Debug),
        }
    }

    /// Parse a stable level name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "off" => Some(Self::Off),
            "error" => Some(Self::Error),
            "warn" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            _ => None,
        }
    }

    /// The stable name of this level.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }

    /// The short label shown in one formatted line.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Error => "Error",
            Self::Warn => "Warn",
            Self::Info => "Info",
            Self::Debug => "Debug",
        }
    }
}

/// The open file, or why there is none.
#[derive(Debug)]
enum Target {
    /// No file was requested, or the level is `Off`.
    Disabled,
    /// One open append descriptor.
    File {
        /// The open file.
        file: file::LogFile,
    },
    /// The open failed once; later lines do not retry it.
    Unavailable {
        /// The failure that closed the target.
        reason: file::OpenError,
    },
}

/// The one owner of the level and the file target.
#[derive(Debug)]
pub struct Sink {
    level: Level,
    target: Target,
}

impl Default for Sink {
    fn default() -> Self {
        Self::new()
    }
}

impl Sink {
    /// A sink that keeps nothing and opens nothing.
    #[must_use]
    pub const fn new() -> Self {
        Self { level: Level::Off, target: Target::Disabled }
    }

    /// The current level.
    #[must_use]
    pub const fn level(&self) -> Level {
        self.level
    }

    /// The `Configure` event: set the level and open the file when the level
    /// is not `Off`.
    pub fn configure(&mut self, level: Level, path: Option<&file::LogPath>) {
        self.level = level;
        if level == Level::Off {
            self.target = Target::Disabled;
        } else {
            self.open(path);
        }
    }

    /// The `SetLevel` event: open on the first move out of `Off`, close at `Off`.
    pub fn set_level(&mut self, level: Level, path: Option<&file::LogPath>) {
        let was_off = self.level == Level::Off;
        self.level = level;
        match level {
            Level::Off => self.target = Target::Disabled,
            Level::Error | Level::Warn | Level::Info | Level::Debug if was_off => self.open(path),
            Level::Error | Level::Warn | Level::Info | Level::Debug => {}
        }
    }

    /// The `Write` event: filter, format, post to the console, and append.
    ///
    /// `post` receives the entry level and the console text, so the console is
    /// fed without this machine knowing about the framework and tests can
    /// record it without touching the global console.
    pub fn write(&mut self, entry: Level, tag: &str, message: &str, mut post: impl FnMut(Level, &str)) {
        if !self.level.allows(entry) {
            return;
        }
        let text = line::format(entry, tag, message);
        post(entry, &format!("{tag}: {message}"));
        let failure = match &mut self.target {
            Target::File { file } => file.append_line(&text).err(),
            Target::Disabled | Target::Unavailable { .. } => None,
        };
        if let Some(reason) = failure {
            self.target = Target::Unavailable { reason };
        }
    }

    /// Open the file, or record why it stays closed.
    fn open(&mut self, path: Option<&file::LogPath>) {
        self.target = match path {
            Some(log_path) => match file::LogFile::open(&log_path.path, log_path.origin.is_shared()) {
                Ok(file) => Target::File { file },
                Err(reason) => Target::Unavailable { reason },
            },
            None => Target::Unavailable { reason: file::OpenError::NoPath },
        };
    }
}

/// The one sink every thread and the panic hook share.
static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();

/// The shared sink, created at its default on first use.
fn global() -> &'static Mutex<Sink> {
    SINK.get_or_init(|| Mutex::new(Sink::new()))
}

/// Run one short operation against the shared sink.
fn with_sink<R>(operation: impl FnOnce(&mut Sink) -> R) -> R {
    match global().lock() {
        Ok(mut sink) => operation(&mut sink),
        Err(poisoned) => operation(&mut poisoned.into_inner()),
    }
}

/// The log path from the process environment, if one resolves.
#[must_use]
pub fn path() -> Option<PathBuf> {
    resolve_path().path.map(|log_path| log_path.path)
}

/// Resolve the log path and report an ignored relative XDG base.
#[must_use]
pub fn resolve_path() -> file::Resolution {
    file::resolve(&file::Environment::from_process())
}

/// Start the sink with one level and one resolved path.
pub fn init(level: Level, path: Option<&file::LogPath>) {
    with_sink(|sink| sink.configure(level, path));
}

/// Change the level, opening or closing the file as the transition requires.
pub fn set_level(level: Level) {
    let path = resolve_path().path;
    with_sink(|sink| sink.set_level(level, path.as_ref()));
}

/// The session level: an explicit debug request wins, then the environment,
/// then the saved setting.
#[must_use]
pub fn session_level(debug: bool, environment: Option<&str>, configured: Level) -> Level {
    if debug {
        return Level::Debug;
    }
    environment.and_then(Level::parse).unwrap_or(configured)
}

/// The current level.
#[must_use]
pub fn level() -> Level {
    with_sink(|sink| sink.level())
}

/// Whether any entry can be kept.
#[must_use]
pub fn enabled() -> bool {
    level() != Level::Off
}

/// Why the file target is unavailable, when it is.
#[must_use]
pub fn unavailable_reason() -> Option<file::OpenError> {
    with_sink(|sink| match &sink.target {
        Target::Unavailable { reason } => Some(*reason),
        Target::Disabled | Target::File { .. } => None,
    })
}

/// Write one debug entry.
pub fn debug(tag: &str, message: &str) {
    record(Level::Debug, tag, message);
}

/// Write one information entry.
pub fn info(tag: &str, message: &str) {
    record(Level::Info, tag, message);
}

/// Write one warning entry.
pub fn warn(tag: &str, message: &str) {
    record(Level::Warn, tag, message);
}

/// Write one error entry.
pub fn error(tag: &str, message: &str) {
    record(Level::Error, tag, message);
}

/// The text of a panic payload, shared by the panic hook and worker capture.
#[must_use]
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.as_str()
    } else {
        "non-string panic payload"
    }
}

/// Filter, write to the file, and post to the console overlay.
fn record(entry: Level, tag: &str, message: &str) {
    with_sink(|sink| sink.write(entry, tag, message, post));
}

/// Post one allowed entry to the console overlay.
fn post(level: Level, text: &str) {
    opentui::console::log(console_level(level), text);
}

/// Write one error entry only when the sink is free.
///
/// The panic hook runs before unwinding starts, so a panic raised while the
/// sink lock is held would deadlock on the same mutex. Skipping one line is
/// the safe choice: the default hook still prints the panic.
pub fn try_error(tag: &str, message: &str) {
    let Ok(mut sink) = global().try_lock() else { return };
    sink.write(Level::Error, tag, message, post);
}

/// Map our level onto the console's own level.
fn console_level(level: Level) -> opentui::console::LogLevel {
    match level {
        Level::Off => opentui::console::LogLevel::Log,
        Level::Error => opentui::console::LogLevel::Error,
        Level::Warn => opentui::console::LogLevel::Warn,
        Level::Info => opentui::console::LogLevel::Info,
        Level::Debug => opentui::console::LogLevel::Debug,
    }
}

#[cfg(test)]
mod tests {
    use super::file::{LogPath, Origin};
    use super::{Level, Sink, Target};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A unique path per test so parallel tests never share a file.
    fn temp_path(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("tfm-log-{name}-{}-{token}.log", std::process::id()))
    }

    fn explicit(path: PathBuf) -> LogPath {
        LogPath { path, origin: Origin::Explicit }
    }

    /// The test-only order: a later level keeps everything an earlier one does.
    fn rank(level: Level) -> u8 {
        match level {
            Level::Off => 0,
            Level::Error => 1,
            Level::Warn => 2,
            Level::Info => 3,
            Level::Debug => 4,
        }
    }

    #[test]
    fn a_level_allows_itself_and_every_more_severe_entry() {
        let levels = [Level::Off, Level::Error, Level::Warn, Level::Info, Level::Debug];
        for level in levels {
            for entry in levels {
                let expected = level != Level::Off && entry != Level::Off && rank(entry) <= rank(level);
                assert_eq!(level.allows(entry), expected, "{level:?} allows {entry:?}");
            }
        }
    }

    #[test]
    fn level_names_round_trip() {
        for level in [Level::Off, Level::Error, Level::Warn, Level::Info, Level::Debug] {
            assert_eq!(Level::parse(level.as_str()), Some(level));
            assert_eq!(level.title().to_ascii_lowercase(), level.as_str(), "the Settings name matches the config name");
        }
        assert_eq!(Level::parse("trace"), None);
        assert_eq!(Level::parse(""), None);
    }

    #[test]
    fn a_configured_level_opens_the_file() {
        let path = temp_path("configure");
        let mut sink = Sink::new();
        sink.configure(Level::Debug, Some(&explicit(path.clone())));
        assert!(matches!(sink.target, Target::File { .. }));
        assert_eq!(sink.level(), Level::Debug);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_open_failure_becomes_unavailable_and_keeps_the_level() {
        let mut sink = Sink::new();
        sink.configure(Level::Info, Some(&explicit(PathBuf::from("/dev/null/tfm.log"))));
        assert!(matches!(sink.target, Target::Unavailable { .. }));
        assert_eq!(sink.level(), Level::Info, "the level stays truthful");
    }

    #[test]
    fn a_missing_path_becomes_unavailable() {
        let mut sink = Sink::new();
        sink.configure(Level::Info, None);
        assert!(matches!(sink.target, Target::Unavailable { reason: super::file::OpenError::NoPath }));
    }

    #[test]
    fn a_write_failure_becomes_unavailable() {
        let mut sink = Sink::new();
        sink.configure(Level::Debug, Some(&explicit(PathBuf::from("/dev/full"))));
        assert!(matches!(sink.target, Target::File { .. }), "the device opens");
        sink.write(Level::Debug, "dnd", "one", |_, _| {});
        assert!(matches!(sink.target, Target::Unavailable { .. }), "the failed write closes the target");
    }

    #[test]
    fn a_later_level_off_closes_the_file() {
        let path = temp_path("close");
        let mut sink = Sink::new();
        sink.configure(Level::Debug, Some(&explicit(path.clone())));
        assert!(matches!(sink.target, Target::File { .. }));
        sink.set_level(Level::Off, Some(&explicit(path.clone())));
        assert!(matches!(sink.target, Target::Disabled));
        assert_eq!(sink.level(), Level::Off);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_first_move_out_of_off_opens_the_file() {
        let path = temp_path("reopen");
        let mut sink = Sink::new();
        sink.set_level(Level::Info, Some(&explicit(path.clone())));
        assert!(matches!(sink.target, Target::File { .. }));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_busy_sink_skips_instead_of_blocking() {
        let guard = super::global().lock().expect("the test holds the sink");
        super::try_error("panic", "while busy");
        drop(guard);
    }

    #[test]
    fn the_session_level_prefers_debug_then_the_environment_then_the_setting() {
        assert_eq!(super::session_level(true, Some("error"), Level::Info), Level::Debug, "a debug request wins");
        assert_eq!(
            super::session_level(false, Some("warn"), Level::Info),
            Level::Warn,
            "the environment beats the setting"
        );
        assert_eq!(
            super::session_level(false, Some("trace"), Level::Info),
            Level::Info,
            "an unknown name keeps the setting"
        );
        assert_eq!(super::session_level(false, None, Level::Off), Level::Off);
    }

    #[test]
    fn a_filtered_entry_writes_nothing_and_posts_nothing() {
        let path = temp_path("filtered");
        let mut sink = Sink::new();
        sink.configure(Level::Info, Some(&explicit(path.clone())));
        let mut posted = Vec::new();
        sink.write(Level::Debug, "nav", "hidden", |level, text| posted.push((level, text.to_owned())));
        assert!(posted.is_empty(), "the console sees only allowed entries");
        assert_eq!(std::fs::read_to_string(&path).expect("the log file"), "");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_allowed_entry_reaches_the_file_and_the_console() {
        let path = temp_path("allowed");
        let mut sink = Sink::new();
        sink.configure(Level::Info, Some(&explicit(path.clone())));
        let mut posted = Vec::new();
        sink.write(Level::Info, "nav", "opened /home", |level, text| posted.push((level, text.to_owned())));
        assert_eq!(posted, [(Level::Info, "nav: opened /home".to_owned())]);
        let written = std::fs::read_to_string(&path).expect("the log file");
        assert!(written.contains(" INFO  nav: opened /home\n"), "{written:?}");
        let _ = std::fs::remove_file(path);
    }
}
