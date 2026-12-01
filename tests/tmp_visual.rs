#![allow(
    clippy::pedantic,
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    clippy::unwrap_used,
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
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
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
