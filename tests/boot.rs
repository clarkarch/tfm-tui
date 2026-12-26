//! Check that the app shell boots, lays out, and responds.

use opentui::input::{KeyEvent, KeyEventKind};
use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, Cell, TestApp};
use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;
use tfm::config::{Config, ConfigLocation, ConfigOrigin, LoadedConfig, TerminalSettings};
use tfm::launch::Target;
use tfm::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

mod support;

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A shell whose terminal cannot spawn, so a drawer test never forks a shell.
fn shell_with_broken_terminal(app: &TestApp, tree: &TempTree) -> tfm::shell::ShellHandle {
    let config = Config {
        terminal: TerminalSettings::new(
            12,
            10,
            true,
            true,
            true,
            false,
            "/nonexistent/tfm-test-shell".to_owned(),
            true,
            true,
        ),
        ..Config::default()
    };
    let loaded = LoadedConfig {
        config,
        location: ConfigLocation { path: tree.root.join("config.toml"), origin: ConfigOrigin::Default },
        warnings: Vec::new(),
    };
    support::no_open();
    tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    )
}

#[allow(dead_code, reason = "one wrapper set stays uniform across the test binaries")]
fn shell_with_places(
    app: &TestApp,
    target: &Target,
    places: tfm::places::PlacesEnvironment,
) -> tfm::shell::ShellHandle {
    support::no_open();
    tfm::shell::build(
        app,
        target,
        tfm::shell::ShellOptions { places: Some(places), root_label: Some("Root".to_owned()), ..Default::default() },
    )
}

#[allow(dead_code, reason = "one wrapper set stays uniform across the test binaries")]
fn shell_with_loaded(
    app: &TestApp,
    target: &Target,
    loaded: &LoadedConfig,
    places: Option<tfm::places::PlacesEnvironment>,
) -> tfm::shell::ShellHandle {
    support::no_open();
    tfm::shell::build(app, target, tfm::shell::ShellOptions { loaded: Some(loaded), places, ..Default::default() })
}

/// An injected empty directory, so tests never browse the machine's real paths.
struct TempTree {
    root: PathBuf,
    places_home: PathBuf,
}

impl TempTree {
    fn new() -> Result<Self, Box<dyn Error>> {
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-boot-test-{}-{id}", std::process::id()));
        let places_home = std::env::temp_dir().join(format!("tfm-boot-test-{}-{id}-home", std::process::id()));
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(places_home.join(".config"))?;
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
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.places_home);
    }
}

fn text_cell<'a>(frame: &'a Capture, needle: &str) -> Result<&'a Cell, String> {
    for y in 0..frame.height {
        if let Ok(column) = row_column(frame, y, needle) {
            return frame.cell(column, y).ok_or_else(|| format!("{needle:?} should have a cell"));
        }
    }
    Err(format!("{needle:?} should be visible:\n{}", frame.text()))
}

/// Map a needle's byte offset in one row to its display column. Half-block
/// icon fallbacks are multi-byte, so a byte offset is not a column once a row
/// carries raster artwork.
fn row_column(frame: &Capture, y: u32, needle: &str) -> Result<u32, String> {
    let row = frame.row(y);
    let byte = row.find(needle).ok_or_else(|| format!("{needle:?} should be in row {y}:\n{}", frame.text()))?;
    let mut start = 0usize;
    for x in 0..frame.width {
        let cell = frame.cell(x, y).ok_or_else(|| "cell should exist".to_owned())?;
        let end = start + cell.symbol.len();
        if byte >= start && byte < end {
            return Ok(x);
        }
        start = end;
    }
    Err(format!("{needle:?} column not found"))
}

/// The rightmost painted cell of the top row before a column.
fn rightmost_before(frame: &Capture, limit: u32) -> Option<u32> {
    (0..limit.min(frame.width)).rev().find(|x| frame.cell(*x, 0).is_some_and(|cell| !cell.symbol.trim().is_empty()))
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

#[test]
fn the_wide_shell_renders_its_regions_and_launch_path() {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("alt+p");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("tfm"), "the brand is on the frame:\n{text}");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(text.contains(&base), "the launch directory crumb is on the frame:\n{text}");
    assert!(text.contains("Root"), "the breadcrumb base is on the frame:\n{text}");
    assert!(!text.contains("Sort"), "the sort control is icon-only:\n{text}");
    let preview_column = row_column(&frame, 0, "No preview.").expect("the preview body starts on the bar row");
    let tools_column = rightmost_before(&frame, preview_column).expect("the tools should be painted on the bar row");
    assert!(
        tools_column + 2 <= preview_column,
        "the tools sit at the file area's right edge: {tools_column} < {preview_column}"
    );
    assert!(text.contains("Home"), "the sidebar places are on the frame:\n{text}");
    assert!(text.contains("This Device"), "the devices group is on the frame:\n{text}");
    assert!(text.contains("0 selected"), "the file area is on the frame:\n{text}");
    assert!(text.contains("No preview."), "the preview is on the frame:\n{text}");
    assert!(text.contains("0 selected"), "the status is on the frame:\n{text}");
}

#[test]
fn the_brand_and_browser_bars_live_in_their_regions() {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    let frame = app.render();
    let top = frame.row(0);
    let bottom = frame.row(23);
    // The wordmark block's first glyph row sits under one blank row.
    let brand_column = row_column(&frame, 1, "▀").expect("the wordmark is in the sidebar block");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    let crumb_column = row_column(&frame, 0, &base).expect("the current crumb is in the top row");
    let status_column = bottom.find("0 selected").expect("the status bar is in the bottom row");

    assert!(brand_column < 24, "the brand belongs to the sidebar: {top:?}");
    assert!(brand_column + 13 <= 24, "the wordmark fits the sidebar: {top:?}");
    assert!((24..88).contains(&crumb_column), "the directory bar belongs to the file area: {top:?}");
    assert!(status_column >= 24, "the status bar belongs to the file area: {bottom:?}");
    assert!(
        status_column + "0 selected".len() <= usize::try_from(frame.width).unwrap_or(usize::MAX),
        "the status stays inside: {bottom:?}"
    );
}

#[test]
fn a_narrow_shell_hides_the_sidebar_and_preview() {
    let app = TestApp::new(50, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    let text = app.render().text();
    assert!(text.contains("0 selected"), "the file area stays visible:\n{text}");
    assert!(!text.contains("This Device"), "the sidebar is hidden:\n{text}");
    assert!(!text.contains("Preview"), "the preview is hidden:\n{text}");
}

#[test]
fn a_resize_updates_the_visible_regions() {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("alt+p");
    assert!(app.render().text().contains("No preview."));

    app.resize(50, 20);

    let text = app.render().text();
    assert!(!text.contains("This Device"), "the sidebar is hidden:\n{text}");
    assert!(!text.contains("No preview."), "the preview is hidden:\n{text}");
}

#[test]
fn ctrl_backtick_opens_and_closes_the_terminal_drawer() {
    let app = TestApp::new(80, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_broken_terminal(&app, &tree);
    settle_listing(&app, &shell);

    app.press("ctrl+`");
    let open = app.render().text();
    assert!(open.contains("Terminal ·"), "the terminal is open:\n{open}");

    app.press("ctrl+`");
    let closed = app.render().text();
    assert!(!closed.contains("Terminal ·"), "the terminal is closed:\n{closed}");
}

#[test]
fn releasing_the_key_that_opened_the_terminal_keeps_it_open() {
    let app = TestApp::new(80, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_broken_terminal(&app, &tree);
    settle_listing(&app, &shell);

    app.press("ctrl+`");
    let press = KeyEvent::from_shortcut("ctrl+`").expect("ctrl+` parses");
    app.key(KeyEvent { kind: KeyEventKind::Release, ..press });

    let text = app.render().text();
    assert!(text.contains("Terminal ·"), "the release must not toggle the drawer shut:\n{text}");
}

#[test]
fn the_terminal_header_close_button_closes_the_drawer() {
    let app = TestApp::new(80, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_broken_terminal(&app, &tree);
    settle_listing(&app, &shell);

    app.press("ctrl+`");
    let open = app.render();
    let row = u16::try_from(
        open.text().lines().position(|line| line.contains("Terminal ·")).expect("the drawer title is painted"),
    )
    .expect("the drawer row fits a terminal");
    // The drawer is the last row of the file column at width 80: the sidebar
    // takes 24 cells, and the close slot is the two cells before the right
    // padding at column 79.
    app.click(78, row);
    let closed = app.render().text();
    assert!(!closed.contains("Terminal ·"), "the close button closes the drawer:\n{closed}");
}

#[test]
fn ctrl_q_quits_but_a_bare_q_does_not() {
    let app = TestApp::new(80, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("q");
    assert!(!app.is_quitting(), "a bare q must not quit");

    app.press("ctrl+q");
    assert!(app.is_quitting(), "ctrl+q must quit");
}

#[test]
fn changing_the_theme_recolors_existing_widgets() -> Result<(), Box<dyn Error>> {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_broken_terminal(&app, &tree);
    settle_listing(&app, &shell);

    app.press("alt+p");
    let initial = app.render();
    let initial_brand = initial.cell(1, 1).expect("the wordmark starts in the second column");
    assert_eq!(initial_brand.symbol, "▀");
    assert_eq!(initial_brand.fg, OpenColor::rgb(0x7a, 0xa2, 0xf7));
    // Off nudges the published canvas one blue step above the raw preset
    // background so kitty opacity compositing cannot turn it see-through.
    assert_eq!(
        initial.cell(24, 0).expect("the file canvas starts after the sidebar").bg,
        OpenColor::rgb(0x1a, 0x1b, 0x27)
    );
    assert_eq!(
        initial.cell(0, 0).expect("the sidebar surface starts at the origin").bg,
        OpenColor::rgb(0x16, 0x16, 0x1e)
    );
    assert_eq!(
        initial.cell(88, 0).expect("the preview surface starts after the file area").bg,
        OpenColor::rgb(0x16, 0x16, 0x1e)
    );

    let settings = ThemeSettings::new(
        ThemeName::parse("github").expect("the built-in theme should parse"),
        ThemeMode::Dark,
        ThemeOverrides::default(),
    );
    shell.set_theme(&settings).expect("the theme event is accepted");
    let updated = app.render();
    let updated_brand = updated.cell(1, 1).expect("the wordmark remains in the second column");
    assert_eq!(updated_brand.fg, OpenColor::rgb(0x58, 0xa6, 0xff));
    assert_eq!(updated.cell(24, 0).expect("the file canvas remains in place").bg, OpenColor::rgb(0x0d, 0x11, 0x18));
    assert_eq!(updated.cell(0, 0).expect("the sidebar surface remains in place").bg, OpenColor::rgb(0x01, 0x04, 0x09));
    assert_eq!(updated.cell(88, 0).expect("the preview surface remains in place").bg, OpenColor::rgb(0x01, 0x04, 0x09));
    let preview_column = row_column(&updated, 0, "No preview.").expect("the preview body should remain visible");
    let preview_text = updated.cell(preview_column, 0).expect("the preview text has a cell");
    assert_eq!(preview_text.fg, OpenColor::rgb(0x8b, 0x94, 0x9e));
    // The Home label starts after padding, the two-cell icon slot, and the
    // gap. Icon fallback glyphs are multi-byte, so a byte offset is not a
    // column here.
    let home_label = updated.cell(4, 5).expect("the Home label has a cell");
    assert_eq!(home_label.symbol, "H");
    assert_eq!(home_label.fg, OpenColor::rgb(0xc9, 0xd1, 0xd9), "sidebar labels follow the sidebar text role");
    let crumb_column = row_column(&updated, 0, "Root").expect("the breadcrumb base is visible");
    let crumb = updated.cell(crumb_column, 0).expect("the crumb has a cell");
    assert_eq!(crumb.fg, OpenColor::rgb(0x8b, 0x94, 0x9e), "a parent crumb follows the muted text role");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    let current_column = row_column(&updated, 0, &base).expect("the current crumb is visible");
    let current = updated.cell(current_column, 0).expect("the current crumb has a cell");
    assert_eq!(current.fg, OpenColor::rgb(0xc9, 0xd1, 0xd9), "the current crumb follows the file text role");
    assert_eq!(text_cell(&updated, "0 selected")?.fg, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_cell(&updated, "No preview.")?.fg, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(text_cell(&updated, "0 selected")?.fg, OpenColor::rgb(0x8b, 0x94, 0x9e));

    shell.set_notice("theme changed").expect("the notice event is accepted");
    let with_notice = app.render();
    assert_eq!(text_cell(&with_notice, "theme changed")?.fg, OpenColor::rgb(0xe3, 0xb3, 0x41));
    assert_eq!(text_cell(&with_notice, "theme changed")?.bg, OpenColor::rgb(0x0d, 0x11, 0x18));

    app.press("ctrl+`");
    let with_terminal = app.render();
    let terminal_title = text_cell(&with_terminal, "Terminal ·")?;
    assert_eq!(terminal_title.fg, OpenColor::rgb(0x8b, 0x94, 0x9e));
    assert_eq!(terminal_title.bg, OpenColor::rgb(0x01, 0x04, 0x09));
    Ok(())
}

#[test]
fn changing_the_mode_recolors_existing_widgets() {
    let app = TestApp::new(120, 24);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("alt+p");

    let settings = ThemeSettings::new(
        ThemeName::parse("tokyonight").expect("the built-in theme should parse"),
        ThemeMode::Light,
        ThemeOverrides::default(),
    );
    shell.set_theme(&settings).expect("the theme event is accepted");
    let updated = app.render();
    let updated_brand = updated.cell(1, 1).expect("the wordmark remains in the second column");
    assert_eq!(updated_brand.fg, OpenColor::rgb(0x2e, 0x7d, 0xe9));
    assert_eq!(
        updated.cell(24, 0).expect("the file canvas starts after the sidebar").bg,
        OpenColor::rgb(0xe1, 0xe2, 0xe8)
    );
    assert_eq!(
        updated.cell(0, 0).expect("the sidebar surface starts at the origin").bg,
        OpenColor::rgb(0xd5, 0xd6, 0xdb)
    );
    assert_eq!(
        updated.cell(88, 0).expect("the preview surface starts after the file area").bg,
        OpenColor::rgb(0xd5, 0xd6, 0xdb)
    );
    let preview_column = row_column(&updated, 0, "No preview.").expect("the preview body should remain visible");
    let preview_text = updated.cell(preview_column, 0).expect("the preview text has a cell");
    assert_eq!(preview_text.fg, OpenColor::rgb(0x89, 0x90, 0xa3));
}

#[test]
fn a_startup_notice_appears_without_blocking_input() {
    let app = TestApp::new(80, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    shell.set_notice("config warning: theme.bg was ignored").expect("the notice event is accepted");

    let text = app.render().text();
    assert!(text.contains("config warning: theme.bg was ignored"), "the notice is visible:\n{text}");
    assert!(text.contains("0 selected"), "the shell remains usable:\n{text}");
}

#[test]
fn the_console_opens_only_while_logging_is_on() {
    let app = TestApp::new(80, 20);
    let tree = TempTree::new().expect("the temporary directory should be created");
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    tfm::log::init(tfm::log::Level::Off, None);
    app.press("ctrl+shift+l");
    app.advance(Duration::from_millis(250));
    let off = app.render().text();
    assert!(!app.app().console().is_visible(), "logging off keeps the console hidden:\n{off}");
    assert!(off.contains("Logging is off"), "logging off explains the key:\n{off}");
    // Let the hint toast expire so the later Escape checks see the menu.
    app.advance(Duration::from_secs(4));

    tfm::log::init(tfm::log::Level::Debug, None);
    app.press("ctrl+shift+l");
    app.advance(Duration::from_millis(250));
    let _ = app.render();
    assert!(app.app().console().is_visible(), "logging on opens the console");

    // While open, the console owns Escape and the workspace does not act.
    app.press("escape");
    app.advance(Duration::from_millis(250));
    let text = app.render().text();
    assert!(!app.app().console().is_visible(), "escape closes the console");
    assert!(!text.contains("About"), "escape did not open the menu underneath:\n{text}");

    // Focus came back, so the workspace handles the next Escape.
    app.press("escape");
    app.advance(Duration::from_millis(250));
    let text = app.render().text();
    assert!(text.contains("Settings"), "the next escape opens the menu:\n{text}");
    app.press("escape");
    app.advance(Duration::from_millis(250));
    let _ = app.render();

    // The toggle closes it too.
    app.press("ctrl+shift+l");
    app.advance(Duration::from_millis(250));
    let _ = app.render();
    assert!(app.app().console().is_visible(), "the toggle reopens the console");
    app.press("ctrl+shift+l");
    app.advance(Duration::from_millis(250));
    let _ = app.render();
    assert!(!app.app().console().is_visible(), "the same key toggles it shut");

    // The level is process-global, so hand it back to the other boot tests.
    tfm::log::init(tfm::log::Level::Off, None);
}
