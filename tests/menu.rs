//! Check the floating Escape menu and Settings panel.

use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, TestApp};
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tfm::config::{Config, ConfigLocation, ConfigOrigin, LoadedConfig, UiSettings, UiStyle};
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

fn build_with_style(app: &TestApp, config: &TempConfig, ui_style: UiStyle) -> tfm::shell::ShellHandle {
    let loaded = LoadedConfig {
        config: Config { theme: ThemeSettings::default(), ui: UiSettings::new(ui_style) },
        location: ConfigLocation { path: config.path.clone(), origin: ConfigOrigin::Default },
        warnings: Vec::new(),
    };
    tfm::shell::build_with_loaded_config(app, &target(), &loaded)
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
    let mut consumed = 0;
    for column in 0..frame.width {
        if consumed == byte {
            return u16::try_from(column).map_err(io::Error::other);
        }
        let cell =
            frame.cell(column, row).ok_or_else(|| io::Error::other(format!("cell ({column}, {row}) should exist")))?;
        consumed += cell.symbol.len();
    }
    Err(io::Error::other(format!("byte {byte} should map to a cell")))
}

fn text_foreground(frame: &Capture, needle: &str) -> Result<OpenColor, io::Error> {
    let (column, row) = find_text(frame, needle)?;
    Ok(cell_at(frame, column, row)?.fg)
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
fn the_menu_uses_plain_titles_a_blank_row_and_a_close_button() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("menu-structure")?;
    let _shell = build(&app, &config);

    app.press("escape");
    let root_frame = app.render();
    let root = root_frame.text();
    assert!(root.contains("Menu"), "the root menu should have a title:\n{root}");
    assert!(!root.contains('~'), "the root menu should not have a divider below its title:\n{root}");
    let (_, title_row) = find_text(&root_frame, "Menu")?;
    let (_, first_row) = find_text(&root_frame, "Settings")?;
    let (close_column, close_row) = find_text(&root_frame, "X")?;
    assert_eq!(first_row, title_row + 2, "one blank row should separate the title and options:\n{root}");
    assert_eq!(close_row, title_row, "the close button should share the title row:\n{root}");
    assert_eq!(close_column, 75, "the close button should stay near the panel's right edge:\n{root}");

    app.press("down");
    app.press("enter");
    let settings = app.render().text();
    assert!(settings.contains("Settings"), "Settings should have a plain title:\n{settings}");
    assert!(!settings.contains("Menu · settings"), "Settings should not add a menu prefix:\n{settings}");
    assert!(!settings.contains('~'), "Settings should not have a divider below its title:\n{settings}");
    assert!(settings.contains("‹"), "Settings should show the previous-value chevron:\n{settings}");
    assert!(settings.contains("›"), "Settings should show the next-value chevron:\n{settings}");
    let settings_frame = app.render();
    assert_centered_switch(&settings_frame, "Theme", "Tokyo Night")?;
    assert_centered_switch(&settings_frame, "Theme mode", "Dark")?;
    assert_centered_switch(&settings_frame, "UI style", "Solid")?;
    assert!(settings.contains("Choose a built-in theme."), "Settings should show the description footer:\n{settings}");
    assert!(!settings.contains("Applies now."), "Settings should not show decorative notices:\n{settings}");
    Ok(())
}

#[test]
fn settings_options_use_contiguous_one_cell_rows() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("settings-row-height")?;
    let _shell = build(&app, &config);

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

    assert_eq!(cell_at(&outline, 42, 7)?.symbol, "╭", "the outline menu should draw a rounded border");
    assert_eq!(cell_at(&outline, 0, 0)?.symbol, "╭", "outline workspace chrome should draw a rounded border");
    Ok(())
}

#[test]
fn the_root_uses_portrait_geometry_and_settings_uses_landscape_geometry() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("floating-geometry")?;
    let _shell = build_with_style(&app, &config, UiStyle::Outline);

    app.press("escape");
    let root = app.render();
    assert_eq!(cell_at(&root, 42, 7)?.symbol, "╭", "the portrait root should start at 42,7");
    assert_eq!(cell_at(&root, 77, 7)?.symbol, "╮", "the portrait root should be 36 cells wide");
    assert_eq!(cell_at(&root, 42, 16)?.symbol, "╰", "the portrait root should be 10 cells tall");
    assert_eq!(cell_at(&root, 77, 16)?.symbol, "╯", "the portrait root should end at 77,16");

    app.press("down");
    app.press("enter");
    let settings = app.render();
    assert_eq!(cell_at(&settings, 20, 3)?.symbol, "╭", "the landscape panel should start at 20,3");
    assert_eq!(cell_at(&settings, 99, 3)?.symbol, "╮", "the landscape panel should be 80 cells wide");
    assert_eq!(cell_at(&settings, 20, 20)?.symbol, "╰", "the landscape panel should be 18 cells tall");
    assert_eq!(cell_at(&settings, 99, 20)?.symbol, "╯", "the landscape panel should end at 99,20");
    Ok(())
}

#[test]
fn floating_panels_keep_all_of_their_content_inside_their_bounds() -> TestResult {
    for (style, root_top, root_bottom) in [(UiStyle::Solid, 9, 14), (UiStyle::Outline, 9, 14)] {
        let app = TestApp::new(120, 24);
        let config = TempConfig::new("panel-content")?;
        let _shell = build_with_style(&app, &config, style);

        app.press("escape");
        let root = app.render();
        for label in ["Settings", "Help", "About", "Quit"] {
            assert_text_inside(&root, label, 42, root_top, 77, root_bottom)?;
        }

        app.press("down");
        app.press("enter");
        let settings = app.render();
        for label in ["Theme", "Theme mode", "UI style", "Appearance"] {
            assert_text_inside(&settings, label, 20, 3, 99, 20)?;
        }
        assert_eq!(
            settings.text().matches("Choose a built-in theme.").count(),
            1,
            "the active-row footer should stay on one line:\n{}",
            settings.text()
        );

        app.press("escape");
        app.press("f1");
        let help = app.render();
        let (help_top, help_bottom) = match style {
            UiStyle::Solid => (5, 18),
            UiStyle::Outline => (4, 19),
        };
        for label in ["Controls", "Ctrl+Q"] {
            assert_text_inside(&help, label, 34, help_top, 85, help_bottom)?;
        }

        app.press("escape");
        app.press("escape");
        let root_again = app.render();
        let (about_column, about_row) = find_text(&root_again, "About")?;
        app.click(about_column, about_row);
        let about = app.render();
        let (about_top, about_bottom) = match style {
            UiStyle::Solid => (7, 16),
            UiStyle::Outline => (6, 17),
        };
        for label in ["Version 2.0.0", "https://github.com/clarkarch/tfm-tui"] {
            assert_text_inside(&about, label, 40, about_top, 79, about_bottom)?;
        }
    }
    Ok(())
}

#[test]
fn the_settings_footer_stays_on_one_line_at_the_minimum_width() -> TestResult {
    let app = TestApp::new(68, 24);
    let config = TempConfig::new("minimum-settings-width")?;
    let _shell = build_with_style(&app, &config, UiStyle::Outline);

    app.press("escape");
    app.press("down");
    app.press("enter");

    let frame = app.render();
    let (_, icon_row) = find_text(&frame, "ⓘ")?;
    let (_, help_row) = find_text(&frame, "Choose a built-in")?;
    let (_, tail_row) = find_text(&frame, "theme.")?;
    assert_eq!(
        (help_row, tail_row),
        (icon_row, icon_row),
        "the footer should not wrap at the minimum Settings width:\n{}",
        frame.text()
    );
    assert!(!frame.text().contains("Applies now."), "the footer should not contain decorative notices");
    Ok(())
}

#[test]
fn changing_the_ui_style_updates_the_open_panel_and_saves_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("style-save")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("right");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Outline"), "the live UI style should change:\n{text}");
    assert_eq!(cell_at(&frame, 20, 3)?.symbol, "╭", "the open Settings panel should become outlined");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("ui-style = \"outline\""), "the UI style should be saved:\n{saved}");
    Ok(())
}

#[test]
fn the_ui_style_can_switch_back_to_solid_live() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("style-round-trip")?;
    let _shell = build(&app, &config);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("right");
    app.press("left");

    let frame = app.render();
    assert!(frame.text().contains("Solid"), "the live UI style should return to Solid:\n{}", frame.text());
    assert_ne!(cell_at(&frame, 20, 3)?.symbol, "╭", "the open Settings panel should lose its border");
    let saved = fs::read_to_string(&config.path)?;
    assert!(saved.contains("ui-style = \"solid\""), "the UI style should be saved:\n{saved}");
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
fn hovering_the_close_button_highlights_it() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("close-button-hover")?;
    let _shell = build(&app, &config);

    app.press("escape");
    let before = app.render();
    let (column, row) = find_text(&before, "X")?;
    let before_foreground = text_foreground(&before, "X")?;
    let before_background = text_background(&before, "X")?;

    app.hover(column, row);

    let after = app.render();
    assert_ne!(text_foreground(&after, "X")?, before_foreground, "hovering should brighten the close button");
    assert_ne!(text_background(&after, "X")?, before_background, "hovering should fill the close button");
    Ok(())
}

#[test]
fn clicking_the_close_button_closes_the_menu() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("close-button")?;
    let _shell = build(&app, &config);

    app.press("escape");
    let frame = app.render();
    let (column, row) = find_text(&frame, "X")?;
    app.click(column, row);

    let text = app.render().text();
    assert!(!text.contains("Menu"), "the close button should dismiss the menu:\n{text}");
    assert!(text.contains("Files"), "the workspace should return:\n{text}");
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
fn clicking_the_previous_chevron_selects_the_previous_value() -> TestResult {
    let app = TestApp::new(120, 24);
    let config = TempConfig::new("previous-chevron-click")?;
    let _shell = build(&app, &config);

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
    let _shell = build(&app, &config);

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
    let shell = build(&app, &config);
    let settings = ThemeSettings::new(ThemeName::parse("github")?, ThemeMode::Dark, ThemeOverrides::default());
    shell.set_theme(&settings)?;

    app.press("escape");
    let root = app.render();
    assert_eq!(text_foreground(&root, "Menu")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&root, "Settings")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_background(&root, "Settings")?, OpenColor::rgb(0x01, 0x04, 0x09));

    app.press("down");
    app.press("enter");
    let settings_panel = app.render();
    assert_eq!(text_foreground(&settings_panel, "Settings")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&settings_panel, "Search")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&settings_panel, "Search settings")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&settings_panel, "Appearance")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_background(&settings_panel, "Appearance")?, OpenColor::rgb(0x01, 0x04, 0x09));
    assert_eq!(text_foreground(&settings_panel, "Theme")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_background(&settings_panel, "Theme")?, OpenColor::rgb(0x16, 0x1b, 0x22));
    assert_eq!(text_foreground(&settings_panel, "Theme mode")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_foreground(&settings_panel, "Dark")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&settings_panel, "Choose a built-in theme")?, OpenColor::rgb(0x8b, 0x94, 0x9e));

    app.press("escape");
    app.press("f1");
    let help = app.render();
    assert_eq!(text_foreground(&help, "Controls")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&help, "Ctrl+Q")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_background(&help, "Controls")?, OpenColor::rgb(0x01, 0x04, 0x09));

    app.press("escape");
    app.press("escape");
    let root_again = app.render();
    let (about_column, about_row) = find_text(&root_again, "About")?;
    app.click(about_column, about_row);
    let about = app.render();
    assert_eq!(text_foreground(&about, "About")?, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(text_foreground(&about, "Version 2.0.0")?, OpenColor::rgb(0xc9, 0xd1, 0xd9));
    assert_eq!(text_foreground(&about, "A Rust rewrite of tfm.")?, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_foreground(&about, "https://github.com/clarkarch/tfm-tui")?, OpenColor::rgb(0x58, 0xa6, 0xff));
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
fn a_failed_ui_style_save_keeps_the_live_outline_and_shows_the_error() -> TestResult {
    let app = TestApp::new(120, 24);
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!("tfm-menu-style-failure-{}-{sequence}", std::process::id()));
    fs::create_dir(&directory)?;
    let location = ConfigLocation { path: directory.clone(), origin: ConfigOrigin::Default };
    let shell = tfm::shell::build_with_settings_and_warnings_and_location(
        &app,
        &target(),
        &ThemeSettings::default(),
        Vec::new(),
        location,
    );
    let settings = ThemeSettings::new(ThemeName::parse("github")?, ThemeMode::Dark, ThemeOverrides::default());
    shell.set_theme(&settings)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("right");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("config not saved"), "the panel should show the failure:\n{text}");
    assert_eq!(last_text_foreground(&frame, "config not saved")?, OpenColor::rgb(0xf8, 0x51, 0x49));
    assert!(text.contains("Outline"), "the live UI style should remain changed:\n{text}");
    assert_eq!(cell_at(&frame, 20, 3)?.symbol, "╭", "the live panel should remain outlined");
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
