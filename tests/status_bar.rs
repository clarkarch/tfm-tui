//! Integration coverage for the status bar settings slice.
//!
//! Every test injects a temporary tree and config, then asserts on the drawn
//! cells, the live summary, the save file, or the Settings panel.

use opentui::prelude::Color as OpenColor;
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

struct TempTree {
    root: PathBuf,
    home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-status-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-status-{label}-{}-{id}-home", std::process::id()));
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

    fn dir(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        fs::write(self.root.join(name), bytes)?;
        Ok(())
    }

    fn config(&self, text: &str) -> io::Result<PathBuf> {
        let path = self.home.join("status-config.toml");
        fs::write(&path, text)?;
        Ok(path)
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

fn build_config(
    app: &TestApp,
    tree: &TempTree,
    config: &std::path::Path,
) -> Result<tfm::shell::ShellHandle, Box<dyn Error>> {
    support::no_open();
    let loaded = tfm::config::load_startup(Some(config))?;
    let shell = tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(app, &shell);
    Ok(shell)
}

fn status_y(frame: &Capture) -> io::Result<u16> {
    Ok(find(frame, "selected")?.1)
}

fn visible_rows(frame: &Capture) -> usize {
    frame.text().lines().filter(|line| line.contains(".txt")).count()
}

/// Wait for the asynchronous first listing, then paint it.
fn settle_stats(app: &TestApp) {
    for _ in 0..40 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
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
fn disabling_reclaims_the_row_and_re_enabling_restores_it() -> TestResult {
    let tree = TempTree::new("toggle")?;
    for index in 0..80 {
        tree.file(&format!("f{index:02}.txt"), b"x")?;
    }
    let config = tree.config("[file-view]\ntile-height = 3\ntile-width = 12\n[status-bar]\nenabled = false\n")?;
    let app = TestApp::new(120, 22);
    let _shell = build_config(&app, &tree, &config)?;
    let disabled = app.render();
    assert!(!disabled.text().contains("0 selected"), "the bar is gone:\n{}", disabled.text());
    let reclaimed = visible_rows(&disabled);

    // Settings -> Status bar category -> the enabled row.
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..5 {
        app.press("down");
    }
    app.press("enter");
    app.press("right");
    app.press("escape");

    let frame = app.render();
    assert!(frame.text().contains("0 selected"), "the bar is back:\n{}", frame.text());
    assert!(
        visible_rows(&frame) < reclaimed,
        "the grid loses the reclaimed row while the bar is shown: shown={} disabled={}",
        visible_rows(&frame),
        reclaimed
    );
    assert!(fs::read_to_string(&config)?.contains("enabled = true"));
    Ok(())
}

#[test]
fn a_top_position_sits_above_the_directory_bar() -> TestResult {
    let tree = TempTree::new("top")?;
    tree.file("one.txt", b"x")?;
    let config = tree.config("[status-bar]\nposition = \"top\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    let frame = app.render();
    let (status_x, y) = find(&frame, "0 selected")?;
    assert_eq!(y, 0, "the bar owns the top row");
    assert!(status_x > 24, "the bar stays in the file area");
    assert!(frame.row(1).contains("Root"), "the directory bar follows it:\n{}", frame.text());
    assert!(frame.text().contains("one.txt"), "the grid keeps its space below");

    app.press("ctrl+l");
    let frame = app.render();
    assert!(
        frame.text().contains(&tree.root.display().to_string()),
        "the re-added directory bar keeps its editor:\n{}",
        frame.text()
    );
    app.press("escape");
    Ok(())
}

#[test]
fn alignment_and_padding_land_in_the_expected_cells() -> TestResult {
    let tree = TempTree::new("align")?;
    tree.file("one.txt", b"x")?;
    let mut positions = Vec::new();
    for (name, settings) in [
        ("left", "[status-bar]\nalign = \"left\"\n"),
        ("center", "[status-bar]\nalign = \"center\"\n"),
        ("right", "[status-bar]\nalign = \"right\"\n"),
    ] {
        let config = tree.config(settings)?;
        let app = TestApp::new(120, 24);
        let _shell = build_config(&app, &tree, &config)?;
        let frame = app.render();
        let (x, _) = find(&frame, "0 selected")?;
        positions.push((name, x));
    }
    assert_eq!(positions[0].1, 25, "left padding stays one cell");
    assert!(positions[1].1 > positions[0].1, "center moves right: {positions:?}");
    assert!(positions[2].1 > positions[1].1, "right moves further right: {positions:?}");

    let no_pad = tree.config("[status-bar]\nalign = \"left\"\npadding = 4\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &no_pad)?;
    let frame = app.render();
    let (x, _) = find(&frame, "0 selected")?;
    assert_eq!(x, 28, "padding moves the text four cells from the region edge");
    Ok(())
}

#[test]
fn every_count_mode_and_content_toggle_shape_the_line() -> TestResult {
    let tree = TempTree::new("content")?;
    tree.file("one.txt", b"x")?;
    tree.file("two.txt", b"y")?;

    let plain = tree.config("[status-bar]\ncount = \"selected\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &plain)?;
    app.press("down");
    let frame = app.render();
    assert!(frame.text().contains("1 selected "), "the plain count shows:\n{}", frame.text());
    assert!(!frame.text().contains("of 2"), "the total drops:\n{}", frame.text());

    let bytes = tree.config("[appearance]\nsize-units = \"bytes\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &bytes)?;
    app.press("down");
    settle_stats(&app);
    assert!(app.render().text().contains("(1 B)"), "the exact byte sum prints");

    let location = tree.config("[status-bar]\ncount = \"none\"\nshow-size = false\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &location)?;
    let text = app.render().text();
    assert!(
        text.contains(&tree.root.file_name().expect("a root name").to_string_lossy().into_owned()),
        "the location fallback shows:\n{text}"
    );
    Ok(())
}

#[test]
fn hidden_and_breakdown_counts_match_the_fixture() -> TestResult {
    let tree = TempTree::new("counts")?;
    tree.dir("folder")?;
    tree.file("one.txt", b"x")?;
    tree.file(".hidden-one", b"x")?;
    tree.file(".hidden-two", b"x")?;
    let config = tree.config("[status-bar]\nshow-hidden = true\nshow-breakdown = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    let text = app.render().text();
    assert!(text.contains("2 hidden"), "the hidden count matches:\n{text}");
    assert!(text.contains("1 folder, 1 file"), "the visible breakdown matches:\n{text}");

    app.press("ctrl+a");
    let text = app.render().text();
    assert!(text.contains("2 selected"), "the selection count matches:\n{text}");
    assert!(text.contains("1 folder, 1 file"), "the selected breakdown matches:\n{text}");
    Ok(())
}

#[test]
fn surface_defaults_to_transparent_and_overrides_reach_the_pixels() -> TestResult {
    let tree = TempTree::new("surface")?;
    tree.file("one.txt", b"x")?;

    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &tree.config("")?)?;
    let frame = app.render();
    let y = status_y(&frame)?;
    let bar = frame.cell(60, u32::from(y)).ok_or_else(|| io::Error::other("status cell"))?.bg;
    let body = frame.cell(60, 1).ok_or_else(|| io::Error::other("body cell"))?.bg;
    assert_eq!(bar, body, "the default surface shows the canvas");

    let file = tree.config("[appearance]\nstatusBg = \"#ff0000\"\n[status-bar]\nsurface = \"file\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &file)?;
    let frame = app.render();
    let y = status_y(&frame)?;
    assert_eq!(
        frame.cell(60, u32::from(y)).ok_or_else(|| io::Error::other("status cell"))?.bg,
        OpenColor::rgb(255, 0, 0)
    );

    let raised = tree.config("[status-bar]\nsurface = \"raised\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &raised)?;
    let frame = app.render();
    let y = status_y(&frame)?;
    assert_eq!(
        frame.cell(60, u32::from(y)).ok_or_else(|| io::Error::other("status cell"))?.bg,
        OpenColor::rgb(0x16, 0x16, 0x1e)
    );

    let transparent = tree.config("[status-bar]\nsurface = \"transparent\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &transparent)?;
    let frame = app.render();
    let y = status_y(&frame)?;
    let bar = frame.cell(60, u32::from(y)).ok_or_else(|| io::Error::other("status cell"))?.bg;
    let body = frame.cell(60, 1).ok_or_else(|| io::Error::other("body cell"))?.bg;
    assert_eq!(bar, body, "a transparent surface shows the canvas");
    assert_ne!(bar, OpenColor::rgb(255, 0, 0));
    Ok(())
}

#[test]
fn a_navigation_transient_names_the_target_then_the_summary_returns() -> TestResult {
    let tree = TempTree::new("transient")?;
    let target = tree.dir("target")?;
    tree.file("one.txt", b"x")?;
    let config = tree.config("")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;
    let (x, y) = find(&app.render(), "target")?;

    app.click(x, y);
    app.click(x, y);
    let frame = app.render();
    assert!(frame.text().contains("→ target"), "the target name shows:\n{}", frame.text());
    assert!(!frame.text().contains("0 selected"), "the summary yields:\n{}", frame.text());

    app.advance(Duration::from_millis(2600));
    let frame = app.render();
    assert!(!frame.text().contains("→ target"), "the transient expires");
    assert!(frame.text().contains("0 selected"), "the summary returns:\n{}", frame.text());
    assert_eq!(target, tree.root.join("target"));
    Ok(())
}

#[test]
fn an_older_transient_timer_cannot_clear_the_newer_message() -> TestResult {
    let tree = TempTree::new("generation")?;
    tree.dir("first")?;
    tree.dir("second")?;
    let config = tree.config("")?;
    let app = TestApp::new(120, 24);
    let handle = build_config(&app, &tree, &config)?;

    let (x, y) = find(&app.render(), "first")?;
    let settled = handle.settled_count();
    app.click(x, y);
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || handle.settled_count() > settled), "the first folder opens");
    app.advance(Duration::from_millis(2000));
    let settled = handle.settled_count();
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || handle.settled_count() > settled), "the parent opens again");
    app.advance(Duration::from_millis(100));
    let (x, y) = find(&app.render(), "second")?;
    let settled = handle.settled_count();
    app.click(x, y);
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || handle.settled_count() > settled), "the second folder opens");
    app.advance(Duration::from_millis(600));
    let frame = app.render();
    assert!(frame.text().contains("→ second"), "the newer message survives the older timer:\n{}", frame.text());

    app.advance(Duration::from_millis(3000));
    assert!(app.render().text().contains("0 selected"));
    Ok(())
}

#[test]
fn sort_and_view_labels_follow_the_live_state() -> TestResult {
    let tree = TempTree::new("labels")?;
    tree.file("one.txt", b"x")?;
    let config = tree.config("[file-view]\nsort = \"size\"\nsort-direction = \"descending\"\n[status-bar]\nshow-sort = true\nshow-view = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;
    assert!(app.render().text().contains("size ↓ Grid"));

    app.press("ctrl+g");
    assert!(app.render().text().contains("size ↓ List"), "the view label follows the live view");
    Ok(())
}

#[test]
fn clicking_inverts_or_clears_according_to_the_setting() -> TestResult {
    let tree = TempTree::new("click")?;
    tree.file("one.txt", b"x")?;
    tree.file("two.txt", b"y")?;

    let invert = tree.config("[status-bar]\nclick-action = \"invert-selection\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &invert)?;
    let y = status_y(&app.render())?;
    app.click(60, y);
    assert!(app.render().text().contains("2 selected"), "the click inverts the selection");

    let clear = tree.config("[status-bar]\nclick-action = \"clear-selection\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &clear)?;
    app.press("down");
    let focused = app.render().cell(25, 2).ok_or_else(|| io::Error::other("tile cell"))?.bg;
    app.press("ctrl+a");
    assert!(app.render().text().contains("2 selected"), "both entries are selected");
    let y = status_y(&app.render())?;
    app.click(60, y);
    assert!(app.render().text().contains("0 selected"), "the click clears the selection");
    let after = app.render().cell(25, 2).ok_or_else(|| io::Error::other("tile cell"))?.bg;
    assert_ne!(after, focused, "the selected surface is gone");
    assert_eq!(after, OpenColor::rgb(0x24, 0x28, 0x3b), "the focus highlight stays");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_save_keeps_the_live_bar_setting() -> TestResult {
    let tree = TempTree::new("failed-save")?;
    tree.file("one.txt", b"x")?;
    let directory = tree.root.join("config-dir");
    fs::create_dir(&directory)?;
    let config = directory.join("config.toml");
    fs::write(&config, "")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;
    // Replace config.toml's parent directory with a regular file so the save
    // fails with ENOTDIR for root and non-root alike.
    fs::remove_file(&config)?;
    fs::remove_dir(&directory)?;
    fs::write(&directory, b"")?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..5 {
        app.press("down");
    }
    app.press("enter");
    app.press("right");
    app.press("escape");

    let text = app.render().text();
    assert!(!text.contains("0 selected"), "the live bar hides:\n{text}");
    assert!(text.contains("Settings not saved"), "the save failure shows:\n{text}");
    Ok(())
}

#[test]
fn the_settings_category_lists_its_rows_and_uses_its_icon() -> TestResult {
    let tree = TempTree::new("category")?;
    tree.file("one.txt", b"x")?;
    let config = tree.config("[appearance]\nforced-glyphs = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..5 {
        app.press("down");
    }
    let text = app.render().text();
    assert!(text.contains('\u{ebf5}'), "the filled category icon shows:\n{text}");
    app.press("enter");
    app.press("down");
    app.press("down");
    let text = app.render().text();
    assert!(text.contains("Alignment"), "the category shows its rows:\n{text}");
    assert!(text.contains("Padding"), "a later row is reachable:\n{text}");
    Ok(())
}
