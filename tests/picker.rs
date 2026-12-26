//! Open With picker wiring: the key route, the title, and Escape.
#![allow(clippy::panic, reason = "test helpers report a missing cell directly")]

use opentui::input::MouseButton;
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
        let root = std::env::temp_dir().join(format!("tfm-picker-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-picker-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        fs::write(root.join("alpha.txt"), b"alpha")?;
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

#[test]
fn open_with_opens_the_picker_on_a_focused_file() -> TestResult {
    let tree = Tree::new("open")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    let (column, row) = cell_of(&app, "alpha.txt");
    app.click(column + 1, row);
    app.render();
    app.press("ctrl+shift+o");
    assert!(wait(&app, "Open With"), "the picker opens:\n{}", app.render().text());
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert!(!app.render().text().contains("Open With"), "escape closes the picker");
    Ok(())
}

#[test]
fn open_with_without_a_target_toasts() -> TestResult {
    let tree = Tree::new("none")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+shift+o");
    let noticed = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        app.render().text().contains("Select one file first.")
    });
    assert!(noticed, "the toast shows:\n{}", app.render().text());
    Ok(())
}

#[test]
fn the_picker_scrim_matches_the_menu_scrim() -> TestResult {
    let tree = Tree::new("scrim")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");

    app.press("escape");
    app.advance(Duration::from_millis(40));
    let menu = app.render();
    let menu_scrim = menu.cell(0, 0).ok_or_else(|| io::Error::other("the menu scrim cell"))?.bg;

    app.press("escape");
    app.advance(Duration::from_millis(40));
    let (column, row) = cell_of(&app, "alpha.txt");
    app.click(column + 1, row);
    app.render();
    app.press("ctrl+shift+o");
    assert!(wait(&app, "Open With"), "the picker opens:\n{}", app.render().text());
    let picker = app.render();
    let picker_scrim = picker.cell(0, 0).ok_or_else(|| io::Error::other("the picker scrim cell"))?.bg;
    assert_eq!(menu_scrim, picker_scrim, "one scrim shade covers the menu and every dialog");
    Ok(())
}

#[test]
fn the_open_with_row_opens_the_picker() -> TestResult {
    let tree = Tree::new("row")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    let (column, row) = cell_of(&app, "alpha.txt");
    app.mouse(opentui::input::MouseEventKind::Down(MouseButton::Right), column + 1, row);
    assert!(wait(&app, "Open With…"), "the menu opens:\n{}", app.render().text());
    let (row_column, row_row) = cell_of(&app, "Open With…");
    app.click(row_column + 2, row_row);
    assert!(wait(&app, "Open With"), "the picker opens:\n{}", app.render().text());
    Ok(())
}
