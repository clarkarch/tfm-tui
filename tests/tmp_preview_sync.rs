//! Throwaway probe: does toggling the preview re-sync the file area geometry?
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
    let before_counts = tfm::shell::mount_counts();
    let (x_before, _) = find(&before, "f005.txt")?;

    app.press("f3");
    let _ = app.render();
    for _ in 0..10 {
        app.advance(Duration::from_millis(100));
        let _ = app.render();
    }
    let after = app.render();
    let after_counts = tfm::shell::mount_counts();
    let (x_after, _) = find(&after, "f005.txt")?;

    println!("before mounted x={x_before} counts={before_counts:?}");
    println!("after  mounted x={x_after} counts={after_counts:?}");
    println!("AFTER FRAME:\n{}", after.text());
    assert!(
        x_after != x_before,
        "opening the preview re-syncs the file area geometry, so the tile moves: {x_before} -> {x_after}"
    );
    Ok(())
}

#[test]
fn settings_scrollbar_follows_a_theme_change() -> TestResult {
    support::no_open();
    let tree = TempTree::new("settingscroll")?;
    let app = TestApp::new(64, 11);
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
    let _ = app.render();

    app.press("escape");
    app.press("down");
    app.press("enter");
    let before = app.render();
    let default_track = opentui::prelude::Color::rgb(0x25, 0x25, 0x27);
    let default_thumb = opentui::prelude::Color::rgb(0x9a, 0x9a, 0xa3);
    let count = |frame: &opentui::testing::Capture, color: opentui::prelude::Color| {
        let mut n = 0;
        let mut columns = Vec::new();
        for y in 0..frame.height {
            for x in 0..frame.width {
                let cell = frame.cell(x, y).expect("cell");
                if cell.bg == color {
                    n += 1;
                    columns.push(x);
                }
            }
        }
        columns.sort_unstable();
        columns.dedup();
        (n, columns)
    };
    let (track_cells, columns) = count(&before, default_track);
    let (thumb_cells, _) = count(&before, default_thumb);
    println!("BEFORE track={track_cells} thumb={thumb_cells} columns={columns:?}");
    println!("FRAME:\n{}", before.text());
    let mut column = 0;
    for y in 0..before.height {
        for x in 0..before.width {
            if before.cell(x, y).expect("cell").symbol == "█" {
                column = column.max(x);
            }
        }
    }
    println!("scrollbar column guess: {column}");
    for y in 0..before.height {
        let cell = before.cell(column, y).expect("cell");
        println!("before y={y} {:?} bg={:?} fg={:?}", cell.symbol, cell.bg, cell.fg);
    }

    let settings = tfm::theme::ThemeSettings::new(
        tfm::theme::ThemeName::parse("github").expect("theme"),
        tfm::theme::ThemeMode::Dark,
        tfm::theme::ThemeOverrides::default(),
    );
    shell.set_theme(&settings).expect("theme event");
    let after = app.render();
    let (track_after, columns_after) = count(&after, default_track);
    let (thumb_after, _) = count(&after, default_thumb);
    println!("AFTER track={track_after} thumb={thumb_after} columns={columns_after:?}");
    for y in 0..after.height {
        let cell = after.cell(column, y).expect("cell");
        println!("after y={y} {:?} bg={:?} fg={:?}", cell.symbol, cell.bg, cell.fg);
    }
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
#[test]
fn a_preview_toggle_repaints_the_open_settings_row() -> TestResult {
    support::no_open();
    let tree = TempTree::new("settingspreviewrow")?;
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
    let _ = app.render();

    app.press("escape");
    app.press("down");
    app.press("enter");
    // Settings opens on the category pane at Appearance; walk to Preview.
    for _ in 0..3 {
        app.press("down");
    }
    app.press("enter");
    app.hover(0, 0);
    let before = app.render();
    println!("BEFORE:\n{}", before.text());
    app.press("f3");
    let after = app.render();
    println!("AFTER:\n{}", after.text());
    Ok(())
}

#[test]
fn the_overlay_key_repaints_its_open_settings_row() -> TestResult {
    support::no_open();
    let tree = TempTree::new("settingsoverlayrow")?;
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
    let _ = app.render();

    app.press("escape");
    app.press("down");
    app.press("enter");
    // Settings opens on Appearance; walk to Advanced.
    for _ in 0..9 {
        app.press("down");
    }
    app.press("enter");
    app.hover(0, 0);
    let before = app.render();
    let find_row = |frame: &opentui::testing::Capture| -> String {
        for y in 0..frame.height {
            let row = frame.row(y);
            if row.contains("Debug overlay") {
                return row.trim().to_owned();
            }
        }
        String::new()
    };
    let row_before = find_row(&before);
    app.press("f9");
    let after = app.render();
    let row_after = find_row(&after);
    println!("BEFORE row: {row_before}");
    println!("AFTER  row: {row_after}");
    println!("AFTER:\n{}", after.text());
    Ok(())
}
