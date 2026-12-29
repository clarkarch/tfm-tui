//! Integration coverage for the useful file-area top bar.
//!
//! These tests drive the mounted shell through `TestApp` with injected
//! temporary paths and assert on listing content, crumb labels, control
//! behavior, and cell colors rather than one long unbroken path string.

use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, TestApp};
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use tfm::launch::Target;

mod support;

type TestResult = Result<(), Box<dyn std::error::Error>>;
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

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// An injected tree with a browsed root and a separate places home.
struct TempTree {
    root: PathBuf,
    home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-topbar-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-topbar-{label}-{}-{id}-home", std::process::id()));
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(home.join(".config"))?;
        Ok(Self { root, home })
    }

    fn dir(base: &std::path::Path, name: &str) -> io::Result<PathBuf> {
        let path = base.join(name);
        std::fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn file(base: &std::path::Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = base.join(name);
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: true }
    }

    fn home_target(&self) -> Target {
        Target { directory: self.home.clone(), selected: None, explicit: true }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.home);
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
                    let x = u16::try_from(column).map_err(io::Error::other)?;
                    let y = u16::try_from(y).map_err(io::Error::other)?;
                    return Ok((x, y));
                }
                start = end;
            }
        }
    }
    Err(io::Error::other(format!("{needle:?} should be visible:\n{}", frame.text())))
}

fn build(app: &TestApp, tree: &TempTree) -> tfm::shell::ShellHandle {
    let shell = shell_with_places(app, &tree.target(), tree.places());
    settle_listing(app, &shell);
    settle_icons(app, &shell);
    shell
}

fn settle_icons(app: &TestApp, shell: &tfm::shell::ShellHandle) {
    // A silent test terminal settles only at the fallback deadline.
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

/// The back button cell: the first content cell of the directory bar.
const fn back_cell() -> (u16, u16) {
    (25, 0)
}

/// The search control's cell: the bar's last content column is 118 in the
/// 120-column tests, so the two-cell control owns 117 and 118.
const fn search_cell() -> (u16, u16) {
    (117, 0)
}

/// The sort control's left cell in the bar row.
///
/// The search control is the rightmost icon-only tool, so the sort control is
/// the second painted run from the right edge. A one-cell gap always separates
/// them. The run's left edge is the control's first cell regardless of whether
/// the icon paints one cell or two.
fn sort_cell(frame: &Capture) -> io::Result<(u16, u16)> {
    sort_cell_in_row(frame, 0, frame.width)
}

/// The sort control's left cell in the bar row, left of a column.
///
/// The preview owns the file region's right edge when it is open, so the
/// search stops before it.
fn sort_cell_before(frame: &Capture, limit: u32) -> io::Result<(u16, u16)> {
    sort_cell_in_row(frame, 0, limit)
}

/// The second painted run's left edge from the right, left of a column.
fn sort_cell_in_row(frame: &Capture, row: u32, limit: u32) -> io::Result<(u16, u16)> {
    let mut runs: Vec<u32> = Vec::new();
    let mut run_left: Option<u32> = None;
    for x in (0..limit.min(frame.width)).rev() {
        let cell = frame.cell(x, row).ok_or_else(|| io::Error::other("cell should exist"))?;
        if cell.symbol.trim().is_empty() {
            if let Some(left) = run_left.take() {
                runs.push(left);
            }
        } else {
            run_left = Some(x);
        }
    }
    if let Some(left) = run_left {
        runs.push(left);
    }
    let x = runs.get(1).copied().ok_or_else(|| io::Error::other("the bar should paint the sort control"))?;
    Ok((u16::try_from(x).map_err(io::Error::other)?, u16::try_from(row).map_err(io::Error::other)?))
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
fn the_wide_bar_shows_controls_and_crumbs_in_the_file_region() -> TestResult {
    let tree = TempTree::new("wide")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let frame = app.render();
    let text = frame.text();
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(frame.row(0).contains("Root"), "the breadcrumb base shows:\n{text}");
    assert!(frame.row(0).contains(&base), "the current crumb shows:\n{text}");
    assert!(!frame.row(0).contains("Sort"), "the sort control is icon-only:\n{text}");
    let (crumb_x, crumb_y) = find(&frame, "Root")?;
    assert_eq!(crumb_y, 0);
    assert!(crumb_x >= 24, "the bar lives in the file region: {crumb_x}");
    let (sort_x, sort_y) = sort_cell(&frame)?;
    assert_eq!(sort_y, 0, "the sort control shares the bar row");
    assert!(sort_x > crumb_x, "the sort control follows the crumbs: {sort_x}");
    assert!(text.contains("0 selected"), "the status bar stays separate:\n{text}");
    Ok(())
}

#[test]
fn clicking_back_and_forward_changes_the_directory_and_crumb() -> TestResult {
    let tree = TempTree::new("history")?;
    let child = TempTree::dir(&tree.root, "child")?;
    TempTree::file(&child, "inside.txt", b"x")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    // Open the focused child directory.
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the child loads");
    let frame = app.render();
    assert!(frame.row(0).contains("child"), "the child crumb shows:\n{}", frame.text());
    assert!(frame.text().contains("inside.txt"), "the child listing loads:\n{}", frame.text());

    // Back returns to the root.
    let (bx, by) = back_cell();
    let settled = shell.settled_count();
    app.click(bx, by);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "back loads the root");
    let frame = app.render();
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(frame.row(0).contains(&base), "back returns to the root crumb:\n{}", frame.text());
    assert!(!frame.text().contains("inside.txt"), "the child listing is gone:\n{}", frame.text());

    // Forward returns to the child.
    let settled = shell.settled_count();
    app.click(28, 0);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "forward loads the child");
    let frame = app.render();
    assert!(frame.row(0).contains("child"), "forward returns to the child crumb:\n{}", frame.text());
    assert!(frame.text().contains("inside.txt"), "the child listing restores:\n{}", frame.text());
    Ok(())
}

#[test]
fn alt_left_and_alt_right_match_the_history_buttons() -> TestResult {
    let tree = TempTree::new("keys")?;
    TempTree::dir(&tree.root, "child")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("enter");
    assert!(app.render().row(0).contains("child"));
    app.press("alt+left");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(app.render().row(0).contains(&base), "alt+left goes back");
    app.press("alt+right");
    assert!(app.render().row(0).contains("child"), "alt+right goes forward");
    Ok(())
}

#[test]
fn clicking_a_breadcrumb_opens_that_exact_directory() -> TestResult {
    let tree = TempTree::new("crumb")?;
    let alpha = TempTree::dir(&tree.root, "alpha")?;
    let beta = TempTree::dir(&alpha, "beta")?;
    TempTree::file(&alpha, "a.txt", b"a")?;
    TempTree::file(&beta, "b.txt", b"b")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    // Navigate root -> alpha -> beta.
    for _ in 0..2 {
        let settled = shell.settled_count();
        app.press("enter");
        assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the folder loads");
    }
    let frame = app.render();
    assert!(frame.row(0).contains("beta"), "the beta crumb shows:\n{}", frame.text());
    assert!(frame.text().contains("b.txt"), "the beta listing loads:\n{}", frame.text());

    // Click the alpha crumb to jump back to alpha.
    let (x, y) = find(&frame, "alpha")?;
    assert_eq!(y, 0, "alpha is a top-bar crumb");
    let settled = shell.settled_count();
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the crumb navigates");
    let frame = app.render();
    assert!(frame.text().contains("a.txt"), "the alpha listing loads:\n{}", frame.text());
    assert!(!frame.text().contains("b.txt"), "the beta listing is gone:\n{}", frame.text());
    assert!(frame.row(0).contains("alpha"), "alpha is now the current crumb:\n{}", frame.text());
    Ok(())
}

#[test]
fn ctrl_l_opens_the_path_input_in_the_same_row() -> TestResult {
    let tree = TempTree::new("editor")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("ctrl+l");
    let frame = app.render();
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(frame.row(0).contains(&base), "the draft prefills the current path:\n{}", frame.text());
    assert!(!frame.row(0).contains("Root"), "the crumbs give way to the input:\n{}", frame.text());
    assert!(frame.text().contains("0 selected"), "no second row is added:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_path_editor_takes_the_crumb_area_and_keeps_the_tools_at_the_right_edge() -> TestResult {
    let tree = TempTree::new("editorplace")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("ctrl+l");
    let frame = app.render();
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    let (draft_x, draft_y) = find(&frame, &base)?;
    assert_eq!(draft_y, 0, "the editor stays on the bar row");
    assert!(draft_x < 40, "the editor starts where the crumbs were: {draft_x}");
    assert!(!frame.row(0).contains("Root"), "the crumbs give way:\n{}", frame.text());

    // The search field stays closed while the path editor owns the bar, so the
    // two tools keep the last four cells and nothing follows them.
    let (sort_x, sort_y) = sort_cell(&frame)?;
    assert_eq!(sort_y, 0);
    assert_eq!(sort_x, 114, "the sort control's two-cell slot starts at the edge");
    let search = frame.cell(u32::from(search_cell().0), 0).ok_or_else(|| io::Error::other("search cell"))?;
    assert!(!search.symbol.trim().is_empty(), "the search control stays at the edge");
    Ok(())
}

#[test]
fn a_valid_path_commits_and_navigates() -> TestResult {
    let tree = TempTree::new("commit")?;
    let child = TempTree::dir(&tree.root, "child")?;
    TempTree::file(&child, "inside.txt", b"x")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    app.press("ctrl+l");
    app.type_text(&child.to_string_lossy());
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the path navigates");

    let frame = app.render();
    assert!(frame.row(0).contains("child"), "the commit navigates to the child:\n{}", frame.text());
    assert!(frame.text().contains("inside.txt"), "the child listing loads:\n{}", frame.text());
    assert!(!frame.row(0).contains("Go to path"), "the editor closes after a commit:\n{}", frame.text());
    Ok(())
}

#[test]
fn an_invalid_path_keeps_the_editor_open_and_shows_a_notice() -> TestResult {
    let tree = TempTree::new("invalid")?;
    let app = TestApp::new(240, 24);
    let _shell = build(&app, &tree);
    let missing = tree.root.join("missing");

    app.press("ctrl+l");
    app.type_text(&missing.to_string_lossy());
    app.press("enter");

    for _ in 0..4 {
        app.advance(Duration::from_millis(250));
        app.render();
        std::thread::sleep(Duration::from_millis(10));
    }
    let frame = app.render();
    assert!(frame.text().contains("no such"), "the resolve failure settles:\n{}", frame.text());
    app.advance(Duration::from_millis(220));
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Couldn't open"), "the failure is a toast:\n{text}");
    assert!(text.contains("no such") && text.contains("folder"), "the failure names the reason:\n{text}");
    assert!(frame.row(0).contains("missing"), "the editor keeps the invalid draft:\n{text}");
    assert!(!frame.row(0).contains("Root"), "the crumbs stay hidden while editing:\n{text}");
    Ok(())
}

#[test]
fn escape_cancels_editing_without_navigating() -> TestResult {
    let tree = TempTree::new("cancel")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("ctrl+l");
    app.type_text("/tmp");
    app.press("escape");

    let frame = app.render();
    assert!(frame.row(0).contains("Root"), "the crumbs return after cancel:\n{}", frame.text());
    assert!(frame.text().contains("0 selected"), "the listing did not change:\n{}", frame.text());
    Ok(())
}

#[test]
fn typing_in_the_editor_does_not_move_the_file_selection() -> TestResult {
    let tree = TempTree::new("typing")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    TempTree::file(&tree.root, "b.txt", b"b")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("ctrl+l");
    app.type_text("xyz");
    let frame = app.render();
    assert!(frame.text().contains("0 selected"), "typing selects nothing:\n{}", frame.text());
    assert!(frame.row(0).contains("xyz"), "the typed text lands in the input:\n{}", frame.text());
    Ok(())
}

#[test]
fn an_app_level_shortcut_still_works_while_editing() -> TestResult {
    let tree = TempTree::new("appkey")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("ctrl+l");
    app.press("ctrl+q");
    assert!(app.is_quitting(), "ctrl+q quits while the editor owns input");
    Ok(())
}

#[test]
fn the_search_button_opens_a_trailing_fixed_box_and_crumbs_stay_clickable() -> TestResult {
    let tree = TempTree::new("searchplace")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let before = app.render();
    let empty = before.cell(60, 0).ok_or_else(|| io::Error::other("empty cell"))?.bg;
    // Closed, the two tools own the last four cells and no field follows.
    let (sort_x, sort_y) = sort_cell(&before)?;
    assert_eq!(sort_y, 0);
    assert_eq!(sort_x, 114, "the closed bar keeps the tools at the right edge");
    assert_eq!(search_cell().0, 117, "the search control owns the last two cells");

    let (x, y) = search_cell();
    app.click(x, y);
    let frame = app.render();
    let (placeholder_x, _) = find(&frame, "Search")?;
    assert_eq!(placeholder_x, 103, "the field follows the control after both tools");
    // Stop before the field's own text, which is adjacent to the search tool.
    let (sort_x, _) = sort_cell_before(&frame, u32::from(placeholder_x))?;
    assert!(sort_x < 101, "both tools shift left by the field width: sort at {sort_x}");
    let control = frame.cell(101, 0).ok_or_else(|| io::Error::other("control cell"))?;
    assert!(!control.symbol.trim().is_empty(), "the control sits just before the field");
    let field = frame.cell(u32::from(placeholder_x), 0).ok_or_else(|| io::Error::other("field cell"))?;
    assert_ne!(field.bg, empty, "the open field paints its own surface");
    assert!(frame.row(0).contains("Root"), "the crumbs stay visible:\n{}", frame.text());

    // A parent crumb is still a live target: clicking it closes the box and
    // navigates, exactly as the crumbs did while the box was closed.
    let (parent_x, parent_y) = find(&frame, "tmp")?;
    app.click(parent_x, parent_y);
    let after = app.render();
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(!after.row(0).contains("Search"), "the crumb click closes the box:\n{}", after.text());
    assert!(!after.row(0).contains(&base), "the crumb click navigated:\n{}", after.text());
    Ok(())
}

#[test]
fn the_sort_button_opens_an_anchored_popup_without_dimming() -> TestResult {
    let tree = TempTree::new("sortopen")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let before = app.render();
    let sidebar_bg = before.cell(0, 5).ok_or_else(|| io::Error::other("sidebar cell"))?.bg;
    let (sx, sy) = sort_cell(&before)?;
    app.click(sx, sy);

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Modified"), "the sort popup lists its modes:\n{text}");
    assert!(text.contains("Name") && text.contains("Size") && text.contains("Type"), "all four rows show:\n{text}");
    let after_sidebar = frame.cell(0, 5).ok_or_else(|| io::Error::other("sidebar cell"))?.bg;
    assert_eq!(after_sidebar, sidebar_bg, "the workspace is not dimmed by a scrim");
    let (_, popup_y) = find(&frame, "Modified")?;
    assert!(popup_y > 0, "the popup anchors below the bar");
    Ok(())
}

#[test]
fn choosing_size_changes_the_real_listing_order() -> TestResult {
    let tree = TempTree::new("sortsize")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    TempTree::file(&tree.root, "b.txt", b"bbbbbbbbb")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    // Name order: a before b.
    let frame = app.render();
    let (ax, _) = find(&frame, "a.txt")?;
    let (bx, _) = find(&frame, "b.txt")?;
    assert!(ax < bx, "name order puts a first");

    let (sx, sy) = sort_cell(&frame)?;
    app.click(sx, sy);
    let frame = app.render();
    let (mx, my) = find(&frame, "Size")?;
    app.click(mx, my);
    settle_listing(&app, &shell);

    let frame = app.render();
    let (ax, _) = find(&frame, "a.txt")?;
    let (bx, _) = find(&frame, "b.txt")?;
    assert!(bx < ax, "size order puts the larger b first:\n{}", frame.text());
    assert!(!frame.text().contains("Modified"), "the popup closes after a choice:\n{}", frame.text());
    Ok(())
}

#[test]
fn choosing_the_active_mode_reverses_the_order() -> TestResult {
    let tree = TempTree::new("sortreverse")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    TempTree::file(&tree.root, "b.txt", b"b")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let frame = app.render();
    let (sx, sy) = sort_cell(&frame)?;
    app.click(sx, sy);
    let frame = app.render();
    let (nx, ny) = find(&frame, "Name")?;
    app.click(nx, ny);

    let frame = app.render();
    let (ax, _) = find(&frame, "a.txt")?;
    let (bx, _) = find(&frame, "b.txt")?;
    assert!(bx < ax, "choosing the active Name mode reverses to b first:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_sort_popup_keyboard_cursor_and_enter_activate_a_mode() -> TestResult {
    let tree = TempTree::new("sortkeys")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    TempTree::file(&tree.root, "b.txt", b"bbbbbbbbb")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    let frame = app.render();
    let (sx, sy) = sort_cell(&frame)?;
    app.click(sx, sy);
    // Cursor starts at Name; down moves to Size, enter activates it.
    app.press("down");
    app.press("enter");
    settle_listing(&app, &shell);

    let frame = app.render();
    let (ax, _) = find(&frame, "a.txt")?;
    let (bx, _) = find(&frame, "b.txt")?;
    assert!(bx < ax, "keyboard Size choice sorts by size:\n{}", frame.text());
    Ok(())
}

#[test]
fn a_narrow_resize_keeps_one_row_and_elides_old_crumbs() -> TestResult {
    let tree = TempTree::new("narrow")?;
    let alpha = TempTree::dir(&tree.root, "alpha")?;
    let beta = TempTree::dir(&alpha, "beta")?;
    TempTree::dir(&beta, "gamma")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);
    for _ in 0..3 {
        let settled = shell.settled_count();
        app.press("enter");
        assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the folder loads");
    }
    assert!(app.render().row(0).contains("gamma"));
    app.advance(Duration::from_millis(2600));

    app.resize(30, 24);
    let frame = app.render();
    let text = frame.text();
    assert!(frame.row(0).contains("gamma"), "the current crumb survives:\n{text}");
    assert!(frame.row(0).contains('…'), "old crumbs elide with a leading ellipsis:\n{text}");
    assert!(text.contains("0 selected"), "the status bar stays on its own row:\n{text}");
    let (sort_x, sort_y) = sort_cell(&frame)?;
    assert_eq!(sort_y, 0, "the icon-only sort control stays on the bar row:\n{text}");
    assert!(sort_x > 0, "the sort control stays in the bar:\n{text}");
    Ok(())
}

#[test]
fn a_preview_open_resize_keeps_the_bar_in_the_file_region() -> TestResult {
    let tree = TempTree::new("preview")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);
    app.press("alt+p");

    let frame = app.render();
    let (crumb_x, _) = find(&frame, "Root")?;
    let (preview_x, _) = find(&frame, "No preview.")?;
    assert!(crumb_x < preview_x, "the bar stays left of the preview: {crumb_x} < {preview_x}");
    let (sort_x, _) = sort_cell_before(&frame, u32::from(preview_x))?;
    assert!(sort_x < preview_x, "the sort control stays in the file region: {sort_x}");
    Ok(())
}

#[test]
fn a_live_theme_change_recolors_the_bar_and_popup() -> TestResult {
    let tree = TempTree::new("theme")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    let before = app.render();
    let (cx, cy) = find(&before, "Root")?;
    let before_fg = before.cell(u32::from(cx), u32::from(cy)).ok_or_else(|| io::Error::other("crumb"))?.fg;

    let settings = tfm::theme::ThemeSettings::new(
        tfm::theme::ThemeName::parse("github")?,
        tfm::theme::ThemeMode::Dark,
        tfm::theme::ThemeOverrides::default(),
    );
    shell.set_theme(&settings)?;
    let frame = app.render();

    // The base crumb is a parent, so it stays muted; the current crumb is lit.
    let (cx, cy) = find(&frame, "Root")?;
    let parent_fg = frame.cell(u32::from(cx), u32::from(cy)).ok_or_else(|| io::Error::other("crumb"))?.fg;
    assert_ne!(parent_fg, before_fg, "the crumb text follows the new theme");
    assert_eq!(parent_fg, OpenColor::rgb(0x8b, 0x94, 0x9e), "github muted text role");

    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    let (cx, cy) = find(&frame, &base)?;
    let current_fg = frame.cell(u32::from(cx), u32::from(cy)).ok_or_else(|| io::Error::other("crumb"))?.fg;
    assert_eq!(current_fg, OpenColor::rgb(0xc9, 0xd1, 0xd9), "github file text role");

    // The popup recolors too.
    let (sx, sy) = sort_cell(&frame)?;
    app.click(sx, sy);
    let frame = app.render();
    let (mx, my) = find(&frame, "Modified")?;
    let row_fg = frame.cell(u32::from(mx), u32::from(my)).ok_or_else(|| io::Error::other("row"))?.fg;
    assert_eq!(row_fg, OpenColor::rgb(0xc9, 0xd1, 0xd9), "the popup row follows the new theme");
    Ok(())
}

#[test]
fn escape_closes_the_sort_popup() -> TestResult {
    let tree = TempTree::new("sortesc")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    assert!(app.render().text().contains("Modified"), "the popup opens");

    app.press("escape");
    let frame = app.render();
    assert!(!frame.text().contains("Modified"), "escape closes the popup:\n{}", frame.text());
    assert!(frame.text().contains("a.txt"), "the workspace is untouched:\n{}", frame.text());
    Ok(())
}

#[test]
fn an_outside_click_closes_the_sort_popup() -> TestResult {
    let tree = TempTree::new("sortoutside")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    assert!(app.render().text().contains("Modified"), "the popup opens");

    // Empty file-area background, far from the popup.
    app.click(40, 10);
    let frame = app.render();
    assert!(!frame.text().contains("Modified"), "an outside click closes the popup:\n{}", frame.text());
    Ok(())
}

#[test]
fn a_tile_click_closes_the_sort_popup_and_still_selects() -> TestResult {
    let tree = TempTree::new("sorttile")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let frame = app.render();
    let (tx, ty) = find(&frame, "a.txt")?;
    let (sx, sy) = sort_cell(&frame)?;
    app.click(sx, sy);
    assert!(app.render().text().contains("Modified"), "the popup opens");

    // Tile clicks stop propagation, so the runtime must dismiss the toolbar
    // itself rather than rely on the outside-click fallback.
    app.click(tx, ty);
    let frame = app.render();
    assert!(!frame.text().contains("Modified"), "a tile click closes the popup:\n{}", frame.text());
    assert!(frame.text().contains("1 selected"), "the tile click still selects:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_sort_popup_has_no_title_row_or_close_button() -> TestResult {
    let tree = TempTree::new("sorttitle")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    let frame = app.render();
    let text = frame.text();
    assert!(!text.contains("Sort"), "the popup has no title row:\n{text}");

    // The popup is just the four mode rows, starting right under the bar.
    let (name_x, name_y) = find(&frame, "Name")?;
    let (type_x, type_y) = find(&frame, "Type")?;
    assert_eq!(name_y, 1, "the first mode row sits right under the bar:\n{text}");
    assert_eq!(type_y, 4, "the popup is four rows tall:\n{text}");
    assert_eq!(name_x, type_x, "every mode label starts in the same column");
    Ok(())
}

#[test]
fn the_sort_popup_puts_the_direction_arrow_at_the_right_edge() -> TestResult {
    let tree = TempTree::new("sortarrow")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    let frame = app.render();
    let (name_x, name_y) = find(&frame, "Name")?;
    let name_row = u32::from(name_y);
    let arrow = (0..frame.width)
        .rev()
        .find(|x| frame.cell(*x, name_row).is_some_and(|cell| cell.symbol == "↑"))
        .ok_or_else(|| io::Error::other("the active row should show the direction arrow"))?;
    assert!(arrow > u32::from(name_x), "the arrow follows the label: {arrow} > {name_x}");

    // The inactive rows keep the same blank indicator column, so the labels
    // stay put. The popup is clamped inside the pane, so the indicator is not
    // the rightmost cell on screen: read the active arrow's own column.
    let blank = frame.cell(arrow, name_row + 1).ok_or_else(|| io::Error::other("indicator cell"))?;
    assert_eq!(blank.symbol, " ", "the blank keeps the indicator column");
    Ok(())
}

#[test]
fn the_sort_popup_shows_a_mode_icon_before_each_label() -> TestResult {
    let tree = TempTree::new("sorticons")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    settle_icons(&app, &shell);
    let frame = app.render();

    // Every mode row leads with its own two-cell icon slot and a gap.
    let mut icon_column = None;
    for label in ["Name", "Size", "Modified", "Type"] {
        let (label_x, label_y) = find(&frame, label)?;
        let row = u32::from(label_y);
        let icon_x = u32::from(label_x) - 3;
        let first = frame.cell(icon_x, row).ok_or_else(|| io::Error::other("icon cell"))?;
        let second = frame.cell(icon_x + 1, row).ok_or_else(|| io::Error::other("icon cell"))?;
        assert!(!first.symbol.trim().is_empty(), "{label} paints its icon slot");
        assert!(!second.symbol.trim().is_empty(), "{label} paints its icon slot");
        let gap = frame.cell(u32::from(label_x) - 1, row).ok_or_else(|| io::Error::other("gap cell"))?;
        assert!(gap.symbol.trim().is_empty(), "{label} keeps a gap before its label");
        // The icons share one column, so the labels stay aligned.
        match icon_column {
            None => icon_column = Some(icon_x),
            Some(column) => assert_eq!(column, icon_x, "{label} keeps the icon column"),
        }
    }
    Ok(())
}

#[test]
fn the_sort_popup_icon_flattens_onto_its_row() -> TestResult {
    let tree = TempTree::new("sorticoncolor")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    settle_icons(&app, &shell);
    let frame = app.render();

    // Every icon flattens onto its own row's surface and carries ink.
    let mut selected_surface = None;
    for label in ["Name", "Size", "Modified", "Type"] {
        let (label_x, label_y) = find(&frame, label)?;
        let row = u32::from(label_y);
        let label_cell = frame.cell(u32::from(label_x), row).ok_or_else(|| io::Error::other("label cell"))?;
        let mut inked = false;
        for x in (u32::from(label_x) - 3)..(u32::from(label_x) - 1) {
            let cell = frame.cell(x, row).ok_or_else(|| io::Error::other("icon cell"))?;
            assert_eq!(cell.fg, label_cell.bg, "{label} flattens its icon onto the row's surface");
            if cell.bg != label_cell.bg {
                inked = true;
            }
        }
        assert!(inked, "{label} paints ink in its icon slot");
        if label == "Name" {
            selected_surface = Some(label_cell.bg);
        }
    }
    // The selected row and the resting rows carry different surfaces.
    let resting_surface = frame.cell(110, 2).ok_or_else(|| io::Error::other("cell"))?.bg;
    assert_ne!(selected_surface, Some(resting_surface), "the selected row is highlighted");
    Ok(())
}

#[test]
fn a_notice_keeps_the_sort_popup_anchored_below_the_bar() -> TestResult {
    let tree = TempTree::new("sortnotice")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    let (sx, sy) = sort_cell(&app.render())?;
    app.click(sx, sy);
    assert!(app.render().text().contains("Modified"), "the popup opens");

    // A notice appears while the popup stays open.
    shell.notify(tfm::notify::Level::Info, "Notice", "This command isn't available yet.")?;
    app.advance(Duration::from_millis(220));
    let frame = app.render();
    assert!(frame.text().contains("available"), "the toast shows:\n{}", frame.text());
    let (_, sort_y) = sort_cell_in_row(&frame, 0, frame.width)?;
    assert_eq!(sort_y, 0, "the toasts never shift the bar:\n{}", frame.text());
    shell.dismiss_all_notifications()?;
    app.advance(Duration::from_millis(220));
    app.render();
    let frame = app.render();
    if !frame.text().contains("Modified") {
        let (sx, sy) = sort_cell_in_row(&frame, 0, frame.width)?;
        app.click(sx, sy);
    }
    let frame = app.render();
    let (_, modified_y) = find(&frame, "Modified")?;
    assert_eq!(modified_y, 3, "the popup stays below the bar:\n{}", frame.text());
    Ok(())
}

#[test]
fn an_outside_click_cancels_the_path_editor() -> TestResult {
    let tree = TempTree::new("editoroutside")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("ctrl+l");
    assert!(!app.render().row(0).contains("Root"), "the editor replaces the crumbs");

    app.click(40, 10);
    let frame = app.render();
    assert!(frame.row(0).contains("Root"), "an outside click cancels the editor:\n{}", frame.text());
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(frame.row(0).contains(&base), "the location did not change:\n{}", frame.text());
    Ok(())
}

#[test]
fn a_tile_click_cancels_the_path_editor_without_committing() -> TestResult {
    let tree = TempTree::new("editortile")?;
    TempTree::file(&tree.root, "a.txt", b"a")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let (tx, ty) = find(&app.render(), "a.txt")?;
    app.press("ctrl+l");
    app.type_text("/tmp");
    app.click(tx, ty);

    let frame = app.render();
    assert!(frame.row(0).contains("Root"), "the tile click cancels the editor:\n{}", frame.text());
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(frame.row(0).contains(&base), "the draft did not commit:\n{}", frame.text());
    assert!(frame.text().contains("1 selected"), "the tile click still selects:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_root_crumb_shows_the_injected_machine_name() -> TestResult {
    let tree = TempTree::new("rootlabel")?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            places: Some(tree.places()),
            root_label: Some("test-box".to_owned()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);

    let frame = app.render();
    let text = frame.text();
    assert!(frame.row(0).contains("test-box"), "the root crumb shows the machine name:\n{text}");
    assert!(!frame.row(0).contains("Root"), "the literal Root label is gone:\n{text}");
    Ok(())
}

#[test]
fn the_root_directory_crumb_shows_the_machine_name_and_its_icon() -> TestResult {
    let tree = TempTree::new("rootdir")?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            places: Some(tree.places()),
            root_label: Some("test-box".to_owned()),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);
    settle_icons(&app, &shell);

    app.press("ctrl+l");
    app.type_text("/");
    app.press("enter");

    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("test-box")),
        "the root resolve settles"
    );
    settle_icons(&app, &shell);
    let frame = app.render();
    let text = frame.text();
    let (crumb_x, crumb_y) = find(&frame, "test-box")?;
    assert_eq!(crumb_y, 0, "the root crumb is in the bar row:\n{text}");
    assert_base_icon(&frame, crumb_x, crumb_y)?;
    Ok(())
}

#[test]
fn the_home_crumb_shows_its_icon() -> TestResult {
    let tree = TempTree::new("homeicon")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.home_target(), tree.places());
    settle_listing(&app, &shell);
    settle_icons(&app, &shell);

    let frame = app.render();
    let text = frame.text();
    let (crumb_x, crumb_y) = find(&frame, "Home")?;
    assert_eq!(crumb_y, 0, "the home crumb is in the bar row:\n{text}");
    assert_base_icon(&frame, crumb_x, crumb_y)?;
    Ok(())
}

#[test]
fn only_the_current_crumb_is_lit() -> TestResult {
    let tree = TempTree::new("emphasis")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let frame = app.render();
    let text = frame.text();
    let (parent_x, parent_y) = find(&frame, "Root")?;
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    let (current_x, current_y) = find(&frame, &base)?;
    let parent_fg = frame.cell(u32::from(parent_x), u32::from(parent_y)).ok_or_else(|| io::Error::other("parent"))?.fg;
    let current_fg =
        frame.cell(u32::from(current_x), u32::from(current_y)).ok_or_else(|| io::Error::other("current"))?.fg;
    assert_ne!(parent_fg, current_fg, "the parent crumb is muted and the current crumb is lit:\n{text}");

    // The separator between the crumbs stays muted too.
    let separator_x = u32::from(parent_x) + u32::try_from("Root".len()).unwrap_or(0) + 1;
    let separator = frame.cell(separator_x, u32::from(parent_y)).ok_or_else(|| io::Error::other("separator"))?;
    assert_eq!(separator.symbol, ">", "the separator follows the parent crumb:\n{text}");
    assert_eq!(separator.fg, parent_fg, "the separator stays muted:\n{text}");
    Ok(())
}

/// Assert that a base crumb paints its two-cell icon slot and the gap that
/// separates it from the label.
///
/// The file-area bar starts at column 25. The two nav buttons and their gaps
/// take six cells, so a base crumb's icon owns columns 31 and 32 and its
/// label starts at column 34.
fn assert_base_icon(frame: &Capture, crumb_x: u16, crumb_y: u16) -> io::Result<()> {
    assert_eq!(crumb_x, 34, "the base crumb's label follows its icon slot");
    let icon_x = u32::from(crumb_x) - 3;
    let first = frame.cell(icon_x, u32::from(crumb_y)).ok_or_else(|| io::Error::other("icon cell"))?;
    let second = frame.cell(icon_x + 1, u32::from(crumb_y)).ok_or_else(|| io::Error::other("icon cell"))?;
    assert!(!first.symbol.trim().is_empty(), "the base crumb paints its icon slot");
    assert!(!second.symbol.trim().is_empty(), "the base crumb paints its icon slot");
    let gap = frame.cell(u32::from(crumb_x) - 1, u32::from(crumb_y)).ok_or_else(|| io::Error::other("gap cell"))?;
    assert!(gap.symbol.trim().is_empty(), "the icon keeps a gap before the label");
    Ok(())
}

#[test]
fn the_virtual_places_show_one_named_crumb() -> TestResult {
    let tree = TempTree::new("virtual")?;
    let data_home = tree.home.join(".local/share");
    std::fs::create_dir_all(&data_home)?;
    let recent_file = tree.home.join("recent.txt");
    std::fs::write(&recent_file, b"recent")?;
    std::fs::write(
        data_home.join("recently-used.xbel"),
        format!("<xbel><bookmark href=\"file://{}\" modified=\"2026-11-20T10:00:00Z\"/></xbel>", recent_file.display()),
    )?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    // Open Recent through the path editor.
    app.press("ctrl+l");
    app.type_text("recent://");
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "recent loads");

    let frame = app.render();
    assert!(frame.row(0).contains("Recent"), "Recent is one named crumb:\n{}", frame.text());
    assert!(!frame.row(0).contains("recent://"), "no filesystem-looking segments:\n{}", frame.text());
    assert!(frame.text().contains("recent.txt"), "the recent listing loads:\n{}", frame.text());
    Ok(())
}
