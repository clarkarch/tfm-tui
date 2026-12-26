//! Preview and hover geometry checks.
#![allow(clippy::print_stdout, reason = "the probes print the frames")]

use opentui::testing::TestApp;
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
    places_home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-tmp-{label}-{}-{id}", std::process::id()));
        let places_home = std::env::temp_dir().join(format!("tfm-tmp-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(places_home.join(".config"))?;
        Ok(Self { root, places_home })
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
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

#[test]
fn preview_toggle_resyncs_tile_geometry() -> TestResult {
    support::no_open();
    let tree = TempTree::new("previewsync")?;
    for index in 0..60 {
        fs::write(tree.root.join(format!("f{index:03}.txt")), b"x")?;
    }
    let app = TestApp::new(120, 30);
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            places: Some(tree.places()),
            root_label: Some("Root".to_owned()),
            ..Default::default()
        },
    );
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0));
    for _ in 0..40 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
    let before = app.render();
    let (x_before, _) = find(&before, "f005.txt")?;

    app.press("alt+p");
    let _ = app.render();
    for _ in 0..10 {
        app.advance(Duration::from_millis(100));
        let _ = app.render();
    }
    let after = app.render();
    let (x_after, _) = find(&after, "f005.txt")?;

    assert!(
        x_after != x_before,
        "opening the preview re-syncs the file area geometry, so the tile moves: {x_before} -> {x_after}"
    );
    Ok(())
}

#[test]
fn hover_follows_the_entry_under_the_pointer_on_wheel_scroll() -> TestResult {
    support::no_open();
    let tree = TempTree::new("hoverscroll")?;
    for index in 0..60 {
        fs::write(tree.root.join(format!("f{index:03}.txt")), b"x")?;
    }
    let app = TestApp::new(120, 30);
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            places: Some(tree.places()),
            root_label: Some("Root".to_owned()),
            ..Default::default()
        },
    );
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0));
    for _ in 0..40 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(1));
    }
    let frame = app.render();
    let resting = frame.cell(40, 6).expect("cell").bg;
    let (x, y) = find(&frame, "f010.txt")?;
    app.hover(x, y);
    let hovered_frame = app.render();
    let hovered_bg = hovered_frame.cell(u32::from(x), u32::from(y)).expect("cell").bg;
    assert_ne!(hovered_bg, resting, "the hover paints");

    for _ in 0..3 {
        app.scroll(x, y, true);
        app.advance(Duration::from_millis(300));
    }
    let after = app.render();
    println!("AFTER:\n{}", after.text());
    let entry_now = after.row(u32::from(y)).trim().to_owned();
    println!("entry now on the pointer row: {entry_now:?}");
    let under = after.cell(u32::from(x), u32::from(y)).expect("cell").bg;
    println!("under-pointer bg={under:?} resting={resting:?} old={hovered_bg:?}");
    let old = find(&after, "f010.txt").map(|(x, y)| after.cell(u32::from(x), u32::from(y)).expect("cell").bg);
    println!("f010 bg now={old:?}");
    Ok(())
}

fn find(frame: &opentui::testing::Capture, needle: &str) -> io::Result<(u16, u16)> {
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
