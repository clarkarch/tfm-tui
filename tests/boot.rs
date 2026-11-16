//! Check that the app shell boots, lays out, and responds.

use opentui::prelude::Color as OpenColor;
use opentui::testing::TestApp;
use std::path::PathBuf;
use tfm::launch::Target;
use tfm::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

fn target() -> Target {
    Target { directory: PathBuf::from("/tmp/tfm-launch"), selected: None, explicit: true }
}

#[test]
fn the_wide_shell_renders_its_regions_and_launch_path() {
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build(&app, &target());

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("tfm"), "the brand is on the frame:\n{text}");
    assert!(text.contains("/tmp/tfm-launch"), "the launch directory is on the frame:\n{text}");
    assert!(text.contains("Places"), "the sidebar is on the frame:\n{text}");
    assert!(text.contains("Files"), "the file area is on the frame:\n{text}");
    assert!(text.contains("Preview"), "the preview is on the frame:\n{text}");
    assert!(text.contains("0 selected"), "the status is on the frame:\n{text}");
}

#[test]
fn the_brand_and_browser_bars_live_in_their_regions() {
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build(&app, &target());

    let frame = app.render();
    let top = frame.row(0);
    let bottom = frame.row(23);
    let brand_column = top.find("tfm").expect("the brand is in the top row");
    let path_column = top.find("/tmp/tfm-launch").expect("the directory bar is in the top row");
    let status_column = bottom.find("0 selected").expect("the status bar is in the bottom row");

    assert!(brand_column < 24, "the brand belongs to the sidebar: {top:?}");
    assert!((24..88).contains(&path_column), "the directory bar belongs to the file area: {top:?}");
    assert!((24..88).contains(&status_column), "the status bar belongs to the file area: {bottom:?}");
}

#[test]
fn a_narrow_shell_hides_the_sidebar_and_preview() {
    let app = TestApp::new(50, 20);
    let _shell = tfm::shell::build(&app, &target());

    let text = app.render().text();
    assert!(text.contains("Files"), "the file area stays visible:\n{text}");
    assert!(!text.contains("Places"), "the sidebar is hidden:\n{text}");
    assert!(!text.contains("Preview"), "the preview is hidden:\n{text}");
}

#[test]
fn a_resize_updates_the_visible_regions() {
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build(&app, &target());
    assert!(app.render().text().contains("Preview"));

    app.resize(50, 20);

    let text = app.render().text();
    assert!(!text.contains("Places"), "the sidebar is hidden:\n{text}");
    assert!(!text.contains("Preview"), "the preview is hidden:\n{text}");
}

#[test]
fn f4_opens_and_closes_the_terminal_drawer() {
    let app = TestApp::new(80, 20);
    let _shell = tfm::shell::build(&app, &target());

    app.press("f4");
    let open = app.render().text();
    assert!(open.contains("Terminal"), "the terminal is open:\n{open}");
    assert!(open.contains("embedded terminal"), "the terminal empty state is visible:\n{open}");

    app.press("f4");
    let closed = app.render().text();
    assert!(!closed.contains("Terminal"), "the terminal is closed:\n{closed}");
}

#[test]
fn ctrl_q_quits_but_a_bare_q_does_not() {
    let app = TestApp::new(80, 20);
    let _shell = tfm::shell::build(&app, &target());

    app.press("q");
    assert!(!app.is_quitting(), "a bare q must not quit");

    app.press("ctrl+q");
    assert!(app.is_quitting(), "ctrl+q must quit");
}

#[test]
fn changing_the_theme_recolors_existing_widgets() {
    let app = TestApp::new(80, 20);
    let shell = tfm::shell::build(&app, &target());

    let initial = app.render();
    let initial_brand = initial.cell(1, 0).expect("the brand starts in the second column");
    assert_eq!(initial_brand.symbol, "t");
    assert_eq!(initial_brand.fg, OpenColor::rgb(0x7a, 0xa2, 0xf7));

    let settings = ThemeSettings::new(
        ThemeName::parse("github").expect("the built-in theme should parse"),
        ThemeMode::Dark,
        ThemeOverrides::default(),
    );
    shell.set_theme(&settings).expect("the theme event is accepted");
    let updated = app.render();
    let updated_brand = updated.cell(1, 0).expect("the brand remains in the second column");
    assert_eq!(updated_brand.fg, OpenColor::rgb(0x58, 0xa6, 0xff));
}

#[test]
fn changing_the_mode_recolors_existing_widgets() {
    let app = TestApp::new(80, 20);
    let shell = tfm::shell::build(&app, &target());

    let settings = ThemeSettings::new(
        ThemeName::parse("tokyonight").expect("the built-in theme should parse"),
        ThemeMode::Light,
        ThemeOverrides::default(),
    );
    shell.set_theme(&settings).expect("the theme event is accepted");
    let updated = app.render();
    let updated_brand = updated.cell(1, 0).expect("the brand remains in the second column");
    assert_eq!(updated_brand.fg, OpenColor::rgb(0x2e, 0x7d, 0xe9));
}

#[test]
fn a_startup_notice_appears_without_blocking_input() {
    let app = TestApp::new(80, 20);
    let shell = tfm::shell::build(&app, &target());

    shell.set_notice("config warning: theme.bg was ignored").expect("the notice event is accepted");

    let text = app.render().text();
    assert!(text.contains("config warning: theme.bg was ignored"), "the notice is visible:\n{text}");
    assert!(text.contains("Files"), "the shell remains usable:\n{text}");
}
