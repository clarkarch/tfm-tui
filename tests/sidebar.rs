//! Check that the places sidebar renders, navigates, and follows settings.
//!
//! Every assertion names something that changes with the behavior under
//! test: row surfaces, the directory bar, status counts, or saved config.
//! All place sources are injected; no test reads the machine's real home.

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

/// A browsed tree plus an injected places home with real source files.
struct TempTree {
    root: PathBuf,
    home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-sidebar-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-sidebar-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        Ok(Self { root, home })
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

    fn dir(base: &std::path::Path, name: &str) -> io::Result<PathBuf> {
        let path = base.join(name);
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// The standard source set: two user dirs and one bookmark.
    fn write_sources(&self) -> io::Result<()> {
        Self::dir(&self.home, "Documents")?;
        Self::dir(&self.home, "Downloads")?;
        Self::dir(&self.home, "projects")?;
        fs::write(
            self.home.join(".config/user-dirs.dirs"),
            "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n",
        )?;
        self.write_bookmark("projects", "proj")?;
        Ok(())
    }

    fn write_bookmark(&self, dir_name: &str, label: &str) -> io::Result<()> {
        use std::fmt::Write;
        let path = self.home.join(dir_name);
        let uri = format!("file://{}", path.display());
        let file = self.home.join(".config/gtk-3.0/bookmarks");
        let parent = file.parent().ok_or_else(|| io::Error::other("bookmarks should have a parent"))?;
        fs::create_dir_all(parent)?;
        let mut contents = fs::read_to_string(&file).unwrap_or_default();
        let _ = writeln!(contents, "{uri} {label}");
        fs::write(file, contents)?;
        Ok(())
    }

    fn config(&self, text: &str) -> io::Result<PathBuf> {
        let path = self.root.join("tfm-sidebar-config.toml");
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

/// Locate one text inside the sidebar columns, so a directory-bar path that
/// contains the same word cannot win the search.
fn find_sidebar(frame: &Capture, needle: &str) -> io::Result<(u16, u16)> {
    for y in 0..frame.height {
        if let Some(byte) = frame.row(y).find(needle) {
            let mut start = 0;
            for column in 0..24.min(frame.width) {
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
    Err(io::Error::other(format!("{needle:?} should be visible in the sidebar:\n{}", frame.text())))
}

fn background(frame: &Capture, needle: &str) -> io::Result<OpenColor> {
    let (x, y) = find(frame, needle)?;
    let cell = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell should exist"))?;
    Ok(cell.bg)
}

/// The background behind one sidebar label, scoped to the sidebar columns so
/// a same-named breadcrumb in the top bar cannot win the search.
fn sidebar_background(frame: &Capture, needle: &str) -> io::Result<OpenColor> {
    let (x, y) = find_sidebar(frame, needle)?;
    let cell = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell should exist"))?;
    Ok(cell.bg)
}

fn build(app: &TestApp, tree: &TempTree) -> tfm::shell::ShellHandle {
    let shell = shell_with_places(app, &tree.target(), tree.places());
    settle_listing(app, &shell);
    shell
}

fn build_config(
    app: &TestApp,
    tree: &TempTree,
    config: &std::path::Path,
) -> Result<tfm::shell::ShellHandle, Box<dyn Error>> {
    let loaded = tfm::config::load_startup(Some(config))?;
    Ok(shell_with_loaded(app, &tree.target(), &loaded, Some(tree.places())))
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
fn places_render_from_the_injected_sources() -> TestResult {
    let tree = TempTree::new("render")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let frame = app.render();
    let text = frame.text();
    for label in ["Home", "Documents", "Downloads", "proj", "This Device"] {
        assert!(text.contains(label), "{label} should be on the frame:\n{text}");
    }
    let (_, home_y) = find(&frame, "Home")?;
    let (_, documents_y) = find(&frame, "Documents")?;
    let (_, device_y) = find(&frame, "This Device")?;
    assert!(home_y < documents_y && documents_y < device_y, "presentation order holds:\n{text}");
    assert!(text.contains('~'), "divider mode draws a divider by default:\n{text}");
    assert!(!text.contains("Folders"), "titles are off by default:\n{text}");
    Ok(())
}

#[test]
fn clicking_a_place_navigates_and_focuses_the_sidebar() -> TestResult {
    let tree = TempTree::new("click")?;
    tree.write_sources()?;
    fs::write(tree.home.join("Documents/one.txt"), b"hello")?;
    fs::write(tree.root.join("root.txt"), b"root")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    // A file-area handoff focuses a tile without selecting it; capture that
    // surface. The launch itself paints the listing unfocused.
    app.press("tab");
    app.press("right");
    let startup = app.render();
    let focused_surface = background(&startup, "root.txt")?;

    let (x, y) = find(&startup, "Documents")?;
    app.click(x, y);
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            let frame = app.render();
            frame.row(0).contains("Documents") && frame.text().contains("one.txt")
        }),
        "the click navigation settles:\n{}",
        app.render().text()
    );
    // The navigation transient owns the status line until its timer expires.
    app.advance(Duration::from_millis(3000));

    let frame = app.render();
    let text = frame.text();
    assert!(frame.row(0).contains("Documents"), "the directory bar follows the click:\n{text}");
    assert!(text.contains("0 selected"), "the new listing loads:\n{text}");
    assert_ne!(background(&frame, "one.txt")?, focused_surface, "the newly opened listing focuses no file:\n{text}");

    // Focus routing without a color cue: the next arrow steers the sidebar
    // cursor, not the grid selection.
    let resting = background(&frame, "Downloads")?;
    app.press("down");
    let frame = app.render();
    assert_ne!(background(&frame, "Downloads")?, resting, "down moves the sidebar cursor after a place click");
    assert!(frame.text().contains("0 selected"), "the grid selection stays untouched:\n{}", frame.text());

    // Returning to the file area seeds its first entry again.
    app.press("right");
    let frame = app.render();
    assert_eq!(
        background(&frame, "one.txt")?,
        focused_surface,
        "the file area focuses its first entry when it takes the keyboard back"
    );
    Ok(())
}

#[test]
fn typing_after_a_place_click_searches_the_opened_folder() -> TestResult {
    let tree = TempTree::new("type-search")?;
    tree.write_sources()?;
    fs::write(tree.home.join("Documents/one.txt"), b"1")?;
    fs::write(tree.home.join("Documents/two.txt"), b"2")?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);

    let (x, y) = find(&app.render(), "Documents")?;
    let settled = shell.settled_count();
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the folder settles");
    assert!(app.render().text().contains("one.txt"), "the click opens the folder");

    app.type_text("one");
    app.advance(Duration::from_millis(200));
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("two.txt")), "the rank settles");
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("one.txt"), "the typed query filters the opened folder:\n{text}");
    assert!(!text.contains("two.txt"), "the miss hides:\n{text}");

    // Escape closes the box and hands the keyboard back to the sidebar.
    app.press("escape");
    let frame = app.render();
    let resting = background(&frame, "Downloads")?;
    app.press("down");
    assert_ne!(
        background(&app.render(), "Downloads")?,
        resting,
        "the sidebar still owns the arrows after the search closes"
    );
    Ok(())
}

#[test]
fn the_current_directory_place_is_highlighted() -> TestResult {
    let tree = TempTree::new("highlight")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.home_target(), tree.places());
    settle_listing(&app, &shell);

    let frame = app.render();
    let home_background = sidebar_background(&frame, "Home")?;
    let device_background = background(&frame, "This Device")?;
    assert_ne!(home_background, device_background, "the matching place paints the selection surface");

    let (x, y) = find_sidebar(&frame, "Documents")?;
    app.click(x, y);
    let frame = app.render();
    assert_ne!(sidebar_background(&frame, "Home")?, home_background, "the highlight leaves Home");
    let (x, y) = find_sidebar(&frame, "Documents")?;
    let cell = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell"))?;
    assert_eq!(cell.bg, home_background, "the highlight follows the location");
    Ok(())
}

#[test]
fn tab_focuses_the_sidebar_and_arrows_move_the_cursor() -> TestResult {
    let tree = TempTree::new("keyboard")?;
    tree.write_sources()?;
    fs::write(tree.home.join("Documents/one.txt"), b"hello")?;
    fs::write(tree.home.join("Documents/two.txt"), b"hello")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("tab");
    let frame = app.render();
    let resting = background(&frame, "Documents")?;
    let cursor = background(&frame, "Home")?;
    assert_ne!(cursor, resting, "the cursor starts at the first place");

    app.press("down");
    app.press("down");
    app.press("down");
    let frame = app.render();
    assert_eq!(background(&frame, "Documents")?, cursor, "down moves the cursor surface");
    assert_ne!(background(&frame, "Home")?, cursor, "the old cursor row rests again");

    app.press("enter");
    app.advance(Duration::from_millis(2600));
    let frame = app.render();
    assert!(frame.row(0).contains("Documents"), "enter opens the cursor place:\n{}", frame.text());
    assert!(frame.text().contains("0 selected"), "the listing loads:\n{}", frame.text());

    app.press("right");
    app.press("shift+down");
    let frame = app.render();
    assert!(
        frame.text().contains("2 selected"),
        "right returns focus to the files: shift+down extends the grid:\n{}",
        frame.text()
    );
    assert_ne!(background(&frame, "Downloads")?, cursor, "the sidebar cursor is cleared on leave");
    Ok(())
}

#[test]
fn shift_arrows_move_the_cursor_without_touching_the_grid_selection() -> TestResult {
    let tree = TempTree::new("shift")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("tab");
    let cursor = background(&app.render(), "Home")?;
    app.press("shift+down");
    app.press("shift+down");
    app.press("shift+down");
    let frame = app.render();
    assert_eq!(background(&frame, "Documents")?, cursor, "shift+down steers the sidebar cursor");
    assert!(frame.text().contains("0 selected"), "no grid selection leaks:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_yazi_preset_steers_the_cursor_with_j_and_k() -> TestResult {
    let tree = TempTree::new("yazi")?;
    tree.write_sources()?;
    let config = tree.config("[keys]\npreset = \"yazi\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    app.press("tab");
    let cursor = background(&app.render(), "Home")?;
    app.press("j");
    app.press("j");
    app.press("j");
    assert_eq!(background(&app.render(), "Documents")?, cursor, "j moves the cursor down");
    app.press("k");
    app.press("k");
    app.press("k");
    assert_eq!(background(&app.render(), "Home")?, cursor, "k moves the cursor up");
    Ok(())
}

#[test]
fn ctrl_r_reloads_the_place_sources() -> TestResult {
    let tree = TempTree::new("reload")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);
    assert!(!app.render().text().contains("later"));

    TempTree::dir(&tree.home, "later")?;
    tree.write_bookmark("later", "later")?;
    app.press("ctrl+shift+r");
    app.advance(Duration::from_millis(220));

    let text = app.render().text();
    assert!(text.contains("later"), "the new bookmark appears after reload:\n{text}");
    assert!(text.contains("Places reloaded"), "the reload is announced:\n{text}");
    Ok(())
}

#[test]
fn section_titles_replace_dividers() -> TestResult {
    let tree = TempTree::new("titles")?;
    tree.write_sources()?;
    let config = tree.config("[sidebar]\nsection-titles = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    let frame = app.render();
    let text = frame.text();
    for title in ["Places", "Folders", "Bookmarks", "Devices"] {
        assert!(text.contains(title), "the {title} group is named:\n{text}");
    }
    let sidebar_row = frame.row(1);
    assert!(!sidebar_row.contains('~'), "titles mode drops the divider:\n{text}");
    Ok(())
}

#[test]
fn section_title_position_moves_the_titles() -> TestResult {
    let tree = TempTree::new("title-position")?;
    tree.write_sources()?;

    let left_config = tree.config("[sidebar]\nsection-titles = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &left_config)?;
    let (x, _) = find(&app.render(), "Places")?;
    assert_eq!(x, 1, "titles default to the left edge with one cell of breathing room");

    let middle_config = tree.config("[sidebar]\nsection-titles = true\nsection-title-position = \"middle\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &middle_config)?;
    let (x, _) = find(&app.render(), "Places")?;
    assert_eq!(x, 9, "middle centers the title across the 22-cell inner width");

    let right_config = tree.config("[sidebar]\nsection-titles = true\nsection-title-position = \"right\"\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &right_config)?;
    let (x, _) = find(&app.render(), "Places")?;
    assert_eq!(x, 17, "right keeps one cell of breathing room at the right edge");
    Ok(())
}

#[test]
fn visibility_flags_hide_their_groups() -> TestResult {
    let tree = TempTree::new("visibility")?;
    tree.write_sources()?;
    let config = tree.config("[sidebar]\nshow-user-dirs = false\nshow-bookmarks = false\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    let text = app.render().text();
    assert!(text.contains("Home"), "Home stays:\n{text}");
    assert!(text.contains("This Device"), "devices stay:\n{text}");
    assert!(!text.contains("Documents"), "user dirs are hidden:\n{text}");
    assert!(!text.contains("proj"), "bookmarks are hidden:\n{text}");
    Ok(())
}

#[test]
fn the_settings_bookmarks_toggle_applies_live_and_saves() -> TestResult {
    let tree = TempTree::new("settings-toggle")?;
    tree.write_sources()?;
    let config = tree.config("")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;
    assert!(app.render().text().contains("proj"));

    // Open Settings, move to the Sidebar category, then to the Bookmarks row.
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("right");
    app.press("escape");

    let text = app.render().text();
    assert!(!text.contains("proj"), "the bookmark group hides live:\n{text}");
    assert!(text.contains("Home"), "the rest of the sidebar stays:\n{text}");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read_to_string(&config)
            .is_ok_and(|saved| saved.contains("show-bookmarks = false"))),
        "the toggle was saved:\n{}",
        fs::read_to_string(&config)?
    );
    Ok(())
}

#[test]
fn a_narrow_viewport_hides_the_sidebar_and_repairs_focus() -> TestResult {
    let tree = TempTree::new("narrow")?;
    tree.write_sources()?;
    fs::write(tree.root.join("a.txt"), b"a")?;
    fs::write(tree.root.join("b.txt"), b"b")?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("tab");
    app.resize(50, 20);

    let frame = app.render();
    let text = frame.text();
    assert!(!text.contains("This Device"), "the sidebar is hidden:\n{text}");
    assert!(!text.contains("Home"), "the brand and places hide with the sidebar:\n{text}");
    app.press("down");
    assert!(app.render().text().contains("1 selected"), "focus repaired to the files: down selects a grid entry");
    Ok(())
}

#[test]
fn the_cursor_scrolls_into_view_on_a_short_terminal() -> TestResult {
    let tree = TempTree::new("scroll")?;
    tree.write_sources()?;
    for index in 0..20 {
        let name = format!("extra{index}");
        TempTree::dir(&tree.home, &name)?;
        tree.write_bookmark(&name, &name)?;
    }
    let app = TestApp::new(120, 12);
    let _shell = build(&app, &tree);
    assert!(find(&app.render(), "extra19").is_err(), "the last bookmark starts off screen");

    app.press("tab");
    app.press("end");

    let frame = app.render();
    assert!(find(&frame, "extra19").is_ok(), "end scrolls the cursor into view:\n{}", frame.text());
    Ok(())
}

#[test]
fn the_sidebar_width_setting_resizes_rows_and_truncates_labels() -> TestResult {
    let tree = TempTree::new("width")?;
    tree.write_sources()?;
    TempTree::dir(&tree.home, "long-name")?;
    tree.write_bookmark("long-name", "a-very-long-bookmark-label")?;

    let narrow_config = tree.config("[sidebar]\nsidebar-width = 12\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &narrow_config)?;
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("a-ver…"), "the label truncates into the 12-cell sidebar minus the scrollbar:\n{text}");
    assert!(!text.contains("a-very-long-bookmark-label"), "the full label cannot fit:\n{text}");
    let (crumb_x, _) = find(&frame, "Root")?;
    assert_eq!(crumb_x, 22, "the crumbs start after the 12-cell sidebar, padding, nav buttons, and the base icon");

    let wide_config = tree.config("[sidebar]\nsidebar-width = 48\n")?;
    let wide = TestApp::new(120, 24);
    let _wide_shell = build_config(&wide, &tree, &wide_config)?;
    let frame = wide.render();
    assert!(frame.text().contains("a-very-long-bookmark-label"), "the wide sidebar fits the label");
    let (crumb_x, _) = find(&frame, "Root")?;
    assert_eq!(crumb_x, 58, "the crumbs start after the 48-cell sidebar, padding, nav buttons, and the base icon");
    Ok(())
}

#[test]
fn recent_starred_and_trash_places_render_and_open() -> TestResult {
    let tree = TempTree::new("virtual")?;
    tree.write_sources()?;
    let data_home = tree.home.join(".local/share");
    let state_home = tree.home.join(".local/state");
    fs::create_dir_all(&data_home)?;
    fs::create_dir_all(state_home.join("tfm"))?;
    let recent_file = tree.home.join("recent.txt");
    fs::write(&recent_file, b"recent")?;
    let starred_file = tree.home.join("starred.txt");
    fs::write(&starred_file, b"starred")?;
    fs::write(
        data_home.join("recently-used.xbel"),
        format!("<xbel><bookmark href=\"file://{}\" modified=\"2026-11-20T10:00:00Z\"/></xbel>", recent_file.display()),
    )?;
    fs::write(state_home.join("tfm/starred.list"), format!("{}\n", starred_file.display()))?;
    let trash_files = data_home.join("Trash/files");
    fs::create_dir_all(&trash_files)?;
    fs::write(trash_files.join("trashed.txt"), b"trashed")?;

    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);
    let text = app.render().text();
    for label in ["Recent", "Starred", "Trash"] {
        assert!(text.contains(label), "the {label} place renders:\n{text}");
    }

    let (x, y) = find_sidebar(&app.render(), "Recent")?;
    let settled = shell.settled_count();
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "recent loads");
    app.advance(Duration::from_millis(2600));
    let frame = app.render();
    let text = frame.text();
    assert!(frame.row(0).contains("Recent"), "the directory bar shows the Recent crumb:\n{text}");
    assert!(text.contains("recent.txt"), "the recent listing loads from the xbel:\n{text}");
    assert!(text.contains("0 selected"), "the listing counts:\n{text}");

    // A virtual place has no filesystem parent; backspace goes home.
    app.press("right");
    let settled = shell.settled_count();
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "home loads");
    let frame = app.render();
    assert!(frame.row(0).contains("Home"), "backspace from recent goes home:\n{}", frame.text());

    let (x, y) = find_sidebar(&app.render(), "Starred")?;
    let settled = shell.settled_count();
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "starred loads");
    let frame = app.render();
    assert!(frame.row(0).contains("Starred"), "the Starred crumb shows:\n{}", frame.text());
    assert!(frame.text().contains("starred.txt"), "the starred listing loads:\n{}", frame.text());

    let (x, y) = find_sidebar(&app.render(), "Trash")?;
    let settled = shell.settled_count();
    app.click(x, y);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "trash loads");
    let frame = app.render();
    let text = frame.text();
    assert!(frame.row(0).contains("Trash"), "trash opens its files dir:\n{text}");
    assert!(text.contains("trashed.txt"), "the trash listing loads:\n{text}");
    Ok(())
}

#[test]
fn hiding_recent_starred_or_trash_drops_only_those_rows() -> TestResult {
    let tree = TempTree::new("virtual-visibility")?;
    tree.write_sources()?;
    let trash_files = tree.home.join(".local/share/Trash/files");
    fs::create_dir_all(&trash_files)?;
    let config = tree.config("[sidebar]\nshow-recent = false\nshow-trash = false\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;

    let text = app.render().text();
    assert!(!text.contains("Recent"), "Recent hides:\n{text}");
    assert!(!text.contains("Trash"), "Trash hides:\n{text}");
    assert!(text.contains("Starred"), "Starred stays:\n{text}");
    assert!(text.contains("Home"), "Home stays:\n{text}");
    Ok(())
}

#[test]
fn an_absent_trash_directory_paints_no_trash_row() -> TestResult {
    let tree = TempTree::new("no-trash")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);
    let text = app.render().text();
    assert!(text.contains("Recent"), "Recent still renders:\n{text}");
    assert!(!text.contains("Trash"), "no trash dir, no trash row:\n{text}");
    Ok(())
}

#[test]
fn the_title_position_changes_live_from_settings() -> TestResult {
    let tree = TempTree::new("title-live")?;
    tree.write_sources()?;
    let config = tree.config("[sidebar]\nsection-titles = true\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;
    let (x, _) = find(&app.render(), "Places")?;
    assert_eq!(x, 1, "starts left");

    // Settings -> Sidebar category -> Title position row.
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("enter");
    for _ in 0..12 {
        app.press("down");
    }
    app.press("right");
    app.press("escape");

    let (x, _) = find(&app.render(), "Places")?;
    assert_eq!(x, 9, "the position change applies live without a restart");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read_to_string(&config)
            .is_ok_and(|saved| saved.contains("section-title-position = \"middle\""))),
        "the change was saved:\n{}",
        fs::read_to_string(&config)?
    );
    Ok(())
}

#[test]
fn the_cursor_scrolls_into_view_with_two_row_titles() -> TestResult {
    let tree = TempTree::new("scroll-titles")?;
    tree.write_sources()?;
    for index in 0..20 {
        let name = format!("extra{index}");
        TempTree::dir(&tree.home, &name)?;
        tree.write_bookmark(&name, &name)?;
    }
    let config = tree.config("[sidebar]\nsection-titles = true\n")?;
    let app = TestApp::new(120, 12);
    let _shell = build_config(&app, &tree, &config)?;
    assert!(find(&app.render(), "extra19").is_err(), "the last bookmark starts off screen");

    app.press("tab");
    app.press("end");

    let frame = app.render();
    assert!(find(&frame, "extra19").is_ok(), "end scrolls past the two-row titles:\n{}", frame.text());
    Ok(())
}

#[test]
fn reset_restores_the_sidebar_keys() -> TestResult {
    let tree = TempTree::new("reset-sidebar")?;
    tree.write_sources()?;
    let config = tree.config("[sidebar]\nsidebar-width = 30\nsection-titles = true\nshow-recent = false\n")?;
    let app = TestApp::new(120, 24);
    let _shell = build_config(&app, &tree, &config)?;
    let text = app.render().text();
    assert!(!text.contains("Recent"), "the tweaked config hides Recent:\n{text}");

    // Settings -> Advanced category -> Reset row.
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
    app.press("enter");
    app.press("escape");

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Recent"), "reset brings Recent back:\n{text}");
    assert!(text.contains('~'), "reset brings the dividers back:\n{text}");
    let (crumb_x, _) = find(&frame, "Root")?;
    assert_eq!(crumb_x, 34, "reset restores the 24-cell width");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read_to_string(&config)
            .is_ok_and(|saved| saved.contains("show-recent = true") && saved.contains("sidebar-width = 24"))),
        "the reset was saved:\n{}",
        fs::read_to_string(&config)?
    );
    Ok(())
}

#[test]
fn a_live_theme_change_recolors_the_sidebar_rows() -> TestResult {
    let tree = TempTree::new("theme")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let shell = build(&app, &tree);
    let before = background(&app.render(), "Home")?;

    let settings = tfm::theme::ThemeSettings::new(
        tfm::theme::ThemeName::parse("github")?,
        tfm::theme::ThemeMode::Dark,
        tfm::theme::ThemeOverrides::default(),
    );
    shell.set_theme(&settings)?;

    let frame = app.render();
    let after = background(&frame, "Home")?;
    assert_ne!(after, before, "the resting row surface follows the new theme");
    assert_eq!(after, OpenColor::rgb(0x01, 0x04, 0x09), "github sidebar surface");
    let (x, y) = find_sidebar(&frame, "Home")?;
    let cell = frame.cell(u32::from(x), u32::from(y)).ok_or_else(|| io::Error::other("cell"))?;
    assert_eq!(cell.fg, OpenColor::rgb(0xc9, 0xd1, 0xd9), "the label follows the sidebar text role");
    Ok(())
}

#[test]
fn alt_home_uses_the_injected_home() -> TestResult {
    let tree = TempTree::new("alt-home")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    app.press("alt+home");

    let frame = app.render();
    assert!(frame.row(0).contains("Home"), "alt+home opens the injected home:\n{}", frame.text());
    Ok(())
}

#[test]
fn hover_paints_the_place_row() -> TestResult {
    let tree = TempTree::new("hover")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    let frame = app.render();
    let resting = background(&frame, "Documents")?;
    let (x, y) = find(&frame, "Documents")?;
    app.hover(x, y);
    let hovered = background(&app.render(), "Documents")?;
    assert_ne!(hovered, resting, "hover paints a surface");

    app.hover(60, 12);
    assert_eq!(background(&app.render(), "Documents")?, resting, "leaving restores the row");
    Ok(())
}

#[test]
fn a_reload_keeps_the_cursor_on_its_place_identity() -> TestResult {
    let tree = TempTree::new("rebuild")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    // Put the cursor on This Device, then add a bookmark before it so its
    // index shifts. The cursor surface must follow the place, not the index.
    app.press("tab");
    app.press("end");
    let device_cursor = background(&app.render(), "This Device")?;

    TempTree::dir(&tree.home, "later")?;
    tree.write_bookmark("later", "later")?;
    app.press("ctrl+shift+r");

    let frame = app.render();
    assert!(frame.text().contains("later"), "the reload picked up the bookmark:\n{}", frame.text());
    assert_eq!(background(&frame, "This Device")?, device_cursor, "the cursor followed the place identity");
    assert_ne!(background(&frame, "Home")?, device_cursor, "the cursor did not fall back to the first row");
    Ok(())
}

#[test]
fn show_free_space_defaults_off_and_hides_the_sidebar_label() -> TestResult {
    let tree = TempTree::new("hide-free")?;
    tree.write_sources()?;
    let config = tree.config("[sidebar]\nsidebar-width = 40\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    support::no_open();
    let app = TestApp::new(120, 24);
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            loaded: Some(&loaded),
            places: Some(tree.places()),
            devices_probe: Some(true),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);
    // Give the device probe worker time to settle so a stray free-space label
    // would show here if the setting failed to gate it.
    for _ in 0..40 {
        app.advance(Duration::from_millis(5));
        let _ = app.render();
        std::thread::sleep(Duration::from_millis(2));
    }
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("This Device"), "the device row stays:\n{text}");
    assert!(!text.contains(" free"), "no free-space label paints:\n{text}");
    Ok(())
}

#[test]
fn switching_size_units_repaints_sidebar_and_list_sizes_live() -> TestResult {
    let tree = TempTree::new("size-units-live")?;
    tree.write_sources()?;
    fs::write(tree.root.join("sample.bin"), vec![b'x'; 2048])?;
    let config = tree.config(
        "[appearance]\nsize-units = \"compact\"\n[file-view]\nview = \"list\"\n[sidebar]\nsidebar-width = 40\nshow-free-space = true\n",
    )?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let root_free = tfm::sys::stat::free_space(std::path::Path::new("/"))?;
    let compact_free = format!("{} free", tfm::text::format_size(root_free, tfm::config::SizeUnits::Compact));
    let binary_free = format!("{} free", tfm::text::format_size(root_free, tfm::config::SizeUnits::Binary));
    support::no_open();
    let app = TestApp::new(120, 24);
    let shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions {
            loaded: Some(&loaded),
            places: Some(tree.places()),
            devices_probe: Some(true),
            ..Default::default()
        },
    );
    settle_listing(&app, &shell);
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            let text = app.render().text();
            text.contains("2.0K") && (text.contains(" free") || text.contains(&compact_free))
        }),
        "the compact list size and free space render:\n{}",
        app.render().text()
    );
    let compact_frame = app.render();
    assert!(compact_frame.text().contains("2.0K"), "the list uses compact units:\n{}", compact_frame.text());

    fs::write(
        &config,
        "[appearance]\nsize-units = \"binary\"\n[file-view]\nview = \"list\"\n[sidebar]\nsidebar-width = 40\nshow-free-space = true\n",
    )?;
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(200));
            let text = app.render().text();
            text.contains("2.0 KiB") && text.contains(&binary_free)
        }),
        "the binary size and free space repaint live:\n{}",
        app.render().text()
    );
    let binary_frame = app.render();
    let text = binary_frame.text();
    assert!(text.contains("2.0 KiB"), "the list uses binary units:\n{text}");
    assert!(text.contains(&binary_free), "the sidebar uses binary free space:\n{text}");
    if compact_free != binary_free {
        assert!(!text.contains(&compact_free), "the old sidebar free-space format is gone:\n{text}");
    }
    Ok(())
}

#[test]
fn a_reload_that_drops_the_cursor_place_repairs_and_announces() -> TestResult {
    let tree = TempTree::new("repair")?;
    tree.write_sources()?;
    let app = TestApp::new(120, 24);
    let _shell = build(&app, &tree);

    // Cursor onto the proj bookmark: Home, Recent, Starred, Documents,
    // Downloads, proj.
    app.press("tab");
    for _ in 0..5 {
        app.press("down");
    }
    let cursor = background(&app.render(), "proj")?;

    fs::remove_dir_all(tree.home.join("projects"))?;
    app.press("ctrl+shift+r");
    app.advance(Duration::from_millis(220));

    let frame = app.render();
    let text = frame.text();
    assert!(!text.contains("proj"), "the vanished bookmark is gone:\n{text}");
    assert!(
        text.contains("Can't open the selected place") && text.contains("longer available."),
        "the repair is announced:\n{text}"
    );
    assert_eq!(background(&frame, "Home")?, cursor, "the cursor repaired to the first place");
    Ok(())
}
