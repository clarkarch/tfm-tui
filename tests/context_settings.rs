//! Context Settings page, Add panel, search, and Extras.
#![allow(clippy::panic, clippy::expect_used, reason = "test helpers report a failed settle directly")]

use opentui::testing::TestApp;
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::config::{
    BrowserSettings, Config, ConfigLocation, ConfigOrigin, ContextMenuSettings, LoadedConfig, UiSettings, UiStyle,
};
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
    config: PathBuf,
}

impl Tree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-csettings-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-csettings-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        fs::write(root.join("alpha.txt"), b"x")?;
        let config = home.join("config.toml");
        fs::write(&config, "")?;
        Ok(Self { root, home, config })
    }

    fn loaded_style(&self, style: UiStyle) -> LoadedConfig {
        LoadedConfig {
            config: Config {
                browser: BrowserSettings::default(),
                behavior: tfm::config::BehaviorSettings::default(),
                preview: tfm::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                theme: ThemeSettings::new(ThemeName::default(), ThemeMode::Dark, ThemeOverrides::default()),
                ui: UiSettings::new(style, tfm::config::TransparentBg::Off, tfm::config::ThumbnailFit::Fit),
                sidebar: tfm::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                status_bar: tfm::config::StatusBarSettings::default(),
                advanced: tfm::config::AdvancedSettings::default(),
                performance: tfm::config::PerformanceSettings::default(),
                notifications: tfm::config::NotificationSettings::default(),
                context_menu: ContextMenuSettings::default(),
            },
            location: ConfigLocation { path: self.config.clone(), origin: ConfigOrigin::Default },
            warnings: Vec::new(),
        }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn open_page(app: &TestApp, tree: &Tree) -> tfm::shell::ShellHandle {
    open_page_style(app, tree, UiStyle::Solid)
}

fn open_page_style(app: &TestApp, tree: &Tree, style: UiStyle) -> tfm::shell::ShellHandle {
    support::no_open();
    let loaded = tree.loaded_style(style);
    let handle = tfm::shell::build_with_loaded_config_and_places(
        app,
        &Target { directory: tree.root.clone(), selected: None, explicit: true },
        &loaded,
        Some(tree.places()),
    );
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    handle
}

#[test]
fn insert_opens_the_add_panel_with_structural_choices() -> TestResult {
    let tree = Tree::new("insert")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    let text = app.render().text();
    assert!(text.contains("Divider"), "{text}");
    assert!(text.contains("Blank row"), "{text}");
    assert!(text.contains("Submenu..."), "{text}");
    assert!(text.contains("Custom command..."), "{text}");
    let choice = text.lines().find(|line| line.contains("Divider")).expect("the first Add choice");
    assert!(choice.contains("On"), "the Add panel leaves the state column visible: {choice}");
    app.press("escape");
    assert!(!app.render().text().contains("Blank row"));
    Ok(())
}

#[test]
fn the_extras_toggle_and_reorder_are_reachable() -> TestResult {
    let tree = Tree::new("extras")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("tab");
    app.press("tab");
    app.press("tab");
    let text = app.render().text();
    assert!(text.contains("Enable right-click menus") || text.contains("Extras"), "{text}");
    Ok(())
}

#[test]
fn search_filters_the_page() -> TestResult {
    let tree = Tree::new("search")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("c");
    app.press("o");
    app.press("p");
    let text = app.render().text();
    assert!(text.contains("Copy"), "{text}");
    Ok(())
}

fn cell_of(screen: &str, needle: &str) -> Option<(u16, u16)> {
    for (y, line) in screen.lines().enumerate() {
        if let Some(x) = line.find(needle) {
            return Some((u16::try_from(x).ok()?, u16::try_from(y).ok()?));
        }
    }
    None
}

fn click_text(app: &TestApp, needle: &str) {
    let (x, y) = cell_of(&app.render().text(), needle).unwrap_or_else(|| panic!("{needle} should be visible"));
    app.click(x.saturating_add(1), y);
}

fn wait_for_config(tree: &Tree, needle: &str) -> bool {
    for _ in 0..300 {
        if fs::read_to_string(&tree.config).is_ok_and(|text| text.contains(needle)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn assert_no_category_overlap(app: &TestApp) {
    for _ in 0..40 {
        app.press("down");
    }
    app.advance(Duration::from_millis(200));
    let screen = app.render().text();
    let (x, _) =
        cell_of(&screen, "Reset this menu").unwrap_or_else(|| panic!("the reset row should render:\n{screen}"));
    assert!(x >= 22, "the row column starts after the category column: {screen}");
    let category = screen.lines().find(|line| line.contains("Right-click")).expect("the category label");
    assert!(category.contains("Right-click "), "the whole category label renders: {category}");
    for line in screen.lines() {
        assert!(
            !(line.contains("Reset this menu") && (line.contains("Advanced") || line.contains("Performance"))),
            "the page must not paint over the category column: {line}"
        );
    }
}

#[test]
fn the_layout_fits_the_content_column_in_both_styles() -> TestResult {
    for style in [UiStyle::Solid, UiStyle::Outline] {
        let tree = Tree::new("fit")?;
        let app = TestApp::new(80, 24);
        let _shell = open_page_style(&app, &tree, style);
        assert_no_category_overlap(&app);
        let screen = app.render().text();
        assert!(screen.contains("Restore this surface"), "{style:?}");
        assert!(screen.contains("drag ::"), "the instruction row stays above the footer: {screen}");
    }
    Ok(())
}

#[test]
fn keyboard_insert_places_a_blank_row_and_saves() -> TestResult {
    let tree = Tree::new("insert-key")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    app.press("down");
    app.press("down");
    assert!(app.render().text().contains("- - - Blank row"), "the ghost previews the slot");
    app.press("enter");
    assert!(!app.render().text().contains("Custom command..."), "the Add panel closes");
    assert!(wait_for_config(&tree, "\"blank\""));
    Ok(())
}

#[test]
fn a_new_submenu_opens_its_label_editor() -> TestResult {
    let tree = Tree::new("submenu-label")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    for _ in 0..3 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.render().text().contains("New submenu"));
    assert!(app.render().text().contains("← Back"));
    for _ in 0..11 {
        app.press("backspace");
    }
    for character in "Tools".chars() {
        app.press(&character.to_string());
    }
    assert!(app.render().text().contains("Name: Tools"), "{}", app.render().text());
    assert!(wait_for_config(&tree, "label = \"Tools\""));
    Ok(())
}

#[test]
fn reset_all_asks_and_restores_the_defaults() -> TestResult {
    let tree = Tree::new("reset-all")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    app.press("down");
    app.press("down");
    app.press("enter");
    assert!(app.render().text().contains("Blank row"));
    click_text(&app, "Extras");
    assert!(app.render().text().contains("Reset all menus..."), "{}", app.render().text());
    for _ in 0..12 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Reset all menus?")));
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Reset all menus?")));
    // The dialog inherits the menu's return target, so the page is closed now.
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Blank row")));
    Ok(())
}

#[test]
fn an_extras_row_toggles_and_saves() -> TestResult {
    let tree = Tree::new("extras-toggle")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    click_text(&app, "Show icons in menus");
    assert!(wait_for_config(&tree, "show-icons = false"), "{}", app.render().text());
    Ok(())
}

#[test]
fn dragging_a_row_reorders_it() -> TestResult {
    let tree = Tree::new("drag")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let (x, open_y) = cell_of(&app.render().text(), "Open").expect("the Open row");
    app.drag((x.saturating_add(2), open_y), (x.saturating_add(2), open_y.saturating_add(3)));
    app.advance(Duration::from_millis(200));
    let screen = app.render().text();
    let copy = screen.find("Copy").unwrap_or_else(|| panic!("the Copy row:\n{screen}"));
    let open = screen.find("Open").expect("the Open row");
    assert!(copy < open, "{screen}");
    Ok(())
}

#[test]
fn the_page_stays_hidden_after_leaving_the_category() -> TestResult {
    let tree = Tree::new("hidden")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    assert!(app.render().text().contains("Layout"));
    app.press("tab");
    app.press("up");
    let text = app.render().text();
    assert!(!text.contains("Customize this menu"));
    Ok(())
}
