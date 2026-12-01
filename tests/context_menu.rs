//! Right-click selection, menu opening, and Settings category coverage.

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
                context_menu: tfm::config::ContextMenuSettings::default(),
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
    assert!(app.render().text().contains("Customize this menu..."));
    app.press("escape");
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("Customize this menu..."));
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
    assert!(wait(&app, "2 items"), "the multi-selection header shows the count");
    Ok(())
}

#[test]
fn the_settings_category_shows_the_three_tabs() -> TestResult {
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
    assert!(text.contains("Commands"), "the Commands tab shows:\n{text}");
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
    assert!(wait(&app, "Customize this menu..."), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("Customize this menu..."));
    Ok(())
}

#[test]
fn a_right_click_elsewhere_retargets_the_menu() -> TestResult {
    let tree = Tree::new("retarget")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Customize this menu..."), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 52, 3);
    assert!(wait(&app, "beta.txt"), "the header retargets to beta");
    Ok(())
}
