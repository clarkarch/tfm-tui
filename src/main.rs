//! Start tfm and choose how it exits.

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

    let current_directory = match env::current_dir() {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("tfm: cannot determine the current directory: {error}");
            return ExitCode::FAILURE;
        }
    };

    let config_request = tfm::config::ConfigRequest::from_environment(current_directory.clone())
        .with_command_line_path(options.config_override.clone());
    let config = match tfm::config::load(&config_request) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("tfm: {error}");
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

    let app = match App::new(AppOptions::default()) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("tfm: cannot start the terminal interface: {error}");
            return ExitCode::FAILURE;
        }
    };
    tfm::build(&app, &target, &config);

    match app.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tfm: terminal interface failed: {error}");
            ExitCode::FAILURE
        }
    }
}
