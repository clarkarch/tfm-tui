//! Check that the file grid and list paint, navigate, select, and scroll.
//!
//! Every assertion names something that changes with the behavior under test:
//! status counts, cell backgrounds, row layout, or the directory bar. A name
//! merely being on screen is never the assertion.

use opentui::input::{Event, Modifiers, MouseButton, MouseEvent, MouseEventKind};
use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, TestApp};
use std::error::Error;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::keys::action::Action;
use tfm::launch::Target;
use tfm::shell::mount_counts;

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
    places_home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let root = std::env::temp_dir().join(format!("tfm-grid-{label}-{}-{id}-{nanos}", std::process::id()));
        let places_home =
            std::env::temp_dir().join(format!("tfm-grid-{label}-{}-{id}-{nanos}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(places_home.join(".config"))?;
        Ok(Self { root, places_home })
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
    }

    fn file(&self, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        fs::write(&path, bytes)?;
        Ok(path)
    }

    fn dir(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        fs::create_dir(&path)?;
        Ok(path)
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: false }
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.places_home);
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

/// Give the file area a focused first entry without selecting it.
///
/// A launch leaves the listing unfocused, so tests that start from a focused
/// entry take the sidebar handoff: tab out and `right` back.
fn seed_focus(app: &TestApp) {
    app.press("tab");
    app.press("right");
}

/// Let any running glide finish before the next frame assertion.
///
/// The default 160 ms budget is the longest drain; 250 ms also covers a late
/// manual tick and the deadline write.
fn settle(app: &TestApp) {
    app.advance(Duration::from_millis(250));
}

/// Let the window stat debounce and its worker settle.
fn settle_stats(app: &TestApp) {
    for _ in 0..40 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The background behind one text's first cell: the tile or row surface.
fn background(frame: &Capture, needle: &str) -> io::Result<OpenColor> {
    let (x, y) = find(frame, needle)?;
    let cell = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell should exist"))?;
    Ok(cell.bg)
}

/// The foreground of one text's first cell.
fn foreground(frame: &Capture, needle: &str) -> io::Result<OpenColor> {
    let (x, y) = find(frame, needle)?;
    let cell = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell should exist"))?;
    Ok(cell.fg)
}

fn click_with_modifiers(app: &TestApp, x: u16, y: u16, modifiers: Modifiers) {
    app.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), x, y, modifiers }));
    app.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), x, y, modifiers }));
}

/// A three-entry tree: one folder and two files, folders first.
fn three_entries(label: &str) -> io::Result<TempTree> {
    let tree = TempTree::new(label)?;
    tree.file("alpha.txt", b"a")?;
    tree.file("beta.rs", b"bb")?;
    tree.dir("folder")?;
    Ok(tree)
}

/// Install a shell whose settings turn smooth scrolling on, plus `extra`
/// behavior lines.
fn build_smooth(app: &TestApp, tree: &TempTree, extra: &str) -> TestResult {
    let (_cfg, config) = config_file("smooth-cfg", &format!("[behavior]\nsmooth-scrolling = true\n{extra}"))?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let shell = shell_with_loaded(app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(app, &shell);
    settle_icons(app, &shell);
    std::mem::forget(shell);
    Ok(())
}

/// A config file outside the browsed tree, so it is not counted as an entry.
fn config_file(label: &str, text: &str) -> io::Result<(TempTree, PathBuf)> {
    let tree = TempTree::new(label)?;
    let path = tree.file("config.toml", text.as_bytes())?;
    Ok((tree, path))
}

/// Wait for the asynchronous first listing, then paint it.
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
fn the_grid_paints_entries_without_a_launch_focus() -> TestResult {
    let tree = three_entries("paint")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("alpha.txt"), "entries paint:\n{text}");
    assert!(text.contains("beta.rs"), "entries paint:\n{text}");
    assert!(text.contains("0 selected"), "the status counts the listing:\n{text}");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(text.contains(&base), "the directory bar shows the location crumb:\n{text}");
    let resting = background(&frame, "beta.rs")?;
    assert_eq!(background(&frame, "folder")?, resting, "no tile looks focused at launch");

    seed_focus(&app);
    let frame = app.render();
    assert_ne!(background(&frame, "folder")?, resting, "a file-area handoff focuses the first tile");
    Ok(())
}

#[test]
fn arrow_keys_move_focus_and_selection_together() -> TestResult {
    let tree = three_entries("arrows")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let resting = background(&frame, "alpha.txt")?;
    // Learn the selected surface from a deliberate selection.
    app.press("space");
    let selected = background(&app.render(), "folder")?;
    app.press("space");
    assert_ne!(selected, resting, "selection has its own surface");

    app.press("right");
    let frame = app.render();
    assert!(frame.text().contains("1 selected"), "arrow navigation selects:\n{}", frame.text());
    assert_eq!(background(&frame, "alpha.txt")?, selected, "focus and selection moved to alpha");
    assert_eq!(background(&frame, "folder")?, resting, "the folder lost focus and selection");

    app.press("right");
    let frame = app.render();
    assert_eq!(background(&frame, "beta.rs")?, selected, "focus moved to beta");
    assert!(frame.text().contains("1 selected"), "selection follows, it does not grow");

    app.press("left");
    let frame = app.render();
    assert_eq!(background(&frame, "alpha.txt")?, selected, "focus moved back");
    Ok(())
}

#[test]
fn up_and_down_move_by_grid_rows() -> TestResult {
    let tree = TempTree::new("rows")?;
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        tree.file(name, b"x")?;
    }
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let selected = {
        app.press("space");
        let bg = background(&app.render(), "a.txt")?;
        app.press("space");
        bg
    };

    app.press("down");
    let frame = app.render();
    assert_eq!(background(&frame, "e.txt")?, selected, "down moved one full row:\n{}", frame.text());
    assert!(frame.text().contains("1 selected"));

    app.press("up");
    let frame = app.render();
    assert_eq!(background(&frame, "a.txt")?, selected, "up moved back one row");

    app.press("shift+down");
    let frame = app.render();
    assert!(frame.text().contains("5 selected"), "shift+down extended a full row:\n{}", frame.text());
    Ok(())
}

#[test]
fn left_at_the_left_edge_clamps_without_leaving_the_grid() -> TestResult {
    let tree = three_entries("edge")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);
    let frame = app.render();
    let resting_home = background(&frame, "Home")?;
    let focused = background(&frame, "folder")?;

    app.press("left");
    let frame = app.render();
    assert_eq!(background(&frame, "Home")?, resting_home, "arrows never hand focus to the sidebar");
    assert_eq!(background(&frame, "folder")?, focused, "the left edge clamps on the first entry");
    assert!(frame.text().contains("0 selected"), "a clamped move selects nothing");
    Ok(())
}

#[test]
fn shift_arrows_extend_the_range_from_the_anchor() -> TestResult {
    let tree = three_entries("range")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);

    app.press("shift+right");
    app.press("shift+right");
    let text = app.render().text();
    assert!(text.contains("3 selected"), "the range covers anchor to focus:\n{text}");
    Ok(())
}

#[test]
fn space_toggles_without_moving() -> TestResult {
    let tree = three_entries("space")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);
    app.press("right");

    app.press("space");
    let frame = app.render();
    assert!(frame.text().contains("0 selected"), "space deselected:\n{}", frame.text());
    let focused_only = background(&frame, "alpha.txt")?;

    app.press("space");
    let frame = app.render();
    assert!(frame.text().contains("1 selected"), "space selected again");
    assert_ne!(background(&frame, "alpha.txt")?, focused_only, "the selected surface differs");

    app.press("space");
    let frame = app.render();
    assert_eq!(background(&frame, "alpha.txt")?, focused_only, "focus stayed on alpha throughout");
    Ok(())
}

#[test]
fn the_icon_flatten_background_matches_the_tile_surface() -> TestResult {
    let tree = three_entries("flatten")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    // The first tile starts at (25, 1) and is 20x5; its 6x3 icon slot is
    // centered on the first row, so the slot's top-left corner cell is (32, 1).
    // The test renderer samples the raster into half blocks: the corner's
    // foreground carries the flatten background behind the artwork.
    seed_focus(&app);
    settle_icons(&app, &shell);
    let frame = app.render();
    let corner = frame.cell(32, 1).ok_or_else(|| io::Error::other("icon corner cell"))?;
    assert_eq!(corner.fg, background(&frame, "folder")?, "the focused icon flattens onto the focus surface");

    app.press("space");
    settle_icons(&app, &shell);
    let frame = app.render();
    let corner = frame.cell(32, 1).ok_or_else(|| io::Error::other("icon corner cell"))?;
    assert_eq!(corner.fg, background(&frame, "folder")?, "the selected icon flattens onto the selected surface");
    Ok(())
}

#[test]
fn a_second_boot_paints_the_same_entry_and_a_corrupt_one_still_paints() -> TestResult {
    let tree = three_entries("diskcache")?;
    let cache = support::cache_home().join("icons");
    let _ = fs::remove_dir_all(&cache);

    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    settle_icons(&app, &shell);
    let first = app.render();
    let first_icon = cell_signature(&first, 32, 1)?;
    drop(shell);
    let entry = fs::read_dir(&cache)?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|extension| extension == "tfi"))
        .ok_or_else(|| io::Error::other("the boot writes an icon entry"))?;

    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    settle_icons(&app, &shell);
    let second = app.render();
    assert_eq!(cell_signature(&second, 32, 1)?, first_icon, "the stored entry paints the same icon");
    drop(shell);

    fs::write(&entry, b"TFMIbroken")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    settle_icons(&app, &shell);
    let third = app.render();
    assert_eq!(cell_signature(&third, 32, 1)?, first_icon, "a corrupt entry falls back to the same icon");
    let rewritten = fs::read(&entry)?;
    assert_eq!(rewritten.get(..4), Some(b"TFMI".as_slice()), "the fallback rewrites the entry");
    Ok(())
}

fn cell_signature(frame: &Capture, x: u32, y: u32) -> io::Result<(String, OpenColor)> {
    let cell = frame.cell(x, y).ok_or_else(|| io::Error::other("the icon cell exists"))?;
    Ok((cell.symbol.clone(), cell.fg))
}

#[test]
fn the_icon_sits_at_the_tile_top_above_the_label() -> TestResult {
    let tree = three_entries("icontop")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    // The first tile spans rows 1 to 5. Its 6x3 icon slot starts on row 1 and
    // the label follows on row 4, leaving the spare row at the bottom.
    let frame = app.render();
    let icon_row = frame.cell(32, 1).ok_or_else(|| io::Error::other("icon top row"))?;
    assert_eq!(icon_row.fg, background(&frame, "folder")?, "the icon starts on the tile's first row");
    assert_eq!(find(&frame, "folder")?.1, 4, "the label sits directly under the icon");
    Ok(())
}

#[test]
fn ctrl_a_selects_every_visible_entry() -> TestResult {
    let tree = three_entries("selectall")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("ctrl+a");

    assert!(app.render().text().contains("3 selected"));
    Ok(())
}

#[test]
fn a_plain_click_selects_only_the_clicked_entry() -> TestResult {
    let tree = three_entries("click")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("ctrl+a");
    let frame = app.render();
    let (x, y) = find(&frame, "beta.rs")?;

    app.click(x, y);

    let frame = app.render();
    assert!(frame.text().contains("1 selected"), "the click replaced the selection:\n{}", frame.text());
    let focused = background(&frame, "beta.rs")?;
    assert_ne!(focused, background(&frame, "alpha.txt")?, "beta carries the focus surface");
    Ok(())
}

#[test]
fn ctrl_click_toggles_membership_and_shift_click_extends() -> TestResult {
    let tree = three_entries("modclick")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (alpha_x, alpha_y) = find(&frame, "alpha.txt")?;
    let (beta_x, beta_y) = find(&frame, "beta.rs")?;

    app.click(alpha_x, alpha_y);
    click_with_modifiers(&app, beta_x, beta_y, Modifiers::CTRL);
    assert!(app.render().text().contains("2 selected"), "ctrl+click added beta");

    click_with_modifiers(&app, beta_x, beta_y, Modifiers::CTRL);
    let text = app.render().text();
    assert!(text.contains("1 selected"), "ctrl+click removed beta again:\n{text}");

    click_with_modifiers(&app, alpha_x, alpha_y, Modifiers::SHIFT);
    assert!(app.render().text().contains("2 selected"), "shift+click extended from the anchor");
    Ok(())
}

#[test]
fn a_double_click_opens_a_directory_and_parent_returns() -> TestResult {
    let tree = three_entries("double")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "folder")?;

    let settled = shell.settled_count();
    app.click(x, y);
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the folder opens");
    app.advance(Duration::from_millis(2600));
    let frame = app.render();
    let text = frame.text();
    assert!(!text.contains("alpha.txt"), "the parent listing is gone:\n{text}");
    assert!(text.contains("0 selected"), "the empty folder loaded:\n{text}");

    let settled = shell.settled_count();
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "backspace returns");
    app.advance(Duration::from_millis(2600));
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("alpha.txt"), "backspace returned to the parent:\n{text}");
    assert!(text.contains("0 selected"), "the parent listing restored:\n{text}");
    Ok(())
}

#[test]
fn modified_clicks_never_arm_a_double_click_open() -> TestResult {
    let tree = three_entries("moddouble")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "folder")?;

    click_with_modifiers(&app, x, y, Modifiers::CTRL);
    app.click(x, y);

    let text = app.render().text();
    assert!(text.contains("1 selected"), "the plain click after ctrl+click must not open:\n{text}");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(text.contains(&base), "the location did not change:\n{text}");
    Ok(())
}

#[test]
fn hidden_files_toggle_live() -> TestResult {
    let tree = three_entries("hidden")?;
    tree.file(".hidden", b"h")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    assert!(app.render().text().contains("0 selected"));

    app.press("ctrl+h");
    let text = app.render().text();
    assert!(text.contains(".hidden"), "the dotfile appeared:\n{text}");
    assert!(text.contains("0 selected"), "the count includes it:\n{text}");

    app.press("ctrl+h");
    let text = app.render().text();
    assert!(!text.contains(".hidden"), "the dotfile hid again:\n{text}");
    assert!(text.contains("0 selected"));
    Ok(())
}

#[test]
fn zoom_rebuilds_the_tile_layout() -> TestResult {
    let tree = TempTree::new("zoom")?;
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        tree.file(name, b"x")?;
    }
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let row = find(&frame, "a.txt")?.1;
    assert!(frame.row(u32::from(row)).contains("c.txt"), "three 20-cell tiles fit before zoom");

    for _ in 0..4 {
        app.press("ctrl+=");
    }
    let frame = app.render();
    let row = find(&frame, "a.txt")?.1;
    assert!(!frame.row(u32::from(row)).contains("d.txt"), "wider tiles wrap the fourth entry:\n{}", frame.text());
    assert!(frame.text().contains("d.txt"), "the entry is still mounted");
    Ok(())
}

#[test]
fn end_scrolls_to_the_last_entry() -> TestResult {
    let tree = TempTree::new("scroll")?;
    for index in 0..60 {
        tree.file(&format!("f{index:03}.txt"), b"x")?;
    }
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    assert!(!app.render().text().contains("f059.txt"), "the last entry starts off screen");

    app.press("end");

    let text = app.render().text();
    assert!(text.contains("f059.txt"), "end scrolled the last entry into view:\n{text}");
    assert!(text.contains("1 selected"), "the full listing stays counted:\n{text}");
    Ok(())
}

#[test]
fn page_down_moves_one_geometry_page() -> TestResult {
    let tree = TempTree::new("page")?;
    for index in 0..60 {
        tree.file(&format!("f{index:03}.txt"), b"x")?;
    }
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);

    app.press("pagedown");
    settle(&app);

    let frame = app.render();
    let text = frame.text();
    // 120x24 with the preview closed fits four columns of 20x5 tiles, four rows: a 16-entry page.
    assert!(text.contains("f016.txt"), "the focus moved one page:\n{text}");
    assert!(text.contains("1 selected"));
    let focused = background(&frame, "f016.txt")?;
    assert_ne!(focused, background(&frame, "f015.txt")?, "the focus landed exactly on entry 16");

    app.press("pagedown");
    settle(&app);
    let text = app.render().text();
    assert!(text.contains("f032.txt"), "the second page advanced:\n{text}");
    assert!(!text.contains("f000.txt"), "the first row scrolled out:\n{text}");
    Ok(())
}

#[test]
fn the_status_bar_reports_the_selection_size() -> TestResult {
    let tree = TempTree::new("size")?;
    tree.file("alpha.txt", &[0; 2048])?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "alpha.txt")?;

    app.click(x, y);
    settle_stats(&app);

    let text = app.render().text();
    assert!(text.contains("1 selected (2.0K)"), "the size summary is selection info:\n{text}");
    Ok(())
}

#[test]
fn a_symlink_to_a_directory_navigates() -> TestResult {
    let tree = TempTree::new("sym")?;
    tree.dir("folder")?;
    std::os::unix::fs::symlink("folder", tree.root.join("link"))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "link")?;

    app.click(x, y);
    app.click(x, y);
    app.advance(Duration::from_millis(2600));

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("0 selected"), "the symlink target opened as an empty directory:\n{text}");
    let (_, crumb_y) = find(&frame, "link")?;
    assert_eq!(crumb_y, 0, "the current crumb names the opened symlink:\n{text}");
    Ok(())
}

#[test]
fn an_unreadable_directory_shows_an_error_pane() -> TestResult {
    let tree = TempTree::new("locked")?;
    let locked = tree.dir("locked")?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    if fs::read_dir(&locked).is_ok() {
        // Running with privileges that bypass the mode; the error path cannot run.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        return Ok(());
    }
    let app = TestApp::new(120, 24);
    let target = Target { directory: locked.clone(), selected: None, explicit: true };
    let shell = shell_with_places(&app, &target, tree.places());
    settle_listing(&app, &shell);

    let text = app.render().text();
    assert!(text.contains("cannot open"), "the failure is explained:\n{text}");
    assert!(text.contains("0 selected"), "no stale entries paint:\n{text}");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[test]
fn ctrl_g_switches_between_grid_and_list() -> TestResult {
    let tree = three_entries("switch")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    assert!(!app.render().text().contains("1 B"), "the grid has no size column");

    app.press("ctrl+g");
    settle_stats(&app);
    let frame = app.render();
    let row = find(&frame, "alpha.txt")?.1;
    assert!(frame.row(u32::from(row)).contains("1 B"), "the list shows size on the entry row:\n{}", frame.text());
    assert!(frame.text().contains("just now"), "the list shows the modified column");

    app.press("ctrl+g");
    assert!(!app.render().text().contains("1 B"), "the grid returned");
    Ok(())
}

#[test]
fn hidden_entries_render_muted_while_the_setting_is_on() -> TestResult {
    let tree = TempTree::new("muted")?;
    tree.dir("plain")?;
    tree.dir(".cache")?;
    tree.file(".env", b"x")?;
    let (_cfg, config) =
        config_file("muted-cfg", "[file-view]\nshow-hidden = true\nhidden-muted = true\nview = \"list\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let plain = foreground(&frame, "plain")?;
    assert_ne!(foreground(&frame, ".cache")?, plain, "the hidden folder is muted");
    assert_ne!(foreground(&frame, ".env")?, plain, "the hidden file is muted too");
    Ok(())
}

#[test]
fn hidden_entries_keep_the_base_color_when_muting_is_off() -> TestResult {
    let tree = TempTree::new("unmuted")?;
    tree.dir("plain")?;
    tree.dir(".cache")?;
    tree.file(".env", b"x")?;
    let (_cfg, config) =
        config_file("unmuted-cfg", "[file-view]\nshow-hidden = true\nhidden-muted = false\nview = \"list\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let plain = foreground(&frame, "plain")?;
    assert_eq!(foreground(&frame, ".cache")?, plain, "the hidden folder keeps base text");
    assert_eq!(foreground(&frame, ".env")?, plain, "the hidden file keeps base text");
    Ok(())
}

#[test]
fn the_yazi_preset_starts_in_list_and_moves_with_j() -> TestResult {
    let tree = three_entries("yazi")?;
    let (_cfg, config) = config_file("yazi-cfg", "[keys]\npreset = \"yazi\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let frame = app.render();
    assert!(frame.text().contains("1 B"), "yazi starts in list view:\n{}", frame.text());
    assert!(frame.text().contains("0 selected"));

    app.press("j");

    assert!(app.render().text().contains("1 selected"), "j moved and selected");
    Ok(())
}

#[test]
fn an_explicit_list_view_config_starts_in_list() -> TestResult {
    let tree = three_entries("viewlist")?;
    let (_cfg, config) = config_file("viewlist-cfg", "[file-view]\nview = \"list\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    assert!(app.render().text().contains("1 B"), "the configured view is honored");
    Ok(())
}

#[test]
fn a_custom_binding_moves_and_an_empty_list_unbinds() -> TestResult {
    let tree = three_entries("custom")?;
    let (_cfg, config) = config_file("custom-cfg", "[keys]\n\"move.down\" = [\"n\"]\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    app.press("down");
    assert!(app.render().text().contains("0 selected"), "the preset key was replaced");
    app.press("n");
    assert!(app.render().text().contains("1 selected"), "the custom key moves");
    Ok(())
}

#[test]
fn an_empty_binding_list_really_unbinds() -> TestResult {
    let tree = three_entries("unbind")?;
    let (_cfg, config) = config_file("unbind-cfg", "[keys]\n\"move.down\" = []\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    app.press("down");

    assert!(app.render().text().contains("0 selected"), "no lower layer keeps the binding alive");
    Ok(())
}

#[test]
fn a_live_remap_replaces_the_old_binding() -> TestResult {
    let tree = three_entries("remap")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    shell.set_binding(Action::MoveDown, vec!["n".to_owned()])?;
    // Drain the queued remap before the next key, as the event loop would.
    app.event(Event::Wake);

    app.press("n");
    let frame = app.render();
    assert!(frame.text().contains("1 selected"), "the remapped key works");
    let focused = background(&frame, "beta.rs")?;

    app.press("down");
    let frame = app.render();
    assert_eq!(background(&frame, "beta.rs")?, focused, "the old key no longer moves focus");
    Ok(())
}

#[test]
fn open_failure_is_visible() -> TestResult {
    // Re-run the inner test with an empty PATH so xdg-open cannot be found.
    let exe = std::env::current_exe()?;
    let output = std::process::Command::new(exe)
        .args(["--ignored", "--exact", "open_failure_with_no_path", "--nocapture"])
        .env("PATH", "")
        .output()?;
    assert!(
        output.status.success(),
        "the inner test failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
#[ignore = "run by open_failure_is_visible with an empty PATH"]
fn open_failure_with_no_path() -> TestResult {
    let tree = three_entries("openfail")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "alpha.txt")?;
    support::allow_open();

    app.click(x, y);
    app.click(x, y);

    app.advance(Duration::from_millis(220));
    let text = app.render().text();
    assert!(text.contains("Couldn't open"), "the failure is reported:\n{text}");
    assert!(!text.contains("Launching"), "no false success is claimed:\n{text}");
    Ok(())
}

#[test]
fn an_empty_area_click_clears_the_selection() -> TestResult {
    let tree = three_entries("emptyclick")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("ctrl+a");
    assert!(app.render().text().contains("3 selected"));

    // Below the three tiles, inside the file body background.
    app.click(60, 20);

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("0 selected"), "the empty click cleared the selection:\n{text}");
    let resting = background(&frame, "beta.rs")?;
    assert_eq!(background(&frame, "folder")?, resting, "no focus highlight lingers after the empty click");
    Ok(())
}

#[test]
fn an_empty_area_click_from_the_sidebar_leaves_the_listing_unfocused() -> TestResult {
    let tree = three_entries("emptyfromsidebar")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("tab");
    // The click hit-tests the last frame, so render the new focus first.
    let _ = app.render();

    // Below the three tiles, inside the file body background.
    app.click(60, 10);

    let frame = app.render();
    let resting = background(&frame, "beta.rs")?;
    assert_eq!(background(&frame, "folder")?, resting, "no focus highlight lingers after the empty click");
    Ok(())
}

#[test]
fn a_tile_click_does_not_clear_the_selection() -> TestResult {
    let tree = three_entries("tileclick")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "alpha.txt")?;

    app.click(x, y);

    assert!(app.render().text().contains("1 selected"), "the tile click selected, not cleared");
    Ok(())
}

#[test]
fn hover_focus_and_selection_use_distinct_surfaces() -> TestResult {
    let tree = three_entries("surfaces")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);
    let frame = app.render();
    let resting = background(&frame, "alpha.txt")?;
    let focused = background(&frame, "folder")?;
    let (beta_x, beta_y) = find(&frame, "beta.rs")?;

    app.hover(beta_x, beta_y);
    let hovered = background(&app.render(), "beta.rs")?;

    app.press("space");
    let frame = app.render();
    let (folder_x, folder_y) = find(&frame, "folder")?;
    app.click(folder_x, folder_y);
    let selected = background(&app.render(), "folder")?;

    assert_ne!(resting, focused);
    assert_ne!(hovered, resting, "hover paints a surface");
    assert_ne!(hovered, focused, "hover is not the focus surface");
    assert_ne!(selected, hovered, "selection is stronger than hover");
    assert_ne!(selected, focused, "selection is not the focus surface");
    Ok(())
}

#[test]
fn configured_tile_sizes_drive_the_layout() -> TestResult {
    let tree = TempTree::new("tilesizes")?;
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        tree.file(name, b"x")?;
    }
    let (_cfg, config) = config_file("tilesizes-cfg", "[file-view]\ntile-width = 24\ntile-height = 6\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let row = find(&frame, "a.txt")?.1;
    assert!(frame.row(u32::from(row)).contains("c.txt"), "three 24-cell tiles fit");
    assert!(!frame.row(u32::from(row)).contains("d.txt"), "the fourth wraps:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_truncate_position_config_keeps_the_configured_end() -> TestResult {
    let tree = TempTree::new("truncate")?;
    tree.file("abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.txt", b"x")?;
    let (_cfg, config) = config_file("truncate-cfg", "[file-view]\ntruncate-position = \"left\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let text = app.render().text();
    assert!(text.contains("…"), "the name is truncated:\n{text}");
    assert!(text.contains(".txt"), "left truncation keeps the tail:\n{text}");
    assert!(!text.contains("abcdef"), "the head is cut:\n{text}");
    Ok(())
}

#[test]
fn word_wrap_shows_multiple_label_lines() -> TestResult {
    let tree = TempTree::new("wrap")?;
    tree.file("a very long file name.txt", b"x")?;
    let (_cfg, config) = config_file("wrap-cfg", "[file-view]\nwrap = \"word\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let (x, y) = find(&frame, "very")?;
    let text = frame.text();
    assert!(!text.contains("…"), "word wrap does not truncate:\n{text}");
    let below = frame.row(u32::from(y) + 1);
    assert!(
        below.contains("long") || below.contains("file") || below.contains("name"),
        "the label wraps to a second line:\n{text}"
    );
    assert!(x > 0, "the wrapped label has a real position");
    Ok(())
}

#[test]
fn the_list_row_height_config_spreads_the_rows() -> TestResult {
    let tree = three_entries("rowheight")?;
    let (_cfg, config) = config_file("rowheight-cfg", "[file-view]\nview = \"list\"\nlist-row-height = 2\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let folder_row = find(&frame, "folder")?.1;
    let alpha_row = find(&frame, "alpha.txt")?.1;
    assert_eq!(alpha_row, folder_row + 2, "rows are two cells apart");
    Ok(())
}

#[test]
fn a_live_wrap_adjustment_relayouts_and_saves() -> TestResult {
    let tree = TempTree::new("livewrap")?;
    tree.file("a very long file name.txt", b"x")?;
    let (_cfg, config) = config_file("livewrap-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    assert!(app.render().text().contains("…"), "starts truncated");

    // Escape menu -> Settings -> File view category -> Name wrap row -> Word.
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("enter");
    for _ in 0..5 {
        app.press("down");
    }
    app.press("right");
    app.press("right");
    app.press("escape");
    app.press("escape");

    let text = app.render().text();
    assert!(!text.contains("…"), "the live wrap change reached the grid:\n{text}");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config).is_ok_and(|saved| saved.contains("wrap = \"word\""))
        }),
        "the wrap save settles: {}",
        fs::read_to_string(&config)?
    );
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("wrap = \"word\""), "the wrap change was saved:\n{saved}");
    Ok(())
}

#[test]
fn menu_icons_stay_full_strength_under_the_scrim() -> TestResult {
    let tree = three_entries("menudim")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("escape");
    let frame = app.render();
    let (text_x, row) = find(&frame, "Settings")?;
    // The row icon is two cells wide, one gap before the label.
    let tint = OpenColor::rgb(192, 202, 245);
    let mut full_strength = false;
    for offset in [3_u16, 2] {
        let cell =
            frame.cell(u32::from(text_x - offset), u32::from(row)).ok_or_else(|| io::Error::other("menu icon cell"))?;
        if cell.fg == tint || cell.bg == tint {
            full_strength = true;
        }
    }
    assert!(full_strength, "the menu icon keeps its full tint under the scrim:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_double_click_window_config_controls_opening() -> TestResult {
    let tree = three_entries("dcwindow")?;
    let (_cfg, config) = config_file("dcwindow-cfg", "[behavior]\ndouble-click-ms = 100\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "folder")?;

    app.click(x, y);
    std::thread::sleep(Duration::from_millis(150));
    app.click(x, y);

    let text = app.render().text();
    assert!(text.contains("1 selected"), "the second click selected without opening:\n{text}");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(text.contains(&base), "the location did not change:\n{text}");
    Ok(())
}

#[test]
fn a_double_click_inside_a_wide_window_opens() -> TestResult {
    let tree = three_entries("dcwide")?;
    // A 2000 ms window against a 150 ms gap leaves a wide scheduling margin.
    let (_cfg, config) = config_file("dcwide-cfg", "[behavior]\ndouble-click-ms = 2000\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let frame = app.render();
    let (x, y) = find(&frame, "folder")?;

    app.click(x, y);
    std::thread::sleep(Duration::from_millis(150));
    app.click(x, y);
    app.advance(Duration::from_millis(2600));

    let text = app.render().text();
    assert!(text.contains("0 selected"), "the wide window opens:\n{text}");
    Ok(())
}

#[test]
fn the_sidebar_width_config_moves_the_file_area() -> TestResult {
    let tree = three_entries("sidebarwidth")?;
    let (_cfg, config) = config_file("sidebarwidth-cfg", "[sidebar]\nsidebar-width = 32\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let (crumb_x, crumb_y) = find(&frame, "Root")?;
    assert_eq!(crumb_y, 0, "the breadcrumb base is in the top bar");
    assert_eq!(crumb_x, 42, "the crumbs start after the 32-cell sidebar, padding, nav buttons, and the base icon");
    Ok(())
}

#[test]
fn the_reset_row_restores_defaults_and_saves() -> TestResult {
    let tree = three_entries("reset")?;
    let (_cfg, config) = config_file("reset-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    // Change the theme, then reset everything from the last Settings row.
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("right");
    assert!(app.render().text().contains("OpenCode"), "the theme changed first");
    app.press("shift+tab");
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
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read_to_string(&config)
            .is_ok_and(|text| text.contains("name = \"tokyonight\""))),
        "the reset save settles"
    );
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("name = \"tokyonight\""), "the default theme is saved:\n{saved}");
    assert!(saved.contains("tile-width = 20"), "the default layout is saved:\n{saved}");
    assert!(saved.contains("double-click-ms = 300"), "the default window is saved:\n{saved}");
    assert!(saved.contains("tile-gap = 0"), "the default gap is saved:\n{saved}");
    Ok(())
}

#[test]
fn the_reset_row_is_reachable_by_scrolling_on_a_short_terminal() -> TestResult {
    let tree = three_entries("shortreset")?;
    let (_cfg, config) = config_file("shortreset-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 16);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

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
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Reset settings"), "the Advanced category shows the reset row:\n{text}");
    let row = find(&frame, "Reset settings")?.1;
    assert!(!frame.row(u32::from(row)).contains('‹'), "the reset row has no previous chevron");
    assert!(!frame.row(u32::from(row)).contains('›'), "the reset row has no next chevron");
    assert!(frame.row(u32::from(row)).trim_end().ends_with("Reset settings"), "the reset row is label-only");

    app.press("enter");
    app.press("escape");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(50));
            app.render().text().contains("Settings reset")
        }),
        "the scrolled reset row activates"
    );
    Ok(())
}

#[test]
fn enter_opens_the_focused_directory() -> TestResult {
    let tree = three_entries("enteropen")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let _ = app.render();

    app.press("enter");
    app.advance(Duration::from_millis(2600));

    let text = app.render().text();
    assert!(!text.contains("alpha.txt"), "enter left the parent listing:\n{text}");
    assert!(text.contains("0 selected"), "enter opened the focused folder:\n{text}");
    Ok(())
}

#[test]
fn one_wheel_notch_scrolls_one_cell() -> TestResult {
    let tree = TempTree::new("wheelgrid")?;
    for index in 0..60 {
        tree.file(&format!("f{index:03}.txt"), b"x")?;
    }
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let before = find(&app.render(), "f000.txt")?.1;

    app.scroll(40, 10, true);
    settle(&app);

    let frame = app.render();
    let after = find(&frame, "f000.txt")?.1;
    assert_eq!(after + 1, before, "the default notch moved one cell:\n{}", frame.text());
    assert!(frame.text().contains("f005.txt"), "the next tile row stays mounted:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_wheel_scrolls_settings_rows() -> TestResult {
    let tree = three_entries("wheelsettings")?;
    let (_cfg, config) = config_file("wheelsettings-cfg", "[behavior]\nwheel-step = 1\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 16);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..8 {
        app.press("down");
    }
    app.press("enter");
    let frame = app.render();
    assert!(frame.text().contains("Keymap preset"), "the Keys category starts at the preset row");

    for _ in 0..9 {
        app.scroll(45, 7, true);
    }
    settle(&app);

    let text = app.render().text();
    assert!(!text.contains("Keymap preset"), "the wheel scrolled past the preset row:\n{text}");
    assert!(text.contains("Paste"), "binding rows scrolled into view:\n{text}");
    Ok(())
}

/// Open Settings and land on the Keys category row list.
fn open_keys_rows(app: &TestApp) {
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..8 {
        app.press("down");
    }
    app.press("enter");
}

#[test]
fn the_keys_category_lists_the_preset_and_every_binding() -> TestResult {
    let tree = three_entries("keyscat")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    open_keys_rows(&app);

    let text = app.render().text();
    assert!(text.contains("Keymap preset"), "the preset row leads the Keys category:\n{text}");
    assert!(text.contains("ctrl+q"), "bindings show their current keys:\n{text}");
    assert!(text.contains("Copy"), "action rows are present:\n{text}");
    Ok(())
}

#[test]
fn capturing_a_free_key_rebinds_and_saves() -> TestResult {
    let tree = three_entries("capture")?;
    let (_cfg, config) = config_file("capture-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    open_keys_rows(&app);
    for _ in 0..8 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.render().text().contains("Press a key for Copy"), "the footer asks for a key");

    app.press("ctrl+shift+c");

    let text = app.render().text();
    assert!(text.contains("ctrl+shift+c"), "the row shows the new binding:\n{text}");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config)
                .is_ok_and(|saved| saved.contains("\"file.copy\"") && saved.contains("ctrl+shift+c"))
        }),
        "the captured binding is persisted: {}",
        fs::read_to_string(&config)?
    );
    Ok(())
}

#[test]
fn a_capture_conflict_offers_swap_and_keep_both() -> TestResult {
    let tree = three_entries("conflict")?;
    let (_cfg, config) = config_file("conflict-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    open_keys_rows(&app);
    for _ in 0..10 {
        app.press("down");
    }
    app.press("enter");
    app.press("ctrl+c");
    let text = app.render().text();
    assert!(text.contains("belongs to Copy"), "the conflict names the occupant:\n{text}");

    app.press("s");

    let text = app.render().text();
    assert!(text.contains("unbound"), "Copy lost the swapped key:\n{text}");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config)
                .is_ok_and(|saved| saved.contains("\"file.copy\"") && saved.contains("[]") && saved.contains("ctrl+c"))
        }),
        "the swapped binding is persisted: {}",
        fs::read_to_string(&config)?
    );
    Ok(())
}

#[test]
fn cancelling_a_capture_keeps_every_binding() -> TestResult {
    let tree = three_entries("cancel")?;
    let (_cfg, config) = config_file("cancel-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    open_keys_rows(&app);
    app.press("down");
    app.press("enter");
    app.press("ctrl+c");
    app.press("escape");

    let text = app.render().text();
    assert!(text.contains("ctrl+q"), "Quit keeps its binding:\n{text}");
    assert!(text.contains("ctrl+c"), "Copy keeps its binding:\n{text}");
    let saved = fs::read_to_string(&config)?;
    assert!(!saved.contains("file.quit"), "nothing was saved:\n{saved}");
    Ok(())
}

#[test]
fn the_preset_row_applies_yazi_defaults_and_saves() -> TestResult {
    let tree = three_entries("preset")?;
    let (_cfg, config) = config_file("preset-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    assert!(!app.render().text().contains("1 B"), "the default grid has no size column");

    open_keys_rows(&app);
    app.press("left");
    let text = app.render().text();
    assert!(text.contains("Yazi"), "the preset row wraps to Yazi:\n{text}");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            app.render().text().contains("Yazi keymap on: list view")
        }),
        "the preset announces the user settings it changed:\n{}",
        app.render().text()
    );
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read_to_string(&config).is_ok_and(|saved| {
            saved.contains("preset = \"yazi\"")
                && saved.contains("view = \"list\"")
                && saved.contains("type-to-search = false")
        })),
        "the preset and its changed defaults are saved"
    );

    app.press("escape");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            app.render().text().contains("1 B")
        }),
        "yazi switches the view to list:\n{}",
        app.render().text()
    );
    app.press("j");
    assert!(app.render().text().contains("1 selected"), "yazi keys are live immediately");
    Ok(())
}

#[test]
fn leaving_the_yazi_preset_restores_the_defaults_and_saves() -> TestResult {
    let tree = three_entries("leaveyazi")?;
    let (_cfg, config) = config_file("leaveyazi-cfg", "[keys]\npreset = \"yazi\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    assert!(app.render().text().contains("1 B"), "yazi starts in list view");

    open_keys_rows(&app);
    app.press("right");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            app.render().text().contains("TfM keymap on: grid view")
        }),
        "leaving yazi announces the restored defaults:\n{}",
        app.render().text()
    );
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read_to_string(&config).is_ok_and(|saved| {
            saved.contains("preset = \"tfm\"")
                && saved.contains("view = \"grid\"")
                && saved.contains("type-to-search = true")
        })),
        "leaving the preset saves the restored defaults"
    );
    app.press("escape");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            !app.render().text().contains("1 B")
        }),
        "leaving yazi restores the grid view:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn closing_the_menu_mid_capture_releases_workspace_input() -> TestResult {
    let tree = three_entries("captureclose")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    open_keys_rows(&app);
    app.press("down");
    app.press("enter");
    assert!(app.render().text().contains("Press a key for"), "capture started");

    // Click the scrim outside the panel.
    app.click(5, 5);
    assert!(!app.render().text().contains("Search settings"), "the menu closed");

    app.press("down");
    assert!(app.render().text().contains("1 selected"), "workspace input is live again");
    Ok(())
}

#[test]
fn a_no_match_search_stays_editable() -> TestResult {
    let tree = three_entries("noresults")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("zzz");
    assert!(!app.render().text().contains("Theme mode"), "no rows match");

    app.press("backspace");
    app.press("backspace");
    app.press("backspace");
    assert!(app.render().text().contains("Theme mode"), "clearing the query restores rows");
    Ok(())
}

#[test]
fn conflict_detection_sees_enter_and_return_aliases() -> TestResult {
    let tree = three_entries("alias")?;
    let (_cfg, config) = config_file("alias-cfg", "[keys]\n\"file.copy\" = [\"return\"]\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    // The duplicate-binding notice owns Escape until it folds, and it may
    // still be entering when the first press lands.
    for _ in 0..10 {
        if !app.render().text().contains("Duplicate shortcuts") {
            break;
        }
        app.press("escape");
        app.advance(Duration::from_millis(100));
    }
    assert!(!app.render().text().contains("Duplicate shortcuts"), "the duplicate toast folds");
    open_keys_rows(&app);
    for _ in 0..10 {
        app.press("down");
    }
    app.press("enter");
    app.press("enter");

    assert!(
        app.render().text().contains("belongs to Copy"),
        "return and enter are the same key:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn unbinding_quit_disables_ctrl_q_and_remaps_work_globally() -> TestResult {
    let tree = three_entries("unbindquit")?;
    let (_cfg, config) = config_file("unbindquit-cfg", "[keys]\n\"app.quit\" = []\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    app.press("ctrl+q");
    assert!(!app.is_quitting(), "the unbound quit key does nothing");

    let (_cfg2, config2) = config_file("remapquit-cfg", "[keys]\n\"app.quit\" = [\"ctrl+x\"]\n")?;
    let loaded2 = tfm::config::load_startup(Some(&config2))?;
    let app2 = TestApp::new(120, 24);
    let shell2 = shell_with_loaded(&app2, &tree.target(), &loaded2, Some(tree.places()));
    settle_listing(&app2, &shell2);
    app2.press("ctrl+q");
    assert!(!app2.is_quitting(), "the old quit key is gone");
    app2.press("ctrl+x");
    assert!(app2.is_quitting(), "the remapped quit key works");
    Ok(())
}

#[test]
fn keep_both_binds_the_new_action_and_leaves_the_occupant() -> TestResult {
    let tree = three_entries("keepboth")?;
    let (_cfg, config) = config_file("keepboth-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    open_keys_rows(&app);
    for _ in 0..10 {
        app.press("down");
    }
    app.press("enter");
    app.press("ctrl+c");
    assert!(app.render().text().contains("belongs to Copy"), "the conflict names the occupant");

    app.press("k");

    let frame = app.render();
    let (_, copy_row) = find(&frame, "Copy")?;
    assert!(frame.row(u32::from(copy_row)).contains("ctrl+c"), "Copy kept its key:\n{}", frame.text());
    let (_, paste_row) = find(&frame, "Paste")?;
    assert!(frame.row(u32::from(paste_row)).contains("ctrl+c"), "Paste gained the key:\n{}", frame.text());
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config).is_ok_and(|saved| saved.contains("\"file.paste\"") && saved.contains("ctrl+c"))
        }),
        "the new binding is persisted: {}",
        fs::read_to_string(&config)?
    );
    Ok(())
}

#[test]
fn alt_click_extends_a_range_like_shift_click() -> TestResult {
    let tree = three_entries("altclick")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let (alpha_x, alpha_y) = find(&frame, "alpha.txt")?;
    let (beta_x, beta_y) = find(&frame, "beta.rs")?;

    app.click(alpha_x, alpha_y);
    click_with_modifiers(&app, beta_x, beta_y, Modifiers::ALT);
    assert!(app.render().text().contains("2 selected"), "alt+click extended from the anchor");
    Ok(())
}

#[test]
fn clicking_a_category_row_filters_the_settings_rows() -> TestResult {
    let tree = three_entries("catclick")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (x, y) = find(&frame, "File view")?;
    app.click(x, y);

    let text = app.render().text();
    assert!(text.contains("Tile width"), "the Layout rows are visible:\n{text}");
    assert!(!text.contains("Theme mode"), "the Appearance rows are filtered out:\n{text}");
    Ok(())
}

#[test]
fn clicking_the_reset_row_restores_the_live_workspace() -> TestResult {
    let tree = three_entries("resetlive")?;
    let (_cfg, config) = config_file("resetlive-cfg", "[file-view]\ntile-width = 32\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let alpha = find(&frame, "alpha.txt")?;
    let beta = find(&frame, "beta.rs")?;
    assert_ne!(alpha.1, beta.1, "wide tiles put beta on the second row");

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (x, y) = find(&frame, "Advanced")?;
    app.click(x, y);
    let frame = app.render();
    let (x, y) = find(&frame, "Reset settings")?;
    app.click(x, y);
    app.press("escape");

    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(50));
            app.render().text().contains("Settings reset")
        }),
        "the reset is announced:\n{}",
        app.render().text()
    );
    let frame = app.render();
    let alpha = find(&frame, "alpha.txt")?;
    let beta = find(&frame, "beta.rs")?;
    assert_eq!(alpha.1, beta.1, "default tiles fit all three entries on one row");
    Ok(())
}

#[test]
fn the_tile_gap_config_spreads_the_rows() -> TestResult {
    let tree = TempTree::new("tilegap")?;
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        tree.file(name, b"x")?;
    }
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let a = find(&frame, "a.txt")?;
    let f = find(&frame, "f.txt")?;
    assert_eq!(f.1 - a.1, 5, "gap 0 packs rows at the tile height:\n{}", frame.text());

    let (_cfg, config) = config_file("tilegap-cfg", "[file-view]\ntile-gap = 2\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app2 = TestApp::new(120, 24);
    let shell2 = shell_with_loaded(&app2, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app2, &shell2);
    let frame = app2.render();
    let a = find(&frame, "a.txt")?;
    let f = find(&frame, "f.txt")?;
    assert_eq!(f.1 - a.1, 7, "gap 2 adds two cells between rows:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_tile_gap_config_counts_toward_columns() -> TestResult {
    let tree = TempTree::new("tilegapcols")?;
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        tree.file(name, b"x")?;
    }
    let (_cfg, config) = config_file("tilegapcols-cfg", "[file-view]\ntile-gap = 4\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let frame = app.render();
    let row = find(&frame, "a.txt")?.1;
    assert!(frame.row(u32::from(row)).contains("d.txt"), "four 20-cell tiles plus 4-cell gaps fit");
    assert!(!frame.row(u32::from(row)).contains("e.txt"), "the fifth wraps:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_tile_gap_row_adjusts_from_settings() -> TestResult {
    let tree = three_entries("gaprow")?;
    let (_cfg, config) = config_file("gaprow-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (x, y) = find(&frame, "File view")?;
    app.click(x, y);
    app.press("right");
    for _ in 0..9 {
        app.press("down");
    }
    app.press("right");

    let frame = app.render();
    let (_, row) = find(&frame, "Tile gap")?;
    assert!(frame.row(u32::from(row)).contains("1 cells"), "the gap advanced to 1:\n{}", frame.text());
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config).is_ok_and(|saved| saved.contains("tile-gap = 1"))
        }),
        "the gap save settles: {}",
        fs::read_to_string(&config)?
    );
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("tile-gap = 1"), "the gap was saved:\n{saved}");
    Ok(())
}

#[test]
fn the_wheel_step_config_scrolls_multiple_cells() -> TestResult {
    let tree = TempTree::new("wheelstep")?;
    for index in 0..60 {
        tree.file(&format!("f{index:03}.txt"), b"x")?;
    }
    let (_cfg, config) = config_file("wheelstep-cfg", "[behavior]\nwheel-step = 2\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let before = find(&app.render(), "f000.txt")?.1;

    app.scroll(40, 10, true);
    settle(&app);

    let frame = app.render();
    let after = find(&frame, "f000.txt")?.1;
    assert_eq!(after + 2, before, "wheel-step 2 moved two cells: before={before} after={after}\n{}", frame.text());
    assert!(frame.text().contains("f003.txt"), "the first tile row is still partly visible:\n{}", frame.text());
    Ok(())
}

#[test]
fn switching_to_list_swaps_the_gated_settings_rows() -> TestResult {
    let tree = three_entries("gateswitch")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("ctrl+g");
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("enter");

    let text = app.render().text();
    assert!(text.contains("List row height"), "list view shows the list row:\n{text}");
    assert!(!text.contains("Tile width"), "list view hides the tile rows:\n{text}");
    Ok(())
}

#[test]
fn a_live_wheel_step_adjustment_scrolls_two_cells() -> TestResult {
    let tree = TempTree::new("livewheel")?;
    for index in 0..60 {
        tree.file(&format!("f{index:03}.txt"), b"x")?;
    }
    let (_cfg, config) = config_file("livewheel-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("wheel step");
    app.press("enter");
    app.press("right");
    app.press("right");
    app.press("escape");
    app.press("escape");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config).is_ok_and(|saved| saved.contains("wheel-step = 2"))
        }),
        "the step saved: {}",
        fs::read_to_string(&config)?
    );
    let before = find(&app.render(), "f000.txt")?.1;

    app.scroll(40, 10, true);
    settle(&app);

    let frame = app.render();
    let after = find(&frame, "f000.txt")?.1;
    assert_eq!(after + 2, before, "wheel-step 2 moved two cells: before={before} after={after}\n{}", frame.text());
    assert!(frame.text().contains("f003.txt"), "the first tile row is still partly visible:\n{}", frame.text());
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("wheel-step = 2"), "the step was saved:\n{saved}");
    Ok(())
}

#[test]
fn the_preview_starts_closed_and_alt_p_opens_it() -> TestResult {
    let tree = three_entries("previewtoggle")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    assert!(!starts_at(&app.render(), 81, 0, "No preview."), "the preview starts closed");

    app.press("alt+p");
    let frame = app.render();
    assert!(starts_at(&frame, 81, 0, "No preview."), "alt+p opens the preview:\n{}", frame.text());

    app.press("alt+p");
    assert!(!starts_at(&app.render(), 81, 0, "No preview."), "alt+p closes it again");
    Ok(())
}

#[test]
fn the_preview_width_config_moves_the_pane() -> TestResult {
    let tree = three_entries("previewwidth")?;
    let (_cfg, config) = config_file(
        "previewwidth-cfg",
        "[preview]\npreview-width = 60\npreview-enabled = true\nfolder-summary = true\n",
    )?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    // The preview read is debounced and runs on its worker, so settle it
    // before asserting on its body.
    for _ in 0..50 {
        app.advance(Duration::from_millis(10));
        let _ = app.render();
        if starts_at(&app.render(), 62, 0, "3 items") {
            return Ok(());
        }
    }
    let frame = app.render();
    assert!(
        starts_at(&frame, 62, 0, "3 items"),
        "the configured width applies plus padding; found at {:?}:\n{}",
        find(&frame, "3 items"),
        frame.text()
    );
    Ok(())
}

/// Whether `needle` starts exactly at one cell, cell by cell.
fn starts_at(frame: &Capture, x: u32, y: u32, needle: &str) -> bool {
    needle.char_indices().all(|(index, character)| {
        let Ok(offset) = u32::try_from(index) else {
            return false;
        };
        frame.cell(x.saturating_add(offset), y).is_some_and(|cell| cell.symbol == character.to_string())
    })
}

/// Write `count` plain files named `f000.txt` onward.
fn many_files(tree: &TempTree, count: usize) -> io::Result<()> {
    for index in 0..count {
        tree.file(&format!("f{index:03}.txt"), b"x")?;
    }
    Ok(())
}

/// Open Settings and land on the Performance category rows.
fn open_optimization(app: &TestApp) {
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..10 {
        app.press("down");
    }
    app.press("enter");
}

#[test]
fn a_thousand_entries_mount_only_the_window_in_both_views() -> TestResult {
    let tree = TempTree::new("windowbound")?;
    many_files(&tree, 1_000)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    let frame = app.render();
    assert!(frame.text().contains("f000.txt"), "the top row is mounted:\n{}", frame.text());
    let counts = mount_counts();
    assert!(counts.grid_mounted > 0, "the window still mounts rows");
    assert!(counts.grid_mounted < 300, "the window is far below 1,000: {}", counts.grid_mounted);
    assert!(counts.grid_mounted <= counts.grid_bound, "the mounted set fits its bound");
    assert_eq!(counts.grid_pool, counts.grid_bound, "the pool is the window bound");
    assert!(counts.grid_bound < 300, "the bound is the window plus overscan, not the listing");
    // At the top the clamp drops the overscan above row zero; off the edge the
    // window fills the pool.
    app.scroll(40, 10, true);
    settle(&app);
    let _ = app.render();
    let counts = mount_counts();
    assert!(counts.grid_mounted <= counts.grid_pool, "the moved window fits the pool");

    app.press("ctrl+g");
    settle_stats(&app);
    let frame = app.render();
    assert!(frame.text().contains("f000.txt"), "the list mounts the top row:\n{}", frame.text());
    let counts = mount_counts();
    assert!(counts.list_mounted > 0, "the list window still mounts rows");
    assert!(counts.list_mounted < 300, "the list window is far below 1,000: {}", counts.list_mounted);
    assert!(counts.list_mounted <= counts.list_bound, "the list set fits its bound");
    assert!(counts.list_bound < 300, "the list bound is the window plus overscan");
    Ok(())
}

#[test]
fn one_tile_row_of_wheel_steps_slides_the_window_in_one_frame() -> TestResult {
    let tree = TempTree::new("slide")?;
    many_files(&tree, 60)?;
    let (_cfg, config) = config_file("slide-cfg", "[behavior]\nwheel-step = 1\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let _ = app.render();
    let before = mount_counts();

    for _ in 0..5 {
        app.scroll(40, 10, true);
    }
    settle(&app);

    let text = app.render().text();
    assert!(!text.contains("f000.txt"), "the first tile row left the window:\n{text}");
    assert!(text.contains("f005.txt"), "the second tile row is now at the top:\n{text}");
    assert!(text.contains("f020.txt"), "a later row is in view:\n{text}");
    let after = mount_counts();
    assert!(after.grid_mounted <= after.grid_bound, "the slide stays inside the bound");
    assert_eq!(after.grid_pool, before.grid_pool, "the pool does not grow with the slide");
    Ok(())
}

#[test]
fn a_wheel_burst_rebuilds_in_one_frame() -> TestResult {
    let tree = TempTree::new("fling")?;
    many_files(&tree, 300)?;
    let app = TestApp::new(120, 40);
    build_smooth(&app, &tree, "wheel-step = 1\n")?;
    let _ = app.render();

    for _ in 0..60 {
        app.scroll(40, 10, true);
    }
    settle(&app);

    let text = app.render().text();
    assert!(!text.contains("f019.txt"), "the 24-cell queue cap left the first rows:\n{text}");
    assert!(text.contains("f024.txt"), "the burst landed at the 24-cell cap:\n{text}");
    Ok(())
}

#[test]
fn down_past_the_window_keeps_the_focus_painted() -> TestResult {
    let tree = TempTree::new("focusdown")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);

    for _ in 0..10 {
        app.press("down");
    }
    settle(&app);

    let frame = app.render();
    assert!(frame.text().contains("f040.txt"), "the focused row scrolled into view:\n{}", frame.text());
    let focused = background(&frame, "f040.txt")?;
    assert_ne!(focused, background(&frame, "f041.txt")?, "the focus highlight is on f040");
    assert!(frame.text().contains("1 selected"));
    Ok(())
}

#[test]
fn end_and_home_jump_rebuild_and_show_the_focus() -> TestResult {
    let tree = TempTree::new("jump")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    app.press("end");
    let text = app.render().text();
    assert!(text.contains("f059.txt"), "end shows the last entry:\n{text}");

    app.press("home");
    let text = app.render().text();
    assert!(text.contains("f000.txt"), "home shows the first entry:\n{text}");
    assert!(!text.contains("f059.txt"), "the last row left the window:\n{text}");
    Ok(())
}

#[test]
fn a_click_after_a_slide_reports_the_painted_entry() -> TestResult {
    let tree = TempTree::new("slideclick")?;
    many_files(&tree, 60)?;
    let (_cfg, config) = config_file("slideclick-cfg", "[behavior]\nwheel-step = 1\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let _ = app.render();

    for _ in 0..5 {
        app.scroll(40, 10, true);
    }
    settle(&app);
    let frame = app.render();
    let resting = background(&frame, "f009.txt")?;
    let (x, y) = find(&frame, "f010.txt")?;
    app.click(x, y);

    let frame = app.render();
    assert!(frame.text().contains("1 selected"), "the click selected one entry:\n{}", frame.text());
    assert_ne!(background(&frame, "f010.txt")?, resting, "the clicked entry carries the focus surface");
    assert_eq!(background(&frame, "f009.txt")?, resting, "its neighbour stays resting");
    Ok(())
}

#[test]
fn sliding_a_hovered_tile_out_clears_the_hover() -> TestResult {
    let tree = TempTree::new("slidehover")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let resting = background(&frame, "f010.txt")?;
    let (x, y) = find(&frame, "f020.txt")?;

    app.hover(x, y);
    assert_ne!(background(&app.render(), "f020.txt")?, resting, "the hover paints");

    for _ in 0..5 {
        app.scroll(40, 10, true);
    }
    for _ in 0..5 {
        app.scroll(40, 10, false);
    }
    settle(&app);
    assert_ne!(background(&app.render(), "f020.txt")?, resting, "the hover survives while the entry stays mounted");

    app.press("end");
    let frame = app.render();
    assert!(!frame.text().contains("f020.txt"), "the hovered entry left the window:\n{}", frame.text());
    let pointer = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("pointer cell"))?;
    assert_eq!(pointer.bg, resting, "the tile now under the pointer is resting");
    Ok(())
}

#[test]
fn a_selection_survives_a_slide_over_unmounted_entries() -> TestResult {
    let tree = TempTree::new("slideselect")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("ctrl+a");
    assert!(app.render().text().contains("60 selected"));
    let before = mount_counts();

    for _ in 0..5 {
        app.scroll(40, 10, true);
    }
    settle(&app);

    let text = app.render().text();
    assert!(text.contains("60 selected"), "every unmounted entry stays selected:\n{text}");
    let after = mount_counts();
    assert_eq!(after.grid_bound, before.grid_bound, "the geometry and bound stay the same");
    assert_eq!(after.grid_pool, before.grid_pool, "the pool does not grow with the slide");
    assert!(after.grid_mounted <= after.grid_bound, "the window stays bounded");
    Ok(())
}

#[test]
fn live_layout_changes_keep_focus_and_selection() -> TestResult {
    let tree = three_entries("shapechange")?;
    let (_cfg, config) = config_file("shapechange-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    seed_focus(&app);
    app.press("space");
    assert!(app.render().text().contains("1 selected"));

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("enter");
    // Name wrap to Word, then Tile width, then Tile gap one step up each.
    for _ in 0..5 {
        app.press("down");
    }
    app.press("right");
    app.press("right");
    app.press("down");
    app.press("right");
    app.press("down");
    app.press("down");
    app.press("right");
    app.press("escape");
    app.press("escape");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("folder"), "the focused entry is still painted:\n{text}");
    let resting = background(&frame, "beta.rs")?;
    assert_ne!(background(&frame, "folder")?, resting, "the focus surface stayed on the focused entry");
    assert!(text.contains("1 selected"), "the selection held:\n{text}");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config).is_ok_and(|saved| {
                saved.contains("wrap = \"word\"") && saved.contains("tile-width = 21") && saved.contains("tile-gap = 1")
            })
        }),
        "the layout saves settle: {}",
        fs::read_to_string(&config)?
    );
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("wrap = \"word\""), "the wrap change saved:\n{saved}");
    assert!(saved.contains("tile-width = 21"), "the width change saved:\n{saved}");
    assert!(saved.contains("tile-gap = 1"), "the gap change saved:\n{saved}");
    Ok(())
}

#[test]
fn an_empty_listing_mounts_nothing_and_shows_the_empty_state() -> TestResult {
    let tree = TempTree::new("emptywindow")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);

    let text = app.render().text();
    assert!(text.contains("This folder is empty"), "the empty state paints:\n{text}");
    let counts = mount_counts();
    assert_eq!(counts.grid_mounted, 0, "nothing is mounted");
    assert_eq!(counts.grid_pool, 0, "the pool is empty");
    Ok(())
}

#[test]
fn a_navigation_reset_returns_to_the_top_row() -> TestResult {
    let tree = TempTree::new("navigate")?;
    tree.dir("sub")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);
    app.press("end");
    assert!(app.render().text().contains("f059.txt"), "the bottom row is in view first");

    app.press("home");
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the subfolder opens");
    let settled = shell.settled_count();
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the parent opens again");

    let text = app.render().text();
    assert!(text.contains("f000.txt"), "the parent listing starts at the top:\n{text}");
    assert!(!text.contains("f059.txt"), "the old bottom row is off screen:\n{text}");
    Ok(())
}

#[test]
fn the_list_slides_and_selects_by_entry_index() -> TestResult {
    let tree = TempTree::new("listwindow")?;
    many_files(&tree, 60)?;
    let (_cfg, config) = config_file("listwindow-cfg", "[behavior]\nwheel-step = 1\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    app.press("ctrl+g");
    settle_stats(&app);
    let frame = app.render();
    assert!(frame.text().contains("f000.txt"), "the list starts at the top:\n{}", frame.text());

    for _ in 0..3 {
        app.scroll(40, 10, true);
    }
    settle(&app);
    let frame = app.render();
    assert!(!frame.text().contains("f000.txt"), "the list slid three rows:\n{}", frame.text());
    assert!(frame.text().contains("f003.txt"), "the fourth row is at the top:\n{}", frame.text());
    let (x, y) = find(&frame, "f004.txt")?;
    app.click(x, y);
    assert!(app.render().text().contains("1 selected"), "the click hit f004, not a stale index");

    app.press("ctrl+a");
    assert!(app.render().text().contains("60 selected"), "select-all covers the full listing");
    let counts = mount_counts();
    assert!(counts.list_mounted <= counts.list_bound, "the list window stays bounded");
    Ok(())
}

#[test]
fn a_pool_shrinks_back_to_the_shorter_bound() -> TestResult {
    let tree = TempTree::new("resize")?;
    many_files(&tree, 300)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let _ = app.render();
    let short = mount_counts().grid_bound;

    app.resize(120, 60);
    let _ = app.render();
    let tall = mount_counts().grid_bound;
    assert!(tall > short, "the taller viewport mounts more: {tall} against {short}");

    app.resize(120, 24);
    let _ = app.render();
    let counts = mount_counts();
    assert_eq!(counts.grid_bound, (counts.grid_bound).min(tall), "the bound follows the viewport");
    assert_eq!(counts.grid_pool, counts.grid_bound, "the pool drops the high-water surplus");
    assert!(counts.grid_bound < tall, "the shorter bound wins");
    Ok(())
}

#[test]
fn a_queued_grid_scroll_never_moves_the_list() -> TestResult {
    let tree = TempTree::new("queuedscroll")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let _ = app.render();

    app.scroll(40, 10, true);
    app.press("ctrl+g");

    let frame = app.render();
    assert!(frame.text().contains("f000.txt"), "the list stays at the top:\n{}", frame.text());
    let counts = mount_counts();
    assert!(counts.list_mounted <= counts.list_bound, "the list stays inside its window");
    Ok(())
}

#[test]
fn the_optimization_row_flips_live_and_persists() -> TestResult {
    let tree = TempTree::new("windowtoggle")?;
    many_files(&tree, 60)?;
    let (_cfg, config) = config_file("windowtoggle-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let _ = app.render();
    assert!(mount_counts().grid_mounted < 60, "windowing starts on");

    open_optimization(&app);
    let frame = app.render();
    assert!(frame.text().contains("Windowed rendering"), "the row is present:\n{}", frame.text());
    let row = find(&frame, "Windowed rendering")?.1;
    assert!(frame.row(u32::from(row)).contains("On"), "the default is On:\n{}", frame.text());

    app.press("right");
    let frame = app.render();
    let row = find(&frame, "Windowed rendering")?.1;
    assert!(frame.row(u32::from(row)).contains("Off"), "the row flipped:\n{}", frame.text());
    assert_eq!(mount_counts().grid_mounted, 60, "the toggle remounted every entry in the same path");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(20));
            fs::read_to_string(&config).is_ok_and(|saved| saved.contains("windowed-rendering = false"))
        }),
        "the toggle save settles: {}",
        fs::read_to_string(&config)?
    );
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("windowed-rendering = false"), "the toggle saved:\n{saved}");
    Ok(())
}

#[test]
fn windowed_off_mounts_every_entry_and_on_returns_to_the_window() -> TestResult {
    let tree = TempTree::new("windowoff")?;
    let (_cfg, config) = config_file("windowoff-cfg", "[performance]\nwindowed-rendering = false\n")?;
    many_files(&tree, 60)?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);

    let _ = app.render();
    let counts = mount_counts();
    assert_eq!(counts.grid_mounted, 60, "off mounts one tile per entry");
    assert_eq!(counts.grid_pool, 60, "the pool holds every entry");

    open_optimization(&app);
    app.press("right");
    app.press("escape");
    let _ = app.render();
    let counts = mount_counts();
    assert!(counts.grid_mounted <= counts.grid_bound, "on returns to the bounded window");
    assert!(counts.grid_mounted < 60, "the entry count is no longer the window size");
    Ok(())
}

#[test]
fn startup_with_windowing_off_mounts_everything_and_reset_restores_on() -> TestResult {
    let tree = TempTree::new("windowstartup")?;
    let (_cfg, config) = config_file("windowstartup-cfg", "[performance]\nwindowed-rendering = false\n")?;
    many_files(&tree, 60)?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 40);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let _ = app.render();
    assert_eq!(mount_counts().grid_mounted, 60, "startup honors the off flag");

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("tab");
    app.press("shift+tab");
    for _ in 0..13 {
        app.press("down");
    }
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("enter");
    app.press("escape");

    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(50));
            app.render().text().contains("Settings reset")
        }),
        "the reset ran:\n{}",
        app.render().text()
    );
    let saved = fs::read_to_string(&config)?;
    assert!(saved.contains("windowed-rendering = true"), "the reset restored on:\n{saved}");
    let counts = mount_counts();
    assert!(counts.grid_mounted < 60, "the reset returned to the window: {}", counts.grid_mounted);
    Ok(())
}

#[test]
fn a_one_cell_focus_reveal_snaps_and_starts_no_ticker() -> TestResult {
    let tree = TempTree::new("onecell")?;
    many_files(&tree, 60)?;
    let app = TestApp::new(120, 20);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("ctrl+g");
    let _ = app.render();
    seed_focus(&app);
    for _ in 0..17 {
        app.press("down");
    }
    assert!(!tfm::shell::list_ticker(), "visible moves arm nothing");

    app.press("down");
    let frame = app.render();
    assert!(frame.text().contains("f018.txt"), "the one-cell reveal snapped:\n{}", frame.text());
    assert!(!tfm::shell::list_ticker(), "a one-cell reveal starts no ticker");
    Ok(())
}

#[test]
fn a_focus_reveal_glides_while_page_down_snaps_same_frame() -> TestResult {
    let tree = TempTree::new("focusglide")?;
    many_files(&tree, 200)?;
    let app = TestApp::new(120, 40);
    build_smooth(&app, &tree, "")?;
    seed_focus(&app);
    for _ in 0..6 {
        app.press("down");
    }
    settle(&app);

    let before = app.render();
    assert!(!before.text().contains("f028.txt"), "the target row is below the viewport:\n{}", before.text());

    app.press("down");
    assert!(tfm::shell::grid_ticker(), "the multi-cell reveal arms a ticker");
    settle(&app);
    let after = app.render();
    assert!(after.text().contains("f028.txt"), "the reveal glided into view:\n{}", after.text());

    app.press("pagedown");
    let frame = app.render();
    assert!(frame.text().contains("f056.txt"), "page down snapped on the same frame:\n{}", frame.text());
    assert!(!tfm::shell::grid_ticker(), "the page jump cancelled the glide");
    Ok(())
}

#[test]
fn a_page_down_during_a_glide_lands_the_page_target() -> TestResult {
    let tree = TempTree::new("pageglide")?;
    many_files(&tree, 200)?;
    let app = TestApp::new(120, 40);
    build_smooth(&app, &tree, "")?;
    seed_focus(&app);
    for _ in 0..6 {
        app.press("down");
    }
    settle(&app);

    app.press("down");
    assert!(tfm::shell::grid_ticker(), "the reveal armed a glide");
    app.press("pagedown");
    let frame = app.render();
    assert!(frame.text().contains("f056.txt"), "the page target beat the older glide target:\n{}", frame.text());
    assert!(!tfm::shell::grid_ticker(), "the page jump dropped the glide");
    Ok(())
}

#[test]
fn a_throttled_burst_drains_inside_the_budget_without_blank_rows() -> TestResult {
    let tree = TempTree::new("throttle")?;
    many_files(&tree, 300)?;
    let app = TestApp::new(120, 20);
    build_smooth(&app, &tree, "wheel-step = 1\n")?;
    let _ = app.render();

    for _ in 0..24 {
        app.scroll(40, 10, true);
        let counts = mount_counts();
        assert!(counts.grid_mounted <= counts.grid_bound, "the window stays inside the bound");
        assert!(
            counts.grid_bound - counts.grid_mounted <= 8,
            "the window covers the viewport plus its available two-row overscan"
        );
    }
    let _ = app.idle(Duration::from_millis(160));

    let frame = app.render();
    assert!(frame.text().contains("f024.txt"), "the burst landed at the cap:\n{}", frame.text());
    // Keep frames flowing until the glide's own deadline settles it.
    for _ in 0..70 {
        if !tfm::shell::grid_ticker() {
            break;
        }
        let _ = app.idle(Duration::from_millis(16));
    }
    assert!(!tfm::shell::grid_ticker(), "the burst finished by its deadline");
    let counts = mount_counts();
    assert!(counts.grid_mounted <= counts.grid_bound, "the final window stays inside the bound");
    Ok(())
}

#[test]
fn windowing_off_still_glides() -> TestResult {
    let tree = TempTree::new("glideoffwindow")?;
    many_files(&tree, 100)?;
    let (_cfg, config) = config_file(
        "glideoffwindow-cfg",
        "[performance]\nwindowed-rendering = false\n[behavior]\nsmooth-scrolling = true\nwheel-step = 4\n",
    )?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 20);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle_listing(&app, &shell);
    let before = find(&app.render(), "f004.txt")?.1;

    app.scroll(40, 10, true);
    let frame = app.render();
    assert_eq!(find(&frame, "f004.txt")?.1 + 1, before, "the notch writes one cell in the event:\n{}", frame.text());
    assert!(tfm::shell::grid_ticker(), "windowing off leaves the glide on");

    settle(&app);
    assert_eq!(find(&app.render(), "f004.txt")?.1 + 4, before, "the rest glided with every row mounted");
    Ok(())
}

#[test]
fn smooth_off_and_a_zero_budget_both_snap() -> TestResult {
    for (label, settings) in
        [("glideoff", "[behavior]\nsmooth-scrolling = false\n"), ("glidezero", "[behavior]\nsmooth-scroll-ms = 0\n")]
    {
        let tree = TempTree::new(label)?;
        many_files(&tree, 60)?;
        let (_cfg, config) = config_file(&format!("{label}-cfg"), settings)?;
        let loaded = tfm::config::load_startup(Some(&config))?;
        let app = TestApp::new(120, 20);
        let _shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
        let before = find(&app.render(), "f000.txt")?.1;

        app.scroll(40, 10, true);
        let frame = app.render();
        assert_eq!(find(&frame, "f000.txt")?.1 + 1, before, "{label} moved in the event:\n{}", frame.text());
        assert!(!tfm::shell::grid_ticker(), "{label} arms no ticker");
    }
    Ok(())
}

#[test]
fn a_view_switch_stops_the_old_glide() -> TestResult {
    let tree = TempTree::new("switchglide")?;
    many_files(&tree, 100)?;
    let app = TestApp::new(120, 20);
    build_smooth(&app, &tree, "")?;
    let _ = app.render();

    app.scroll(40, 10, true);
    assert!(tfm::shell::grid_ticker(), "the grid glide is armed");
    app.press("ctrl+g");
    assert!(!tfm::shell::grid_ticker(), "the switch dropped the grid glide");
    settle(&app);
    assert!(app.render().text().contains("f000.txt"), "the list starts at the top");
    Ok(())
}

#[test]
fn a_listing_replacement_stops_the_old_glide() -> TestResult {
    let tree = TempTree::new("replaceglide")?;
    let folder = tree.root.join("folder");
    fs::create_dir(&folder)?;
    for index in 0..40 {
        fs::write(folder.join(format!("g{index:03}.txt")), b"x")?;
    }
    let app = TestApp::new(120, 20);
    build_smooth(&app, &tree, "")?;
    let _ = app.render();
    seed_focus(&app);

    app.scroll(40, 10, true);
    assert!(app.wait_until(Duration::from_secs(2), tfm::shell::grid_ticker), "the glide is armed");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(2), || !tfm::shell::grid_ticker()), "the replacement dropped the glide");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("g000.txt")),
        "the new listing paints"
    );
    let text = app.render().text();
    assert!(text.contains("g000.txt"), "the new listing starts at the top:\n{text}");
    Ok(())
}

#[test]
fn a_recycled_inline_editor_reseeds_from_the_model_after_scrolling_away() -> TestResult {
    let tree = TempTree::new("editorrecycle")?;
    many_files(&tree, 200)?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("f000.txt"), "the first entry starts renamed:\n{}", app.render().text());

    // Scroll the edited tile far past the slot pool so it unmounts.
    for _ in 0..40 {
        app.scroll(40, 10, true);
    }
    settle(&app);
    let frame = app.render();
    assert!(!frame.text().contains("f000.txt"), "the edited tile scrolled out:\n{}", frame.text());
    // A hover sync notices the editor unmounted and drops its focus, so the
    // next plain key takes the model path.
    app.hover(40, 10);

    // One edit while unmounted grows the model and pulls the tile back.
    app.press("x");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("f000.txtx")),
        "the unmounted draft grew:\n{}",
        app.render().text()
    );
    app.press("y");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("f000.txtxy")),
        "the remounted editor kept both additions:\n{}",
        app.render().text()
    );
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || tree.root.join("f000.txtxy").exists()),
        "the final name has both additions:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn a_recycled_list_editor_reseeds_from_the_model_after_scrolling_away() -> TestResult {
    let tree = TempTree::new("listeditorrecycle")?;
    many_files(&tree, 200)?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    app.press("ctrl+g");
    seed_focus(&app);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("f000.txt"), "the first row starts renamed:\n{}", app.render().text());

    for _ in 0..40 {
        app.scroll(40, 10, true);
    }
    settle(&app);
    let frame = app.render();
    assert!(!frame.text().contains("f000.txt"), "the edited row scrolled out:\n{}", frame.text());
    app.hover(40, 10);

    app.press("x");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("f000.txtx")),
        "the unmounted draft grew:\n{}",
        app.render().text()
    );
    app.press("y");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("f000.txtxy")),
        "the remounted editor kept both additions:\n{}",
        app.render().text()
    );
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || tree.root.join("f000.txtxy").exists()),
        "the final name has both additions:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn a_rebuild_under_a_stationary_pointer_does_not_hover_a_tile() -> TestResult {
    let tree = three_entries("stationary")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    seed_focus(&app);
    let frame = app.render();
    let resting = background(&frame, "beta.rs")?;
    let (x, y) = find(&frame, "alpha.txt")?;
    app.hover(x, y);
    assert_ne!(background(&app.render(), "alpha.txt")?, resting, "the hover paints");

    // Park the pointer on the tile and rebuild the listing with keys. The
    // synthetic hover a repaint fires must not light the tile that lands
    // under the stationary pointer.
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the folder opens");
    let settled = shell.settled_count();
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "backspace returns");

    let returned = app.render();
    let under = returned.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell"))?.bg;
    assert_eq!(under, resting, "the rebuild alone does not hover");

    app.hover(x, y);
    assert_ne!(background(&app.render(), "alpha.txt")?, resting, "real motion lights the hover again");
    Ok(())
}

#[test]
fn clicking_the_reset_row_leaves_the_listing_unfocused_and_unselected() -> TestResult {
    let tree = three_entries("resetfocus")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let resting = background(&frame, "beta.rs")?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    let frame = app.render();
    let (x, y) = find(&frame, "Advanced")?;
    app.click(x, y);
    let frame = app.render();
    let (x, y) = find(&frame, "Reset settings")?;
    app.click(x, y);
    app.press("escape");
    app.advance(Duration::from_millis(220));

    let frame = app.render();
    assert!(frame.text().contains("0 selected"), "reset seeds no selection:\n{}", frame.text());
    let alpha = background(&frame, "alpha.txt")?;
    assert_eq!(alpha, resting, "no tile is focused or hovered after the reset");
    Ok(())
}

#[test]
fn navigation_does_not_focus_the_first_entry() -> TestResult {
    let tree = TempTree::new("navfocus")?;
    tree.dir("folder")?;
    tree.file("folder/one.txt", b"1")?;
    tree.file("folder/two.txt", b"2")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle_listing(&app, &shell);
    let frame = app.render();
    let resting = background(&frame, "folder")?;
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();

    // Opening a folder with keys, then returning by the parent crumb, must
    // leave the landing listing unfocused.
    seed_focus(&app);
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the folder opens");
    app.advance(Duration::from_millis(2600));
    let inside = app.render();
    assert_eq!(background(&inside, "one.txt")?, resting, "opening a folder does not focus its first entry");
    assert!(inside.text().contains("0 selected"), "opening selects nothing:\n{}", inside.text());

    let (crumb_x, crumb_y) = find(&inside, &base)?;
    let settled = shell.settled_count();
    app.click(crumb_x, crumb_y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the crumb returns");
    app.advance(Duration::from_millis(2600));
    let returned = app.render();
    assert_eq!(background(&returned, "folder")?, resting, "the crumb does not focus the first entry");
    assert!(returned.text().contains("0 selected"), "the crumb selects nothing:\n{}", returned.text());
    Ok(())
}
