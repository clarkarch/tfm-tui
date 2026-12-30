//! Read tfm's command-line arguments.
//!
//! The parser keeps three small states: `ImmediateAction` remembers help and
//! version requests, `ParseProblem` keeps the first usage error, and
//! `OptionPhase` records whether option parsing has ended. Each incoming
//! argument is the only event that moves these states.
//!
//! Keep these invariants:
//!
//! - Never touch the filesystem, environment, or terminal while parsing.
//! - Let help take precedence over version, and let either take precedence over
//!   a usage error.
//! - Accept zero or one path, with `update`, `desktop`, `default-filemanager`,
//!   and hidden `--filemanager-service` as headless subcommands unless `--`
//!   makes them ordinary paths.
//! - Accept config files only through `-c FILE` and `--config FILE`.

use crate::update::Version;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

/// Choose what the parsed arguments should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Show help and exit successfully.
    Help,
    /// Show the version and exit successfully.
    Version,
    /// Start the terminal file manager.
    Run(RunOptions),
    /// Run the headless update command.
    Update(UpdateOptions),
    /// Register or remove desktop artifacts.
    Desktop(DesktopCommand),
    /// Manage the default folder handler.
    DefaultFilemanager(DefaultManagerCommand),
    /// Run the hidden `FileManager1` daemon.
    FileManagerService,
}

/// The headless desktop registration actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopCommand {
    /// Register the desktop entry and icon.
    Install,
    /// Restore the default and remove owned artifacts.
    Uninstall,
}

/// The headless default-manager actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultManagerCommand {
    /// Print the current status.
    Status,
    /// Make tfm the default folder handler.
    Set,
    /// Restore the saved previous handler.
    Unset,
    /// Clear only the recorded answer.
    Forget,
    /// Register the `FileManager1` activator.
    ServiceInstall,
    /// Remove the `FileManager1` activator.
    ServiceRemove,
}

/// Choices for one headless `tfm update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOptions {
    /// Install one specific release tag when set.
    pub tag: Option<Version>,
    /// Reinstall even when the current version is already current.
    pub force: bool,
}

/// Keep the choices for one file manager run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOptions {
    /// Turn on verbose runtime diagnostics.
    pub debug: bool,
    /// Use this config file when it is set.
    pub config_override: Option<PathBuf>,
    /// Open this path when it is set.
    pub path: Option<OsString>,
}

/// Explain why the command line could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// We did not recognize this option.
    UnknownOption(String),
    /// This option needs a value, but it did not get one.
    MissingOptionValue {
        /// The option that needs a value.
        option: String,
    },
    /// The user supplied more than one path.
    UnexpectedPath {
        /// The extra path that made the command ambiguous.
        path: OsString,
    },
    /// An option value could not be parsed.
    InvalidValue {
        /// The option that was given the value.
        option: String,
        /// The rejected value.
        value: String,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOption(option) => write!(formatter, "There is no option '{option}'."),
            Self::MissingOptionValue { option } => write!(formatter, "Option '{option}' needs a value."),
            Self::UnexpectedPath { path } => {
                write!(
                    formatter,
                    "Unexpected path '{}'.",
                    crate::fs::path_display::encode_path(std::path::Path::new(path))
                )
            }
            Self::InvalidValue { option, value } => write!(formatter, "Invalid value '{value}' for '{option}'."),
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImmediateAction {
    None,
    Help,
    Version,
}

impl ImmediateAction {
    fn request_help(&mut self) {
        match self {
            Self::Help => {}
            Self::None | Self::Version => *self = Self::Help,
        }
    }

    fn request_version(&mut self) {
        if let Self::None = self {
            *self = Self::Version;
        }
    }
}

#[derive(Debug)]
enum ParseProblem {
    None,
    Error(ParseError),
}

impl ParseProblem {
    fn record(&mut self, error: ParseError) {
        if let Self::None = self {
            *self = Self::Error(error);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionPhase {
    Active,
    Ended,
}

#[derive(Debug)]
struct ParseState {
    immediate: ImmediateAction,
    problem: ParseProblem,
    options: RunOptions,
}

impl ParseState {
    fn new() -> Self {
        Self {
            immediate: ImmediateAction::None,
            problem: ParseProblem::None,
            options: RunOptions { debug: false, config_override: None, path: None },
        }
    }

    fn add_path(&mut self, path: OsString) {
        if self.options.path.is_none() {
            self.options.path = Some(path);
        } else {
            self.problem.record(ParseError::UnexpectedPath { path });
        }
    }

    fn into_action(self) -> Result<Action, ParseError> {
        match self.immediate {
            ImmediateAction::Help => Ok(Action::Help),
            ImmediateAction::Version => Ok(Action::Version),
            ImmediateAction::None => match self.problem {
                ParseProblem::None => Ok(Action::Run(self.options)),
                ParseProblem::Error(error) => Err(error),
            },
        }
    }
}

/// Read tfm's command-line arguments, excluding the executable name.
///
/// # Errors
///
/// Return the first usage error. Help and version take precedence over it.
pub fn parse_args<I>(arguments: I) -> Result<Action, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut state = ParseState::new();
    let mut arguments = arguments.into_iter().peekable();
    let mut option_phase = OptionPhase::Active;
    match arguments.peek().and_then(|argument| argument.to_str()) {
        Some("update") => {
            let _ = arguments.next();
            return parse_update(arguments);
        }
        Some("desktop") => {
            let _ = arguments.next();
            return parse_desktop(arguments);
        }
        Some("default-filemanager") => {
            let _ = arguments.next();
            return parse_default_filemanager(arguments);
        }
        Some("--filemanager-service") => {
            let _ = arguments.next();
            if let Some(path) = arguments.next() {
                return Err(ParseError::UnexpectedPath { path });
            }
            return Ok(Action::FileManagerService);
        }
        _ => {}
    }

    while let Some(argument) = arguments.next() {
        if option_phase == OptionPhase::Ended {
            state.add_path(argument);
            continue;
        }

        match argument.to_str() {
            Some("--") => option_phase = OptionPhase::Ended,
            Some("-h" | "--help") => state.immediate.request_help(),
            Some("-v" | "--version") => state.immediate.request_version(),
            Some("-d" | "--debug") => state.options.debug = true,
            Some("-c" | "--config") => {
                let option = argument.to_string_lossy().into_owned();
                match arguments.next() {
                    Some(value) if !value.is_empty() => {
                        state.options.config_override = Some(PathBuf::from(value));
                    }
                    Some(_) | None => state.problem.record(ParseError::MissingOptionValue { option }),
                }
            }
            Some(value) if value.starts_with('-') && value != "-" => {
                state.problem.record(ParseError::UnknownOption(value.to_owned()));
            }
            _ => state.add_path(argument),
        }
    }

    state.into_action()
}

fn parse_update<I>(arguments: I) -> Result<Action, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut tag = None;
    let mut force = false;
    let mut arguments = arguments.into_iter();
    let mut options_ended = false;
    let mut unexpected = None;
    while let Some(argument) = arguments.next() {
        if options_ended {
            let _ = unexpected.get_or_insert(argument);
            continue;
        }
        match argument.to_str() {
            Some("--") => options_ended = true,
            Some("--force") => force = true,
            Some("--tag") => {
                let Some(value) = arguments.next() else {
                    return Err(ParseError::MissingOptionValue { option: "--tag".to_owned() });
                };
                let text = value.to_string_lossy();
                let Some(version) = Version::parse_tag(&text).or_else(|| Version::parse(&text)) else {
                    return Err(ParseError::InvalidValue { option: "--tag".to_owned(), value: text.into_owned() });
                };
                tag = Some(version);
            }
            Some("-h" | "--help") => return Ok(Action::Help),
            Some(value) if value.starts_with('-') && value != "-" => {
                return Err(ParseError::UnknownOption(value.to_owned()));
            }
            _ => {
                let _ = unexpected.get_or_insert(argument);
            }
        }
    }
    if let Some(path) = unexpected {
        return Err(ParseError::UnexpectedPath { path });
    }
    Ok(Action::Update(UpdateOptions { tag, force }))
}

enum HeadlessSubcommand<T> {
    Help,
    Command(Option<T>),
}

fn parse_headless_subcommand<T, I>(
    arguments: I,
    option: &str,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<HeadlessSubcommand<T>, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut command = None;
    let mut unexpected = None;
    let mut options_ended = false;
    for argument in arguments {
        if options_ended {
            let _ = unexpected.get_or_insert(argument);
            continue;
        }
        match argument.to_str() {
            Some("--") => options_ended = true,
            Some("-h" | "--help") => return Ok(HeadlessSubcommand::Help),
            Some(value) if value.starts_with('-') && value != "-" => {
                return Err(ParseError::UnknownOption(value.to_owned()));
            }
            Some(value) if command.is_none() => {
                let Some(parsed) = parse(value) else {
                    return Err(ParseError::InvalidValue { option: option.to_owned(), value: value.to_owned() });
                };
                command = Some(parsed);
            }
            _ => {
                let _ = unexpected.get_or_insert(argument);
            }
        }
    }
    if let Some(path) = unexpected {
        return Err(ParseError::UnexpectedPath { path });
    }
    Ok(HeadlessSubcommand::Command(command))
}

fn parse_desktop<I>(arguments: I) -> Result<Action, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    match parse_headless_subcommand(arguments, "desktop", |value| match value {
        "install" => Some(DesktopCommand::Install),
        "uninstall" => Some(DesktopCommand::Uninstall),
        _ => None,
    })? {
        HeadlessSubcommand::Help => Ok(Action::Help),
        HeadlessSubcommand::Command(Some(command)) => Ok(Action::Desktop(command)),
        HeadlessSubcommand::Command(None) => {
            Err(ParseError::InvalidValue { option: "desktop".to_owned(), value: String::new() })
        }
    }
}

fn parse_default_filemanager<I>(arguments: I) -> Result<Action, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    match parse_headless_subcommand(arguments, "default-filemanager", |value| match value {
        "status" => Some(DefaultManagerCommand::Status),
        "set" => Some(DefaultManagerCommand::Set),
        "unset" => Some(DefaultManagerCommand::Unset),
        "forget" => Some(DefaultManagerCommand::Forget),
        "service-install" => Some(DefaultManagerCommand::ServiceInstall),
        "service-remove" => Some(DefaultManagerCommand::ServiceRemove),
        _ => None,
    })? {
        HeadlessSubcommand::Help => Ok(Action::Help),
        HeadlessSubcommand::Command(command) => {
            Ok(Action::DefaultFilemanager(command.unwrap_or(DefaultManagerCommand::Status)))
        }
    }
}

/// Build the usage text the user sees in `tfm --help`.
#[must_use]
pub fn help_text() -> String {
    format!(
        "tfm v{} - file manager for the terminal\n\n\
         Usage: tfm [OPTIONS] [PATH]\n\n\
         Arguments:\n  \
           PATH  Open PATH to browse it. If PATH is a file, open its folder and select it.\n\n\
         Options:\n  \
           -h, --help        Show this help.\n  \
           -v, --version     Show the version.\n  \
           -d, --debug       Show more detail while running.\n  \
           -c, --config FILE Use FILE instead of the default settings file.\n  \
           --                Treat everything after this as a path.\n\n\
         Commands:\n  \
           update            Check and install the latest release.\n  \
             --tag VERSION   Request one specific release tag.\n  \
             --force         Reinstall even when the current version is current.\n  \
           desktop install   Register the desktop entry and icon.\n  \
           desktop uninstall Restore the default and remove owned desktop files.\n  \
           default-filemanager [status|set|unset|forget|service-install|service-remove]\n  \
                             Manage the default folder handler.\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// Build the version text the user sees in `tfm --version`.
#[must_use]
pub fn version_text() -> String {
    format!("tfm v{}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::{Action, ParseError, RunOptions, help_text, parse_args, version_text};
    use std::ffi::{OsStr, OsString};
    use std::path::PathBuf;

    fn parse(arguments: &[&str]) -> Result<Action, ParseError> {
        parse_args(arguments.iter().map(OsString::from))
    }

    fn run_options(arguments: &[&str]) -> RunOptions {
        match parse(arguments) {
            Ok(Action::Run(options)) => options,
            other => panic!("expected run options, got {other:?}"),
        }
    }

    #[test]
    fn recognizes_help_and_version_in_short_and_long_forms() {
        assert_eq!(parse(&["-h"]), Ok(Action::Help));
        assert_eq!(parse(&["--help"]), Ok(Action::Help));
        assert_eq!(parse(&["-v"]), Ok(Action::Version));
        assert_eq!(parse(&["--version"]), Ok(Action::Version));
    }

    #[test]
    fn recognizes_debug_in_short_and_long_forms() {
        assert!(run_options(&["-d"]).debug);
        assert!(run_options(&["--debug"]).debug);
        assert!(!run_options(&[]).debug);
    }

    #[test]
    fn accepts_only_the_two_documented_config_forms() {
        assert_eq!(run_options(&["-c", "one.toml"]).config_override, Some(PathBuf::from("one.toml")));
        assert_eq!(run_options(&["--config", "two.toml"]).config_override, Some(PathBuf::from("two.toml")));
        assert_eq!(parse(&["--config=one.toml"]), Err(ParseError::UnknownOption("--config=one.toml".to_owned())));
        assert_eq!(parse(&["-cone.toml"]), Err(ParseError::UnknownOption("-cone.toml".to_owned())));
    }

    #[test]
    fn permits_options_before_or_after_the_path() {
        assert_eq!(run_options(&["--debug", "/tmp/example"]).path.as_deref(), Some(OsStr::new("/tmp/example")));
        assert_eq!(run_options(&["/tmp/example", "--debug"]).path.as_deref(), Some(OsStr::new("/tmp/example")));
    }

    #[test]
    fn end_of_options_makes_dash_prefixed_values_paths() {
        assert_eq!(run_options(&["--", "-weird-dir"]).path.as_deref(), Some(OsStr::new("-weird-dir")));
    }

    #[test]
    fn treats_a_lone_dash_as_a_path() {
        assert_eq!(run_options(&["-"]).path.as_deref(), Some(OsStr::new("-")));
    }

    #[test]
    fn rejects_unknown_options() {
        assert_eq!(parse(&["--deubg"]), Err(ParseError::UnknownOption("--deubg".to_owned())));
        assert_eq!(parse(&["-x"]), Err(ParseError::UnknownOption("-x".to_owned())));
    }

    #[test]
    fn rejects_missing_and_empty_config_values() {
        assert_eq!(parse(&["--config"]), Err(ParseError::MissingOptionValue { option: "--config".to_owned() }));
        assert_eq!(parse(&["-c"]), Err(ParseError::MissingOptionValue { option: "-c".to_owned() }));
        assert_eq!(parse(&["--config", ""]), Err(ParseError::MissingOptionValue { option: "--config".to_owned() }));
    }

    #[test]
    fn config_consumes_the_next_argument_verbatim() {
        let options = run_options(&["--config", "--debug"]);
        assert_eq!(options.config_override, Some(PathBuf::from("--debug")));
        assert!(!options.debug);
    }

    #[test]
    fn rejects_multiple_paths() {
        assert_eq!(parse(&["one", "two"]), Err(ParseError::UnexpectedPath { path: OsString::from("two") }));
    }

    #[cfg(unix)]
    #[test]
    fn an_unexpected_non_utf8_path_uses_the_shared_path_encoding() {
        use std::os::unix::ffi::OsStringExt;
        let error = parse_args(vec![OsString::from("one"), OsString::from_vec(vec![b'a', 0xff])])
            .expect_err("two paths are ambiguous");
        assert_eq!(error.to_string(), "Unexpected path 'a\\xFF'.");
    }

    #[test]
    fn immediate_actions_take_precedence_over_usage_errors() {
        assert_eq!(parse(&["--help", "--version", "--unknown"]), Ok(Action::Help));
        assert_eq!(parse(&["--version", "--unknown"]), Ok(Action::Version));
        assert_eq!(parse(&["--unknown", "--help"]), Ok(Action::Help));
    }

    #[test]
    fn retains_the_first_usage_error() {
        assert_eq!(parse(&["--first", "--second"]), Err(ParseError::UnknownOption("--first".to_owned())));
    }

    #[test]
    fn parses_the_update_command_and_its_options() {
        let options = match parse(&["update", "--tag", "v2.1.0", "--force"]) {
            Ok(Action::Update(options)) => options,
            other => panic!("expected update options, got {other:?}"),
        };
        assert_eq!(options.tag, Some(super::Version::new(2, 1, 0)));
        assert!(options.force);
        assert_eq!(parse(&["update"]), Ok(Action::Update(super::UpdateOptions { tag: None, force: false })));
        assert_eq!(parse(&["update", "--tag"]), Err(ParseError::MissingOptionValue { option: "--tag".to_owned() }));
        assert!(matches!(parse(&["update", "--tag", "nope"]), Err(ParseError::InvalidValue { .. })));
        assert_eq!(parse(&["update", "extra"]), Err(ParseError::UnexpectedPath { path: OsString::from("extra") }));
        assert_eq!(
            parse(&["--", "update"]),
            Ok(Action::Run(RunOptions { debug: false, config_override: None, path: Some(OsString::from("update")) }))
        );
    }

    #[test]
    fn parses_desktop_and_default_manager_commands() {
        use super::{DefaultManagerCommand, DesktopCommand};
        assert_eq!(parse(&["desktop", "install"]), Ok(Action::Desktop(DesktopCommand::Install)));
        assert_eq!(parse(&["desktop", "uninstall"]), Ok(Action::Desktop(DesktopCommand::Uninstall)));
        assert_eq!(parse(&["default-filemanager"]), Ok(Action::DefaultFilemanager(DefaultManagerCommand::Status)));
        assert_eq!(
            parse(&["default-filemanager", "status"]),
            Ok(Action::DefaultFilemanager(DefaultManagerCommand::Status))
        );
        assert_eq!(parse(&["default-filemanager", "set"]), Ok(Action::DefaultFilemanager(DefaultManagerCommand::Set)));
        assert_eq!(
            parse(&["default-filemanager", "unset"]),
            Ok(Action::DefaultFilemanager(DefaultManagerCommand::Unset))
        );
        assert_eq!(
            parse(&["default-filemanager", "forget"]),
            Ok(Action::DefaultFilemanager(DefaultManagerCommand::Forget))
        );
        assert_eq!(
            parse(&["default-filemanager", "service-install"]),
            Ok(Action::DefaultFilemanager(DefaultManagerCommand::ServiceInstall))
        );
        assert_eq!(
            parse(&["default-filemanager", "service-remove"]),
            Ok(Action::DefaultFilemanager(DefaultManagerCommand::ServiceRemove))
        );
        assert_eq!(parse(&["--filemanager-service"]), Ok(Action::FileManagerService));
        assert_eq!(
            parse(&["--", "desktop"]),
            Ok(Action::Run(RunOptions { debug: false, config_override: None, path: Some(OsString::from("desktop")) }))
        );
        assert_eq!(
            parse(&["desktop"]),
            Err(ParseError::InvalidValue { option: "desktop".to_owned(), value: String::new() })
        );
        assert!(matches!(parse(&["desktop", "bogus"]), Err(ParseError::InvalidValue { .. })));
        assert_eq!(
            parse(&["default-filemanager", "bogus"]),
            Err(ParseError::InvalidValue { option: "default-filemanager".to_owned(), value: "bogus".to_owned() })
        );
        assert_eq!(
            parse(&["desktop", "install", "extra"]),
            Err(ParseError::UnexpectedPath { path: OsString::from("extra") })
        );
        assert_eq!(
            parse(&["--filemanager-service", "extra"]),
            Err(ParseError::UnexpectedPath { path: OsString::from("extra") })
        );
    }

    #[test]
    fn prints_the_current_version() {
        assert_eq!(version_text(), "tfm v2.0.0");
        let help = help_text();
        assert!(help.contains("tfm v2.0.0"));
        assert!(help.contains("Usage: tfm [OPTIONS] [PATH]"));
        assert!(help.contains("--config FILE"));
        assert!(help.contains("desktop install"));
        assert!(help.contains("desktop uninstall"));
        assert!(help.contains("default-filemanager [status|set|unset|forget|service-install|service-remove]"));
        assert!(!help.contains("--filemanager-service"));
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_path_arguments() {
        use std::os::unix::ffi::OsStringExt;

        let path = OsString::from_vec(vec![b'/', b't', 0xff]);
        let action = parse_args(vec![path.clone()]);
        assert_eq!(action, Ok(Action::Run(RunOptions { debug: false, config_override: None, path: Some(path) })));
    }
}
