//! Right-click selection, menu opening, and Settings category coverage.
#![allow(clippy::panic, reason = "test helpers report a missing cell directly")]

use opentui::input::{MouseButton, MouseEventKind};
use opentui::testing::TestApp;
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::config::{BrowserSettings, Config, ConfigLocation, ConfigOrigin, LoadedConfig, UiSettings};
use tfm::icons::IconSettings;
use tfm::keys::config::KeyConfig;
use tfm::launch::Target;
use tfm::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

mod support;

static NEXT: AtomicU64 = AtomicU64::new(0);
type TestResult = Result<(), Box<dyn Error>>;

struct Tree {
    root: PathBuf,
    home: PathBuf,
}

impl Tree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-context-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-context-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        fs::write(root.join("alpha.txt"), b"alpha")?;
        fs::write(root.join("beta.txt"), b"beta")?;
        Ok(Self { root, home })
    }

    fn loaded(&self) -> LoadedConfig {
        LoadedConfig {
            config: Config {
                browser: BrowserSettings::default(),
                behavior: tfm::config::BehaviorSettings::default(),
                preview: tfm::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                theme: ThemeSettings::new(ThemeName::default(), ThemeMode::Dark, ThemeOverrides::default()),
                ui: UiSettings::new(
                    tfm::config::UiStyle::Solid,
                    tfm::config::TransparentBg::Off,
                    tfm::config::ThumbnailFit::Fit,
                ),
                sidebar: tfm::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                status_bar: tfm::config::StatusBarSettings::default(),
                advanced: tfm::config::AdvancedSettings::default(),
                performance: tfm::config::PerformanceSettings::default(),
                notifications: tfm::config::NotificationSettings::default(),
                context_menu: {
                    let mut c = tfm::config::ContextMenuSettings::default();
                    c.set_enabled(true);
                    c
                },
            },
            location: ConfigLocation { path: self.home.join("config.toml"), origin: ConfigOrigin::Default },
            warnings: Vec::new(),
        }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: true }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn wait(app: &TestApp, needle: &str) -> bool {
    app.wait_until(Duration::from_secs(5), || app.render().text().contains(needle))
}

fn build(app: &TestApp, tree: &Tree) -> tfm::shell::ShellHandle {
    support::no_open();
    let loaded = tree.loaded();
    tfm::shell::build_with_loaded_config_and_places(app, &tree.target(), &loaded, Some(tree.places()))
}

#[test]
fn right_click_opens_an_anchored_menu_and_escape_closes_it() -> TestResult {
    let tree = Tree::new("open")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    let x = 30;
    app.mouse(MouseEventKind::Down(MouseButton::Right), x, 3);
    assert!(wait(&app, "Copy"), "the menu opens on the pointer");
    assert!(!app.render().text().contains("Customize this menu..."), "the customize row stays off by default");
    app.press("escape");
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("Move to Trash"));
    Ok(())
}

#[test]
fn a_disabled_right_click_changes_nothing() -> TestResult {
    let tree = Tree::new("disabled")?;
    let app = TestApp::new(100, 30);
    support::no_open();
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_enabled(false);
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("down");
    app.advance(Duration::from_millis(80));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(120));
    let text = app.render().text();
    assert!(!text.contains("Copy"), "no menu row appears:\n{text}");
    assert!(text.contains("1 selected"), "the right click does not re-select:\n{text}");
    Ok(())
}

#[test]
fn right_click_on_a_selected_member_keeps_the_selection() -> TestResult {
    let tree = Tree::new("selected")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+a");
    app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    let _ = wait(&app, "Copy");
    assert!(wait(&app, "Copy 2 items"), "the labels show the count");
    Ok(())
}

/// Whether either icon cell before one menu row label is painted.
///
/// The row icon is two cells wide with one gap before the label, so the icon
/// sits at `label_column - 2` and `label_column - 3`. A pending raster leaves
/// those cells blank, so any symbol there proves a presentation arrived.
fn menu_icon_present(app: &TestApp, label: &str) -> bool {
    let frame = app.render();
    let text = frame.text();
    let Some(row) = text.lines().position(|line| line.contains(label)) else {
        return false;
    };
    let Some(source) = text.lines().nth(row) else {
        return false;
    };
    let Some(byte) = source.find(label) else {
        return false;
    };
    let column = u16::try_from(source[..byte].chars().count()).unwrap_or(0);
    let row = u16::try_from(row).unwrap_or(0);
    [3_u16, 2].into_iter().any(|offset| {
        frame
            .cell(u32::from(column.saturating_sub(offset)), u32::from(row))
            .is_some_and(|cell| !cell.symbol.trim().is_empty())
    })
}

#[test]
fn a_settled_menu_raster_reaches_its_slot() -> TestResult {
    let tree = Tree::new("menu-icons")?;
    let app = TestApp::new(100, 30);
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_show_icons(true);
    support::no_open();
    let _shell = tfm::shell::build_with_loaded_config_and_places(&app, &tree.target(), &loaded, Some(tree.places()));
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    // The anchored menu is not one of the surfaces the raster settle repaints
    // by default, so only its own re-sync can fill the slot.
    assert!(
        app.wait_until(Duration::from_secs(5), || menu_icon_present(&app, "Copy")),
        "the settled menu raster reaches its slot:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn the_settings_category_shows_the_tabs() -> TestResult {
    let tree = Tree::new("settings")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    let text = app.render().text();
    assert!(text.contains("Choose a surface"), "the category help shows:\n{text}");
    assert!(text.contains("Layout"), "the Layout tab shows:\n{text}");
    assert!(text.contains("Extras"), "the Extras tab shows:\n{text}");
    Ok(())
}

#[test]
fn the_empty_background_menu_offers_creation() -> TestResult {
    let tree = Tree::new("empty")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    assert!(wait(&app, "New File"), "the background menu opens");
    let text = app.render().text();
    assert!(text.contains("New Folder"), "{text}");
    assert!(text.contains("Select All"), "{text}");
    Ok(())
}

#[test]
fn a_sidebar_place_menu_hides_trash_rows() -> TestResult {
    let tree = Tree::new("sidebar")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 10, 1);
    let _ = wait(&app, "Open");
    let text = app.render().text();
    assert!(text.contains("Paste"), "{text}");
    assert!(!text.contains("Empty Trash"), "{text}");
    assert!(!text.contains("Mount"), "{text}");
    Ok(())
}

#[test]
fn a_second_right_click_on_the_same_anchor_toggles_closed() -> TestResult {
    let tree = Tree::new("toggle")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("Move to Trash"));
    Ok(())
}

#[test]
fn a_right_click_elsewhere_retargets_the_menu() -> TestResult {
    let tree = Tree::new("retarget")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    assert!(wait(&app, "New File"), "the menu retargets to the background");
    Ok(())
}

fn cell_of(app: &TestApp, needle: &str) -> (u16, u16) {
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let source = text.lines().nth(line).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let byte = source.find(needle).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    (u16::try_from(source[..byte].chars().count()).unwrap_or(0), u16::try_from(line).unwrap_or(0))
}

fn right_click_text(app: &TestApp, needle: &str) {
    let (column, row) = cell_of(app, needle);
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 2, row);
}

#[test]
fn a_right_click_on_a_menu_row_runs_it() -> TestResult {
    let tree = Tree::new("row")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    right_click_text(&app, "Copy");
    app.advance(Duration::from_millis(80));
    assert!(!app.render().text().contains("Move to Trash"), "the menu closes");
    assert!(wait(&app, "1 item copied"), "the row ran");
    Ok(())
}

#[test]
fn right_clicking_the_background_keeps_the_selection() -> TestResult {
    let tree = Tree::new("keep")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+a");
    app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    assert!(wait(&app, "New File"), "the background menu opens");
    assert!(app.render().text().contains("2 selected"), "the selection survives");
    Ok(())
}

#[test]
fn a_left_click_outside_the_menu_also_acts() -> TestResult {
    let tree = Tree::new("through")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    app.click(5, 1);
    app.advance(Duration::from_millis(120));
    let first = app.render().text().lines().next().unwrap_or_default().to_owned();
    assert!(first.contains("Home"), "the Home place opened: {first}");
    Ok(())
}

#[test]
fn a_right_click_cancels_an_inline_rename() -> TestResult {
    let tree = Tree::new("cancel-edit")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.click(30, 3);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains('▏'), "the editor opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    assert!(!app.render().text().contains('▏'), "the editor is gone");
    Ok(())
}

#[test]
fn a_right_click_on_the_sort_control_retargets_to_the_popup() -> TestResult {
    let tree = Tree::new("sort")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    // The sort control is the second icon cluster in from the right edge.
    app.mouse(MouseEventKind::Down(MouseButton::Right), 94, 0);
    assert!(wait(&app, "Modified"), "the sort popup opens");
    assert!(!app.render().text().contains("New File"), "the file menu is gone");
    Ok(())
}

#[test]
fn a_folder_menu_offers_paste() -> TestResult {
    let tree = Tree::new("paste")?;
    fs::create_dir_all(tree.root.join("folder"))?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "folder"), "the listing settles");
    let (column, row) = cell_of(&app, "folder");
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 1, row);
    assert!(wait(&app, "Open"), "the menu opens");
    let text = app.render().text();
    assert!(text.contains("Paste"), "{text}");
    assert!(!text.contains("into folder"), "{text}");
    Ok(())
}

fn click_text(app: &TestApp, needle: &str) {
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let source = text.lines().nth(line).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let byte = source.find(needle).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let column = source[..byte].chars().count();
    app.click(u16::try_from(column).unwrap_or(0) + 2, u16::try_from(line).unwrap_or(0));
}

#[test]
fn toggling_row_options_remounts_the_next_menu() -> TestResult {
    let tree = Tree::new("remount")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.advance(Duration::from_millis(30));
    app.press("down");
    app.advance(Duration::from_millis(30));
    app.press("enter");
    app.advance(Duration::from_millis(60));
    for _ in 0..7 {
        app.press("down");
        app.advance(Duration::from_millis(20));
    }
    app.press("enter");
    app.advance(Duration::from_millis(60));
    assert!(wait(&app, "Layout"), "the page opens");
    click_text(&app, "Extras");
    app.advance(Duration::from_millis(60));
    assert!(wait(&app, "Show icons in menus"), "the Extras tab opens");
    click_text(&app, "Show icons in menus");
    app.press("enter");
    app.advance(Duration::from_millis(60));
    // Shortcut hints start off, so turn them on to prove the remount follows
    // the toggle, then off again for the assertion below.
    click_text(&app, "Show shortcut hints");
    app.press("enter");
    app.advance(Duration::from_millis(60));
    click_text(&app, "Show shortcut hints");
    app.press("enter");
    app.press("escape");
    app.advance(Duration::from_millis(80));
    let _ = app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(100));
    assert!(wait(&app, "Move to Trash"), "the menu reopens");
    let text = app.render().text();
    assert!(!text.contains("ctrl+c"), "shortcut hints remount off:\n{text}");
    assert!(text.contains("Move to Trash"), "the row fits without stale icon space:\n{text}");
    Ok(())
}
