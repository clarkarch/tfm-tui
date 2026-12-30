//! Check the floating Escape menu and Settings panel.

use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, TestApp};
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::config::{BrowserSettings, Config, ConfigLocation, ConfigOrigin, LoadedConfig, UiSettings, UiStyle};
use tfm::icons::IconSettings;
use tfm::keys::config::KeyConfig;
use tfm::launch::Target;
use tfm::theme::{TerminalThemeInput, ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

mod support;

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

/// An injected empty directory, so tests never browse the machine's real paths.
struct TempTree {
    root: PathBuf,
    places_home: PathBuf,
}

impl TempTree {
    fn new() -> io::Result<Self> {
        let id = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-menu-tree-{}-{id}", std::process::id()));
        let places_home = std::env::temp_dir().join(format!("tfm-menu-tree-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(places_home.join(".config"))?;
        Ok(Self { root, places_home })
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: true }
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

/// A built shell together with the temp tree it browses.
///
/// The tree has to outlive the shell: dropping it first deletes the watched
/// directory, so every listing comes back empty and the dead watch raises its
/// "live refresh is off" toast over the menu.
struct BuiltShell {
    shell: tfm::shell::ShellHandle,
    _tree: TempTree,
}

impl std::ops::Deref for BuiltShell {
    type Target = tfm::shell::ShellHandle;

    fn deref(&self) -> &Self::Target {
        &self.shell
    }
}

fn build(app: &TestApp, config: &TempConfig) -> io::Result<BuiltShell> {
    support::no_open();
    let tree = TempTree::new()?;
    let location = ConfigLocation { path: config.path.clone(), origin: ConfigOrigin::Default };
    let shell = tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions {
            settings: Some(&ThemeSettings::default()),
            config_location: Some(location),
            places: Some(tree.places()),
            ..Default::default()
        },
    );
    Ok(BuiltShell { shell, _tree: tree })
}

fn build_with_style(app: &TestApp, config: &TempConfig, ui_style: UiStyle) -> io::Result<BuiltShell> {
    build_with_ui(app, config, UiSettings::new(ui_style, tfm::config::TransparentBg::Off))
}

fn build_with_ui(app: &TestApp, config: &TempConfig, ui: UiSettings) -> io::Result<BuiltShell> {
    support::no_open();
    let tree = TempTree::new()?;
    let loaded = LoadedConfig {
        config: Config {
            browser: BrowserSettings::default(),
            behavior: tfm::config::BehaviorSettings::default(),
            preview: tfm::config::PreviewSettings::default(),
            terminal: tfm::config::TerminalSettings::default(),
            keys: KeyConfig::default(),
            theme: ThemeSettings::default(),
            ui,
            sidebar: tfm::config::SidebarSettings::default(),
            icons: IconSettings::default(),
            status_bar: tfm::config::StatusBarSettings::default(),
            advanced: tfm::config::AdvancedSettings::default(),
            performance: tfm::config::PerformanceSettings::default(),
            notifications: tfm::config::NotificationSettings::default(),
            animations: tfm::config::AnimationSettings::default(),
            fun: tfm::config::FunSettings::default(),
            context_menu: tfm::config::ContextMenuSettings::default(),
        },
        location: ConfigLocation { path: config.path.clone(), origin: ConfigOrigin::Default },
        warnings: Vec::new(),
    };
    let shell = tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    Ok(BuiltShell { shell, _tree: tree })
}

fn find_text(frame: &Capture, needle: &str) -> Result<(u16, u16), io::Error> {
    for y in 0..frame.height {
        let row = frame.row(y);
        if let Some(byte) = row.find(needle) {
            let column = cell_column_for_byte(frame, y, byte)?;
            return Ok((column, u16::try_from(y).map_err(io::Error::other)?));
        }
    }
    Err(io::Error::other(format!("{needle:?} should be visible:\n{}", frame.text())))
}

fn find_text_on_row(frame: &Capture, needle: &str, row: u16) -> Result<u16, io::Error> {
    let y = u32::from(row);
    let byte = frame
        .row(y)
        .find(needle)
        .ok_or_else(|| io::Error::other(format!("{needle:?} should be visible on row {row}:\n{}", frame.text())))?;
    cell_column_for_byte(frame, y, byte)
}

fn cell_column_for_byte(frame: &Capture, row: u32, byte: usize) -> Result<u16, io::Error> {
    let mut start = 0;
    for column in 0..frame.width {
        let cell =
            frame.cell(column, row).ok_or_else(|| io::Error::other(format!("cell ({column}, {row}) should exist")))?;
        let end = start + cell.symbol.len();
        if byte >= start && byte < end {
            return u16::try_from(column).map_err(io::Error::other);
        }
        start = end;
    }
    Err(io::Error::other(format!("byte {byte} should map to a cell")))
}

fn text_foreground(frame: &Capture, needle: &str) -> Result<OpenColor, io::Error> {
    let (column, row) = find_text(frame, needle)?;
    Ok(cell_at(frame, column, row)?.fg)
}

fn footer_marker_signature(frame: &Capture, needle: &str) -> Result<String, io::Error> {
    let (text_column, text_row) = find_text(frame, needle)?;
    let left = text_column.saturating_sub(3);
    let mut signature = String::new();
    for column_offset in 0..2 {
        let column = left.saturating_add(column_offset);
        signature.push_str(&cell_at(frame, column, text_row)?.symbol);
    }
    Ok(signature)
}

fn find_icon_before_text(frame: &Capture, needle: &str) -> Result<(u16, u16), io::Error> {
    let (text_column, text_row) = find_text(frame, needle)?;
    for column in (0..text_column).rev() {
        let cell = cell_at(frame, column, text_row)?;
        if !cell.symbol.trim().is_empty() {
            return Ok((column, text_row));
        }
    }
    Err(io::Error::other(format!("an icon should precede {needle:?}:\n{}", frame.text())))
}

fn find_icon_after_text(frame: &Capture, needle: &str) -> Result<(u16, u16), io::Error> {
    let (text_column, text_row) = find_text(frame, needle)?;
    let first_column = usize::from(text_column) + needle.chars().count();
    let width = usize::try_from(frame.width).map_err(io::Error::other)?;
    for column in first_column..width {
        let column = u16::try_from(column).map_err(io::Error::other)?;
        let cell = cell_at(frame, column, text_row)?;
        if !cell.symbol.trim().is_empty() {
            return Ok((column, text_row));
        }
    }
    Err(io::Error::other(format!("an icon should follow {needle:?}:\n{}", frame.text())))
}

fn find_row_with_cell(frame: &Capture, column: u16, symbol: &str) -> Result<u16, io::Error> {
    for row in 0..frame.height {
        let row = u16::try_from(row).map_err(io::Error::other)?;
        if cell_at(frame, column, row)?.symbol == symbol {
            return Ok(row);
        }
    }
    Err(io::Error::other(format!("{symbol:?} should appear in column {column}:\n{}", frame.text())))
}

fn menu_icon_signature(frame: &Capture, label: &str) -> Result<Vec<(String, OpenColor, OpenColor)>, io::Error> {
    let (text_column, text_row) = find_text(frame, label)?;
    let left = text_column.saturating_sub(3);
    let mut signature = Vec::with_capacity(2);
    for column_offset in 0..2 {
        let column = left.saturating_add(column_offset);
        let cell = cell_at(frame, column, text_row)?;
        signature.push((cell.symbol.clone(), cell.fg, cell.bg));
    }
    Ok(signature)
}

fn last_text_foreground(frame: &Capture, needle: &str) -> Result<OpenColor, io::Error> {
    let mut found = None;
    for y in 0..frame.height {
        for (byte, _) in frame.row(y).match_indices(needle) {
            let column = cell_column_for_byte(frame, y, byte)?;
            found = Some((column, u16::try_from(y).map_err(io::Error::other)?));
        }
    }
    let (column, row) =
        found.ok_or_else(|| io::Error::other(format!("{needle:?} should be visible:\n{}", frame.text())))?;
    Ok(cell_at(frame, column, row)?.fg)
}

fn text_background(frame: &Capture, needle: &str) -> Result<OpenColor, io::Error> {
    let (column, row) = find_text(frame, needle)?;
    Ok(cell_at(frame, column, row)?.bg)
}

fn assert_text_inside(frame: &Capture, needle: &str, left: u16, top: u16, right: u16, bottom: u16) -> TestResult {
    let (column, row) = find_text(frame, needle)?;
    assert!(
        column >= left && column <= right && row >= top && row <= bottom,
        "{needle:?} at ({column}, {row}) should stay inside ({left}, {top}) to ({right}, {bottom}):\n{}",
        frame.text()
    );
    Ok(())
}

fn assert_centered_switch(frame: &Capture, label: &str, value: &str) -> TestResult {
    let (_, row) = find_text(frame, label)?;
    let previous = find_text_on_row(frame, "‹", row)?;
    let value_column = find_text_on_row(frame, value, row)?;
    let next = find_text_on_row(frame, "›", row)?;
    let value_length = value.chars().count();
    let value_start = usize::from(value_column);
    let previous_column = usize::from(previous);
    let next_column = usize::from(next);

    assert!(
        value_start > previous_column + 1,
        "{value:?} should have space after the previous chevron:\n{}",
        frame.text()
    );
    assert!(
        next_column > value_start + value_length,
        "{value:?} should have space before the next chevron:\n{}",
        frame.text()
    );
    let value_middle = value_start + value_length.saturating_sub(1) / 2;
    let switch_middle = previous_column.midpoint(next_column);
    assert!(
        value_middle.abs_diff(switch_middle) <= 1,
        "{value:?} should stay centered between the chevrons:\n{}",
        frame.text()
    );
    Ok(())
}

fn cell_at(frame: &Capture, column: u16, row: u16) -> Result<&opentui::testing::Cell, io::Error> {
    frame
        .cell(u32::from(column), u32::from(row))
        .ok_or_else(|| io::Error::other(format!("cell ({column}, {row}) should exist")))
}

/// Wait for the asynchronous first listing, then paint it.
fn settle_icons(app: &TestApp, shell: &tfm::shell::ShellHandle) {
    // A silent test terminal settles only at the fallback deadline.
    app.advance(Duration::from_millis(320));
    // Test timers ride the manual clock, so walk past both protocol deadline ticks
    // before waiting for icon quiet: an unsettled gate caches without mounting.
    app.advance(Duration::from_millis(320));
    // A render can rebuild the bar and queue a fresh icon, so wait for a short
    // quiet window rather than one zero reading.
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

fn wait_saved(app: &TestApp, path: &std::path::Path, needle: &str) {
    assert!(
        app.wait_until(Duration::from_secs(5), || { fs::read_to_string(path).is_ok_and(|text| text.contains(needle)) }),
        "the config saves"
    );
}

fn wait_notice(app: &TestApp, needle: &str) {
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains(needle)), "the notice appears");
}

fn settle_listing(app: &TestApp, shell: &tfm::shell::ShellHandle) {
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0), "the listing settled");
    // Let the window stat debounce and its worker settle too.
    for _ in 0..70 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn escape_opens_the_root_menu_above_a_dimmed_workspace() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("root")?;
    let _shell = build(&app, &config)?;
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
fn the_menu_uses_plain_titles_a_blank_row_and_raster_icons() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("menu-structure")?;
    let shell = build(&app, &config)?;

    app.press("escape");
    settle_icons(&app, &shell);
    let root_frame = app.render();
    let root = root_frame.text();
    assert!(root.contains("Menu"), "the root menu should have a title:\n{root}");
    // The sidebar may draw ~ dividers; the menu panel itself may not.
    let panel_left = (root_frame.width - 36) / 2;
    for y in 0..root_frame.height {
        let mut panel_row = String::new();
        for x in panel_left..panel_left + 36 {
            if let Some(cell) = root_frame.cell(x, y) {
                panel_row.push_str(&cell.symbol);
            }
        }
        assert!(!panel_row.contains('~'), "the root menu should not have a divider below its title:\n{root}");
    }
    let (_, title_row) = find_text(&root_frame, "Menu")?;
    let (_, first_row) = find_text(&root_frame, "Settings")?;
    let (close_column, close_row) = find_icon_after_text(&root_frame, "Menu")?;
    assert_eq!(first_row, title_row + 2, "one blank row should separate the title and options:\n{root}");
    assert_eq!(close_row, title_row, "the close button should share the title row:\n{root}");
    assert!(
        close_column >= 73,
        "the close button at column {close_column} should stay near the panel's right edge:\n{root}"
    );
    for label in ["Settings", "Help", "About", "Quit"] {
        let (icon_column, icon_row) = find_icon_before_text(&root_frame, label)?;
        let (_, label_row) = find_text(&root_frame, label)?;
        assert_eq!(icon_row, label_row, "the {label} icon should share its row:\n{root}");
        assert!(icon_column < 50, "the {label} icon should sit before its label:\n{root}");
    }

    app.press("down");
    app.press("enter");
    let settings_frame = app.render();
    let settings = settings_frame.text();
    assert!(settings.contains("Settings"), "Settings should have a plain title:\n{settings}");
    assert!(!settings.contains("Menu · settings"), "Settings should not add a menu prefix:\n{settings}");
    // The sidebar may draw ~ dividers; the Settings panel itself may not.
    let settings_left = (settings_frame.width - 80) / 2;
    for y in 0..settings_frame.height {
        let mut panel_row = String::new();
        for x in settings_left..settings_left + 80 {
            if let Some(cell) = settings_frame.cell(x, y) {
                panel_row.push_str(&cell.symbol);
            }
        }
        assert!(!panel_row.contains('~'), "Settings should not have a divider below its title:\n{settings}");
    }
    assert!(settings.contains("‹"), "Settings should show the previous-value chevron:\n{settings}");
    assert!(settings.contains("›"), "Settings should show the next-value chevron:\n{settings}");
    assert_centered_switch(&settings_frame, "Theme", "Tokyo Night")?;
    assert_centered_switch(&settings_frame, "Theme mode", "Dark")?;
    assert_centered_switch(&settings_frame, "UI style", "Solid")?;
    assert!(
        settings.contains("Pick a theme, or System to match your terminal."),
        "Settings should show the description footer:\n{settings}"
    );
    assert!(!settings.contains("Applies now."), "Settings should not show decorative notices:\n{settings}");
    Ok(())
}

#[test]
fn settings_options_use_contiguous_one_cell_rows() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("settings-row-height")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");

    let frame = app.render();
    let (_, theme_row) = find_text(&frame, "Tokyo Night")?;
    let (_, mode_row) = find_text(&frame, "Dark")?;
    let (_, style_row) = find_text(&frame, "Solid")?;
    assert_eq!(
        (mode_row, style_row),
        (theme_row + 1, theme_row + 2),
        "Settings options should stay on contiguous one-cell rows:\n{}",
        frame.text()
    );
    Ok(())
}

#[test]
fn solid_and_outline_use_distinct_workspace_and_panel_surfaces() -> TestResult {
    let solid_app = TestApp::new(120, 24);
    let solid_config = TempConfig::new("solid-style")?;
    let _solid_shell = build_with_style(&solid_app, &solid_config, UiStyle::Solid);
    solid_app.press("escape");
    let solid = solid_app.render();

    assert_ne!(cell_at(&solid, 42, 8)?.symbol, "╭", "the solid menu should not draw a native border");
    assert_ne!(cell_at(&solid, 0, 0)?.symbol, "╭", "solid workspace chrome should not draw a native border");

    let outline_app = TestApp::new(120, 24);
    let outline_config = TempConfig::new("outline-style")?;
    let _outline_shell = build_with_style(&outline_app, &outline_config, UiStyle::Outline);
    outline_app.press("escape");
    let outline = outline_app.render();

    assert_eq!(cell_at(&outline, 42, 6)?.symbol, "╭", "the outline menu should draw a rounded border");
    assert_eq!(cell_at(&outline, 0, 0)?.symbol, "╭", "outline workspace chrome should draw a rounded border");
    Ok(())
}

#[test]
fn the_root_uses_portrait_geometry_and_settings_uses_landscape_geometry() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("floating-geometry")?;
    let _shell = build_with_style(&app, &config, UiStyle::Outline)?;

    app.press("escape");
    let root = app.render();
    assert_eq!(cell_at(&root, 42, 6)?.symbol, "╭", "the portrait root should start at 42,6");
    assert_eq!(cell_at(&root, 77, 6)?.symbol, "╮", "the portrait root should be 36 cells wide");
    assert_eq!(cell_at(&root, 42, 16)?.symbol, "╰", "the portrait root should be 10 cells tall");
    assert_eq!(cell_at(&root, 77, 16)?.symbol, "╯", "the portrait root should end at 77,16");

    app.press("down");
    app.press("enter");
    let settings = app.render();
    assert_eq!(cell_at(&settings, 20, 1)?.symbol, "╭", "the landscape panel should start at 20,1");
    assert_eq!(cell_at(&settings, 99, 1)?.symbol, "╮", "the landscape panel should be 80 cells wide");
    assert_eq!(cell_at(&settings, 20, 22)?.symbol, "╰", "the landscape panel should be 22 cells tall");
    assert_eq!(cell_at(&settings, 99, 22)?.symbol, "╯", "the landscape panel should end at 99,22");
    Ok(())
}

#[test]
fn floating_panels_keep_all_of_their_content_inside_their_bounds() -> TestResult {
    for (style, root_top, root_bottom) in [(UiStyle::Solid, 9, 14), (UiStyle::Outline, 9, 14)] {
        let app = TestApp::new(120, 24);
        let config = TempConfig::new("panel-content")?;
        let _shell = build_with_style(&app, &config, style)?;

        app.press("escape");
        let root = app.render();
        for label in ["Settings", "Help", "About", "Quit"] {
            assert_text_inside(&root, label, 42, root_top, 77, root_bottom)?;
        }

        app.press("down");
        app.press("enter");
        let settings = app.render();
        for label in ["Theme", "Theme mode", "UI style", "Appearance"] {
            assert_text_inside(&settings, label, 20, 1, 99, 22)?;
        }
        assert_eq!(
            settings.text().matches("Pick a theme, or System to match your terminal.").count(),
            1,
            "the active-row footer should stay on one line:\n{}",
            settings.text()
        );

        app.press("escape");
        app.press("f1");
        let help = app.render();
        for label in ["Lost? Start here.", "MOVE", "EDIT", "VIEW", "GO"] {
            assert_text_inside(&help, label, 2, 2, 117, 21)?;
        }

        app.press("escape");
        app.press("escape");
        let root_again = app.render();
        let (about_column, about_row) = find_text(&root_again, "About")?;
        app.click(about_column, about_row);
        let about = app.render();
        let (about_top, about_bottom) = match style {
            UiStyle::Solid => (2, 21),
            UiStyle::Outline => (1, 22),
        };
        for label in ["Version", "2.0.0", "License", "MIT", "Credits", "Website", "GitHub", "Update"] {
            assert_text_inside(&about, label, 37, about_top, 82, about_bottom)?;
        }
    }
    Ok(())
}

#[test]
fn the_settings_footer_wraps_at_the_minimum_width() -> TestResult {
    let app = TestApp::new(68, 24);
    let config = TempConfig::new("minimum-settings-width")?;
    let _shell = build_with_style(&app, &config, UiStyle::Outline)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");

    let frame = app.render();
    assert!(!frame.text().contains('ⓘ'), "the description marker should be a runtime image, not terminal text");
    let (help_column, help_row) = find_text(&frame, "Choose pictures")?;
    let (tail_column, tail_row) = find_text(&frame, "need a font that has them.")?;
    assert!(tail_row > help_row, "the footer should wrap instead of truncating:\n{}", frame.text());
    assert_eq!(tail_column, help_column, "wrapped footer lines should share the same left edge:\n{}", frame.text());
    assert!(!frame.text().contains("Applies now."), "the footer should not contain decorative notices");
    Ok(())
}

#[test]
fn the_settings_description_stays_on_the_bottom_row_and_wraps_upward() -> TestResult {
    let app = TestApp::new(68, 24);
    let config = TempConfig::new("bottom-settings-description")?;
    let shell = build_with_style(&app, &config, UiStyle::Outline)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");

    settle_icons(&app, &shell);
    let frame = app.render();
    let bottom_border = find_row_with_cell(&frame, 2, "╰")?;
    let bottom_content_row = bottom_border
        .checked_sub(2)
        .ok_or_else(|| io::Error::other("the Settings panel should have a bottom border and padding"))?;
    let (_, short_row) = find_text(&frame, "Pick a theme")?;
    assert_eq!(
        short_row,
        bottom_content_row,
        "a one-line description should stay on the bottom row:\n{}",
        frame.text()
    );
    assert!(
        !footer_marker_signature(&frame, "Pick a theme")?.trim().is_empty(),
        "the marker should share the description row:\n{}",
        frame.text()
    );

    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");

    let frame = app.render();
    let bottom_border = find_row_with_cell(&frame, 2, "╰")?;
    let bottom_content_row = bottom_border
        .checked_sub(2)
        .ok_or_else(|| io::Error::other("the Settings panel should have a bottom border and padding"))?;
    let (first_column, first_row) = find_text(&frame, "Choose pictures")?;
    let (last_column, last_row) = find_text(&frame, "need a font that has them.")?;
    assert!(
        last_row >= bottom_content_row.saturating_sub(1),
        "a wrapped description should reach the bottom of its block:\n{}",
        frame.text()
    );
    assert!(first_row < last_row, "a wrapped description should grow upward from the bottom row:\n{}", frame.text());
    assert_eq!(first_column, last_column, "wrapped footer lines should share the same left edge:\n{}", frame.text());
    assert!(
        !footer_marker_signature(&frame, "Choose pictures")?.trim().is_empty(),
        "the marker should move up with the first wrapped line:\n{}",
        frame.text()
    );
    assert!(
        footer_marker_signature(&frame, "need a font that has them.")?.trim().is_empty(),
        "the marker should not remain on the lower wrapped line:\n{}",
        frame.text()
    );
    Ok(())
}

#[test]
fn changing_the_ui_style_updates_the_open_panel_and_saves_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("style-save")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("right");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Outline"), "the live UI style should change:\n{text}");
    assert_eq!(cell_at(&frame, 20, 1)?.symbol, "╭", "the open Settings panel should become outlined");
    wait_saved(&app, &config.path, "ui-style = \"outline\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("ui-style = \"outline\""), "the UI style should be saved:\n{saved}");
    Ok(())
}

#[test]
fn the_ui_style_can_switch_back_to_solid_live() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("style-round-trip")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("right");
    app.press("left");

    let frame = app.render();
    assert!(frame.text().contains("Solid"), "the live UI style should return to Solid:\n{}", frame.text());
    assert_ne!(cell_at(&frame, 20, 1)?.symbol, "╭", "the open Settings panel should lose its border");
    wait_saved(&app, &config.path, "ui-style = \"solid\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("ui-style = \"solid\""), "the UI style should be saved:\n{saved}");
    Ok(())
}

#[test]
fn icon_style_and_mode_change_the_live_marker() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("icon-marker-live")?;
    let shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");

    settle_icons(&app, &shell);
    let filled = footer_marker_signature(&app.render(), "Pick a theme, or System to match your terminal.")?;
    assert!(!filled.trim().is_empty(), "the filled marker should be visible:\n{filled}");

    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("right");

    settle_icons(&app, &shell);
    let outline = footer_marker_signature(&app.render(), "Choose filled or outline icon artwork.")?;
    assert_ne!(outline, filled, "the outline style should change the marker artwork");

    app.press("down");
    app.press("right");
    app.press("right");

    settle_icons(&app, &shell);
    let forced = footer_marker_signature(&app.render(), "Choose pictures")?;
    assert!(forced.contains('\u{f02fd}'), "glyph mode should mount the outline information character:\n{forced}");
    Ok(())
}

#[test]
fn changing_icon_style_changes_the_escape_menu_artwork() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("icon-style-escape-menu")?;
    let shell = build(&app, &config)?;

    app.press("escape");
    settle_icons(&app, &shell);
    let filled_frame = app.render();
    let filled_settings = menu_icon_signature(&filled_frame, "Settings")?;
    let filled_help = menu_icon_signature(&filled_frame, "Help")?;
    let filled_about = menu_icon_signature(&filled_frame, "About")?;

    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("right");
    app.press("escape");
    app.press("escape");

    settle_icons(&app, &shell);
    let outline_frame = app.render();
    assert_ne!(
        filled_settings,
        menu_icon_signature(&outline_frame, "Settings")?,
        "Outline should change the Settings menu artwork"
    );
    assert_ne!(
        filled_help,
        menu_icon_signature(&outline_frame, "Help")?,
        "Outline should change the Help menu artwork"
    );
    assert_ne!(
        filled_about,
        menu_icon_signature(&outline_frame, "About")?,
        "Outline should change the About menu artwork"
    );
    Ok(())
}

#[test]
fn changing_icon_settings_updates_the_panel_and_saves_them() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("icon-settings-save")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("right");
    app.press("down");
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("Outline"), "the live icon style should change:\n{text}");
    assert!(text.contains("Blocks"), "the live icon mode should change:\n{text}");
    wait_saved(&app, &config.path, "icon-style = \"outline\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("icon-style = \"outline\""), "the icon style should be saved:\n{saved}");
    assert!(saved.contains("icon-mode = \"blocks\""), "the icon mode should be saved:\n{saved}");
    Ok(())
}

#[test]
fn enter_opens_the_implemented_settings_rows() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("settings")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");

    let text = app.render().text();
    assert!(text.contains("Appearance"), "the category should be visible:\n{text}");
    assert!(text.contains("Theme mode"), "the mode row should be visible:\n{text}");
    assert!(text.contains("Icon style"), "the icon style row should be visible:\n{text}");
    assert!(text.contains("Icon mode"), "the icon mode row should be visible:\n{text}");
    assert!(!text.contains("Icon transparency"), "the icon transparency row should stay hidden:\n{text}");
    assert!(text.contains("Tokyo Night"), "the current theme should be visible:\n{text}");
    assert!(!text.contains("Background"), "raw color rows should stay hidden:\n{text}");
    Ok(())
}

#[test]
fn right_adjusts_the_theme_and_saves_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("theme-save")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("OpenCode"), "the live theme value should change:\n{text}");
    wait_saved(&app, &config.path, "name = \"opencode\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("name = \"opencode\""), "the theme should be saved:\n{saved}");
    Ok(())
}

#[test]
fn the_theme_mode_can_be_adjusted_and_saved() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("mode-save")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("Light"), "the live mode should change:\n{text}");
    wait_saved(&app, &config.path, "mode = \"light\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("mode = \"light\""), "the mode should be saved:\n{saved}");
    Ok(())
}

#[test]
fn hovering_the_close_button_highlights_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("close-button-hover")?;
    let shell = build(&app, &config)?;

    app.press("escape");
    settle_icons(&app, &shell);
    let before = app.render();
    let (column, row) = find_icon_after_text(&before, "Menu")?;
    let before_cell = cell_at(&before, column, row)?;

    app.hover(column, row);

    settle_icons(&app, &shell);
    let after = app.render();
    let after_cell = cell_at(&after, column, row)?;
    assert_ne!(
        (after_cell.fg, after_cell.bg),
        (before_cell.fg, before_cell.bg),
        "hovering should highlight the close button"
    );
    Ok(())
}

#[test]
fn clicking_the_close_button_closes_the_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("close-button")?;
    let shell = build(&app, &config)?;

    app.press("escape");
    settle_icons(&app, &shell);
    let frame = app.render();
    let (column, row) = find_icon_after_text(&frame, "Menu")?;
    app.click(column, row);

    let text = app.render().text();
    assert!(!text.contains("Menu"), "the close button should dismiss the menu:\n{text}");
    assert!(text.contains("0 selected"), "the workspace should return:\n{text}");
    Ok(())
}

#[test]
fn a_second_escape_closes_the_root_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("escape-close")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    assert!(app.render().text().contains("Settings"), "the root menu opens");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    let text = app.render().text();
    assert!(!text.contains("Settings"), "the menu should close:\n{text}");
    assert!(text.contains("0 selected"), "the workspace should return:\n{text}");
    Ok(())
}

#[test]
fn clicking_the_scrim_closes_the_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("outside-click")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.click(0, 0);

    let text = app.render().text();
    assert!(!text.contains("Settings"), "the menu should close:\n{text}");
    assert!(text.contains("0 selected"), "the workspace should return:\n{text}");
    Ok(())
}

fn scrim_ui(style: tfm::config::ScrimStyle) -> UiSettings {
    UiSettings::new(UiStyle::Solid, tfm::config::TransparentBg::Off)
        .with_scrim(tfm::config::ScrimSettings::new(style, 50))
}

#[test]
fn clicking_the_scrim_closes_the_menu_when_the_style_is_none() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("outside-click-none")?;
    let _shell = build_with_ui(&app, &config, scrim_ui(tfm::config::ScrimStyle::None))?;

    app.press("escape");
    app.click(0, 0);

    let text = app.render().text();
    assert!(!text.contains("Settings"), "the transparent scrim still dismisses the menu:\n{text}");
    assert!(text.contains("0 selected"), "the workspace should return:\n{text}");
    Ok(())
}

#[test]
fn the_dim_scrim_fades_the_workspace_but_not_the_panel() -> TestResult {
    let none_app = TestApp::new(120, 24);
    let none_config = TempConfig::new("scrim-none-compare")?;
    let _none_shell = build_with_ui(&none_app, &none_config, scrim_ui(tfm::config::ScrimStyle::None))?;
    none_app.press("escape");
    let none_frame = none_app.render();

    let dim_app = TestApp::new(120, 24);
    let dim_config = TempConfig::new("scrim-dim")?;
    let _dim_shell = build_with_ui(&dim_app, &dim_config, scrim_ui(tfm::config::ScrimStyle::Dim))?;
    dim_app.press("escape");
    let dim_frame = dim_app.render();

    assert_ne!(
        last_text_foreground(&none_frame, "0 selected")?,
        last_text_foreground(&dim_frame, "0 selected")?,
        "the workspace content fades under dim"
    );
    assert_eq!(
        last_text_foreground(&none_frame, "Menu")?,
        last_text_foreground(&dim_frame, "Menu")?,
        "the panel is a sibling of the workspace and keeps its color"
    );
    Ok(())
}

#[test]
fn clicking_inside_the_panel_does_not_close_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("inside-click")?;
    let _shell = build(&app, &config)?;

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
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (column, row) = find_text(&frame, "Theme mode")?;
    app.click(column, row);
    app.press("right");

    let text = app.render().text();
    assert!(text.contains("Light"), "the clicked row should adjust:\n{text}");
    wait_saved(&app, &config.path, "mode = \"light\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("mode = \"light\""), "the selected row should save:\n{saved}");
    Ok(())
}

#[test]
fn hovering_a_settings_row_selects_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("row-hover")?;
    let _shell = build(&app, &config)?;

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
fn the_active_settings_category_keeps_the_workspace_selected_style() -> TestResult {
    let click_app = TestApp::new(120, 24);
    let click_config = TempConfig::new("category-click-style")?;
    let _click_shell = build(&click_app, &click_config)?;

    click_app.press("escape");
    click_app.press("down");
    click_app.press("enter");
    let frame = click_app.render();
    let (column, row) = find_text(&frame, "File view")?;
    click_app.click(column, row);
    let clicked = click_app.render();
    let clicked_style = (text_foreground(&clicked, "File view")?, text_background(&clicked, "File view")?);

    let resolution = tfm::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::new())?;
    let resolved = *resolution.theme();
    let selected_surface = resolved.surface_raised.blend(resolved.accent, 30);
    let selected_text = resolved.accent.readable_on(selected_surface);
    let expected_style = (
        OpenColor::rgb(selected_text.red(), selected_text.green(), selected_text.blue()),
        OpenColor::rgb(selected_surface.red(), selected_surface.green(), selected_surface.blue()),
    );
    assert_eq!(clicked_style, expected_style, "a clicked category uses the workspace selected colors");

    click_app.press("shift+tab");
    let search_focused = click_app.render();
    let search_style = (text_foreground(&search_focused, "File view")?, text_background(&search_focused, "File view")?);
    assert_eq!(search_style, clicked_style, "moving focus to search keeps the category selected");

    click_app.press("tab");
    click_app.press("enter");
    let entered = click_app.render();
    let entered_style = (text_foreground(&entered, "File view")?, text_background(&entered, "File view")?);
    assert_eq!(entered_style, clicked_style, "moving into the rows keeps the category selected");

    let keyboard_app = TestApp::new(120, 24);
    let keyboard_config = TempConfig::new("category-keyboard-style")?;
    let _keyboard_shell = build(&keyboard_app, &keyboard_config)?;
    keyboard_app.press("escape");
    keyboard_app.press("down");
    keyboard_app.press("enter");
    keyboard_app.press("down");
    let keyboard_selected = keyboard_app.render();
    let keyboard_style =
        (text_foreground(&keyboard_selected, "File view")?, text_background(&keyboard_selected, "File view")?);
    assert_eq!(keyboard_style, clicked_style, "pointer and keyboard selection use the same colors");

    keyboard_app.press("enter");
    let keyboard_entered = keyboard_app.render();
    let keyboard_entered_style =
        (text_foreground(&keyboard_entered, "File view")?, text_background(&keyboard_entered, "File view")?);
    assert_eq!(keyboard_entered_style, clicked_style, "keyboard entry keeps the category selected");
    Ok(())
}

#[test]
fn hovering_a_settings_category_uses_the_hover_style() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("category-hover-style")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let resolution = tfm::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::new())?;
    let resolved = *resolution.theme();
    let hover_surface = OpenColor::rgb(
        resolved.surface_selected.red(),
        resolved.surface_selected.green(),
        resolved.surface_selected.blue(),
    );
    let hover_text =
        OpenColor::rgb(resolved.text_selected.red(), resolved.text_selected.green(), resolved.text_selected.blue());
    let active_surface = resolved.surface_raised.blend(resolved.accent, 30);
    let active_surface = OpenColor::rgb(active_surface.red(), active_surface.green(), active_surface.blue());

    let (column, row) = find_text(&frame, "File view")?;
    app.hover(column, row);
    let hovered = app.render();
    assert_eq!(text_background(&hovered, "File view")?, hover_surface, "a hovered category shows the hover surface");
    assert_eq!(text_foreground(&hovered, "File view")?, hover_text, "a hovered category shows hover text");
    assert_eq!(
        text_background(&hovered, "Appearance")?,
        active_surface,
        "the active category keeps selection over hover"
    );

    let (column, row) = find_text(&hovered, "Advanced")?;
    app.hover(column, row);
    let moved = app.render();
    assert_eq!(text_background(&moved, "Advanced")?, hover_surface, "the new category takes the hover");
    let resting_surface =
        OpenColor::rgb(resolved.surface_raised.red(), resolved.surface_raised.green(), resolved.surface_raised.blue());
    assert_eq!(text_background(&moved, "File view")?, resting_surface, "the left category rests");
    Ok(())
}

#[test]
fn a_running_search_mutes_the_whole_category_column() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("category-muted-search")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("theme");

    let resolution = tfm::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::new())?;
    let muted = resolution.theme().text_muted;
    let muted = OpenColor::rgb(muted.red(), muted.green(), muted.blue());
    let frame = app.render();
    for label in ["Appearance", "File view", "Advanced"] {
        assert_eq!(text_foreground(&frame, label)?, muted, "{label} mutes while searching");
    }
    Ok(())
}

#[test]
fn a_match_stays_amber_on_the_selected_row() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("selected-match-amber")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("theme");

    let resolution = tfm::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::new())?;
    let resolved = *resolution.theme();
    let selected_surface = resolved.surface_raised.blend(resolved.accent, 30);
    let warning = resolved.feedback_warning.readable_on(selected_surface);
    let warning = OpenColor::rgb(warning.red(), warning.green(), warning.blue());
    let frame = app.render();
    assert_eq!(
        text_foreground(&frame, "Theme")?,
        warning,
        "the matched characters keep the amber tint on the selected row:\n{}",
        frame.text()
    );
    Ok(())
}

#[test]
fn clicking_the_previous_chevron_selects_the_previous_value() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("previous-chevron-click")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (column, row) = find_text(&frame, "‹")?;
    app.click(column, row);

    let text = app.render().text();
    assert!(text.contains("System"), "the previous chevron should select the previous value:\n{text}");
    assert!(!text.contains("Tokyo Night"), "the previous chevron should replace the current value:\n{text}");
    Ok(())
}

#[test]
fn clicking_the_next_chevron_selects_the_next_value() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("next-chevron-click")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (column, row) = find_text(&frame, "›")?;
    app.click(column, row);

    let text = app.render().text();
    assert!(text.contains("OpenCode"), "the next chevron should select the next value:\n{text}");
    assert!(!text.contains("Tokyo Night"), "the next chevron should replace the current value:\n{text}");
    Ok(())
}

#[test]
fn clicking_the_centered_value_advances_it_once() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("value-click")?;
    let _shell = build(&app, &config)?;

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
    let _shell = build(&app, &config)?;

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
    let _shell = build(&app, &config)?;

    app.press("ctrl+`");
    app.press("escape");

    let text = app.render().text();
    assert!(!text.contains("Settings"), "the terminal should keep Escape:\n{text}");
    assert!(text.contains("Terminal ·"), "the terminal should stay open:\n{text}");
    Ok(())
}

#[test]
fn hovering_a_root_item_selects_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("hover")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "Help")?;
    app.hover(column, row);
    app.press("enter");

    let text = app.render().text();
    assert!(text.contains("Lost? Start here."), "the hovered item should activate:\n{text}");
    Ok(())
}

#[test]
fn clicking_about_opens_the_project_information() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("about")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "About")?;
    app.click(column, row);

    let text = app.render().text();
    for needle in [
        "tfm",
        "terminal file manager",
        "Version",
        "2.0.0",
        "License",
        "MIT",
        "Credits",
        "Website",
        "GitHub",
        "Update",
        "Check for updates",
    ] {
        assert!(text.contains(needle), "About should show {needle}:\n{text}");
    }
    assert!(!text.contains("A Rust rewrite"), "the old rewrite line is gone:\n{text}");
    assert!(!text.contains('▸'), "selection uses the row surface, not an arrow marker:\n{text}");
    Ok(())
}

#[test]
fn about_drills_into_credits_returns_and_activates_a_link() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("about-credits")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "About")?;
    app.click(column, row);
    app.press("enter");
    let credits = app.render().text();
    for needle in ["← About", "PROJECTS", "OpenTUI", "OpenCode", "themes, inspired", "Nautilus"] {
        assert!(credits.contains(needle), "Credits should show {needle}:\n{credits}");
    }
    app.press("escape");
    let main = app.render().text();
    assert!(main.contains("Version") && main.contains("Credits"), "Escape returns to About:\n{main}");
    app.press("enter");
    app.press("down");
    let link = app.render().text();
    assert!(link.contains("← About") && link.contains("OpenTUI"), "credits stays open:\n{link}");
    app.press("enter");
    app.advance(Duration::from_millis(40));
    let after = app.render().text();
    assert!(!after.contains("Couldn't open"), "TFM_NO_OPEN suppresses the link spawn:\n{after}");
    assert!(after.contains("PROJECTS"), "the Credits page stays open after opening a link:\n{after}");
    app.press("escape");
    let main = app.render().text();
    assert!(main.contains("Version"), "Escape returns to the main page:\n{main}");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert!(!app.render().text().contains("Version"), "Escape on the main page closes About");
    Ok(())
}

#[test]
fn a_live_theme_change_recolors_the_open_settings_panel() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("panel-theme")?;
    let shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let before = app.render();
    let (column, row) = find_text(&before, "Theme mode")?;
    let before_color = cell_at(&before, column, row)?.fg;
    let before_background = cell_at(&before, column, row)?.bg;
    let (selected_column, selected_row) = find_text(&before, "Theme")?;
    let before_selection = cell_at(&before, selected_column, selected_row)?.bg;

    let settings = ThemeSettings::new(ThemeName::parse("github")?, ThemeMode::Dark, ThemeOverrides::default());
    shell.set_theme(&settings)?;
    let after = app.render();
    let after_color = cell_at(&after, column, row)?.fg;
    let after_background = cell_at(&after, column, row)?.bg;
    let after_selection = cell_at(&after, selected_column, selected_row)?.bg;

    assert_ne!(before_color, after_color, "the open panel should follow the live theme");
    assert_ne!(before_background, after_background, "the open panel surface should follow the live theme");
    assert_ne!(before_selection, after_selection, "the focused selection should use the live theme");
    assert_eq!(after_selection, OpenColor::rgb(0x16, 0x1b, 0x22), "the selection should use the new accent background");
    Ok(())
}

#[test]
fn a_live_theme_change_recolors_every_floating_text_layer() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("all-floating-layers")?;
    let shell = build(&app, &config)?;
    let settings = ThemeSettings::new(ThemeName::parse("github")?, ThemeMode::Dark, ThemeOverrides::default());
    shell.set_theme(&settings)?;

    app.press("escape");
    let root = app.render();
    assert_eq!(text_foreground(&root, "Menu")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&root, "Settings")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_background(&root, "Settings")?, OpenColor::rgb(0x01, 0x04, 0x09));

    app.press("down");
    app.press("enter");
    app.press("tab");
    // A collapsed field cycles only category and rows, so search opens by
    // typing; the space then Backspace leaves an open, empty field.
    app.press(" ");
    app.press("backspace");
    let settings_panel = app.render();
    assert_eq!(text_foreground(&settings_panel, "Settings")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&settings_panel, "Search")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&settings_panel, "Search settings")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&settings_panel, "Appearance")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_background(&settings_panel, "Appearance")?, OpenColor::rgb(0x1b, 0x34, 0x52));
    assert_eq!(text_foreground(&settings_panel, "Theme")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_background(&settings_panel, "Theme")?, OpenColor::rgb(0x16, 0x1b, 0x22));
    assert_eq!(text_foreground(&settings_panel, "Theme mode")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_foreground(&settings_panel, "Dark")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&settings_panel, "Pick a theme")?, OpenColor::rgb(0x8b, 0x94, 0x9e));

    app.press("escape");
    app.press("escape");
    app.press("f1");
    let help = app.render();
    assert_eq!(text_foreground(&help, "MOVE")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&help, "Find it")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_foreground(&help, "The only ones you need to get started.")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_background(&help, "MOVE")?, OpenColor::rgb(0x01, 0x04, 0x09));

    app.press("escape");
    app.press("escape");
    let root_again = app.render();
    let (about_column, about_row) = find_text(&root_again, "About")?;
    app.click(about_column, about_row);
    let about = app.render();
    assert_eq!(text_foreground(&about, "About")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&about, "Version")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_foreground(&about, "2.0.0")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(last_text_foreground(&about, "terminal file manager")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&about, "Website")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    Ok(())
}

#[test]
fn a_failed_save_stays_visible_after_the_menu_closes() -> TestResult {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new()?;
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!("tfm-menu-save-failure-{}-{sequence}", std::process::id()));
    fs::create_dir(&directory)?;
    let location = ConfigLocation { path: directory.clone(), origin: ConfigOrigin::Default };
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            settings: Some(&ThemeSettings::default()),
            config_location: Some(location),
            places: Some(tree.places()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("right");

    wait_notice(&app, "Settings not saved");
    let open = app.render().text();
    assert!(open.contains("Settings not saved"), "the panel should show the failure:\n{open}");
    assert!(open.contains("OpenCode"), "the live theme should remain changed:\n{open}");

    app.press("escape");
    let closed = app.render().text();
    assert!(closed.contains("Settings not saved"), "the notice should remain visible:\n{closed}");
    fs::remove_dir(directory)?;
    Ok(())
}

#[test]
fn a_failed_ui_style_save_keeps_the_live_outline_and_shows_the_error() -> TestResult {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new()?;
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!("tfm-menu-style-failure-{}-{sequence}", std::process::id()));
    fs::create_dir(&directory)?;
    let location = ConfigLocation { path: directory.clone(), origin: ConfigOrigin::Default };
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            settings: Some(&ThemeSettings::default()),
            config_location: Some(location),
            places: Some(tree.places()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);
    let settings = ThemeSettings::new(ThemeName::parse("github")?, ThemeMode::Dark, ThemeOverrides::default());
    shell.set_theme(&settings)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("right");

    wait_notice(&app, "Settings not saved");
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Settings not saved"), "the panel should show the failure:\n{text}");
    assert_eq!(last_text_foreground(&frame, "Settings not saved")?, OpenColor::rgb(0xf8, 0x51, 0x49));
    assert!(text.contains("Outline"), "the live UI style should remain changed:\n{text}");
    assert_eq!(cell_at(&frame, 20, 1)?.symbol, "╭", "the live panel should remain outlined");
    fs::remove_dir(directory)?;
    Ok(())
}

#[test]
fn a_search_with_no_matches_cannot_adjust_a_setting() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("no-results")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("not a setting");
    app.press("right");

    let text = app.render().text();
    assert!(!text.contains("OpenCode"), "a hidden row must not adjust:\n{text}");
    assert!(!text.contains("Settings not saved"), "a hidden row must not save:\n{text}");
    Ok(())
}

#[test]
fn f1_opens_help() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("help")?;
    let _shell = build(&app, &config)?;

    app.press("f1");

    let text = app.render().text();
    assert!(text.contains("Lost? Start here."), "Help should open:\n{text}");
    assert!(text.contains("MOVE"), "Help should show the move card:\n{text}");
    assert!(text.contains("Ctrl+C"), "Help should show the live copy key:\n{text}");
    assert!(
        text.contains("F1 opens or closes this · ↑/↓ or wheel to scroll"),
        "the pinned footer should show:\n{text}"
    );
    Ok(())
}

#[test]
fn f1_toggles_help_closed_from_the_keyboard() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("help-toggle")?;
    let _shell = build(&app, &config)?;

    app.press("f1");
    assert!(app.render().text().contains("Lost? Start here."), "F1 opens Help");
    app.press("f1");
    app.advance(Duration::from_millis(60));
    let text = app.render().text();
    assert!(!text.contains("Lost? Start here."), "F1 closes Help:\n{text}");
    assert!(text.contains("0 selected"), "the workspace returns:\n{text}");
    Ok(())
}

#[test]
fn f1_switches_the_root_menu_to_help_and_closes_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("help-root-switch")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("f1");
    let help = app.render().text();
    assert!(help.contains("Lost? Start here."), "F1 switches the root menu to Help:\n{help}");
    assert!(!help.contains("Quit"), "the root rows leave:\n{help}");

    app.press("f1");
    app.advance(Duration::from_millis(60));
    let text = app.render().text();
    assert!(!text.contains("Lost? Start here."), "F1 closes Help:\n{text}");
    assert!(text.contains("0 selected"), "the workspace returns:\n{text}");
    Ok(())
}

#[test]
fn help_poster_shows_full_card_and_mouse_and_tip_text() -> TestResult {
    for width in [100, 120] {
        let app = TestApp::new(width, 40);
        let config = TempConfig::new("help-full-text")?;
        let _shell = build(&app, &config)?;

        app.press("f1");
        let top = app.render().text();
        for label in [
            "Walk around",
            "Up a folder",
            "Duplicate",
            "Hidden files",
            "Grid or list",
            "Command palette",
            "Other pane",
            "Terminal here",
        ] {
            assert!(top.contains(label), "at {width} columns, {label:?} should not truncate:\n{top}");
        }

        app.press("end");
        let bottom = app.render().text();
        for label in [
            "Right-click",
            "More actions",
            "Drag select",
            "Select multiple",
            "Ctrl+Drag",
            "Drop onto folder",
            "Wheel-click",
            "shift+clicks highlights tui not files?",
            "do alt+click or edit your terminal config",
            "mouse doesnt work on tty?",
        ] {
            assert!(bottom.contains(label), "at {width} columns, {label:?} should not truncate:\n{bottom}");
        }
    }
    Ok(())
}

#[test]
fn help_initial_content_follows_the_loaded_yazi_preset() -> TestResult {
    let tree = TempTree::new()?;
    let config = TempConfig::new("help-yazi")?;
    fs::write(&config.path, "[keys]\npreset = \"yazi\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config.path))?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

    app.press("f1");
    let text = app.render().text();
    assert!(text.contains("Lost? Start here."), "Help should open:\n{text}");
    assert!(text.contains("MOVE"), "the poster renders its cards:\n{text}");
    assert!(text.contains('Y'), "Yazi copy is y:\n{text}");
    assert!(!text.contains("Ctrl+C"), "the default copy key should not show:\n{text}");
    Ok(())
}

#[test]
fn help_scrolls_with_keys_and_wheel_while_footer_stays_pinned() -> TestResult {
    let footer = "F1 opens or closes this · ↑/↓ or wheel to scroll";
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("help-scroll")?;
    let _shell = build(&app, &config)?;

    app.press("f1");
    let top = app.render();
    let top_text = top.text();
    assert!(top_text.contains("Lost? Start here."), "{top_text}");
    let (_, footer_row) = find_text(&top, footer)?;
    let (_, hero_row) = find_text(&top, "Lost? Start here.")?;

    app.press("down");
    let down = app.render();
    let (_, moved_row) = find_text(&down, "Lost? Start here.")?;
    assert!(moved_row < hero_row, "Down scrolls three rows:\n{}", down.text());

    app.press("end");
    let bottom = app.render().text();
    assert!(bottom.contains("mouse doesnt work on tty?"), "End reaches the last tip:\n{bottom}");
    assert!(bottom.contains(footer), "the footer stays pinned:\n{bottom}");

    app.press("home");
    assert!(app.render().text().contains("Lost? Start here."), "Home returns to the top");

    app.press("pagedown");
    assert!(!app.render().text().contains("Lost? Start here."), "PageDown scrolls one viewport");

    app.press("home");
    let before = app.render();
    let (_, before_row) = find_text(&before, "Lost? Start here.")?;
    app.scroll(60, 12, true);
    let after = app.render();
    let (_, after_row) = find_text(&after, "Lost? Start here.")?;
    assert!(after_row < before_row, "the wheel scrolls the poster body");
    let (_, after_footer_row) = find_text(&after, footer)?;
    assert_eq!(after_footer_row, footer_row, "the footer never scrolls away");
    Ok(())
}

#[test]
fn the_ellipsis_row_follows_the_wrap_mode() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("wrap-gate")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    // File view category owns Name wrap and the gated ellipsis row.
    app.press("down");
    app.press("enter");
    let text = app.render().text();
    assert!(text.contains("Ellipsis position"), "the row shows while wrap is none:\n{text}");

    for _ in 0..5 {
        app.press("down");
    }
    app.press("right");

    let text = app.render().text();
    assert!(!text.contains("Ellipsis position"), "the row hides once wrap is not none:\n{text}");
    wait_saved(&app, &config.path, "wrap = \"char\"");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("wrap = \"char\""), "the wrap change was saved:\n{saved}");
    Ok(())
}

#[test]
fn a_visible_save_error_stays_inside_the_panel() -> TestResult {
    let id = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tfm-menu-readonly-{}-{id}", std::process::id()));
    fs::create_dir_all(&dir)?;
    // A regular file as config.toml's parent makes the save fail with ENOTDIR
    // for root and non-root alike.
    let blocked_parent = dir.join("config-parent");
    fs::write(&blocked_parent, "")?;
    let path = blocked_parent.join("config.toml");

    let app = TestApp::new(120, 24);
    let tree = TempTree::new()?;
    let location = ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default };
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            settings: Some(&ThemeSettings::default()),
            config_location: Some(location),
            places: Some(tree.places()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("right");

    wait_notice(&app, "Settings not saved");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Settings not saved"), "the failed save is visible:\n{text}");
    // The global notice row may repeat the message at the top of the screen;
    // the panel's own error row must sit inside the panel with the footer.
    let error_inside = (1..=22).any(|y| {
        let row = frame.row(y);
        row.find("Settings not saved").is_some_and(|x| x >= 20 && x + "Settings not saved".len() <= 99)
    });
    assert!(error_inside, "the panel error row stays inside the panel:\n{text}");
    assert_text_inside(&frame, "Theme mode", 20, 1, 99, 22)?;
    assert_text_inside(&frame, "Pick a theme, or System to match your terminal.", 20, 1, 99, 22)?;
    let _ = fs::remove_file(&blocked_parent);
    let _ = fs::remove_dir(&dir);
    Ok(())
}

#[test]
fn tab_cycles_through_every_settings_pane() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("tabcycle")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    let text = app.render().text();
    assert!(text.contains("Tile width"), "Category pane moved to File view:\n{text}");

    app.press("tab");
    let text = app.render().text();
    assert!(text.contains("Choose the startup file view."), "Row pane owns the row help:\n{text}");

    app.press("tab");
    app.type_text("zzz");
    let text = app.render().text();
    assert!(!text.contains("Tile height"), "Search pane types again:\n{text}");

    app.press("tab");
    let text = app.render().text();
    assert!(text.contains("zzz"), "Tab returns to the category pane with the search still open:\n{text}");
    Ok(())
}

#[test]
fn ctrl_q_quits_from_the_root_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("menuquit")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    assert!(app.render().text().contains("Settings"), "the root menu is open");
    app.press("ctrl+q");
    assert!(app.is_quitting(), "quit works from the root menu");
    Ok(())
}

#[test]
fn ctrl_q_quits_from_settings_without_breaking_type_to_search() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("settingsquit")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("q");
    assert!(!app.is_quitting(), "typing q searches, it does not quit");
    app.press("ctrl+q");
    assert!(app.is_quitting(), "quit works while the search field owns focus");
    Ok(())
}

#[test]
fn remapped_and_unbound_quit_keys_apply_inside_the_menu() -> TestResult {
    let tree = TempTree::new()?;
    let config = TempConfig::new("menuremap")?;
    fs::write(&config.path, "[keys]\n\"app.quit\" = [\"ctrl+x\"]\n")?;
    let loaded = tfm::config::load_startup(Some(&config.path))?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("ctrl+q");
    assert!(!app.is_quitting(), "the old quit key is gone in the menu");
    app.press("ctrl+x");
    assert!(app.is_quitting(), "the remapped quit key works in the menu");

    let tree2 = TempTree::new()?;
    let config2 = TempConfig::new("menuunbind")?;
    fs::write(&config2.path, "[keys]\n\"app.quit\" = []\n")?;
    let loaded2 = tfm::config::load_startup(Some(&config2.path))?;
    let app2 = TestApp::new(120, 24);
    support::no_open();
    let _shell2 = tfm::shell::build(
        &app2,
        &tree2.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded2), places: Some(tree2.places()), ..Default::default() },
    );

    app2.press("escape");
    app2.press("ctrl+q");
    assert!(!app2.is_quitting(), "unbound quit stays inert in the menu");
    Ok(())
}

#[test]
fn the_scroll_hint_appears_only_when_rows_overflow() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("scrollhint")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let text = app.render().text();
    assert!(!text.contains("Scroll with ↑/↓ or the wheel"), "nine Appearance rows fit without a hint:\n{text}");

    // Eight rows down from Appearance reaches Keys, the long binding list.
    for _ in 0..8 {
        app.press("down");
    }
    app.press("enter");
    let frame = app.render();
    let mut hint = None;
    for y in 0..24_u32 {
        if let Some(x) = frame.row(y).find("Scroll with ↑/↓ or the wheel") {
            hint = Some((x, y));
        }
    }
    let (x, y) = hint.ok_or_else(|| io::Error::other("the scroll hint should be visible"))?;
    let hint = "Scroll with ↑/↓ or the wheel";
    let column = usize::from(cell_column_for_byte(&frame, y, x)?);
    assert_eq!(
        column + hint.chars().count(),
        99,
        "the hint reaches the right edge of the 80-cell panel:\n{}",
        frame.text()
    );
    assert_eq!(frame.row(y).trim(), hint, "the hint owns its row below the list:\n{}", frame.text());
    Ok(())
}

#[test]
fn selection_at_the_bottom_of_a_long_list_stays_visible() -> TestResult {
    let app = TestApp::new(120, 16);
    let config = TempConfig::new("bottomselect")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    // Eight rows down from Appearance reaches Keys, the long binding list.
    for _ in 0..8 {
        app.press("down");
    }
    app.press("enter");
    for _ in 0..tfm::keys::action::Action::all().count() {
        app.press("down");
    }

    let last = tfm::keys::action::Action::all().last().expect("actions exist");
    let text = app.render().text();
    assert!(text.contains(last.label()), "the selected bottom row stays visible:\n{text}");
    Ok(())
}

#[test]
fn the_hint_hides_when_the_rows_exactly_fit() -> TestResult {
    let app = TestApp::new(120, 15);
    let config = TempConfig::new("exactfit")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let text = app.render().text();
    assert!(!text.contains("Scroll with ↑/↓ or the wheel"), "nine Appearance rows in nine slots need no hint:\n{text}");

    let app2 = TestApp::new(120, 14);
    let config2 = TempConfig::new("oneover")?;
    let _shell2 = build(&app2, &config2)?;
    app2.press("escape");
    app2.press("down");
    app2.press("enter");
    assert!(app2.render().text().contains("Scroll with ↑/↓ or the wheel"), "one row over earns the hint");
    Ok(())
}

#[test]
fn the_hint_and_a_save_error_coexist_inside_the_panel() -> TestResult {
    let id = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tfm-menu-hinterr-{}-{id}", std::process::id()));
    fs::create_dir_all(&dir)?;
    // A regular file as config.toml's parent makes the save fail with ENOTDIR
    // for root and non-root alike.
    let blocked_parent = dir.join("config-parent");
    fs::write(&blocked_parent, "")?;
    let path = blocked_parent.join("config.toml");

    let app = TestApp::new(120, 13);
    let tree = TempTree::new()?;
    let location = ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default };
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            settings: Some(&ThemeSettings::default()),
            config_location: Some(location),
            places: Some(tree.places()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    // Seven rows down from Appearance reaches Notifications, whose rows
    // overflow a 13-row panel once the save error takes a row.
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    app.press("right");
    wait_notice(&app, "Settings not saved");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Settings not saved"), "the save error is visible:\n{text}");
    assert!(text.contains("Scroll with ↑/↓ or the wheel"), "the hint survives the save error:\n{text}");
    let mut hint_row = None;
    for y in 0..13_u32 {
        if frame.row(y).contains("Scroll with ↑/↓ or the wheel") {
            hint_row = Some(y);
        }
    }
    let y = hint_row.ok_or_else(|| io::Error::other("hint row"))?;
    let row = frame.row(y);
    let hint = "Scroll with ↑/↓ or the wheel";
    let byte = row.find(hint).ok_or_else(|| io::Error::other("hint column"))?;
    let column = usize::from(cell_column_for_byte(&frame, y, byte)?);
    assert_eq!(column + hint.chars().count(), 99, "the hint sits against the right edge of the panel: {row:?}");
    assert!(row[byte + hint.len()..].trim().is_empty(), "the hint owns the rest of its row: {row:?}");
    let _ = fs::remove_file(&blocked_parent);
    let _ = fs::remove_dir(&dir);
    Ok(())
}

fn repeat_key(app: &TestApp, shortcut: &str) {
    let Some(mut key) = opentui::input::KeyEvent::from_shortcut(shortcut) else { return };
    key.kind = opentui::input::KeyEventKind::Repeat;
    app.key(key);
}

fn release_key(app: &TestApp, shortcut: &str) {
    let Some(mut key) = opentui::input::KeyEvent::from_shortcut(shortcut) else { return };
    key.kind = opentui::input::KeyEventKind::Release;
    app.key(key);
}

#[test]
fn a_held_theme_key_applies_once_per_frame() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("theme-hold")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    let _ = app.render();

    // A compositor repeat burst lands before the next paint. Only the first
    // notch may reach the theme, or a burst queues one full repaint each.
    for _ in 0..10 {
        repeat_key(&app, "right");
    }
    let text = app.render().text();
    assert!(text.contains("OpenCode"), "one repeat notch should apply:\n{text}");
    assert!(!text.contains("Aura"), "the rest of the burst should coalesce:\n{text}");

    // The next painted frame admits the next notch.
    repeat_key(&app, "right");
    let text = app.render().text();
    assert!(text.contains("Aura"), "a new frame should admit one more notch:\n{text}");
    Ok(())
}

#[test]
fn a_press_and_its_release_apply_once() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("theme-release")?;
    let _shell = build(&app, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    let _ = app.render();

    app.press("right");
    release_key(&app, "right");
    let text = app.render().text();
    assert!(text.contains("OpenCode"), "the tap applies exactly once:\n{text}");
    assert!(!text.contains("Aura"), "the release must not apply again:\n{text}");
    Ok(())
}
