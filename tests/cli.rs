//! Check tfm's command-line boundary from a real process.

use std::io;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_CONFIG_HOME: AtomicU64 = AtomicU64::new(0);

fn command(arguments: &[&str]) -> Command {
    let sequence = NEXT_CONFIG_HOME.fetch_add(1, Ordering::Relaxed);
    let config_home = std::env::temp_dir().join(format!("tfm-cli-config-home-{}-{sequence}", std::process::id()));
    let mut command = Command::new(env!("CARGO_BIN_EXE_tfm"));
    command.args(arguments);
    command.env_remove("TFM_CONFIG").env("XDG_CONFIG_HOME", config_home);
    command
}

fn run(arguments: &[&str]) -> io::Result<Output> {
    command(arguments).output()
}

#[test]
fn help_exits_successfully_and_prints_usage() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["--help"])?;

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, Vec::new());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Usage: tfm [OPTIONS] [PATH]"));
    Ok(())
}

#[test]
fn version_exits_successfully_and_prints_the_current_version() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["--version"])?;

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, Vec::new());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "tfm v2.0.0\n");
    Ok(())
}

#[test]
fn unknown_options_exit_with_usage_status() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["--unknown-option"])?;

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("There is no option '--unknown-option'."));
    assert!(stderr.contains("Try 'tfm --help'."));
    Ok(())
}

#[test]
fn missing_config_values_exit_with_usage_status() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["--config"])?;

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Option '--config' needs a value."));
    Ok(())
}

#[test]
fn multiple_paths_exit_with_usage_status() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["one", "two"])?;

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Unexpected path 'two'."));
    Ok(())
}

#[test]
fn missing_launch_paths_exit_before_starting_the_interface() -> Result<(), Box<dyn std::error::Error>> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let missing = std::env::temp_dir().join(format!("tfm-cli-missing-{}-{timestamp}", std::process::id()));
    let missing_text = missing.to_str().ok_or_else(|| io::Error::other("temporary path should be UTF-8"))?;
    let output = run(&[missing_text])?;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Can't find"), "the missing path is explained:\n{stderr}");
    Ok(())
}
