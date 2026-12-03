#![allow(
    clippy::pedantic,
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "the temporary visual harness prints frames and indexes cells"
)]
#![allow(clippy::print_stdout, reason = "the harness prints frames")]
//! Temporary visual dump for the context menu.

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
                    c.set_show_customize_row(true);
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

fn dump(app: &TestApp) {
    let cap = app.render();
    let base = cap.cell(0, 12).unwrap().bg;
    for y in 0..cap.height {
        let mut marks = String::new();
        for x in 0..cap.width {
            let cell = cap.cell(x, y).unwrap();
            marks.push(if (cell.bg.r, cell.bg.g, cell.bg.b, cell.bg.a) != (base.r, base.g, base.b, base.a) {
                '#'
            } else {
                '.'
            });
        }
        println!("{y:02}|{}|", cap.row(y));
        println!("{y:02}|{marks}");
    }
}

#[test]
fn visual_dump() -> TestResult {
    let tree = Tree::new("visual")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    println!("--- OPEN ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(40));
    println!("--- ESC ---");
    dump(&app);
    Ok(())
}
#[test]
fn visual_customize() -> TestResult {
    let tree = Tree::new("customize")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    let row = app.render().text().lines().position(|l| l.contains("Customize this menu...")).expect("row");
    app.click(34, row as u16);
    app.advance(Duration::from_millis(60));
    println!("--- CUSTOMIZE ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- AFTER ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_new_file() -> TestResult {
    let tree = Tree::new("newfile")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 20);
    assert!(wait(&app, "New File"), "menu opens");
    let text = app.render().text();
    let row = text.lines().position(|l| l.contains("New File")).expect("row");
    app.click(64, row as u16);
    app.advance(Duration::from_millis(60));
    println!("--- NEW FILE ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- AFTER ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_settings_keys() -> TestResult {
    let tree = Tree::new("settingsk")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.advance(Duration::from_millis(30));
    app.press("down");
    app.advance(Duration::from_millis(30));
    dump(&app);
    app.press("enter");
    app.advance(Duration::from_millis(60));
    for _ in 0..7 {
        app.press("down");
        app.advance(Duration::from_millis(20));
    }
    app.press("enter");
    app.advance(Duration::from_millis(60));
    println!("--- SETTINGS KEYS ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- AFTER ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_inline_escape() -> TestResult {
    let tree = Tree::new("inline")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+alt+n");
    app.advance(Duration::from_millis(60));
    println!("--- INLINE ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- AFTER ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_context_escape() -> TestResult {
    let tree = Tree::new("ctxesc")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    app.press("escape");
    app.advance(Duration::from_millis(100));
    println!("--- CTX ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_escape_menu() -> TestResult {
    let tree = Tree::new("escmenu")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- ESC MENU ---");
    dump(&app);
    Ok(())
}

fn click_row_and_esc(label: &str, row: u16) -> TestResult {
    let tree = Tree::new(label)?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    app.click(33, row);
    app.advance(Duration::from_millis(80));
    println!("--- {label} ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(80));
    println!("--- {label} ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_trash() -> TestResult {
    click_row_and_esc("trashopt", 12)
}

#[test]
fn visual_rename_escape() -> TestResult {
    let tree = Tree::new("renesc")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    app.click(33, 10);
    app.advance(Duration::from_millis(80));
    println!("--- RENAME ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(80));
    println!("--- RENAME ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_settings_appearance() -> TestResult {
    let tree = Tree::new("appearance")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.press("down");
    app.press("enter");
    app.press("enter");
    app.advance(Duration::from_millis(80));
    println!("--- APPEARANCE ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_dialog_escape() -> TestResult {
    let tree = Tree::new("dlgesc")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    app.click(33, 15);
    app.advance(Duration::from_millis(80));
    println!("--- DIALOG ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(120));
    println!("--- DIALOG ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_menu_close_escape() -> TestResult {
    let tree = Tree::new("menuclose")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    assert!(wait(&app, "Settings"), "menu opens");
    app.press("escape");
    app.advance(Duration::from_millis(120));
    println!("--- MENU CLOSED ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_retarget() -> TestResult {
    let tree = Tree::new("retarget")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    app.advance(Duration::from_millis(80));
    println!("--- RETARGET ---");
    dump(&app);
    Ok(())
}

fn open_extras(app: &TestApp) {
    app.press("escape");
    app.advance(Duration::from_millis(30));
    app.press("down");
    app.advance(Duration::from_millis(30));
    dump(app);
    app.press("enter");
    app.advance(Duration::from_millis(60));
    for _ in 0..7 {
        app.press("down");
        app.advance(Duration::from_millis(20));
    }
    app.press("enter");
    app.advance(Duration::from_millis(60));
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains("Extras")).expect("extras tab");
    let x = text.lines().nth(line).unwrap().find("Extras").unwrap() as u16 + 1;
    app.click(x, line as u16);
    app.advance(Duration::from_millis(60));
}

#[test]
fn visual_extras_toggle_each() -> TestResult {
    for (label, row) in [
        ("enabled", 6u16),
        ("icons", 7),
        ("shortcuts", 8),
        ("header", 9),
        ("onlythis", 10),
        ("customize", 11),
        ("typeahead", 12),
        ("animate", 13),
    ] {
        let tree = Tree::new(label)?;
        let app = TestApp::new(100, 30);
        let _shell = build(&app, &tree);
        assert!(wait(&app, "alpha.txt"), "listing");
        open_extras(&app);
        app.click(20, row);
        app.advance(Duration::from_millis(60));
        println!("--- EXTRA {label} ---");
        dump(&app);
        app.press("escape");
        app.press("escape");
        app.press("escape");
        app.advance(Duration::from_millis(100));
        println!("--- EXTRA {label} AFTER ESC ---");
        dump(&app);
    }
    Ok(())
}

#[test]
fn visual_extras_single() -> TestResult {
    let tree = Tree::new("extrasone")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    open_extras(&app);
    let text = app.render().text();
    let row = text.lines().position(|l| l.contains("Enable right-click menus")).expect("extras rows");
    println!("--- EXTRAS OPEN ---");
    dump(&app);
    for label in [
        "Enable right-click menus",
        "Show icons in menus",
        "Show shortcut hints",
        "Show target header",
        "Show \"Only this item\" row",
        "Show \"Customize this menu\" row",
        "Type-ahead",
        "Animate reordering",
    ] {
        let text = app.render().text();
        let Some(line) = text.lines().position(|l| l.contains(label)) else { continue };
        app.click(60, line as u16);
        app.advance(Duration::from_millis(60));
        println!("--- EXTRA {label} ---");
        dump(&app);
    }
    let _ = row;
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- EXTRAS ESC1 ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(60));
    println!("--- EXTRAS ESC2 ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(100));
    println!("--- EXTRAS ESC3 ---");
    dump(&app);
    Ok(())
}

fn build_loaded(app: &TestApp, tree: &Tree, loaded: &LoadedConfig) -> tfm::shell::ShellHandle {
    support::no_open();
    tfm::shell::build_with_loaded_config_and_places(app, &tree.target(), loaded, Some(tree.places()))
}

#[test]
fn visual_menu_options() -> TestResult {
    let tree = Tree::new("menuopts")?;
    let app = TestApp::new(100, 30);
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_show_header(true);
    loaded.config.context_menu.set_show_only_this(true);
    loaded.config.context_menu.set_show_customize_row(true);
    loaded.config.context_menu.set_show_icons(true);
    loaded.config.context_menu.set_show_shortcuts(true);
    let _shell = build_loaded(&app, &tree, &loaded);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "Copy"), "menu");
    println!("--- MENU OPTS ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_reopen_after_option() -> TestResult {
    let tree = Tree::new("reopenopt")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    open_extras(&app);
    let text = app.render().text();
    if let Some(line) = text.lines().position(|l| l.contains("Show icons in menus")) {
        app.click(60, line as u16);
        app.advance(Duration::from_millis(60));
    }
    app.press("escape");
    app.advance(Duration::from_millis(20));
    app.press("escape");
    app.advance(Duration::from_millis(100));
    app.press("escape");
    app.advance(Duration::from_millis(100));
    println!("--- AFTER ESCAPES ---");
    dump(&app);
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu reopens");
    println!("--- REOPEN AFTER ICONS OFF ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_add_submenu() -> TestResult {
    let tree = Tree::new("addsub")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu");
    let text = app.render().text();
    let row = text.lines().position(|l| l.contains("Customize this menu...")).expect("customize");
    let col = text.lines().nth(row).unwrap().find("Customize").unwrap();
    app.click(u16::try_from(col).unwrap() + 2, u16::try_from(row).unwrap());
    app.advance(Duration::from_millis(80));
    println!("--- CUSTOMIZE PAGE ---");
    dump(&app);
    app.press("insert");
    app.advance(Duration::from_millis(80));
    println!("--- ADD PANEL ---");
    dump(&app);
    let text = app.render().text();
    let row = text.lines().position(|l| l.contains("Submenu...")).expect("submenu choice");
    let line = text.lines().nth(row).unwrap();
    let byte = line.find("Submenu...").unwrap();
    let col = line[..byte].chars().count();
    app.click(u16::try_from(col).unwrap() + 2, u16::try_from(row).unwrap());
    app.advance(Duration::from_millis(160));
    println!("--- SUBMENU MADE ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(80));
    println!("--- AFTER ESC ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_with_escape_menu_open() -> TestResult {
    let tree = Tree::new("rcmenu")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT WITH ESC MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_during_inline_rename() -> TestResult {
    let tree = Tree::new("rcinline")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Left), 30, 3);
    app.advance(Duration::from_millis(40));
    app.press("f2");
    app.advance(Duration::from_millis(60));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 10);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT DURING RENAME ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_empty_with_selection() -> TestResult {
    let tree = Tree::new("rcempty")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("ctrl+a");
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT EMPTY WITH SELECTION ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_on_open_menu_row() -> TestResult {
    let tree = Tree::new("rcrow")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains("Copy")).expect("copy row");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 40, u16::try_from(line).unwrap());
    app.advance(Duration::from_millis(120));
    println!("--- RIGHT ON COPY ROW ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_on_submenu_parent() -> Result<(), Box<dyn Error>> {
    let tree = Tree::new("rcsub")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    let mut c = load_loaded();
    c.config.context_menu.reset_surface(tfm::config::MenuSurface::Files);
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "menu opens");
    println!("--- BEFORE SUB RIGHT ---");
    dump(&app);
    Ok(())
}

fn load_loaded() -> LoadedConfig {
    let mut c = tfm::config::ContextMenuSettings::default();
    c.set_show_customize_row(true);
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
            context_menu: c,
        },
        location: ConfigLocation { path: PathBuf::from("/tmp/none.toml"), origin: ConfigOrigin::Default },
        warnings: Vec::new(),
    }
}

#[test]
fn visual_escape_after_right_click_during_rename() -> TestResult {
    let tree = Tree::new("rcinlineesc")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Left), 30, 3);
    app.advance(Duration::from_millis(40));
    app.press("f2");
    app.advance(Duration::from_millis(60));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 10);
    app.advance(Duration::from_millis(80));
    app.press("escape");
    app.advance(Duration::from_millis(120));
    println!("--- ESC AFTER RIGHT DURING RENAME ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_with_confirm_dialog() -> TestResult {
    let tree = Tree::new("rcdialog")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("delete");
    app.advance(Duration::from_millis(100));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT WITH DIALOG ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_left_click_outside_menu_on_empty() -> TestResult {
    let tree = Tree::new("lcempty")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("ctrl+a");
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    assert!(wait(&app, "New File"), "menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Left), 50, 25);
    app.advance(Duration::from_millis(120));
    println!("--- LEFT ON EMPTY OUTSIDE MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_left_click_sidebar_outside_menu() -> TestResult {
    let tree = Tree::new("lcside")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Left), 5, 1);
    app.advance(Duration::from_millis(160));
    println!("--- LEFT ON HOME OUTSIDE MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_left_click_outside_closes_menu() -> TestResult {
    let tree = Tree::new("lcoutclose")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "menu opens");
    app.click(90, 20);
    app.advance(Duration::from_millis(120));
    let text = app.render().text();
    println!("--- LEFT CLICK OUTSIDE: menu={} ---", text.contains("New File"));
    dump(&app);
    Ok(())
}

#[test]
fn visual_left_click_home_outside_closes_and_navigates() -> TestResult {
    let tree = Tree::new("lchome")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "menu opens");
    app.click(5, 1);
    app.advance(Duration::from_millis(200));
    let text = app.render().text();
    println!("--- LEFT CLICK HOME: menu={} home={} ---", text.contains("New File"), text.contains("Root > "));
    dump(&app);
    Ok(())
}

#[test]
fn visual_rename_dead_after_menu() -> TestResult {
    let tree = Tree::new("rcinline2")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Left), 30, 3);
    app.advance(Duration::from_millis(40));
    app.press("f2");
    app.advance(Duration::from_millis(60));
    app.press("x");
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    app.advance(Duration::from_millis(80));
    app.press("escape");
    app.advance(Duration::from_millis(80));
    println!("--- DEAD RENAME: editing still painted ---");
    dump(&app);
    app.press("y");
    app.advance(Duration::from_millis(40));
    println!("--- AFTER TYPING y ---");
    dump(&app);
    app.click(60, 20);
    app.advance(Duration::from_millis(80));
    println!("--- AFTER CLICK ELSEWHERE ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_with_delete_forever_dialog() -> TestResult {
    let tree = Tree::new("rcdlg2")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Left), 30, 3);
    app.advance(Duration::from_millis(40));
    app.press("shift+delete");
    app.advance(Duration::from_millis(120));
    println!("--- DIALOG BEFORE ---");
    dump(&app);
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 20);
    app.advance(Duration::from_millis(120));
    println!("--- RIGHT WITH DIALOG OPEN ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_with_reset_dialog() -> TestResult {
    let tree = Tree::new("rcdlg3")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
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
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains("Extras")).expect("extras");
    let col = text.lines().nth(line).unwrap().find("Extras").unwrap();
    app.click(u16::try_from(col).unwrap(), u16::try_from(line).unwrap());
    app.advance(Duration::from_millis(60));
    for _ in 0..12 {
        app.press("down");
        app.advance(Duration::from_millis(20));
    }
    app.press("enter");
    app.advance(Duration::from_millis(100));
    println!("--- RESET DIALOG ---");
    dump(&app);
    app.mouse(MouseEventKind::Down(MouseButton::Right), 100, 5);
    app.advance(Duration::from_millis(120));
    println!("--- RIGHT WITH RESET DIALOG ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_outside_escape_menu() -> TestResult {
    let tree = Tree::new("rcescout")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 90, 20);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT OUTSIDE ESC MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_during_path_edit() -> TestResult {
    let tree = Tree::new("rcpath")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("ctrl+l");
    app.advance(Duration::from_millis(60));
    for ch in "x".chars() {
        app.press(&ch.to_string());
    }
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT DURING PATH EDIT ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(100));
    println!("--- ESC AFTER ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_during_search() -> TestResult {
    let tree = Tree::new("rcsearch")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("/");
    app.advance(Duration::from_millis(60));
    app.press("a");
    app.advance(Duration::from_millis(60));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT DURING SEARCH ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_multi_selection_menu() -> TestResult {
    let tree = Tree::new("rcmulti")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("ctrl+a");
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(100));
    println!("--- MULTI SELECTION MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_during_inline_create() -> TestResult {
    let tree = Tree::new("rccreate")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("ctrl+alt+n");
    app.advance(Duration::from_millis(80));
    app.press("x");
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT DURING CREATE ---");
    dump(&app);
    app.press("escape");
    app.advance(Duration::from_millis(100));
    println!("--- ESC AFTER CREATE RIGHT ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_trash_place_menu() -> TestResult {
    let tree = Tree::new("rctrash")?;
    fs::create_dir_all(tree.home.join(".local/share/Trash/files"))?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    let text = app.render().text();
    let Some(line) = text.lines().position(|l| l.contains("Trash")) else { return Ok(()) };
    app.mouse(MouseEventKind::Down(MouseButton::Right), 5, u16::try_from(line).unwrap());
    app.advance(Duration::from_millis(100));
    println!("--- TRASH PLACE MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_folder_menu() -> TestResult {
    let tree = Tree::new("rcfolder")?;
    fs::create_dir_all(tree.root.join("adir"))?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "adir"), "listing");
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains("adir")).expect("dir row");
    let col = text.lines().nth(line).unwrap().find("adir").unwrap();
    app.mouse(MouseEventKind::Down(MouseButton::Right), u16::try_from(col).unwrap() + 1, u16::try_from(line).unwrap());
    app.advance(Duration::from_millis(100));
    println!("--- FOLDER MENU ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_with_sort_popup() -> TestResult {
    let tree = Tree::new("rcsort")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.click(96, 0);
    app.advance(Duration::from_millis(80));
    println!("--- AFTER SORT CLICK ---");
    dump(&app);
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT WITH SORT ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_right_click_sort_control() -> TestResult {
    let tree = Tree::new("rcsort2")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 94, 0);
    app.advance(Duration::from_millis(100));
    println!("--- RIGHT SORT ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_tab_switching() -> TestResult {
    let tree = Tree::new("tabs")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.advance(Duration::from_millis(30));
    app.press("down");
    app.advance(Duration::from_millis(30));
    app.press("enter");
    app.advance(Duration::from_millis(60));
    for _ in 0..7 {
        app.press("down");
        app.advance(Duration::from_millis(10));
    }
    app.press("enter");
    app.advance(Duration::from_millis(80));
    let click_tab = |label: &str| {
        let text = app.render().text();
        let line = text.lines().position(|l| l.contains(label)).expect(label);
        let col = text.lines().nth(line).unwrap().find(label).unwrap();
        app.click(u16::try_from(col).unwrap() + 1, u16::try_from(line).unwrap());
        app.advance(Duration::from_millis(400));
    };
    println!("--- START ---");
    dump(&app);
    click_tab("Extras");
    println!("--- EXTRAS ---");
    dump(&app);
    click_tab("Layout");
    println!("--- BACK LAYOUT ---");
    dump(&app);
    click_tab("Extras");
    println!("--- EXTRAS AGAIN ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_surface_switching() -> TestResult {
    let tree = Tree::new("surfaces")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    app.advance(Duration::from_millis(200));
    let click_text = |label: &str| {
        let text = app.render().text();
        let line = text.lines().position(|l| l.contains(label)).expect(label);
        let src = text.lines().nth(line).unwrap();
        let byte = src.find(label).unwrap();
        let col = src[..byte].chars().count();
        app.click(u16::try_from(col).unwrap() + 1, u16::try_from(line).unwrap());
        app.advance(Duration::from_millis(200));
    };
    click_text("Bg");
    println!("--- BG ---");
    dump(&app);
    click_text("Files");
    println!("--- FILES ---");
    dump(&app);
    click_text("Trash");
    println!("--- TRASH ---");
    dump(&app);
    click_text("Files");
    println!("--- FILES AGAIN ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_tab_cycle() -> TestResult {
    let tree = Tree::new("tabcycle")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    app.advance(Duration::from_millis(200));
    let click_text = |label: &str| {
        let text = app.render().text();
        let line = text.lines().position(|l| l.contains(label)).expect(label);
        let src = text.lines().nth(line).unwrap();
        let byte = src.find(label).unwrap();
        let col = src[..byte].chars().count();
        app.click(u16::try_from(col).unwrap() + 1, u16::try_from(line).unwrap());
        app.advance(Duration::from_millis(300));
    };
    for _ in 0..4 {
        click_text("Extras");
        click_text("Layout");
    }
    println!("--- CYCLED ---");
    dump(&app);
    click_text("Open");
    println!("--- AFTER CLICK OPEN ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_outline_page() -> TestResult {
    for (label, style, bg) in [
        ("outline", tfm::config::UiStyle::Outline, tfm::config::TransparentBg::Off),
        ("force", tfm::config::UiStyle::Solid, tfm::config::TransparentBg::Force),
    ] {
        let tree = Tree::new(label)?;
        let mut loaded = tree.loaded();
        loaded.config.ui = UiSettings::new(style, bg, tfm::config::ThumbnailFit::Fit);
        let app = TestApp::new(100, 30);
        let _shell = build_loaded(&app, &tree, &loaded);
        assert!(wait(&app, "alpha.txt"), "listing");
        app.press("escape");
        app.press("down");
        app.press("enter");
        for _ in 0..7 {
            app.press("down");
        }
        app.press("enter");
        app.advance(Duration::from_millis(200));
        println!("--- PAGE {label} ---");
        dump(&app);
    }
    Ok(())
}

#[test]
fn visual_move_button() -> TestResult {
    let tree = Tree::new("movebtn")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    app.advance(Duration::from_millis(150));
    let text = app.render().text();
    let (line, src) = text.lines().enumerate().find(|(_, l)| l.contains("Copy") && l.contains('↓')).expect("row");
    let byte = src.find('↓').unwrap();
    let byte_x = byte;
    let char_x = src[..byte].chars().count();
    println!("byte_x={byte_x} char_x={char_x}");
    app.click(u16::try_from(byte_x).unwrap(), u16::try_from(line).unwrap());
    app.advance(Duration::from_millis(160));
    println!("--- AFTER BYTE CLICK ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_reorder_adjust() -> TestResult {
    let tree = Tree::new("reorderadj")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    app.advance(Duration::from_millis(150));
    let click_text = |label: &str| {
        let text = app.render().text();
        let line = text.lines().position(|l| l.contains(label)).expect(label);
        let src = text.lines().nth(line).unwrap();
        let byte = src.find(label).unwrap();
        let col = src[..byte].chars().count();
        app.click(u16::try_from(col).unwrap() + 1, u16::try_from(line).unwrap());
        app.advance(Duration::from_millis(120));
    };
    click_text("Extras");
    click_text("Reorder length");
    println!("--- ADJUST START ---");
    dump(&app);
    for _ in 0..30 {
        app.press("left");
        app.advance(Duration::from_millis(20));
    }
    println!("--- ADJUSTED ---");
    dump(&app);
    click_text("Layout");
    println!("--- LAYOUT AGAIN ---");
    dump(&app);
    Ok(())
}

#[test]
fn visual_new_command_roundtrip() -> TestResult {
    let tree = Tree::new("newcmd")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "listing");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    app.advance(Duration::from_millis(200));
    let click_text = |label: &str| {
        let text = app.render().text();
        let line = text.lines().position(|l| l.contains(label)).expect(label);
        let src = text.lines().nth(line).unwrap();
        let byte = src.find(label).unwrap();
        let col = src[..byte].chars().count();
        app.click(u16::try_from(col).unwrap() + 1, u16::try_from(line).unwrap());
        app.advance(Duration::from_millis(200));
    };
    println!("--- LAYOUT ---");
    dump(&app);
    app.press("end");
    app.advance(Duration::from_millis(80));
    click_text("New command...");
    println!("--- EDITOR ---");
    dump(&app);
    app.type_text("Test");
    app.press("tab");
    app.type_text("true");
    app.press("down");
    app.press("enter");
    app.advance(Duration::from_millis(400));
    println!("--- AFTER SAVE ---");
    dump(&app);
    Ok(())
}
