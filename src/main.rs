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
    for warning in &loaded.warnings {
        eprintln!("tfm: {warning}");
    }

    let current_directory = match env::current_dir() {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("tfm: couldn't find the current folder: {error}");
            return ExitCode::FAILURE;
        }
    };

    let target = match tfm::launch::resolve_launch(options.path.as_deref(), &current_directory) {
        Ok(target) => target,
        Err(error) => {
            eprintln!("tfm: {error}");
            return ExitCode::FAILURE;
        }
    };

    // Painting stays event-driven. The extra headroom keeps the 60 Hz glide
    // target off the frame cap while idle still draws nothing.
    let mut app_options = AppOptions { palette_size: 16, max_fps: 120, ..AppOptions::default() };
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
            eprintln!("tfm: terminal interface failed: {error}");
            ExitCode::FAILURE
        }
    }
}
