//! Check config loading, fallback, and startup behavior.

use opentui::prelude::Color as OpenColor;
use opentui::testing::TestApp;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use tfm::config::{ConfigEnvironment, UiStyle, load_with_environment};
use tfm::launch::Target;

static NEXT_PATH: AtomicU64 = AtomicU64::new(0);

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(label: &str) -> Self {
        let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tfm-config-test-{label}-{}-{sequence}", std::process::id()));
        Self { path }
    }

    fn write(&self, contents: &str) -> io::Result<()> {
        fs::write(&self.path, contents)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn target() -> Target {
    Target { directory: PathBuf::from("/tmp/tfm-launch"), selected: None, explicit: true }
}

/// An injected empty places environment, so tests never render the machine's
/// real home directories.
struct TempPlaces {
    home: PathBuf,
}

impl TempPlaces {
    fn new(label: &str) -> io::Result<Self> {
        let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("tfm-config-places-{label}-{}-{sequence}", std::process::id()));
        fs::create_dir_all(home.join(".config"))?;
        Ok(Self { home })
    }

    fn environment(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }
}

impl Drop for TempPlaces {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn process_command(arguments: &[&str]) -> Command {
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let config_home = std::env::temp_dir().join(format!("tfm-config-process-home-{}-{sequence}", std::process::id()));
    let mut command = Command::new(env!("CARGO_BIN_EXE_tfm"));
    command.args(arguments);
    command.env_remove("TFM_CONFIG").env("XDG_CONFIG_HOME", config_home);
    command
}

fn run(arguments: &[&str]) -> io::Result<Output> {
    process_command(arguments).output()
}

fn path_text(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| io::Error::other("the temporary config path should be UTF-8"))
}

#[test]
fn a_loaded_config_recolors_the_running_shell() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-theme");
    file.write("[appearance]\nname = \"github\"\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;

    let app = TestApp::new(80, 20);
    let places = TempPlaces::new("shell-theme")?;
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &target(), &loaded, Some(places.environment()));
    let frame = app.render();
    let brand = frame.cell(1, 0).expect("the brand starts in the second column");
    assert_eq!(brand.fg, OpenColor::rgb(0x58, 0xa6, 0xff));
    Ok(())
}

#[test]
fn a_loaded_ui_style_selects_the_outlined_workspace() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-ui-style");
    file.write("[appearance]\nui-style = \"outline\"\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;

    assert_eq!(loaded.config.ui.style(), UiStyle::Outline);

    let app = TestApp::new(120, 24);
    let places = TempPlaces::new("shell-ui-style")?;
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &target(), &loaded, Some(places.environment()));
    let frame = app.render();
    assert_eq!(frame.cell(0, 0).expect("the workspace starts at the origin").symbol, "╭");
    Ok(())
}

#[test]
fn the_shell_keeps_all_warnings_and_shows_the_first() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-warnings");
    file.write("[appearance]\nmode = \"blue\"\nnotAKey = true\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;
    let warnings: Vec<_> = loaded.warnings.iter().map(ToString::to_string).collect();

    let app = TestApp::new(120, 24);
    let places = TempPlaces::new("shell-warnings")?;
    let shell = tfm::shell::build_with_settings_and_warnings_and_location(
        &app,
        &target(),
        &loaded.config.theme,
        warnings.clone(),
        loaded.location.clone(),
        Some(places.environment()),
    );

    assert_eq!(shell.startup_warnings(), warnings.as_slice());
    let text = app.render().text();
    assert!(
        text.contains("config warning: invalid value for 'appearance.mode'"),
        "the first warning is visible:\n{text}"
    );
    Ok(())
}

#[test]
fn a_missing_command_line_config_fails_before_opentui_starts() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("missing-cli");
    let path = path_text(&file.path)?;
    let output = run(&["--config", path])?;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(path), "the selected path is reported:\n{stderr}");
    assert!(stderr.contains("file does not exist"), "the missing file is explained:\n{stderr}");
    assert!(!stderr.contains("\u{1b}[?1049h"), "the alternate screen did not open:\n{stderr}");
    Ok(())
}

#[test]
fn a_missing_environment_config_fails_before_opentui_starts() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("missing-environment");
    let path = path_text(&file.path)?;
    let output = process_command(&[]).env("TFM_CONFIG", path).output()?;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(path), "the selected path is reported:\n{stderr}");
    assert!(stderr.contains("file does not exist"), "the missing file is explained:\n{stderr}");
    assert!(!stderr.contains("\u{1b}[?1049h"), "the alternate screen did not open:\n{stderr}");
    Ok(())
}

#[test]
fn invalid_toml_fails_before_opentui_starts() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("invalid-toml");
    file.write("[theme\nname = \"github\"\n")?;
    let path = path_text(&file.path)?;
    let output = run(&["--config", path])?;

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, Vec::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot parse config"), "the parse failure is explained:\n{stderr}");
    assert!(stderr.contains(path), "the selected path is reported:\n{stderr}");
    assert!(!stderr.contains("\u{1b}[?1049h"), "the alternate screen did not open:\n{stderr}");
    Ok(())
}

#[test]
fn a_value_warning_is_printed_before_startup_continues() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("warning");
    file.write("[appearance]\nmode = \"blue\"\n")?;
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let missing_launch =
        std::env::temp_dir().join(format!("tfm-config-missing-launch-{}-{sequence}", std::process::id()));
    let output = run(&["--config", path_text(&file.path)?, path_text(&missing_launch)?])?;

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "tfm: config warning: invalid value for 'appearance.mode': 'blue'; expected one of dark, light, system; using 'dark'"
        ),
        "the exact warning and fallback are visible:\n{stderr}"
    );
    assert!(stderr.contains("no such file or directory"), "startup continued after the warning:\n{stderr}");
    assert!(!stderr.contains("\u{1b}[?1049h"), "the alternate screen did not open:\n{stderr}");
    Ok(())
}
