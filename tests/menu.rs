//! Check the floating Escape menu and Settings panel.

use opentui::testing::{Capture, TestApp};
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tfm::config::{ConfigLocation, ConfigOrigin};
use tfm::launch::Target;
use tfm::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

static NEXT_PATH: AtomicU64 = AtomicU64::new(0);

type TestResult = Result<(), Box<dyn Error>>;

struct TempConfig {
    path: PathBuf,
}

impl TempConfig {
    fn new(label: &str) -> io::Result<Self> {
        let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tfm-menu-test-{label}-{}-{sequence}", std::process::id()));
        fs::write(&path, "")?;
        Ok(Self { path })
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn target() -> Target {
    Target { directory: PathBuf::from("/tmp/tfm-launch"), selected: None, explicit: true }
}

fn build(app: &TestApp, config: &TempConfig) -> tfm::shell::ShellHandle {
    let location = ConfigLocation { path: config.path.clone(), origin: ConfigOrigin::Default };
    tfm::shell::build_with_settings_and_warnings_and_location(
        app,
        &target(),
        &ThemeSettings::default(),
        Vec::new(),
        location,
    )
}

fn find_text(frame: &Capture, needle: &str) -> Result<(u16, u16), io::Error> {
    for y in 0..frame.height {
        if let Some(column) = frame.row(y).find(needle) {
            let column = u16::try_from(column).map_err(io::Error::other)?;
            let row = u16::try_from(y).map_err(io::Error::other)?;
            return Ok((column, row));
        }
    }
    Err(io::Error::other(format!("{needle:?} should be visible:\n{}", frame.text())))
}

fn cell_at(frame: &Capture, column: u16, row: u16) -> Result<&opentui::testing::Cell, io::Error> {
    frame
        .cell(u32::from(column), u32::from(row))
        .ok_or_else(|| io::Error::other(format!("cell ({column}, {row}) should exist")))
}

#[test]
fn escape_opens_the_root_menu_above_a_dimmed_workspace() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("root")?;
    let _shell = build(&app, &config);
    let before = app.render();
    let before_background = cell_at(&before, 0, 0)?.bg;

    app.press("escape");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Settings"), "the root menu should be visible:\n{text}");
    assert!(text.contains("Help"), "the root menu should be visible:\n{text}");
    assert!(text.contains("About"), "the root menu should be visible:\n{text}");
    assert!(text.contains("Quit"), "the root menu should be visible:\n{text}");
    assert!(!text.contains("ctrl+q"), "the root menu should not print shortcut hints:\n{text}");
    let after_background = cell_at(&frame, 0, 0)?.bg;
    assert_ne!(before_background, after_background, "the scrim should dim the workspace");
    Ok(())
}

#[test]
fn enter_opens_the_implemented_settings_rows() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("settings")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");

    let text = app.render().text();
    assert!(text.contains("Appearance"), "the category should be visible:\n{text}");
    assert!(text.contains("Theme mode"), "the mode row should be visible:\n{text}");
    assert!(text.contains("Tokyo Night"), "the current theme should be visible:\n{text}");
    assert!(!text.contains("Background"), "raw color rows should stay hidden:\n{text}");
    Ok(())
}

#[test]
fn right_adjusts_the_theme_and_saves_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("theme-save")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("OpenCode"), "the live theme value should change:\n{text}");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("name = \"opencode\""), "the theme should be saved:\n{saved}");
    Ok(())
}

#[test]
fn the_theme_mode_can_be_adjusted_and_saved() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("mode-save")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("Light"), "the live mode should change:\n{text}");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("mode = \"light\""), "the mode should be saved:\n{saved}");
    Ok(())
}

#[test]
fn clicking_the_scrim_closes_the_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("outside-click")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.click(0, 0);

    let text = app.render().text();
    assert!(!text.contains("Settings"), "the menu should close:\n{text}");
    assert!(text.contains("Files"), "the workspace should return:\n{text}");
    Ok(())
}

#[test]
fn clicking_inside_the_panel_does_not_close_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("inside-click")?;
    let _shell = build(&app, &config);

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "Settings")?;
    app.click(column, row);

    let text = app.render().text();
    assert!(text.contains("Appearance"), "the click should activate Settings:\n{text}");
    Ok(())
}

#[test]
fn clicking_a_settings_row_selects_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("row-click")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (column, row) = find_text(&frame, "Theme mode")?;
    app.click(column, row);
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("Light"), "the clicked row should adjust:\n{text}");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("mode = \"light\""), "the selected row should save:\n{saved}");
    Ok(())
}

#[test]
fn hovering_a_settings_row_selects_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("row-hover")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (column, row) = find_text(&frame, "Theme mode")?;
    app.hover(column, row);
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("Light"), "the hovered row should adjust:\n{text}");
    Ok(())
}

#[test]
fn clicking_a_value_advances_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("value-click")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (value_start, row) = find_text(&frame, "Tokyo Night")?;
    app.click(value_start, row);

    let text = app.render().text();
    assert!(text.contains("OpenCode"), "the clicked value should advance:\n{text}");
    Ok(())
}

#[test]
fn the_search_field_filters_settings() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("search")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("mode");

    let text = app.render().text();
    assert!(text.contains("Theme mode"), "the matching row should remain visible:\n{text}");
    assert!(text.contains("Dark"), "the matching value should remain visible:\n{text}");
    Ok(())
}

#[test]
fn escape_in_the_terminal_does_not_open_the_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("terminal-escape")?;
    let _shell = build(&app, &config);

    app.press("f4");
    app.press("escape");

    let text = app.render().text();
    assert!(!text.contains("Settings"), "the terminal should keep Escape:\n{text}");
    assert!(text.contains("Terminal"), "the terminal should stay open:\n{text}");
    Ok(())
}

#[test]
fn hovering_a_root_item_selects_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("hover")?;
    let _shell = build(&app, &config);

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "Help")?;
    app.hover(column, row);
    app.press("enter");

    let text = app.render().text();
    assert!(text.contains("Controls"), "the hovered item should activate:\n{text}");
    Ok(())
}

#[test]
fn clicking_about_opens_the_project_information() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("about")?;
    let _shell = build(&app, &config);

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "About")?;
    app.click(column, row);

    let text = app.render().text();
    assert!(text.contains("Version 2.0.0"), "About should show the version:\n{text}");
    assert!(text.contains("https://github.com/clarkarch/tfm-tui"), "About should show the project link:\n{text}");
    Ok(())
}

#[test]
fn a_live_theme_change_recolors_the_open_settings_panel() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("panel-theme")?;
    let shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    let before = app.render();
    let (column, row) = find_text(&before, "Theme mode")?;
    let before_color = cell_at(&before, column, row)?.fg;

    let settings = ThemeSettings::new(ThemeName::parse("github")?, ThemeMode::Dark, ThemeOverrides::default());
    shell.set_theme(&settings)?;
    let after = app.render();
    let after_color = cell_at(&after, column, row)?.fg;

    assert_ne!(before_color, after_color, "the open panel should follow the live theme");
    Ok(())
}

#[test]
fn a_failed_save_stays_visible_after_the_menu_closes() -> TestResult {
    let app = TestApp::new(120, 24);
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!("tfm-menu-save-failure-{}-{sequence}", std::process::id()));
    fs::create_dir(&directory)?;
    let location = ConfigLocation { path: directory.clone(), origin: ConfigOrigin::Default };
    let _shell = tfm::shell::build_with_settings_and_warnings_and_location(
        &app,
        &target(),
        &ThemeSettings::default(),
        Vec::new(),
        location,
    );

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("right");

    let open = app.render().text();
    assert!(open.contains("config not saved"), "the panel should show the failure:\n{open}");
    assert!(open.contains("OpenCode"), "the live theme should remain changed:\n{open}");

    app.press("escape");
    let closed = app.render().text();
    assert!(closed.contains("config not saved"), "the notice should remain visible:\n{closed}");
    fs::remove_dir(directory)?;
    Ok(())
}

#[test]
fn a_search_with_no_matches_cannot_adjust_a_setting() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("no-results")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("not a setting");
    app.press("right");

    let text = app.render().text();
    assert!(!text.contains("OpenCode"), "a hidden row must not adjust:\n{text}");
    assert!(!text.contains("config not saved"), "a hidden row must not save:\n{text}");
    Ok(())
}

#[test]
fn f1_opens_help() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("help")?;
    let _shell = build(&app, &config);

    app.press("f1");

    let text = app.render().text();
    assert!(text.contains("Controls"), "Help should open:\n{text}");
    assert!(text.contains("Ctrl+Q"), "Help should list current controls:\n{text}");
    Ok(())
}
