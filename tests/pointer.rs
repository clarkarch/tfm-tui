//! Check that click targets ask for the hand pointer and that only they do.
//!
//! Every assertion hovers one cell and reads the app's pointer shape, so it
//! fails when a target loses its shape or a plain surface grows one.

use opentui::input::{MouseButton, MouseEventKind};
use opentui::prelude::MousePointer;
use opentui::testing::{Capture, TestApp};
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::launch::Target;

mod support;

static NEXT: AtomicU64 = AtomicU64::new(0);

type TestResult = Result<(), Box<dyn Error>>;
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
    loaded: &tfm::config::LoadedConfig,
    places: Option<tfm::places::PlacesEnvironment>,
) -> tfm::shell::ShellHandle {
    support::no_open();
    tfm::shell::build(app, target, tfm::shell::ShellOptions { loaded: Some(loaded), places, ..Default::default() })
}

struct TempTree {
    root: PathBuf,
    home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-pointer-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-pointer-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        Ok(Self { root, home })
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: true }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }

    fn file(&self, name: &str) -> io::Result<()> {
        fs::write(self.root.join(name), b"x")?;
        Ok(())
    }

    fn source(&self, home: &str) -> io::Result<()> {
        let path = self.home.join(home);
        fs::create_dir_all(&path)?;
        fs::write(self.home.join(".config/user-dirs.dirs"), format!("XDG_DOCUMENTS_DIR=\"$HOME/{home}\"\n"))
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.home);
    }
}

/// Locate one text's first cell, mapping byte offsets to display columns.
fn find(frame: &Capture, needle: &str) -> io::Result<(u16, u16)> {
    for y in 0..frame.height {
        if let Some(byte) = frame.row(y).find(needle) {
            let mut start = 0;
            for column in 0..frame.width {
                let cell = frame.cell(column, y).ok_or_else(|| io::Error::other("cell should exist"))?;
                let end = start + cell.symbol.len();
                if byte >= start && byte < end {
                    return Ok((
                        u16::try_from(column).map_err(io::Error::other)?,
                        u16::try_from(y).map_err(io::Error::other)?,
                    ));
                }
                start = end;
            }
        }
    }
    Err(io::Error::other(format!("{needle:?} should be visible:\n{}", frame.text())))
}

fn pointer_over(app: &TestApp, needle: &str) -> io::Result<MousePointer> {
    let (x, y) = find(&app.render(), needle)?;
    app.hover(x, y);
    Ok(app.app().mouse_pointer())
}

/// Wait for the asynchronous first listing, then paint it.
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
fn file_entries_are_targets_in_both_views() -> TestResult {
    let tree = TempTree::new("entries")?;
    tree.file("alpha.txt")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    assert_eq!(pointer_over(&app, "alpha.txt")?, MousePointer::POINTER, "the grid tile is a target");

    app.press("ctrl+g");
    assert_eq!(pointer_over(&app, "alpha.txt")?, MousePointer::POINTER, "the list row is a target");

    // Blank file-view space keeps the arrow even though a click clears the selection.
    app.hover(60, 15);
    assert_eq!(app.app().mouse_pointer(), MousePointer::DEFAULT, "the empty file view stays plain");

    // The preview pane only takes focus, so it keeps the arrow.
    app.press("alt+p");
    let frame = app.render();
    assert!(frame.text().contains("No preview."), "the preview should be open:\n{}", frame.text());
    app.hover(110, 10);
    assert_eq!(app.app().mouse_pointer(), MousePointer::DEFAULT, "the preview stays plain");
    Ok(())
}

#[test]
fn sidebar_places_and_crumbs_are_targets() -> TestResult {
    let tree = TempTree::new("places")?;
    tree.source("Documents")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    assert_eq!(pointer_over(&app, "Documents")?, MousePointer::POINTER, "a place row is a target");
    let root_name = tree.root.file_name().ok_or("the temporary root should have a name")?.to_string_lossy();
    assert_eq!(pointer_over(&app, &root_name)?, MousePointer::POINTER, "the current crumb is a target");
    Ok(())
}

#[test]
fn menu_and_settings_rows_are_targets() -> TestResult {
    let tree = TempTree::new("menu")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("escape");
    assert_eq!(pointer_over(&app, "Help")?, MousePointer::POINTER, "a root menu row is a target");

    // Hover the row to select it, then open it. Index counting shifted when
    // Commands joined the root menu, so reach Settings by its label.
    assert_eq!(pointer_over(&app, "Settings")?, MousePointer::POINTER, "Settings is a target");
    app.press("enter");
    assert_eq!(pointer_over(&app, "File view")?, MousePointer::POINTER, "a category row is a target");
    assert_eq!(pointer_over(&app, "Theme mode")?, MousePointer::POINTER, "a setting row is a target");
    Ok(())
}

#[test]
fn a_menu_divider_keeps_the_arrow_but_its_rows_take_the_hand() -> TestResult {
    let tree = TempTree::new("menu")?;
    tree.file("alpha.txt")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let (x, y) = find(&app.render(), "alpha.txt")?;
    app.mouse(MouseEventKind::Down(MouseButton::Right), x, y);
    app.mouse(MouseEventKind::Up(MouseButton::Right), x, y);
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Copy")), "the menu opens");

    let frame = app.render();
    let text = frame.text();
    let line = text
        .lines()
        .position(|line| line.matches('─').count() >= 10)
        .ok_or_else(|| io::Error::other(format!("a divider row should be visible:\n{text}")))?;
    let source = text.lines().nth(line).ok_or_else(|| io::Error::other("the divider line"))?;
    let byte = source.find('─').ok_or_else(|| io::Error::other("the divider column"))?;
    let column = u16::try_from(source[..byte].chars().count()).unwrap_or(0);
    app.hover(column, u16::try_from(line).unwrap_or(0));
    assert_eq!(app.app().mouse_pointer(), MousePointer::DEFAULT, "a divider is not a target");

    assert_eq!(pointer_over(&app, "Copy")?, MousePointer::POINTER, "an enabled row is a target");
    Ok(())
}

#[test]
fn the_status_bar_only_becomes_a_target_when_it_clicks() -> TestResult {
    let tree = TempTree::new("status")?;
    tree.file("alpha.txt")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    assert_eq!(pointer_over(&app, "0 selected")?, MousePointer::DEFAULT, "the plain bar keeps the arrow");

    let config = tree.home.join("pointer.toml");
    fs::write(&config, "[status-bar]\nclick-action = \"invert-selection\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let clicking = TestApp::new(120, 24);
    let _clicking_shell = shell_with_loaded(&clicking, &tree.target(), &loaded, Some(tree.places()));
    assert_eq!(pointer_over(&clicking, "0 selected")?, MousePointer::POINTER, "a clickable bar is a target");
    Ok(())
}
