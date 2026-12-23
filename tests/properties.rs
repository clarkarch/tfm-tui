//! Properties dialog wiring: the key route, the menu row, the permission
//! popup, the star write, and Escape.
#![allow(clippy::panic, reason = "test helpers report a missing cell directly")]

use opentui::input::MouseButton;
use opentui::testing::TestApp;
use std::error::Error;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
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
        let root = std::env::temp_dir().join(format!("tfm-props-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-props-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        fs::create_dir_all(home.join(".local").join("state"))?;
        fs::write(root.join("alpha.txt"), b"alpha")?;
        fs::write(root.join("beta.txt"), b"beta")?;
        fs::create_dir_all(root.join("zeta"))?;
        Ok(Self { root, home })
    }

    fn loaded(&self) -> LoadedConfig {
        LoadedConfig {
            config: Config {
                browser: BrowserSettings::default(),
                behavior: tfm::config::BehaviorSettings::default(),
                preview: tfm::config::PreviewSettings::default(),
                terminal: tfm::config::TerminalSettings::default(),
                keys: KeyConfig::default(),
                theme: ThemeSettings::new(ThemeName::default(), ThemeMode::Dark, ThemeOverrides::default()),
                ui: UiSettings::new(tfm::config::UiStyle::Solid, tfm::config::TransparentBg::Off),
                sidebar: tfm::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                status_bar: tfm::config::StatusBarSettings::default(),
                advanced: tfm::config::AdvancedSettings::default(),
                performance: tfm::config::PerformanceSettings::default(),
                notifications: tfm::config::NotificationSettings::default(),
                animations: tfm::config::AnimationSettings::default(),
                context_menu: tfm::config::ContextMenuSettings::default(),
                fun: tfm::config::FunSettings::default(),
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
    tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    )
}

fn cell_of(app: &TestApp, needle: &str) -> (u16, u16) {
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let source = text.lines().nth(line).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let byte = source.find(needle).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    (u16::try_from(source[..byte].chars().count()).unwrap_or(0), u16::try_from(line).unwrap_or(0))
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).map_or(0, |metadata| metadata.permissions().mode() & 0o7777)
}

fn focus(app: &TestApp, name: &str) {
    let (column, row) = cell_of(app, name);
    app.click(column + 1, row);
    app.advance(Duration::from_millis(30));
    app.render();
}

#[test]
fn alt_enter_opens_the_dialog_on_the_focused_file() -> TestResult {
    let tree = Tree::new("open")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    focus(&app, "alpha.txt");
    app.press("alt+enter");
    assert!(wait(&app, "Properties"), "the dialog opens:\n{}", app.render().text());
    assert!(wait(&app, "modified"), "the facts land:\n{}", app.render().text());
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert!(!app.render().text().contains("Properties"), "escape closes the dialog");
    Ok(())
}

#[test]
fn alt_enter_without_a_focus_toasts() -> TestResult {
    let tree = Tree::new("none")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("alt+enter");
    let noticed = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        app.render().text().contains("Select a file or folder first.")
    });
    assert!(noticed, "the toast shows:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_multi_selection_names_the_count() -> TestResult {
    let tree = Tree::new("multi")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    focus(&app, "alpha.txt");
    app.press("shift+down");
    app.press("alt+enter");
    assert!(wait(&app, "items selected"), "the dialog opens:\n{}", app.render().text());
    Ok(())
}

#[test]
fn the_menu_properties_row_opens_the_dialog() -> TestResult {
    let tree = Tree::new("row")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    let (column, row) = cell_of(&app, "alpha.txt");
    app.mouse(opentui::input::MouseEventKind::Down(MouseButton::Right), column + 1, row);
    assert!(wait(&app, "Properties"), "the menu opens:\n{}", app.render().text());
    let (row_column, row_row) = cell_of(&app, "Properties");
    app.click(row_column + 2, row_row);
    assert!(wait(&app, "modified"), "the dialog opens:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_background_properties_row_targets_the_directory() -> TestResult {
    let tree = Tree::new("background")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(opentui::input::MouseEventKind::Down(MouseButton::Right), 60, 20);
    assert!(wait(&app, "Properties"), "the menu opens:\n{}", app.render().text());
    let (row_column, row_row) = cell_of(&app, "Properties");
    app.click(row_column + 2, row_row);
    assert!(wait(&app, "inode/directory"), "the folder facts land:\n{}", app.render().text());
    assert!(wait(&app, "type"), "the metadata rows paint:\n{}", app.render().text());
    Ok(())
}

#[test]
fn the_class_popup_writes_the_mode_through_a_re_read() -> TestResult {
    let tree = Tree::new("chmod")?;
    let path = tree.root.join("alpha.txt");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    let app = TestApp::new(100, 34);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    focus(&app, "alpha.txt");
    app.press("alt+enter");
    assert!(wait(&app, "modified"), "the dialog opens:\n{}", app.render().text());
    for _ in 0..3 {
        app.press("down");
    }
    app.press("enter");
    assert!(wait(&app, "read & write"), "the popup opens:\n{}", app.render().text());
    app.press("up");
    app.press("enter");
    let changed = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        mode_of(&path) == 0o647
    });
    assert!(changed, "the mode is written, found {:o}:\n{}", mode_of(&path), app.render().text());
    Ok(())
}

#[test]
fn escape_closes_the_popup_before_the_dialog() -> TestResult {
    let tree = Tree::new("escape")?;
    let app = TestApp::new(100, 34);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    focus(&app, "alpha.txt");
    app.press("alt+enter");
    assert!(wait(&app, "modified"), "the dialog opens:\n{}", app.render().text());
    for _ in 0..3 {
        app.press("down");
    }
    app.press("enter");
    assert!(wait(&app, "read & write"), "the popup opens:\n{}", app.render().text());
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert!(!app.render().text().contains("read & write"), "escape closes the popup");
    assert!(app.render().text().contains("Properties"), "the dialog stays up");
    Ok(())
}

#[test]
fn the_star_row_writes_the_store() -> TestResult {
    let tree = Tree::new("star")?;
    let app = TestApp::new(100, 34);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    focus(&app, "alpha.txt");
    app.press("alt+enter");
    assert!(wait(&app, "modified"), "the dialog opens:\n{}", app.render().text());
    app.press("enter");
    let store = tree.home.join(".local").join("state").join("tfm").join("starred.list");
    let written = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        fs::read_to_string(&store).is_ok_and(|text| text.contains("alpha.txt"))
    });
    assert!(written, "the star store holds the path:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_folder_dialog_has_no_mime_rows_but_does_have_permissions() -> TestResult {
    let tree = Tree::new("folder")?;
    let app = TestApp::new(100, 34);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "zeta"), "the listing settles");
    focus(&app, "zeta");
    app.press("alt+enter");
    assert!(wait(&app, "read, write, enter"), "the owner triad paints:\n{}", app.render().text());
    assert!(!app.render().text().contains("execute as program"), "a folder hides the execute row");
    Ok(())
}

#[test]
fn the_bookmark_row_writes_the_store_and_reloads_places() -> TestResult {
    let tree = Tree::new("bookmark")?;
    let app = TestApp::new(100, 34);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "zeta"), "the listing settles");
    focus(&app, "zeta");
    app.press("alt+enter");
    assert!(wait(&app, "modified"), "the dialog opens:\n{}", app.render().text());
    app.press("enter");
    let store = tree.home.join(".config").join("gtk-3.0").join("bookmarks");
    let written = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        fs::read_to_string(&store).is_ok_and(|text| text.contains("zeta"))
    });
    assert!(written, "the bookmark store holds the path:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_failed_star_write_reports_instead_of_losing_it() -> TestResult {
    let tree = Tree::new("star-fail")?;
    let app = TestApp::new(100, 34);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    focus(&app, "alpha.txt");
    app.press("alt+enter");
    assert!(wait(&app, "modified"), "the dialog opens:\n{}", app.render().text());
    // A file where the star store expects its directory makes the write fail.
    let store = tree.home.join(".local").join("state").join("tfm");
    let _ = fs::remove_dir_all(&store);
    fs::write(&store, b"not a directory")?;
    app.press("enter");
    let noticed = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        app.render().text().contains("Couldn't save the star")
    });
    assert!(noticed, "the failed star write is reported:\n{}", app.render().text());
    Ok(())
}
