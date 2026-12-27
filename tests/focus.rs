//! Check that a press always claims the region under the pointer.
//!
//! Hit testing uses the last painted frame, so a press can land on a cell whose
//! widget a navigation already removed. The region still owns the keyboard, and
//! the click must never leave the keyboard in the sidebar it came from.

use opentui::input::{Event, Modifiers, MouseButton, MouseEvent, MouseEventKind};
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
type Fixture = (TempTree, TestApp, tfm::shell::ShellHandle);

struct TempTree {
    root: PathBuf,
    home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-focus-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-focus-{label}-{}-{id}-home", std::process::id()));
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
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.home);
    }
}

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

fn settle_listing(app: &TestApp, shell: &tfm::shell::ShellHandle) {
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0), "settled");
    for _ in 0..70 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn build(label: &str) -> Result<Fixture, Box<dyn Error>> {
    let tree = TempTree::new(label)?;
    for name in ["alpha.txt", "beta.txt", "gamma.txt", "delta.txt"] {
        fs::write(tree.root.join(name), b"x")?;
    }
    fs::create_dir(tree.root.join("folder"))?;
    fs::write(tree.home.join("one.txt"), b"x")?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            places: Some(tree.places()),
            root_label: Some("Root".to_owned()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);
    Ok((tree, app, shell))
}

/// Give the file area focus the way a user does: tab out and right back.
fn seed_focus(app: &TestApp) {
    app.press("tab");
    app.press("right");
}

fn assert_files_focus(app: &TestApp, shell: &tfm::shell::ShellHandle, what: &str) {
    let now = shell.focus_label();
    assert_eq!(now, "files", "{what} leaked focus:\n{}", app.render().text());
}

fn down(app: &TestApp, x: u16, y: u16, kind: MouseEventKind) {
    app.event(Event::Mouse(MouseEvent { kind, x, y, modifiers: Modifiers::NONE }));
}

#[test]
fn hovering_a_place_never_takes_focus() -> TestResult {
    let (_tree, app, shell) = build("hover")?;
    seed_focus(&app);
    for label in ["Home", "alpha.txt", "beta.txt"] {
        let (x, y) = find(&app.render(), label)?;
        app.hover(x, y);
        app.advance(Duration::from_millis(30));
    }
    assert_files_focus(&app, &shell, "hovering");
    Ok(())
}

#[test]
fn a_wheel_over_the_file_area_keeps_focus() -> TestResult {
    let (_tree, app, shell) = build("wheel")?;
    seed_focus(&app);
    let (x, y) = find(&app.render(), "alpha.txt")?;
    app.hover(x, y);
    for _ in 0..6 {
        down(&app, x, y, MouseEventKind::ScrollDown);
        app.advance(Duration::from_millis(30));
    }
    app.advance(Duration::from_millis(250));
    assert_files_focus(&app, &shell, "a wheel");
    Ok(())
}

#[test]
fn a_drag_from_a_tile_to_the_sidebar_keeps_focus() -> TestResult {
    let (_tree, app, shell) = build("drag")?;
    seed_focus(&app);
    let (x, y) = find(&app.render(), "alpha.txt")?;
    let (sx, sy) = find(&app.render(), "Home")?;
    down(&app, x, y, MouseEventKind::Down(MouseButton::Left));
    app.advance(Duration::from_millis(20));
    down(&app, sx, sy, MouseEventKind::Drag(MouseButton::Left));
    app.advance(Duration::from_millis(20));
    down(&app, sx, sy, MouseEventKind::Up(MouseButton::Left));
    app.advance(Duration::from_millis(100));
    assert_files_focus(&app, &shell, "a drag to the sidebar");
    Ok(())
}

#[test]
fn keyboard_browsing_keeps_focus_with_a_place_hovered() -> TestResult {
    let (_tree, app, shell) = build("keys")?;
    seed_focus(&app);
    let (hx, hy) = find(&app.render(), "Home")?;
    app.hover(hx, hy);
    for _ in 0..8 {
        app.press("down");
        app.advance(Duration::from_millis(30));
        assert_files_focus(&app, &shell, "a key move");
    }
    Ok(())
}

#[test]
fn a_watcher_refresh_keeps_focus() -> TestResult {
    let (tree, app, shell) = build("watch")?;
    seed_focus(&app);
    for index in 0..5 {
        fs::write(tree.root.join(format!("new{index}.txt")), b"x")?;
        app.advance(Duration::from_millis(300));
        let _ = app.render();
        assert_files_focus(&app, &shell, "a refresh");
    }
    Ok(())
}

#[test]
fn an_empty_area_click_keeps_focus() -> TestResult {
    let (_tree, app, shell) = build("empty")?;
    seed_focus(&app);
    app.click(60, 20);
    app.advance(Duration::from_millis(30));
    assert_files_focus(&app, &shell, "an empty click");
    Ok(())
}

#[test]
fn the_escape_menu_returns_file_focus() -> TestResult {
    let (_tree, app, shell) = build("menu")?;
    seed_focus(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert_files_focus(&app, &shell, "the menu");
    Ok(())
}

#[test]
fn a_search_box_returns_file_focus() -> TestResult {
    let (_tree, app, shell) = build("search")?;
    seed_focus(&app);
    app.press("ctrl+f");
    app.advance(Duration::from_millis(60));
    app.type_text("alpha");
    app.advance(Duration::from_millis(300));
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert_files_focus(&app, &shell, "the search box");
    Ok(())
}

#[test]
fn entering_a_folder_and_going_back_keeps_focus() -> TestResult {
    let (_tree, app, shell) = build("enter")?;
    seed_focus(&app);
    for _ in 0..3 {
        app.press("down");
        app.advance(Duration::from_millis(20));
    }
    app.press("enter");
    app.advance(Duration::from_millis(300));
    assert_files_focus(&app, &shell, "entering a folder");
    app.press("backspace");
    app.advance(Duration::from_millis(300));
    assert_files_focus(&app, &shell, "going back");
    Ok(())
}

#[test]
fn a_right_click_menu_keeps_focus() -> TestResult {
    let (_tree, app, shell) = build("context")?;
    seed_focus(&app);
    let (x, y) = find(&app.render(), "alpha.txt")?;
    down(&app, x, y, MouseEventKind::Down(MouseButton::Right));
    down(&app, x, y, MouseEventKind::Up(MouseButton::Right));
    app.advance(Duration::from_millis(80));
    app.press("escape");
    app.advance(Duration::from_millis(80));
    assert_files_focus(&app, &shell, "the context menu");
    Ok(())
}

#[test]
fn a_status_bar_click_keeps_focus() -> TestResult {
    let (_tree, app, shell) = build("status")?;
    seed_focus(&app);
    let (x, y) = find(&app.render(), "0 selected")?;
    app.click(x, y);
    app.advance(Duration::from_millis(40));
    assert_files_focus(&app, &shell, "a status bar click");
    Ok(())
}

/// A tiny deterministic PRNG so a failure reproduces.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn range(&mut self, low: u16, high: u16) -> u16 {
        let span = u64::from(high.saturating_sub(low)).max(1);
        low + u16::try_from(self.next() % span).unwrap_or(0)
    }
}

#[test]
fn monkey_mouse_browsing_never_leaks_focus() -> TestResult {
    let (_tree, app, shell) = build("monkey")?;
    seed_focus(&app);
    let mut rng = Rng(0x2026_1201_dead_beef);
    let mut log: Vec<String> = Vec::new();
    for step in 0..600 {
        let x = rng.range(0, 100);
        let y = rng.range(2, 21);
        let press_in_files = x >= 24;
        let action = rng.next() % 6;
        log.push(format!("{step}: action {action} at {x},{y} -> {}", shell.focus_label()));
        match action {
            0 => {
                app.click(x, y);
                app.advance(Duration::from_millis(25));
            }
            1 => {
                app.click(x, y);
                app.advance(Duration::from_millis(60));
                app.click(x, y);
                app.advance(Duration::from_millis(200));
            }
            2 => {
                down(&app, x, y, MouseEventKind::Down(MouseButton::Left));
                app.advance(Duration::from_millis(20));
                if press_in_files {
                    assert_eq!(
                        shell.focus_label(),
                        "files",
                        "step {step} press at x={x} y={y} did not claim files\n{}",
                        app.render().text()
                    );
                }
                let x2 = rng.range(0, 100);
                let y2 = rng.range(2, 21);
                down(&app, x2, y2, MouseEventKind::Drag(MouseButton::Left));
                app.advance(Duration::from_millis(20));
                down(&app, x2, y2, MouseEventKind::Up(MouseButton::Left));
                app.advance(Duration::from_millis(60));
            }
            3 => {
                down(&app, x, y, MouseEventKind::ScrollDown);
                app.advance(Duration::from_millis(30));
            }
            4 => {
                app.press(["down", "up", "left", "right"][usize::try_from(rng.next() % 4).unwrap_or(0)]);
                app.advance(Duration::from_millis(25));
            }
            _ => {
                app.hover(x, y);
                app.advance(Duration::from_millis(20));
            }
        }
        if press_in_files && action <= 2 {
            assert_eq!(
                shell.focus_label(),
                "files",
                "step {step} (action {action}) leaked focus at x={x} y={y}\n{}",
                log[log.len().saturating_sub(12)..].join("\n"),
            );
        }
    }
    Ok(())
}
#[test]
fn a_file_click_after_a_place_click_reclaims_focus() -> TestResult {
    let (_tree, app, shell) = build("after-place")?;
    seed_focus(&app);
    let (hx, hy) = find(&app.render(), "Home")?;
    let settled = shell.settled_count();
    app.click(hx, hy);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the place navigates");
    assert_eq!(shell.focus_label(), "sidebar", "the place click takes the sidebar");
    let (x, y) = find(&app.render(), "one.txt")?;
    app.click(x, y);
    app.advance(Duration::from_millis(2000));
    assert_files_focus(&app, &shell, "a file click after a place click");
    Ok(())
}

#[test]
fn a_file_click_with_the_menu_open_reclaims_focus() -> TestResult {
    let (_tree, app, shell) = build("menu-click")?;
    seed_focus(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    let (x, y) = find(&app.render(), "alpha.txt")?;
    app.click(x, y);
    app.advance(Duration::from_millis(200));
    assert_files_focus(&app, &shell, "a file click with the menu open");
    Ok(())
}

#[test]
fn a_file_click_while_the_search_box_is_open_keeps_typing_in_the_box() -> TestResult {
    let (_tree, app, shell) = build("search-click")?;
    seed_focus(&app);
    app.press("ctrl+f");
    app.advance(Duration::from_millis(60));
    app.type_text("alpha");
    app.advance(Duration::from_millis(400));
    let (x, y) = find(&app.render(), "alpha.txt")?;
    app.click(x, y);
    app.advance(Duration::from_millis(200));
    // The box keeps the keyboard so typing can refine the query; the file keys
    // still route while the search box owns focus.
    assert_eq!(shell.focus_label(), "toolbar", "a file click while searching");
    Ok(())
}

#[test]
fn a_click_into_a_just_swapped_listing_still_claims_focus() -> TestResult {
    let (_tree, app, shell) = build("swap")?;
    seed_focus(&app);
    // A painted frame, then a place click that swaps the whole row set without
    // a repaint in between: the click's hit still names the old, removed rows.
    let (tx, ty) = find(&app.render(), "alpha.txt")?;
    let (hx, hy) = find(&app.render(), "Recent")?;
    app.click(hx, hy);
    app.advance(Duration::from_millis(400));
    down(&app, tx, ty, MouseEventKind::Down(MouseButton::Left));
    app.advance(Duration::from_millis(20));
    assert_files_focus(&app, &shell, "a click into a swapped listing");
    down(&app, tx, ty, MouseEventKind::Up(MouseButton::Left));
    app.advance(Duration::from_millis(20));
    assert_files_focus(&app, &shell, "a click into a swapped listing");
    Ok(())
}
