//! Check tfm's command-line boundary from a real process.

use std::io;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn command(arguments: &[&str]) -> Command {
    let empty_config_home = std::env::temp_dir().join(format!("tfm-cli-empty-config-{}", std::process::id()));
    let mut command = Command::new(env!("CARGO_BIN_EXE_tfm"));
    command.args(arguments).env("XDG_CONFIG_HOME", empty_config_home).env_remove("TFM_CONFIG");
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
    assert!(stderr.contains("unknown option '--unknown-option'"));
    assert!(stderr.contains("Try 'tfm --help'."));
    Ok(())
}

#[test]
fn missing_config_values_exit_with_usage_status() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["--config"])?;

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("option '--config' needs a value"));
    Ok(())
}

#[test]
fn multiple_paths_exit_with_usage_status() -> Result<(), Box<dyn std::error::Error>> {
    let output = run(&["one", "two"])?;

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected path 'two'"));
    Ok(())
}

#[test]
fn missing_explicit_config_files_exit_before_starting_the_interface() -> Result<(), Box<dyn std::error::Error>> {
    let missing = std::env::temp_dir().join(format!("tfm-cli-missing-config-{}", std::process::id()));
    let missing_text = missing.to_str().ok_or_else(|| io::Error::other("temporary path should be UTF-8"))?;
    let output = run(&["--config", missing_text])?;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read config file"));
    Ok(())
}

#[test]
fn invalid_config_files_exit_before_starting_the_interface() -> Result<(), Box<dyn std::error::Error>> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!("tfm-cli-invalid-config-{}-{timestamp}", std::process::id()));
    std::fs::write(&path, "[browser\nshow_hidden = true\n")?;
    let path_text = path.to_str().ok_or_else(|| io::Error::other("temporary path should be UTF-8"))?;
    let output = run(&["--config", path_text])?;
    let _ = std::fs::remove_file(&path);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot parse config file"));
    Ok(())
}

#[test]
fn the_environment_config_file_is_used_when_the_cli_does_not_select_one() -> Result<(), Box<dyn std::error::Error>> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!("tfm-cli-environment-config-{}-{timestamp}", std::process::id()));
    std::fs::write(&path, "[browser\nshow_hidden = true\n")?;
    let path_text = path.to_str().ok_or_else(|| io::Error::other("temporary path should be UTF-8"))?;
    let output = command(&[]).env("TFM_CONFIG", path_text).output()?;
    let _ = std::fs::remove_file(&path);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot parse config file"));
    assert!(stderr.contains(path_text));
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
    assert!(stderr.contains("no such file or directory"));
    Ok(())
}
