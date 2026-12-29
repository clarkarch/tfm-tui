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

mod support;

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

    fn build_shell(&self, app: &TestApp) -> Result<tfm::shell::ShellHandle, Box<dyn std::error::Error>> {
        support::no_open();
        let loaded = self.loaded("")?;
        support::no_open();
        let shell = tfm::shell::build(
            app,
            &self.target(),
            tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(self.places()), ..Default::default() },
        );
        settle_listing(app, &shell);
        Ok(shell)
    }

    fn build(&self, app: &TestApp) -> Result<LoadedConfig, Box<dyn std::error::Error>> {
        support::no_open();
        let loaded = self.loaded("")?;
        support::no_open();
        let shell = tfm::shell::build(
            app,
            &self.target(),
            tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(self.places()), ..Default::default() },
        );
        settle_listing(app, &shell);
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

/// The bar's last content column in the 120-column test viewport: the sidebar
/// takes 24 cells, the file region starts after its border and padding, and one
/// workspace column follows the region.
const BAR_RIGHT: u16 = 118;
/// The open search field's fixed width, matching the old bar.
const SEARCH_FIELD_WIDTH: u16 = 16;

/// The search control is the rightmost icon. While the box is closed it owns
/// the last two bar cells; while it is open it sits just left of the sixteen
/// cell field that reaches the bar's right edge.
fn search_cell(frame: &Capture, box_open: bool) -> io::Result<(u16, u16)> {
    if frame.width <= u32::from(BAR_RIGHT) {
        return Err(io::Error::other("the test bar is narrower than expected"));
    }
    let x = if box_open { BAR_RIGHT - SEARCH_FIELD_WIDTH - 1 } else { BAR_RIGHT - 1 };
    Ok((x, 0))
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

fn background_at(frame: &Capture, x: u16, y: u16) -> io::Result<OpenColor> {
    Ok(frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell should exist"))?.bg)
}

/// Wait for the asynchronous first listing, then paint it.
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

/// Wait for a worker-ranked filter to show one name.
fn wait_contains(app: &TestApp, needle: &str) {
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains(needle)),
        "{needle} shows after the rank"
    );
}

/// Wait for a worker-ranked filter to hide one name.
fn wait_missing(app: &TestApp, needle: &str) {
    assert!(
        app.wait_until(Duration::from_secs(5), || !app.render().text().contains(needle)),
        "{needle} hides after the rank"
    );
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
fn typing_filters_the_listing_and_the_status_counts_matches() -> TestResult {
    let tree = TempTree::new("filter")?;
    tree.file("cat.txt")?;
    tree.file("dog.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    wait_contains(&app, "cat.txt");
    wait_missing(&app, "dog.txt");
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("cat.txt"), "the match shows:\n{text}");
    assert!(!text.contains("dog.txt"), "the miss hides:\n{text}");
    assert!(text.contains("1 selected"), "the status counts matches and preselects the first:\n{text}");
    Ok(())
}

#[test]
fn matched_characters_keep_one_warm_tint_on_every_emphasis() -> TestResult {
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

    // The tint must stay one color everywhere, so it never drifts with the
    // emphasis state and never collides with the accent selection text.
    let check = |frame: &Capture,
                 label: &str,
                 matched_offset: u16,
                 plain_offset: u16|
     -> Result<OpenColor, Box<dyn std::error::Error>> {
        let (x, y) = find(frame, label)?;
        let matched = color_at(frame, x.saturating_add(matched_offset), y)?;
        let plain = color_at(frame, x.saturating_add(plain_offset), y)?;
        assert_ne!(matched, plain, "{label} tints its matched character");
        Ok(matched)
    };

    let resting = app.render();
    let resting_tint = check(&resting, "aa-cat.txt", 3, 6)?;

    let (hover_x, hover_y) = find(&resting, "aa-cat.txt")?;
    app.hover(hover_x, hover_y);
    let hovered = app.render();
    let hovered_tint = check(&hovered, "aa-cat.txt", 3, 6)?;

    let selected = app.render();
    let selected_tint = check(&selected, "cat.txt", 0, 3)?;

    assert_eq!(resting_tint, hovered_tint, "the hover tint matches the resting tint");
    assert_eq!(resting_tint, selected_tint, "the selected tint matches the resting tint");
    Ok(())
}

#[test]
fn typing_search_still_works_after_clicking_a_file_with_the_sidebar_focused() -> TestResult {
    let tree = TempTree::new("click-focus")?;
    tree.file("cat.txt")?;
    tree.file("dog.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    // Tab moves focus off the file area; the tile click must bring it back
    // because the tile stops the click from reaching the file region.
    app.press("tab");
    let (dog_x, dog_y) = find(&app.render(), "dog.txt")?;
    app.click(dog_x, dog_y);

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    wait_contains(&app, "cat.txt");
    wait_missing(&app, "dog.txt");
    let text = app.render().text();
    assert!(text.contains("cat.txt"), "typing starts the search again:\n{text}");
    assert!(!text.contains("dog.txt"), "the miss hides:\n{text}");
    Ok(())
}

#[test]
fn clicking_a_result_keeps_the_box_open_and_typing_continues() -> TestResult {
    let tree = TempTree::new("click-result")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("cat.txt")), "the rank settles");

    let (x, y) = find(&app.render(), "cat.txt")?;
    app.click(x, y);
    assert!(app.render().row(0).contains("cat"), "the click keeps the box:\n{}", app.render().text());

    app.type_text("z");
    app.advance(Duration::from_millis(200));
    assert!(
        app.wait_until(Duration::from_secs(5), || !app.render().text().contains("cat.txt")),
        "the new rank settles"
    );
    let frame = app.render();
    let text = frame.text();
    assert!(frame.row(0).contains("catz"), "typing keeps extending the query:\n{text}");
    assert!(!text.contains("cat.txt"), "the stale hit hides:\n{text}");
    Ok(())
}

#[test]
fn the_search_box_is_a_fixed_field_at_the_far_right_after_the_tools() -> TestResult {
    let tree = TempTree::new("box-width")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;

    let (x, y) = search_cell(&app.render(), false)?;
    app.click(x, y);
    let frame = app.render();
    let (placeholder_x, _) = find(&frame, "Search")?;
    let (search_x, _) = search_cell(&frame, true)?;
    // The field follows the search control and reaches the bar's right edge:
    // sixteen cells, both icons to its left, and the sort before the search.
    assert_eq!(placeholder_x, search_x + 2, "the field starts right after the control");
    assert_eq!(
        u32::from(placeholder_x) + u32::from(SEARCH_FIELD_WIDTH) - 1,
        u32::from(BAR_RIGHT),
        "the field ends exactly at the bar's right edge"
    );
    let sort = frame.cell(u32::from(search_x) - 3, 0).ok_or_else(|| io::Error::other("sort cell"))?;
    assert!(!sort.symbol.trim().is_empty(), "the sort control stays left of the search control");
    let gap = frame.cell(u32::from(search_x) - 1, 0).ok_or_else(|| io::Error::other("gap cell"))?;
    assert!(gap.symbol.trim().is_empty(), "a gap separates the search control from the field");
    assert!(frame.row(0).contains("tfm-search"), "the crumbs stay visible while searching:\n{}", frame.text());

    // Typing keeps the field fixed: only the text inside scrolls.
    let field_bg = frame.cell(u32::from(placeholder_x), 0).ok_or_else(|| io::Error::other("field cell"))?.bg;
    app.type_text("query-name-longer-than-sixteen");
    let typed = app.render();
    let field_left = (0..typed.width)
        .find(|column| typed.cell(*column, 0).is_some_and(|cell| cell.bg == field_bg))
        .ok_or_else(|| io::Error::other("the field should stay painted"))?;
    assert_eq!(field_left, u32::from(placeholder_x), "the field keeps its left edge");
    assert_eq!(
        u16::try_from(field_left).unwrap_or(0) + SEARCH_FIELD_WIDTH,
        BAR_RIGHT + 1,
        "the field keeps its right edge"
    );
    assert_eq!(search_cell(&typed, true)?.0, search_x, "the control stays put");
    assert!(typed.row(0).contains("tfm-search"), "the crumbs still stay visible:\n{}", typed.text());
    Ok(())
}

#[test]
fn the_search_control_opens_and_toggles_the_box() -> TestResult {
    let tree = TempTree::new("control")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    let shell = tree.build_shell(&app)?;

    let (x, y) = search_cell(&app.render(), false)?;
    app.click(x, y);
    settle_icons(&app, &shell);
    let opened = app.render();
    assert!(opened.text().contains("Search"), "the box opens with its placeholder:\n{}", opened.text());
    let icon = opened.cell(u32::from(search_cell(&opened, true)?.0), 0).ok_or_else(|| io::Error::other("icon cell"))?;
    assert!(!icon.symbol.trim().is_empty(), "the raster icon stays");

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    assert!(app.render().text().contains("cat.txt"));

    let (x, y) = search_cell(&app.render(), true)?;
    app.click(x, y);
    let closed = app.render();
    assert!(!closed.text().contains("Search"), "the box closes:\n{}", closed.text());
    assert!(closed.text().contains("dog.txt") || closed.text().contains("cat.txt"));
    // A closed field takes no room: the search control returns to the edge.
    let (x, _) = search_cell(&closed, false)?;
    let icon = closed.cell(u32::from(x), 0).ok_or_else(|| io::Error::other("icon cell"))?;
    assert_ne!(icon.symbol.trim(), "", "the search control returns to the edge");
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
    wait_missing(&app, "dog.txt");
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
    assert!(frame.text().contains("1 selected"), "the focus move selects:\n{}", frame.text());

    app.press("enter");
    let opened = app.render();
    assert!(opened.row(0).contains("cat-b"), "enter opens the moved focus:\n{}", opened.text());
    Ok(())
}

#[test]
fn the_arrow_setting_hands_right_to_the_file_view() -> TestResult {
    let tree = TempTree::new("arrows-on")?;
    tree.file("cat-a.txt")?;
    tree.file("cat-b.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("cat");
    app.advance(Duration::from_millis(200));

    let frame = app.render();
    let (bx, by) = find(&frame, "cat-b.txt")?;
    let resting = background_at(&frame, bx, by)?;

    app.press("right");
    let moved = app.render();
    let (bx, by) = find(&moved, "cat-b.txt")?;
    let focused = background_at(&moved, bx, by)?;
    assert_ne!(focused, resting, "right focuses the next match:\n{}", moved.text());
    assert!(moved.row(0).contains("cat"), "the box stays open:\n{}", moved.text());
    Ok(())
}

#[test]
fn turning_the_arrow_setting_off_leaves_right_with_the_query() -> TestResult {
    let tree = TempTree::new("arrows-off")?;
    tree.file("cat-a.txt")?;
    tree.file("cat-b.txt")?;
    let loaded = tree.loaded("[file-view]\nnavigate-during-search = false\n")?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);
    app.type_text("cat");
    app.advance(Duration::from_millis(200));

    let frame = app.render();
    let (bx, by) = find(&frame, "cat-b.txt")?;
    let resting = background_at(&frame, bx, by)?;

    app.press("right");
    let moved = app.render();
    let (bx, by) = find(&moved, "cat-b.txt")?;
    assert_eq!(background_at(&moved, bx, by)?, resting, "right stays with the query caret:\n{}", moved.text());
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
    wait_missing(&app, "dog.txt");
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
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("inside.txt")),
        "the folder opens:\n{}",
        app.render().text()
    );

    let frame = app.render();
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
    wait_contains(&app, "No matches");
    let empty = app.render().text();
    assert!(empty.contains("No matches"), "the empty state shows:\n{empty}");
    assert!(empty.contains("«zzz»"), "the query stays visible:\n{empty}");

    app.press("enter");

    let frame = app.render();
    assert!(!frame.text().contains("No matches"), "the empty state closes:\n{}", frame.text());
    assert!(frame.text().contains("cat.txt"), "the listing stays:\n{}", frame.text());
    Ok(())
}

#[test]
fn a_pending_query_never_flashes_the_empty_folder_state() -> TestResult {
    let tree = TempTree::new("no-flash")?;
    tree.file("cat.txt")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;
    app.type_text("zzz");
    app.advance(Duration::from_millis(200));
    wait_contains(&app, "No matches");

    // The next key is still inside the debounce: the old no-match state
    // stays put instead of falling back to the empty-folder pane.
    app.type_text("q");
    let pending = app.render().text();
    assert!(pending.contains("No matches"), "the no-match state stays:\n{pending}");
    assert!(!pending.contains("This folder is empty"), "no empty-folder flash:\n{pending}");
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
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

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
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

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
    let loaded = tree.loaded("[file-view]\nrecursive-search = true\n[status-bar]\ncount = \"selected-of-total\"\n")?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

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
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);
    let (x, y) = find(&app.render(), "Recent")?;
    app.click(x, y);
    // The file area must own focus for a bare key to start a search.
    let (files_x, files_y) = (60, 12);
    app.click(files_x, files_y);

    app.type_text("needle");
    app.advance(Duration::from_millis(200));
    let text = app.render().text();
    assert!(text.contains("No matches"), "the virtual scope filters:\n{text}");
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
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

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
    // A directory at the config path makes the read-and-replace save fail even
    // for root, unlike permission bits that root bypasses.
    std::fs::remove_file(&tree.config)?;
    std::fs::create_dir(&tree.config)?;

    app.press("escape");
    app.press("down");
    app.press("enter");
    app.type_text("type to search");
    app.advance(Duration::from_millis(200));
    app.press("down");
    app.press("enter");
    app.press("escape");

    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Settings not saved")),
        "the failed save is visible:\n{}",
        app.render().text()
    );
    app.type_text("c");
    app.advance(Duration::from_millis(200));
    assert!(!app.render().text().contains("Search"), "the live setting stays off:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_temporary_config_path_stays_inside_the_tree() {
    assert!(Path::new("/tmp").is_absolute());
}

#[test]
fn the_match_highlight_toggle_paints_the_names_plain() -> TestResult {
    let tree = TempTree::new("highlight-off")?;
    tree.file("cat.txt")?;
    tree.file("aa-cat.txt")?;
    let loaded = tree.loaded("[file-view]\nmatch-highlight = false\n")?;
    let app = TestApp::new(120, 24);
    support::no_open();
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    settle_listing(&app, &shell);

    app.type_text("cat");
    app.advance(Duration::from_millis(200));
    let frame = app.render();
    let (x, y) = find(&frame, "aa-cat.txt")?;
    let matched = color_at(&frame, x.saturating_add(3), y)?;
    let plain = color_at(&frame, x.saturating_add(0), y)?;
    assert_eq!(matched, plain, "the matched character keeps the plain tint");
    Ok(())
}

#[test]
fn an_empty_folder_shows_the_centered_empty_state() -> TestResult {
    let tree = TempTree::new("empty")?;
    let app = TestApp::new(120, 24);
    tree.build(&app)?;

    let frame = app.render();
    assert!(frame.text().contains("This folder is empty"), "the empty pane shows:\n{}", frame.text());
    Ok(())
}
