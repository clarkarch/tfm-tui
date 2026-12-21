//! Start tfm and choose how it exits.
#![allow(clippy::print_stdout, clippy::print_stderr, reason = "CLI messages print before the alternate screen opens")]

use opentui::prelude::{App, AppOptions};
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments = env::args_os().skip(1);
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
    tfm::log::info("startup", &format!("config {} ({:?})", loaded.location.path.display(), loaded.location.origin));
    for warning in &loaded.warnings {
        tfm::log::warn("startup", &warning.to_string());
        eprintln!("tfm: {warning}");
    }
    if let Some(ignored) = &resolved_log.ignored_relative_xdg {
        tfm::log::warn("startup", &format!("XDG_STATE_HOME must be absolute; ignoring {}", ignored.display()));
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
    tfm::log::info("startup", &format!("cwd {}", current_directory.display()));

    let target = match tfm::launch::resolve_launch(options.path.as_deref(), &current_directory) {
        Ok(target) => target,
        Err(error) => {
            eprintln!("tfm: {error}");
            return ExitCode::FAILURE;
        }
    };
    tfm::log::info("startup", &format!("launch {}", target.directory.display()));
    if let Some(selected) = &target.selected {
        tfm::log::debug("startup", &format!("selected {}", selected.display()));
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
    let _shell =
        tfm::shell::build(&app, &target, tfm::shell::ShellOptions { loaded: Some(&loaded), ..Default::default() });

    match app.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tfm::log::error("startup", &format!("the terminal interface failed: {error}"));
            eprintln!("tfm: terminal interface failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The session level: `--debug` wins, then `TFM_LOG_LEVEL`, then the setting.
fn log_level(debug: bool, configured: tfm::log::Level) -> tfm::log::Level {
    if debug {
        return tfm::log::Level::Debug;
    }
    env::var("TFM_LOG_LEVEL").ok().and_then(|text| tfm::log::Level::parse(&text)).unwrap_or(configured)
}

/// Log every panic, then keep the previous hook's terminal behavior.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map_or_else(
            || "unknown location".to_owned(),
            |location| format!("{}:{}:{}", location.file(), location.line(), location.column()),
        );
        tfm::log::try_error("panic", &format!("{} at {location}", panic_message(info.payload())));
        previous(info);
    }));
}

/// The panic payload as text.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.as_str()
    } else {
        "non-string panic payload"
    }
}
