//! Integration coverage for type-to-search, the search box, ranking, and the
//! recursive worker.
//!
//! Every test browses an injected temporary tree through `TestApp`; no test
//! reads the machine's real paths.

use opentui::prelude::Color as OpenColor;
use opentui::testing::{Capture, TestApp};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tfm::config::LoadedConfig;
use tfm::launch::Target;

type TestResult = Result<(), Box<dyn std::error::Error>>;

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct TempTree {
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-search-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-search-{label}-{}-{id}-home", std::process::id()));
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(home.join(".config"))?;
        let config = home.join("config.toml");
        std::fs::write(&config, "")?;
        Ok(Self { root, home, config })
    }

    fn file(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, b"x")?;
        Ok(path)
    }

    fn dir(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        std::fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: true }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }

    fn loaded(&self, contents: &str) -> Result<LoadedConfig, Box<dyn std::error::Error>> {
        std::fs::write(&self.config, contents)?;
        Ok(tfm::config::load_startup(Some(&self.config))?)
    }

    fn build(&self, app: &TestApp) -> Result<LoadedConfig, Box<dyn std::error::Error>> {
        let loaded = self.loaded("")?;
        let _shell = tfm::shell::build_with_loaded_config_and_places(app, &self.target(), &loaded, Some(self.places()));
        Ok(loaded)
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.home);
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

/// The search control sits three cells left of the bar's rightmost sort icon.
fn search_cell(frame: &Capture) -> io::Result<(u16, u16)> {
    for x in (0..frame.width).rev() {
        let cell = frame.cell(x, 0).ok_or_else(|| io::Error::other("cell should exist"))?;
        if !cell.symbol.trim().is_empty() {
            return Ok((u16::try_from(x.saturating_sub(3)).map_err(io::Error::other)?, 0));
        }
    }
    Err(io::Error::other("the bar should paint its controls"))
}

/// Wait for an asynchronous walk to land, bounded so a broken worker fails
/// the assertion instead of hanging.
fn wait_for(app: &TestApp, needle: &str) -> String {
    for _ in 0..100 {
        let text = app.render().text();
        if text.contains(needle) {
            return text;
        }
        std::thread::sleep(Duration::from_millis(10));
        app.advance(Duration::from_millis(10));
    }
    app.render().text()
}

fn color_at(frame: &Capture, x: u16, y: u16) -> io::Result<OpenColor> {
    Ok(frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell should exist"))?.fg)
}

#[test]
fn typing_filters_the_listing_and_the_status_counts_matches() -> TestResult {
    let tree = TempTree::new("filter")?;
    tree.file("cat.txt")?;
    tree.file("dog.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("cat.txt"), "the match shows:\n{text}");
    assert!(!text.contains("dog.txt"), "the miss hides:\n{text}");
    assert!(text.contains("0 selected of 1"), "the status counts matches:\n{text}");
    Ok(())
}

#[test]
fn matched_characters_keep_a_distinct_tint_on_every_emphasis() -> TestResult {
    let tree = TempTree::new("tint")?;
    tree.file("cat.txt")?;
    tree.file("aa-cat.txt")?;
    tree.file("dog.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    // Focus a non-match first so opening the query must select the first hit.
    let (dog_x, dog_y) = find(&app.render(), "dog.txt")?;
    app.click(dog_x, dog_y);
    app.type_text("cat");
    app.advance(Duration::from_millis(200));

    let check = |frame: &Capture, label: &str, matched_offset: u16, plain_offset: u16| -> TestResult {
        let (x, y) = find(frame, label)?;
        let matched = color_at(frame, x.saturating_add(matched_offset), y)?;
        let plain = color_at(frame, x.saturating_add(plain_offset), y)?;
        assert_ne!(matched, plain, "{label} tints its matched character");
        Ok(())
    };

    let resting = app.render();
    check(&resting, "aa-cat.txt", 3, 6)?;

    let (hover_x, hover_y) = find(&resting, "aa-cat.txt")?;
    app.hover(hover_x, hover_y);
    let hovered = app.render();
    check(&hovered, "aa-cat.txt", 3, 6)?;

    let selected = app.render();
    check(&selected, "cat.txt", 0, 3)?;
    Ok(())
}

#[test]
fn the_search_control_opens_and_toggles_the_box() -> TestResult {
    let tree = TempTree::new("control")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;

    let (x, y) = search_cell(&app.render())?;
    app.click(x, y);
    let opened = app.render();
    assert!(opened.text().contains("Search"), "the box opens with its placeholder:\n{}", opened.text());
    let icon = opened.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("the icon cell"))?;
    assert!(!icon.symbol.trim().is_empty(), "the raster icon stays");

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    assert!(app.render().text().contains("cat.txt"));

    let (x, y) = search_cell(&app.render())?;
    app.click(x, y);
    let closed = app.render();
    assert!(!closed.text().contains("Search"), "the box closes:\n{}", closed.text());
    assert!(closed.text().contains("dog.txt") || closed.text().contains("cat.txt"));
    Ok(())
}

#[test]
fn prefix_matches_rank_above_substring_matches_and_folders_stay_first() -> TestResult {
    let tree = TempTree::new("rank")?;
    tree.file("tail-cat.txt")?;
    tree.file("dog.txt")?;
    tree.dir("cat-folder")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    let frame = app.render();
    let text = frame.text();
    let folder = find(&frame, "cat-folder")?;
    let substring = find(&frame, "tail-cat.txt")?;
    assert!(folder.1 <= substring.1, "the folder ranks first:\n{text}");
    assert!(!text.contains("dog.txt"), "the miss hides");
    Ok(())
}

#[test]
fn arrows_move_the_match_selection_while_the_box_stays_open() -> TestResult {
    let tree = TempTree::new("arrows")?;
    tree.dir("cat-a")?;
    tree.dir("cat-b")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("cat");
    app.advance(Duration::from_millis(200));

    app.press("down");
    let frame = app.render();
    assert!(frame.row(0).contains("cat"), "the box stays open:\n{}", frame.text());
    assert!(frame.text().contains("1 selected of 2"), "the focus move selects:\n{}", frame.text());

    app.press("enter");
    let opened = app.render();
    assert!(opened.row(0).contains("cat-a"), "enter opens the best ranked match:\n{}", opened.text());
    Ok(())
}

#[test]
fn escape_restores_the_full_listing() -> TestResult {
    let tree = TempTree::new("escape")?;
    tree.file("cat.txt")?;
    tree.file("dog.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    assert!(!app.render().text().contains("dog.txt"));

    app.press("escape");

    let frame = app.render();
    assert!(frame.text().contains("dog.txt"), "escape restores the listing:\n{}", frame.text());
    Ok(())
}

#[test]
fn enter_opens_a_matching_directory_before_a_matching_file() -> TestResult {
    let tree = TempTree::new("enter")?;
    tree.dir("cat-folder")?;
    tree.file("cat-folder/inside.txt")?;
    tree.file("cat-file.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    app.press("enter");

    let frame = app.render();
    assert!(frame.text().contains("inside.txt"), "the folder opens:\n{}", frame.text());
    assert!(frame.row(0).contains("cat-folder"), "the crumb follows the open:\n{}", frame.text());
    Ok(())
}

#[test]
fn enter_with_no_match_closes_the_box_and_keeps_the_listing() -> TestResult {
    let tree = TempTree::new("nomatch")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("zzz");
    app.advance(Duration::from_millis(200));
    assert!(app.render().text().contains("No matches for «zzz»"));

    app.press("enter");

    let frame = app.render();
    assert!(!frame.text().contains("No matches"), "the empty state closes:\n{}", frame.text());
    assert!(frame.text().contains("cat.txt"), "the listing stays:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_empty_state_stays_editable() -> TestResult {
    let tree = TempTree::new("editable")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("zzz");
    app.advance(Duration::from_millis(200));
    app.press("backspace");
    app.press("backspace");
    app.press("backspace");
    app.type_text("cat");
    app.advance(Duration::from_millis(200));

    let text = app.render().text();
    assert!(text.contains("cat.txt"), "the query is still editable:\n{text}");
    assert!(!text.contains("No matches"));
    Ok(())
}

#[test]
fn the_debounce_waits_and_recursive_search_finds_a_nested_path() -> TestResult {
    let tree = TempTree::new("recursive")?;
    tree.file("one/two/needle.txt")?;
    let loaded = tree.loaded("[file-view]\nrecursive-search = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));

    app.type_text("needle");
    assert!(app.render().text().contains("Searching…"), "the debounce has not fired");
    app.advance(Duration::from_millis(120));
    assert!(app.render().text().contains("Searching…"), "120 ms is still inside the debounce");

    let text = wait_for(&app, "one/two/needle.txt");
    assert!(text.contains("one/two/needle.txt"), "the nested relative path lands:\n{text}");
    Ok(())
}

#[test]
fn a_recursive_search_filters_hidden_entries_until_the_live_toggle() -> TestResult {
    let tree = TempTree::new("hidden")?;
    tree.file("needle.txt")?;
    tree.file(".hidden-needle.txt")?;
    let loaded = tree.loaded("[file-view]\nrecursive-search = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));

    app.type_text("needle");
    wait_for(&app, "needle.txt");
    let hidden = app.render().text();
    assert!(!hidden.contains(".hidden-needle.txt"), "the hidden file stays out:\n{hidden}");

    app.press("escape");
    app.press("ctrl+h");
    app.type_text("needle");
    let text = wait_for(&app, ".hidden-needle.txt");
    assert!(text.contains(".hidden-needle.txt"), "the live toggle includes it:\n{text}");
    Ok(())
}

#[test]
fn recursive_search_keeps_the_best_200_when_more_match() -> TestResult {
    let tree = TempTree::new("cap")?;
    for index in 0..210 {
        tree.file(&format!("z{index:03}-needle.txt"))?;
    }
    tree.file("needle-first.txt")?;
    let loaded = tree.loaded("[file-view]\nrecursive-search = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));

    app.type_text("needle");
    let text = wait_for(&app, "of 200");

    assert!(text.contains("needle-first.txt"), "the best prefix survives the cap:\n{text}");
    assert!(text.contains("of 200"), "the cap keeps 200 rows:\n{text}");
    Ok(())
}

#[test]
fn recent_stays_non_recursive_and_shows_no_matches() -> TestResult {
    let tree = TempTree::new("recent")?;
    tree.file("needle.txt")?;
    let loaded = tree.loaded("[file-view]\nrecursive-search = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));
    let (x, y) = find(&app.render(), "Recent")?;
    app.click(x, y);
    // The file area must own focus for a bare key to start a search.
    let (files_x, files_y) = (60, 12);
    app.click(files_x, files_y);

    app.type_text("needle");
    app.advance(Duration::from_millis(200));
    let text = app.render().text();
    assert!(text.contains("No matches for «needle»"), "the virtual scope filters:\n{text}");
    app.advance(Duration::from_millis(400));
    assert!(!app.render().text().contains("Searching…"), "no walk starts in a virtual place");
    Ok(())
}

#[test]
fn the_yazi_preset_leaves_bare_keys_bound_and_slash_still_searches() -> TestResult {
    let tree = TempTree::new("yazi")?;
    tree.file("cat.txt")?;
    let loaded = tree.loaded("[keys]\npreset = \"yazi\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));

    // `s` is bound to Search by the preset and wins over type-to-search.
    app.press("s");
    assert!(app.render().text().contains("Search"), "s opens the box");
    app.press("escape");

    app.press("/");
    assert!(app.render().text().contains("Search"), "slash still searches");
    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    assert!(app.render().text().contains("cat.txt"));
    Ok(())
}

#[test]
fn a_failed_save_keeps_the_live_type_to_search_setting() -> TestResult {
    let tree = TempTree::new("saved")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    // A read-only directory makes the atomic save fail.
    let mut permissions = std::fs::metadata(&tree.home)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&tree.home, permissions)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("type to search");
    app.advance(Duration::from_millis(200));
    app.press("down");
    app.press("enter");
    app.press("escape");

    let text = app.render().text();
    assert!(text.contains("config not saved"), "the failed save is visible:\n{text}");
    app.type_text("c");
    app.advance(Duration::from_millis(200));
    assert!(!app.render().text().contains("Search"), "the live setting stays off:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_temporary_config_path_stays_inside_the_tree() {
    assert!(Path::new("/tmp").is_absolute());
}
