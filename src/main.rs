//! Start tfm and choose how it exits.
#![allow(clippy::print_stdout, clippy::print_stderr, reason = "CLI messages print before the alternate screen opens")]

use opentui::prelude::{App, AppOptions};
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<std::ffi::OsString> = env::args_os().skip(1).collect();
    match arguments.first().and_then(|argument| argument.to_str()) {
        Some("--internal-sudo-stat") => return internal_sudo_stat(arguments.get(1..).unwrap_or_default()),
        Some("--internal-sudo-list") => return internal_sudo_list(arguments.get(1..).unwrap_or_default()),
        _ => {}
    }
    let options = match tfm::cli::parse_args(arguments) {
        Ok(tfm::cli::Action::Help) => {
            println!("{}", tfm::cli::help_text());
            return ExitCode::SUCCESS;
        }
        Ok(tfm::cli::Action::Version) => {
            println!("{}", tfm::cli::version_text());
            return ExitCode::SUCCESS;
        }
        Ok(tfm::cli::Action::Run(options)) => options,
        Ok(tfm::cli::Action::Update(options)) => return run_update(options),
        Ok(tfm::cli::Action::Desktop(command)) => return run_desktop(command),
        Ok(tfm::cli::Action::DefaultFilemanager(command)) => return run_default_filemanager(command),
        Ok(tfm::cli::Action::FileManagerService) => return run_filemanager_service(),
        Err(error) => {
            eprintln!("tfm: {error}");
            eprintln!("Try 'tfm --help'.");
            return ExitCode::from(2);
        }
    };

    let loaded = match tfm::config::load_startup(options.config_override.as_deref()) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("tfm: {error}");
            return ExitCode::FAILURE;
        }
    };

    let resolved_log = tfm::log::resolve_path();
    tfm::log::init(log_level(options.debug, loaded.config.advanced.log_level()), resolved_log.path.as_ref());
    install_panic_hook();
    tfm::log::info("startup", &format!("tfm {}", env!("CARGO_PKG_VERSION")));
    tfm::log::info(
        "startup",
        &format!("config {} ({:?})", tfm::fs::path_display::encode_path(&loaded.location.path), loaded.location.origin),
    );
    for warning in &loaded.warnings {
        tfm::log::warn("startup", &warning.to_string());
        eprintln!("tfm: {warning}");
    }
    if let Some(ignored) = &resolved_log.ignored_relative_xdg {
        let ignored = tfm::fs::path_display::encode_path(ignored);
        tfm::log::warn("startup", &format!("XDG_STATE_HOME must be absolute; ignoring {ignored}"));
    }
    if resolved_log.path.is_none() {
        tfm::log::warn("startup", "no log file: set HOME or XDG_STATE_HOME");
    } else if let Some(reason) = tfm::log::unavailable_reason() {
        tfm::log::warn("startup", &format!("log file unavailable: {reason}"));
    }

    let current_directory = match env::current_dir() {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("tfm: couldn't find the current folder: {error}");
            return ExitCode::FAILURE;
        }
    };
    tfm::log::info("startup", &format!("cwd {}", tfm::fs::path_display::encode_path(&current_directory)));

    let target = match tfm::launch::resolve_launch(options.path.as_deref(), &current_directory) {
        Ok(target) => target,
        Err(error) => {
            eprintln!("tfm: {error}");
            return ExitCode::FAILURE;
        }
    };
    tfm::log::info("startup", &format!("launch {}", tfm::fs::path_display::encode_path(&target.directory)));
    if let Some(selected) = &target.selected {
        tfm::log::debug("startup", &format!("selected {}", tfm::fs::path_display::encode_path(selected)));
    }

    // Painting stays event-driven. The extra headroom keeps the 60 Hz glide
    // target off the frame cap while idle still draws nothing.
    let mut app_options = AppOptions { palette_size: 16, max_fps: 120, capture_stderr: true, ..AppOptions::default() };
    // Repeat reporting lets the key layer tell a held key from a tap, so it can
    // cap a repeat burst to one action per painted frame instead of queueing
    // the whole burst behind a slow repaint. Terminals without Kitty keyboard
    // support keep sending repeats as presses and simply skip the cap.
    app_options.host.terminal.kitty_keyboard =
        app_options.host.terminal.kitty_keyboard.union(opentui::native::KittyKeyboard::EVENT_TYPES);
    let app = match App::new(app_options) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("tfm: cannot start the terminal interface: {error}");
            return ExitCode::FAILURE;
        }
    };
    let _shell = tfm::shell::build(
        &app,
        &target,
        tfm::shell::ShellOptions {
            loaded: Some(&loaded),
            desktop: Some(tfm::shell::DesktopStartup::system()),
            ..Default::default()
        },
    );

    match app.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tfm::log::error("startup", &format!("the terminal interface failed: {error}"));
            eprintln!("tfm: terminal interface failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Run the headless `tfm update` command.
fn run_update(options: tfm::cli::UpdateOptions) -> ExitCode {
    let runner = tfm::update::run::UpdateRunner::system();
    let latest = match options.tag {
        Some(tag) => {
            if !runner.tag_exists(&tag) {
                eprintln!("tfm: release v{tag} was not found.");
                return ExitCode::FAILURE;
            }
            tag
        }
        None => match runner.check() {
            tfm::update::CheckOutcome::Latest(version) => version,
            tfm::update::CheckOutcome::Unknown => {
                eprintln!("tfm: couldn't check for updates.");
                return ExitCode::FAILURE;
            }
        },
    };
    let current = tfm::update::current_version();
    if !options.force && latest <= current {
        println!("tfm v{current} is up to date.");
        return ExitCode::SUCCESS;
    }
    match runner.install(1, &latest) {
        Ok(()) => {
            println!("tfm {latest} ready, restart to use");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("tfm: couldn't install tfm: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn desktop_context() -> Result<(tfm::desktop::entry::DesktopPaths, std::path::PathBuf), String> {
    let paths = tfm::desktop::entry::DesktopEnvironment::from_process().resolve().map_err(|error| error.to_string())?;
    let executable = env::current_exe().map_err(|error| format!("couldn't find the executable: {error}"))?;
    Ok((paths, executable))
}

/// Run the headless `tfm desktop` command.
fn run_desktop(command: tfm::cli::DesktopCommand) -> ExitCode {
    let (paths, executable) = match desktop_context() {
        Ok(context) => context,
        Err(error) => {
            eprintln!("tfm: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runner = tfm::update::run::UpdateRunner::system();
    match command {
        tfm::cli::DesktopCommand::Install => match tfm::desktop::register::install(&paths, &executable, &runner) {
            Ok(report) => {
                println!("{}", report.entry.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("tfm: {error}");
                ExitCode::FAILURE
            }
        },
        tfm::cli::DesktopCommand::Uninstall => {
            let report = tfm::desktop::default_manager::uninstall(&paths, &executable, &runner);
            for path in &report.removed {
                println!("{}", path.display());
            }
            for failure in &report.failures {
                eprintln!("tfm: {failure}");
            }
            if report.failures.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
    }
}

/// Run the headless `tfm default-filemanager` command.
fn run_default_filemanager(command: tfm::cli::DefaultManagerCommand) -> ExitCode {
    let (paths, executable) = match desktop_context() {
        Ok(context) => context,
        Err(error) => {
            eprintln!("tfm: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runner = tfm::update::run::UpdateRunner::system();
    match command {
        tfm::cli::DefaultManagerCommand::Status => {
            let owned = tfm::desktop::service::probe_name_owner();
            println!("{}", tfm::desktop::default_manager::status_report(&paths, &runner, owned));
            ExitCode::SUCCESS
        }
        tfm::cli::DefaultManagerCommand::Set => {
            match tfm::desktop::default_manager::set_default(&paths, &executable, &runner) {
                Ok(outcome) => {
                    println!("{}", outcome.message);
                    if let Some(warning) = outcome.activator_warning {
                        eprintln!(
                            "tfm: warning: the FileManager1 activator failed: {}",
                            warning.trim().trim_end_matches('.')
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("tfm: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        tfm::cli::DefaultManagerCommand::Unset => {
            match tfm::desktop::default_manager::unset_default(&paths, &executable, &runner) {
                Ok(message) => {
                    println!("{message}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("tfm: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        tfm::cli::DefaultManagerCommand::Forget => match tfm::desktop::default_manager::forget_answer(&paths) {
            Ok(()) => {
                println!("recorded answer forgotten — the prompt will ask again");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("tfm: {error}");
                ExitCode::FAILURE
            }
        },
        tfm::cli::DefaultManagerCommand::ServiceInstall => {
            match tfm::desktop::default_manager::service_install(&paths, &executable, &runner) {
                Ok(message) => {
                    println!("{message}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("tfm: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        tfm::cli::DefaultManagerCommand::ServiceRemove => {
            match tfm::desktop::default_manager::service_remove(&paths, &executable, &runner) {
                Ok(message) => {
                    println!("{message}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("tfm: {error}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

/// Run the hidden `FileManager1` daemon with only the diagnostics sink loaded.
fn run_filemanager_service() -> ExitCode {
    let resolved = tfm::log::resolve_path();
    tfm::log::init(tfm::log::Level::Info, resolved.path.as_ref());
    install_panic_hook();
    tfm::log::info("filemanager1", "starting");
    let code = tfm::desktop::service::run();
    u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
}

/// Parse the one path of a hidden sudo helper argument list.
///
/// The `--` separator is optional, but when present it must be the first
/// argument and is consumed before the path. Extra arguments are refused.
fn helper_path(arguments: &[std::ffi::OsString], helper: &str) -> Result<std::path::PathBuf, String> {
    let (path, rest) = match arguments.first() {
        Some(first) if first == "--" => {
            let Some(path) = arguments.get(1) else {
                return Err(format!("{helper} needs a path"));
            };
            (path, arguments.get(2..).unwrap_or_default())
        }
        Some(path) => (path, arguments.get(1..).unwrap_or_default()),
        None => return Err(format!("{helper} needs a path")),
    };
    if let Some(extra) = rest.first() {
        let extra = tfm::fs::path_display::encode_path(std::path::Path::new(extra));
        return Err(format!("{helper} takes one path, not '{extra}'"));
    }
    Ok(std::path::PathBuf::from(path))
}

/// Hidden helper for `sudo -n EXE --internal-sudo-stat -- PATH`.
fn internal_sudo_stat(arguments: &[std::ffi::OsString]) -> ExitCode {
    let path = match helper_path(arguments, "--internal-sudo-stat") {
        Ok(path) => path,
        Err(message) => {
            eprintln!("tfm: {message}");
            return ExitCode::from(2);
        }
    };
    match tfm::sudo::helper::read_stat(&path) {
        Ok(stat) => {
            print!("{}", tfm::sudo::helper::format_stat(stat.identity, stat.mode));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("tfm: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Hidden helper for `sudo -n EXE --internal-sudo-list -- PATH`.
fn internal_sudo_list(arguments: &[std::ffi::OsString]) -> ExitCode {
    let path = match helper_path(arguments, "--internal-sudo-list") {
        Ok(path) => path,
        Err(message) => {
            eprintln!("tfm: {message}");
            return ExitCode::from(2);
        }
    };
    match tfm::sudo::helper::encode_listing(&path) {
        Ok(bytes) => {
            use std::io::Write;
            let mut stdout = std::io::stdout().lock();
            if stdout.write_all(&bytes).is_err() || stdout.flush().is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("tfm: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The session level: `--debug` or `TFM_DEBUG_KEY` wins, then `TFM_LOG_LEVEL`,
/// then the setting.
fn log_level(debug: bool, configured: tfm::log::Level) -> tfm::log::Level {
    let requested = debug || env::var_os("TFM_DEBUG_KEY").is_some();
    let environment = env::var("TFM_LOG_LEVEL").ok();
    tfm::log::session_level(requested, environment.as_deref(), configured)
}

/// Log every panic, then keep the previous hook's terminal behavior.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map_or_else(
            || "unknown location".to_owned(),
            |location| format!("{}:{}:{}", location.file(), location.line(), location.column()),
        );
        tfm::log::try_error("panic", &format!("{} at {location}", tfm::log::panic_message(info.payload())));
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::helper_path;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn a_helper_path_accepts_with_or_without_the_separator() {
        let bare = vec![OsString::from("/tmp/a")];
        assert_eq!(helper_path(&bare, "helper"), Ok(PathBuf::from("/tmp/a")));
        let separated = vec![OsString::from("--"), OsString::from("-dash")];
        assert_eq!(helper_path(&separated, "helper"), Ok(PathBuf::from("-dash")));
        let dashed_path = vec![OsString::from("--"), OsString::from("--")];
        assert_eq!(helper_path(&dashed_path, "helper"), Ok(PathBuf::from("--")));
    }

    #[test]
    fn a_helper_path_refuses_missing_and_extra_arguments() {
        let missing = vec![OsString::from("--")];
        assert_eq!(helper_path(&missing, "helper"), Err("helper needs a path".to_owned()));
        assert_eq!(helper_path(&[], "helper"), Err("helper needs a path".to_owned()));
        let extra = vec![OsString::from("one"), OsString::from("two")];
        assert_eq!(helper_path(&extra, "helper"), Err("helper takes one path, not 'two'".to_owned()));
    }
}
