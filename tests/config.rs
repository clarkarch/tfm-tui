//! Check config loading, fallback, and startup behavior.

use opentui::post::ColorMatrix;
use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, TestApp};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::config::{ConfigEnvironment, UiStyle, load_with_environment};
use tfm::launch::Target;
use tfm::theme::{Color, TerminalThemeInput, ThemeSettings, resolve};

mod support;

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

/// Wait for the asynchronous first listing, then paint it.
fn settle_listing(app: &TestApp, shell: &tfm::shell::ShellHandle) {
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0), "the listing settled");
    // Let the window stat debounce, its worker, and both protocol deadline
    // timers settle before anything asserts on a cell.
    for _ in 0..70 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn settle_icons(app: &TestApp, shell: &tfm::shell::ShellHandle) {
    // A silent test terminal settles only at the fallback deadline, and a
    // render can rebuild the bar and queue a fresh icon, so wait for a short
    // quiet window rather than one zero reading.
    app.advance(Duration::from_millis(320));
    let mut quiet = 0_u8;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        let _ = app.render();
        app.advance(Duration::from_millis(4));
        if shell.icons_pending() == 0 {
            quiet += 1;
            if quiet == 3 {
                return;
            }
        } else {
            quiet = 0;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(shell.icons_pending(), 0, "the icons settle");
}

#[test]
fn a_loaded_config_recolors_the_running_shell() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-theme");
    file.write("[appearance]\nname = \"github\"\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;

    support::no_open();
    let app = TestApp::new(80, 20);
    let places = TempPlaces::new("shell-theme")?;
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(places.environment()), ..Default::default() },
    );
    settle_listing(&app, &shell);
    let frame = app.render();
    let brand = frame.cell(1, 1).expect("the wordmark starts in the second column");
    assert_eq!(brand.symbol, "▀");
    assert_eq!(brand.fg, OpenColor::rgb(0x58, 0xa6, 0xff));
    Ok(())
}

#[test]
fn a_loaded_ui_style_selects_the_outlined_workspace() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-ui-style");
    file.write("[appearance]\nui-style = \"outline\"\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;

    assert_eq!(loaded.config.ui.style(), UiStyle::Outline);

    support::no_open();
    let app = TestApp::new(120, 24);
    let places = TempPlaces::new("shell-ui-style")?;
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(places.environment()), ..Default::default() },
    );
    settle_listing(&app, &shell);
    let frame = app.render();
    assert_eq!(frame.cell(0, 0).expect("the workspace starts at the origin").symbol, "╭");
    Ok(())
}

#[test]
fn a_ui_style_edit_applies_live_from_the_config_file() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-live-ui-style");
    file.write("")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;

    support::no_open();
    let app = TestApp::new(120, 24);
    let places = TempPlaces::new("shell-live-ui-style")?;
    let shell = tfm::shell::build(
        &app,
        &target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(places.environment()), ..Default::default() },
    );
    settle_listing(&app, &shell);
    assert_ne!(app.render().cell(0, 0).expect("origin").symbol, "╭", "starts solid");

    file.write("[appearance]\nui-style = \"outline\"\n")?;
    let mut outlined = false;
    for _ in 0..20 {
        app.advance(Duration::from_millis(200));
        if app.render().cell(0, 0).is_some_and(|cell| cell.symbol == "╭") {
            outlined = true;
            break;
        }
    }
    assert!(outlined, "the [appearance] edit reloaded live");
    Ok(())
}

#[test]
fn the_shell_keeps_all_warnings_and_shows_the_first() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("shell-warnings");
    file.write("[appearance]\nmode = \"blue\"\nnotAKey = true\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;
    let warnings: Vec<_> = loaded.warnings.iter().map(ToString::to_string).collect();

    support::no_open();
    let app = TestApp::new(120, 24);
    let places = TempPlaces::new("shell-warnings")?;
    let shell = tfm::shell::build(
        &app,
        &target(),
        tfm::shell::ShellOptions {
            settings: Some(&loaded.config.theme),
            startup_warnings: warnings.clone(),
            config_location: Some(loaded.location.clone()),
            places: Some(places.environment()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);

    assert_eq!(shell.startup_warnings(), warnings.as_slice());
    let text = app.render().text();
    assert!(
        text.contains("Settings warning: 'appearance.mode' = 'blue' isn't valid"),
        "the first warning is visible:\n{text}"
    );
    Ok(())
}

#[test]
fn the_removed_show_only_this_key_warns_once_and_still_loads() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("show-only-this");
    file.write("[context-menu]\nshow-only-this = true\nenabled = false\n")?;
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;

    assert!(!loaded.config.context_menu.enabled(), "the remaining keys still apply");
    let matching: Vec<_> = loaded
        .warnings
        .iter()
        .filter(|warning| warning.setting_path() == "context-menu.show-only-this")
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        matching,
        vec![
            "Settings warning: 'context-menu.show-only-this' = true isn't valid; expected a removed setting. Using ignored."
                .to_owned()
        ],
        "the removed key warns exactly once"
    );
    assert!(
        !loaded.warnings.iter().any(|warning| matches!(
            warning,
            tfm::config::ConfigWarning::UnknownSetting { setting } if setting == "context-menu.show-only-this"
        )),
        "the removed key is not also reported as unknown"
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
    assert!(stderr.contains("the file doesn't exist"), "the missing file is explained:\n{stderr}");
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
    assert!(stderr.contains("the file doesn't exist"), "the missing file is explained:\n{stderr}");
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
    assert!(stderr.contains("couldn't read settings"), "the parse failure is explained:\n{stderr}");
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
            "tfm: Settings warning: 'appearance.mode' = 'blue' isn't valid; expected one of dark, light, system. Using 'dark'."
        ),
        "the exact warning and fallback are visible:\n{stderr}"
    );
    assert!(stderr.contains("Can't find"), "startup continued after the warning:\n{stderr}");
    assert!(!stderr.contains("\u{1b}[?1049h"), "the alternate screen did not open:\n{stderr}");
    Ok(())
}

/// A browsable temporary tree with an injected places environment, so the
/// frame tests never render the machine's real paths.
struct TempTree {
    root: PathBuf,
    places_home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-config-tree-{label}-{}-{sequence}", std::process::id()));
        let places_home =
            std::env::temp_dir().join(format!("tfm-config-tree-{label}-{}-{sequence}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(places_home.join(".config"))?;
        Ok(Self { root, places_home })
    }

    fn file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        fs::write(self.root.join(name), bytes)
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: false }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.places_home);
    }
}

/// Two files so the first tile is focused and the second rests.
fn two_files(label: &str) -> io::Result<TempTree> {
    let tree = TempTree::new(label)?;
    tree.file("alpha.txt", b"a")?;
    tree.file("beta.rs", b"bb")?;
    Ok(tree)
}

fn build_loaded(
    app: &TestApp,
    file: &TempFile,
    tree: &TempTree,
) -> Result<tfm::shell::ShellHandle, Box<dyn std::error::Error>> {
    support::no_open();
    let loaded = load_with_environment(Some(&file.path), &ConfigEnvironment::default())?;
    support::no_open();
    let shell = tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(app, &shell);
    Ok(shell)
}

/// The background behind one text's first cell, mapping bytes to columns.
fn text_background(frame: &Capture, needle: &str) -> io::Result<OpenColor> {
    for y in 0..frame.height {
        if let Some(byte) = frame.row(y).find(needle) {
            let mut start = 0;
            for column in 0..frame.width {
                let cell = frame.cell(column, y).ok_or_else(|| io::Error::other("cell should exist"))?;
                let end = start + cell.symbol.len();
                if byte >= start && byte < end {
                    return Ok(cell.bg);
                }
                start = end;
            }
        }
    }
    Err(io::Error::other(format!("{needle:?} should be visible:\n{}", frame.text())))
}

/// The first file-area cell whose foreground matches, as `(x, y)`.
/// The sidebar ends at column 24 in the default 120-cell layout.
fn find_file_fg(frame: &Capture, fg: OpenColor) -> Option<(u32, u32)> {
    for y in 0..frame.height {
        for x in 24..frame.width {
            if frame.cell(x, y).is_some_and(|cell| cell.fg == fg) {
                return Some((x, y));
            }
        }
    }
    None
}

/// The raw default palette, for computing expected interaction surfaces.
fn default_theme() -> Result<tfm::theme::ResolvedTheme, Box<dyn std::error::Error>> {
    let resolution = resolve(&ThemeSettings::default(), &TerminalThemeInput::new())?;
    Ok(*resolution.theme())
}

#[test]
fn off_solid_publishes_the_bumped_canvas_and_keeps_derived_surfaces_raw() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("off-solid");
    file.write("")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("off-solid")?;
    let _shell = build_loaded(&app, &file, &tree)?;

    let frame = app.render();
    let canvas = frame.cell(24, 0).ok_or_else(|| io::Error::other("the directory bar cell"))?;
    assert_eq!(canvas.bg, OpenColor::rgb(0x1a, 0x1b, 0x27), "off nudges the canvas one blue step");
    assert_ne!(canvas.bg, OpenColor::rgb(0x1a, 0x1b, 0x26), "the canvas never byte-equals the raw background");
    let sidebar = frame.cell(0, 0).ok_or_else(|| io::Error::other("the sidebar header cell"))?;
    assert_eq!(sidebar.bg, OpenColor::rgb(0x16, 0x16, 0x1e), "derived surfaces stay raw");
    Ok(())
}

#[test]
fn force_solid_clears_chrome_and_keeps_floats_and_selection_filled() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("force-solid");
    file.write("[appearance]\ntransparent-bg = \"force\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-solid")?;
    let shell = build_loaded(&app, &file, &tree)?;

    let frame = app.render();
    assert_eq!(frame.cell(0, 0).ok_or_else(|| io::Error::other("sidebar header"))?.bg, OpenColor::TRANSPARENT);
    assert_eq!(frame.cell(24, 0).ok_or_else(|| io::Error::other("directory bar"))?.bg, OpenColor::TRANSPARENT);
    assert_eq!(frame.cell(24, 23).ok_or_else(|| io::Error::other("status bar"))?.bg, OpenColor::TRANSPARENT);
    assert_eq!(text_background(&frame, "beta.rs")?, OpenColor::TRANSPARENT, "resting tiles stay transparent");

    // The notice row follows the canvas base, so it clears too.
    shell.set_notice("force notice")?;
    let frame = app.render();
    assert_eq!(text_background(&frame, "force notice")?, OpenColor::TRANSPARENT);
    shell.clear_notice()?;

    // The floating root menu keeps its Solid fill.
    app.press("escape");
    let frame = app.render();
    assert_eq!(
        frame.cell(42, 8).ok_or_else(|| io::Error::other("root panel corner"))?.bg,
        OpenColor::rgb(0x16, 0x16, 0x1e),
        "the open menu panel keeps its fill:\n{}",
        frame.text()
    );
    app.press("escape");

    // Selection keeps the raw accent-derived surface.
    app.press("space");
    let frame = app.render();
    let theme = default_theme()?;
    let selected = theme.surface_base.blend(theme.accent, 30);
    assert_eq!(
        text_background(&frame, "alpha.txt")?,
        OpenColor::rgb(selected.red(), selected.green(), selected.blue()),
        "the selected tile keeps its selection fill"
    );
    Ok(())
}

#[test]
fn force_outline_clears_chrome_and_keeps_the_border_color() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("force-outline");
    file.write("[appearance]\ntransparent-bg = \"force\"\nui-style = \"outline\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-outline")?;
    let _shell = build_loaded(&app, &file, &tree)?;

    let frame = app.render();
    let corner = frame.cell(24, 0).ok_or_else(|| io::Error::other("the file region border corner"))?;
    assert_eq!(corner.symbol, "╭", "Outline keeps its border ring");
    assert_eq!(corner.fg, OpenColor::rgb(0x29, 0x2e, 0x42), "the border keeps the theme border color");
    assert_eq!(corner.bg, OpenColor::TRANSPARENT, "the border cell carries no fill");
    let bar = frame.cell(25, 1).ok_or_else(|| io::Error::other("the directory bar padding cell"))?;
    assert_eq!(bar.bg, OpenColor::TRANSPARENT, "file chrome clears under Force");
    let sidebar = frame.cell(1, 1).ok_or_else(|| io::Error::other("the sidebar header padding cell"))?;
    assert_eq!(sidebar.bg, OpenColor::TRANSPARENT, "sidebar chrome clears under Force");
    Ok(())
}

#[test]
fn force_resting_icons_flatten_onto_the_detected_terminal_background() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("force-icons");
    file.write("[appearance]\ntransparent-bg = \"force\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-icons")?;
    let shell = build_loaded(&app, &file, &tree)?;

    let terminal_bg = Color::from_rgb(0x30, 0x31, 0x32);
    shell.observe_terminal_palette(TerminalThemeInput::new().with_background(terminal_bg))?;
    // A launch leaves the listing unfocused; the sidebar handoff seeds the
    // first entry with a focus so this can compare the two icon treatments.
    app.press("tab");
    app.press("right");
    settle_icons(&app, &shell);
    let frame = app.render();
    // The second tile rests at (45, 1); its centered 6x3 icon slot starts at
    // (52, 1). The test renderer samples the raster into half blocks, so the
    // flatten background lands in the cell foreground.
    let corner = frame.cell(52, 1).ok_or_else(|| io::Error::other("the resting icon corner"))?;
    assert_eq!(corner.fg, OpenColor::rgb(0x30, 0x31, 0x32), "the resting icon flattens onto the terminal background");
    assert_ne!(corner.fg, OpenColor::rgb(0x1a, 0x1b, 0x26), "the flatten differs from the theme background");
    let focused = frame.cell(32, 1).ok_or_else(|| io::Error::other("the focused icon corner"))?;
    assert_eq!(focused.fg, OpenColor::rgb(0x24, 0x28, 0x3b), "the focused icon keeps its exact focus surface");
    Ok(())
}

#[test]
fn force_post_processing_uses_a_translucent_backing_layer_over_every_surface() -> Result<(), Box<dyn std::error::Error>>
{
    let file = TempFile::new("force-post-layer");
    file.write("[appearance]\ntransparent-bg = \"force\"\n[fun]\npost-processing = \"sepia\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-post-layer")?;
    let shell = build_loaded(&app, &file, &tree)?;

    let frame = app.render();
    let canvas = frame.cell(24, 0).ok_or_else(|| io::Error::other("directory bar"))?;
    let theme = default_theme()?;
    let base = theme.surface_base;
    let matrix = ColorMatrix::SEPIA.strength(0.5);
    let expected_canvas = matrix.apply(OpenColor::rgba(base.red(), base.green(), base.blue(), 128));
    assert_ne!(canvas.bg, OpenColor::TRANSPARENT, "the effect is visible through transparent cells");
    assert!(canvas.bg.a > 0 && canvas.bg.a < 255, "the backing keeps terminal transparency: {:?}", canvas.bg);
    assert_eq!(canvas.bg, expected_canvas, "the layer backing is transformed by the effect");

    // The notice row is a sibling painted over the layer; the filter covers it too.
    shell.set_notice("post layer notice")?;
    let frame = app.render();
    assert_eq!(
        text_background(&frame, "post layer notice")?,
        expected_canvas,
        "a later transparent sibling still shows the filtered backing"
    );
    shell.clear_notice()?;

    // A floating menu paints opaque cells over the layer; the full-screen filter transforms them too.
    app.press("escape");
    let frame = app.render();
    let panel = frame.cell(42, 8).ok_or_else(|| io::Error::other("menu panel corner"))?;
    let raised = theme.surface_raised;
    let expected_panel = matrix.apply(OpenColor::rgba(raised.red(), raised.green(), raised.blue(), raised.alpha()));
    assert_eq!(panel.bg, expected_panel, "floating panels are covered by the post-processing filter");
    Ok(())
}

#[test]
fn post_processing_transforms_a_resting_icon_background() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("post-icon-bg");
    file.write("[fun]\npost-processing = \"sepia\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("post-icon-bg")?;
    let shell = build_loaded(&app, &file, &tree)?;
    app.press("tab");
    app.press("right");
    settle_icons(&app, &shell);
    let frame = app.render();
    let corner = frame.cell(52, 1).ok_or_else(|| io::Error::other("the resting icon corner"))?;
    let theme = default_theme()?;
    let base = theme.surface_base.bumped();
    let expected = ColorMatrix::SEPIA.strength(0.5).apply(OpenColor::rgba(base.red(), base.green(), base.blue(), 255));
    let expected = OpenColor::rgba(expected.r, expected.g, expected.b, expected.a);
    assert_eq!(corner.fg, expected, "the flattened icon background matches the filtered cell background");
    assert_ne!(corner.fg, OpenColor::rgba(base.red(), base.green(), base.blue(), 255), "not an unfiltered square");
    Ok(())
}

#[test]
fn a_late_palette_observation_repaints_force_resting_icons() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("force-late-palette");
    file.write("[appearance]\ntransparent-bg = \"force\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-late-palette")?;
    let shell = build_loaded(&app, &file, &tree)?;

    // Without a terminal report, Force falls back to the theme estimate.
    settle_icons(&app, &shell);
    let frame = app.render();
    let corner = frame.cell(52, 1).ok_or_else(|| io::Error::other("the resting icon corner"))?;
    assert_eq!(corner.fg, OpenColor::rgb(0x1a, 0x1b, 0x26), "the fallback is the raw theme background");

    // A preset theme does not re-publish on palette changes; the observation
    // alone must repaint the resting icons.
    shell.observe_terminal_palette(TerminalThemeInput::new().with_background(Color::from_rgb(0x40, 0x41, 0x42)))?;
    settle_icons(&app, &shell);
    let frame = app.render();
    let corner = frame.cell(52, 1).ok_or_else(|| io::Error::other("the resting icon corner"))?;
    assert_eq!(corner.fg, OpenColor::rgb(0x40, 0x41, 0x42), "the reported background replaces the estimate");
    Ok(())
}

#[test]
fn cycling_the_settings_row_flips_the_canvas_live_and_saves_it() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("force-live-flip");
    file.write("")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-live-flip")?;
    let shell = build_loaded(&app, &file, &tree)?;

    settle_icons(&app, &shell);
    let before = app.render();
    assert_eq!(before.cell(24, 0).ok_or_else(|| io::Error::other("canvas cell"))?.bg, OpenColor::rgb(0x1a, 0x1b, 0x27));
    assert_eq!(
        before.cell(52, 1).ok_or_else(|| io::Error::other("resting icon corner"))?.fg,
        OpenColor::rgb(0x1a, 0x1b, 0x27),
        "Solid+off flattens resting icons onto the nudged canvas"
    );

    // Settings opens on Theme; three downs reach the Transparent background
    // row, and right cycles Off to Force.
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("right");
    let open = app.render();
    assert!(open.text().contains("Force"), "the row shows the live value:\n{}", open.text());
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            fs::read_to_string(&file.path).is_ok_and(|saved| saved.contains("transparent-bg = \"force\""))
        }),
        "the mode is saved"
    );

    // Close the menu so the scrim stops covering the canvas, then read the
    // same cell: the flip is live without a restart.
    app.press("escape");
    settle_icons(&app, &shell);
    let after = app.render();
    assert_eq!(
        after.cell(24, 0).ok_or_else(|| io::Error::other("canvas cell"))?.bg,
        OpenColor::TRANSPARENT,
        "the same canvas cell flips without a restart:\n{}",
        after.text()
    );
    assert_eq!(
        after.cell(52, 1).ok_or_else(|| io::Error::other("resting icon corner"))?.fg,
        OpenColor::rgb(0x1a, 0x1b, 0x26),
        "the flip repaints resting icons onto the Force fallback estimate"
    );

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("left");
    app.press("escape");
    settle_icons(&app, &shell);
    let restored = app.render();
    assert_eq!(
        restored.cell(24, 0).ok_or_else(|| io::Error::other("canvas cell"))?.bg,
        OpenColor::rgb(0x1a, 0x1b, 0x27),
        "cycling back restores the nudged canvas"
    );
    let saved = {
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                fs::read_to_string(&file.path).is_ok_and(|saved| saved.contains("transparent-bg = \"off\""))
            }),
            "the mode round-trips"
        );
        fs::read_to_string(&file.path)?
    };
    assert!(saved.contains("transparent-bg = \"off\""), "the mode round-trips:\n{saved}");
    Ok(())
}

#[test]
fn flipping_ui_style_live_repaints_the_resting_file_icon_backdrop() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("style-live-flip");
    file.write("")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("style-live-flip")?;
    let shell = build_loaded(&app, &file, &tree)?;

    let bumped = OpenColor::rgb(0x1a, 0x1b, 0x27);
    let raw = OpenColor::rgb(0x1a, 0x1b, 0x26);

    // Default Off + Solid: the resting tile flattens onto the nudged canvas,
    // never the raw theme estimate.
    settle_icons(&app, &shell);
    let before = app.render();
    assert!(find_file_fg(&before, bumped).is_some(), "the resting icon flattens onto the Solid canvas");
    assert!(find_file_fg(&before, raw).is_none(), "no resting icon uses the raw estimate yet");

    // Settings opens on Theme; two downs reach UI style and right cycles
    // Solid to Outline.
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("right");
    let open = app.render();
    assert!(open.text().contains("Outline"), "the row shows the live value:\n{}", open.text());
    let saved = fs::read_to_string(&file.path)?;
    assert!(saved.contains("ui-style = \"outline\""), "the new style is saved:\n{saved}");

    // Close the menu so the scrim stops covering the canvas, then read the
    // same file area: the live style change repainted the resting icons.
    app.press("escape");
    settle_icons(&app, &shell);
    let after = app.render();
    assert!(find_file_fg(&after, raw).is_some(), "the resting icon now flattens onto the raw Outline estimate");
    assert!(find_file_fg(&after, bumped).is_none(), "no resting icon keeps the bumped Solid canvas");
    Ok(())
}

#[test]
fn the_overlay_key_toggles_from_the_file_area_and_the_menu() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("overlay-key");
    file.write("")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("overlay-key")?;
    let _shell = build_loaded(&app, &file, &tree)?;

    assert_eq!(app.debug_overlay(), None);
    app.press("ctrl+alt+d");
    assert_eq!(app.debug_overlay(), Some(opentui::native::Corner::TopRight));
    assert!(app.render().text().contains("Debug Information"), "the key shows the panel");

    // App-level, so it also fires while the floating menu owns input.
    app.press("escape");
    app.press("ctrl+alt+d");
    assert_eq!(app.debug_overlay(), None, "the key hides it again from the menu");

    let saved = fs::read_to_string(&file.path)?;
    assert!(!saved.contains("debug-overlay"), "the key toggle does not autosave:\n{saved}");
    Ok(())
}

#[test]
fn reset_restores_the_opaque_solid_workspace_live() -> Result<(), Box<dyn std::error::Error>> {
    let file = TempFile::new("force-reset");
    file.write("[appearance]\ntransparent-bg = \"force\"\nui-style = \"outline\"\n")?;
    let app = TestApp::new(120, 24);
    let tree = two_files("force-reset")?;
    let _shell = build_loaded(&app, &file, &tree)?;

    let before = app.render();
    assert_eq!(before.cell(24, 0).ok_or_else(|| io::Error::other("canvas cell"))?.bg, OpenColor::TRANSPARENT);
    assert_eq!(before.cell(0, 0).ok_or_else(|| io::Error::other("sidebar corner"))?.symbol, "╭");

    // Settings -> Advanced category -> Reset row.
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..13 {
        app.press("down");
    }
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("enter");
    app.press("escape");

    // The reset save now carries every animation field, so wait for the
    // success toast instead of assuming one fixed advance is enough.
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(50));
            app.render().text().contains("Settings reset")
        }),
        "the reset is announced:\n{}",
        app.render().text()
    );
    let frame = app.render();
    // The success toast is a filled card, not the old notice row.
    assert_ne!(text_background(&frame, "Settings reset")?, OpenColor::TRANSPARENT, "the toast is filled");
    // Without a notice row the workspace starts at row 0.
    let corner = frame.cell(0, 0).ok_or_else(|| io::Error::other("sidebar header cell"))?;
    assert_ne!(corner.symbol, "╭", "reset restores the borderless Solid style");
    assert_eq!(corner.bg, OpenColor::rgb(0x16, 0x16, 0x1e), "reset refills the sidebar chrome");
    assert_eq!(
        frame.cell(24, 1).ok_or_else(|| io::Error::other("directory bar cell"))?.bg,
        OpenColor::rgb(0x1a, 0x1b, 0x27),
        "reset refills the file canvas"
    );
    let saved = fs::read_to_string(&file.path)?;
    assert!(saved.contains("transparent-bg = \"off\""), "reset saves the default mode:\n{saved}");
    assert!(saved.contains("ui-style = \"solid\""), "reset saves the default style:\n{saved}");
    Ok(())
}
