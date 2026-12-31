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

fn desktop_run(root: &std::path::Path, arguments: &[&str]) -> io::Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tfm"));
    command
        .args(arguments)
        .env_remove("TFM_CONFIG")
        .env("HOME", root.join("home"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", root.join("no-bus.sock").display()))
        .env("PATH", "/nonexistent");
    command.output()
}

#[test]
fn desktop_install_and_uninstall_manage_only_the_temp_tree() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "tfm-cli-desktop-{}-{}",
        std::process::id(),
        NEXT_CONFIG_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home"))?;

    let install = desktop_run(&root, &["desktop", "install"])?;
    assert_eq!(install.status.code(), Some(0), "{}", String::from_utf8_lossy(&install.stderr));
    let entry_path = root.join("data/applications/tfm.desktop");
    assert_eq!(String::from_utf8_lossy(&install.stdout).trim(), entry_path.display().to_string());
    let entry = std::fs::read_to_string(&entry_path)?;
    assert!(entry.contains("X-Tfm-Managed=true"));
    assert!(entry.contains("TryExec="));
    assert!(entry.contains(" %u"));
    assert!(root.join("data/icons/hicolor/scalable/apps/tfm.svg").exists());
    assert!(root.join("data/icons/tfm.svg").exists());

    let uninstall = desktop_run(&root, &["desktop", "uninstall"])?;
    assert_eq!(uninstall.status.code(), Some(0), "{}", String::from_utf8_lossy(&uninstall.stderr));
    let removed = String::from_utf8_lossy(&uninstall.stdout);
    assert!(removed.contains(&entry_path.display().to_string()));
    assert!(!entry_path.exists());
    assert!(!root.join("data/icons/hicolor/scalable/apps/tfm.svg").exists());
    assert!(!root.join("data/icons/tfm.svg").exists());
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn default_filemanager_status_is_headless_and_reports_unknown_bus() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "tfm-cli-status-{}-{}",
        std::process::id(),
        NEXT_CONFIG_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home"))?;
    let output = desktop_run(&root, &["default-filemanager", "status"])?;
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("default file manager for folders:"));
    assert!(stdout.contains("recorded answer:"));
    assert!(stdout.contains("desktop entry:"));
    assert!(stdout.contains("service file:"));
    assert!(stdout.contains("name owned:"));
    assert!(stdout.contains("unknown"));
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn default_filemanager_status_does_not_treat_a_cache_only_tfm_as_explicit() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "tfm-cli-cache-{}-{}",
        std::process::id(),
        NEXT_CONFIG_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    let applications = root.join("data/applications");
    std::fs::create_dir_all(&applications)?;
    std::fs::create_dir_all(root.join("config"))?;
    std::fs::create_dir_all(root.join("system-data/applications"))?;
    std::fs::create_dir_all(root.join("system-config"))?;
    std::fs::write(applications.join("mimeinfo.cache"), "[MIME Cache]\ninode/directory=tfm.desktop;\n")?;
    std::fs::write(applications.join("tfm.desktop"), "[Desktop Entry]\nName=tfm\nX-Tfm-Managed=true\n")?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_tfm"));
    let output = command
        .args(["default-filemanager", "status"])
        .env_remove("TFM_CONFIG")
        .env("HOME", root.join("home"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_DIRS", root.join("system-data"))
        .env("XDG_CONFIG_DIRS", root.join("system-config"))
        .env("XDG_CURRENT_DESKTOP", "")
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", root.join("no-bus.sock").display()))
        .env("PATH", "/nonexistent")
        .output()?;
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("default file manager for folders: none (cache fallback: tfm.desktop, not an explicit choice)"),
        "{stdout}"
    );
    assert!(!stdout.contains("default file manager for folders: tfm.desktop\n"), "{stdout}");
    let _ = std::fs::remove_dir_all(&root);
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
