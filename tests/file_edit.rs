//! Inline create and rename through the shell.
#![allow(clippy::panic, clippy::expect_used, reason = "test helpers report a failed settle directly")]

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

struct Tree(PathBuf, PathBuf);

impl Tree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-fedit-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-fedit-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        fs::write(root.join("alpha.txt"), b"x")?;
        Ok(Self(root, home))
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
            location: ConfigLocation { path: self.1.join("config.toml"), origin: ConfigOrigin::Default },
            warnings: Vec::new(),
        }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.1.clone(), self.1.join(".config"))
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        let _ = fs::remove_dir_all(&self.1);
    }
}

fn build(app: &TestApp, tree: &Tree) -> tfm::shell::ShellHandle {
    support::no_open();
    let loaded = tree.loaded();
    let handle = tfm::shell::build_with_loaded_config_and_places(
        app,
        &Target { directory: tree.0.clone(), selected: None, explicit: true },
        &loaded,
        Some(tree.places()),
    );
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    handle
}

#[test]
fn creating_a_file_waits_for_the_placeholder_and_commits() -> TestResult {
    let tree = Tree::new("create")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+alt+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled.txt")));
    for _ in 0..12 {
        app.press("backspace");
    }
    for character in "new.txt".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("new.txt").exists()));
    Ok(())
}

#[test]
fn cancelling_a_create_removes_the_placeholder() -> TestResult {
    let tree = Tree::new("cancel")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+alt+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled")));
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("Untitled.txt").exists()));
    Ok(())
}

#[test]
fn renaming_keeps_the_parent_and_commits() -> TestResult {
    let tree = Tree::new("rename")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    for _ in 0..9 {
        app.press("backspace");
    }
    for character in "beta.txt".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("beta.txt").exists()));
    Ok(())
}

#[test]
fn undo_and_redo_a_rename() -> TestResult {
    let tree = Tree::new("undo-rename")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    for _ in 0..9 {
        app.press("backspace");
    }
    for character in "beta.txt".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("beta.txt").exists()));
    app.advance(Duration::from_millis(300));
    app.press("ctrl+z");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txt").exists()));
    assert!(!tree.0.join("beta.txt").exists());
    app.advance(Duration::from_millis(300));
    app.press("ctrl+y");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("beta.txt").exists()));
    Ok(())
}

#[test]
fn undo_a_create_removes_it() -> TestResult {
    let tree = Tree::new("undo-create")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+alt+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled")));
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("Untitled.txt").exists()));
    app.advance(Duration::from_millis(300));
    app.press("ctrl+z");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("Untitled.txt").exists()));
    Ok(())
}

#[test]
fn undo_a_trash_restores_the_item() -> TestResult {
    let tree = Tree::new("undo-trash")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("delete");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txt").exists()));
    app.advance(Duration::from_millis(300));
    app.press("ctrl+z");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txt").exists()));
    Ok(())
}

#[test]
fn undo_a_restore_trashes_it_again() -> TestResult {
    let tree = Tree::new("undo-restore")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("delete");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txt").exists()));
    let trash = tree.1.join(".local/share/Trash/files");
    app.press("ctrl+l");
    app.type_text(&trash.display().to_string());
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        let screen = app.render().text();
        screen.contains("Trash > files") && !screen.contains("Trash complete")
    }));
    app.advance(Duration::from_millis(300));
    app.click(32, 5);
    app.advance(Duration::from_millis(200));
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txt").exists()));
    app.advance(Duration::from_millis(300));
    app.press("ctrl+z");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txt").exists()));
    Ok(())
}

fn stage_two_conflicts(tree: &Tree) -> TestResult {
    fs::write(tree.0.join("src_a.txt"), b"A")?;
    fs::create_dir(tree.0.join("dst"))?;
    fs::write(tree.0.join("dst/alpha.txt"), b"victim a")?;
    fs::write(tree.0.join("dst/src_a.txt"), b"victim b")?;
    Ok(())
}

fn start_conflict(app: &TestApp, tree: &Tree, shell: &mut Option<tfm::shell::ShellHandle>) {
    *shell = Some(build(app, tree));
    let (x, y) = app
        .render()
        .text()
        .lines()
        .enumerate()
        .find_map(|(y, line)| {
            line.find("alpha.txt").map(|x| (u16::try_from(x).unwrap_or(0), u16::try_from(y).unwrap_or(0)))
        })
        .expect("the alpha tile");
    app.click(x.saturating_add(2), y.saturating_sub(2));
    app.press("shift+right");
    assert!(app.render().text().contains("2 selected"), "{}", app.render().text());
    app.press("ctrl+c");
    app.advance(Duration::from_millis(300));
    app.press("ctrl+l");
    app.type_text(&tree.0.join("dst").display().to_string());
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            app.render().text().lines().next().is_some_and(|line| line.contains("> dst"))
        }),
        "{}",
        app.render().text()
    );
    app.press("ctrl+v");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep both")),
        "{}",
        app.render().text()
    );
}

#[test]
fn a_skipped_conflict_keeps_the_victim() -> TestResult {
    let tree = Tree::new("skip")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    app.press("down");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep both")));
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Keep both")));
    app.advance(Duration::from_millis(200));
    assert_eq!(fs::read(tree.0.join("dst/alpha.txt"))?, b"victim a");
    assert_eq!(fs::read(tree.0.join("dst/src_a.txt"))?, b"victim b");
    Ok(())
}

#[test]
fn escape_skips_the_conflict() -> TestResult {
    let tree = Tree::new("escape")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep both")));
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Keep both")));
    app.advance(Duration::from_millis(200));
    assert_eq!(fs::read(tree.0.join("dst/alpha.txt"))?, b"victim a");
    assert_eq!(fs::read(tree.0.join("dst/src_a.txt"))?, b"victim b");
    Ok(())
}

#[test]
fn keep_both_lands_a_copy_name() -> TestResult {
    let tree = Tree::new("keep-both")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep both")));
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        tree.0.join("dst/alpha.txt (copy)").exists() && tree.0.join("dst/src_a.txt (copy)").exists()
    }));
    assert_eq!(fs::read(tree.0.join("dst/alpha.txt"))?, b"victim a");
    Ok(())
}

#[test]
fn replace_all_answers_every_remaining_conflict() -> TestResult {
    let tree = Tree::new("replace-all")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    app.press("down");
    app.press("down");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        fs::read(tree.0.join("dst/alpha.txt")).is_ok_and(|bytes| bytes == b"x")
            && fs::read(tree.0.join("dst/src_a.txt")).is_ok_and(|bytes| bytes == b"A")
    }));
    assert!(!app.render().text().contains("Keep both"));
    app.press("ctrl+z");
    assert!(app.wait_until(Duration::from_secs(5), || {
        fs::read(tree.0.join("dst/alpha.txt")).is_ok_and(|bytes| bytes == b"victim a")
            && fs::read(tree.0.join("dst/src_a.txt")).is_ok_and(|bytes| bytes == b"victim b")
    }));
    Ok(())
}

#[test]
fn keep_both_all_copies_every_remaining_conflict() -> TestResult {
    let tree = Tree::new("keep-both-all")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    for _ in 0..3 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        tree.0.join("dst/alpha.txt (copy)").exists() && tree.0.join("dst/src_a.txt (copy)").exists()
    }));
    Ok(())
}

#[test]
fn skip_all_keeps_every_victim() -> TestResult {
    let tree = Tree::new("skip-all")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    for _ in 0..4 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Keep both")));
    app.advance(Duration::from_millis(200));
    assert_eq!(fs::read(tree.0.join("dst/alpha.txt"))?, b"victim a");
    assert_eq!(fs::read(tree.0.join("dst/src_a.txt"))?, b"victim b");
    assert!(!tree.0.join("dst/alpha.txt (copy)").exists());
    Ok(())
}

#[test]
fn undo_a_replace_restores_the_victim() -> TestResult {
    let tree = Tree::new("undo-replace")?;
    fs::write(tree.0.join("alpha.txt"), b"alpha")?;
    fs::create_dir(tree.0.join("sub"))?;
    fs::write(tree.0.join("sub/alpha.txt"), b"victim")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("down");
    app.press("down");
    app.press("ctrl+c");
    app.press("ctrl+l");
    app.type_text(&tree.0.join("sub").display().to_string());
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    app.press("down");
    app.press("ctrl+v");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep both")));
    app.press("up");
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"alpha"))
    );
    app.advance(Duration::from_millis(500));
    app.press("ctrl+z");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"victim"))
    );
    app.press("ctrl+y");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"alpha"))
    );
    app.press("ctrl+z");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"victim"))
    );
    Ok(())
}

#[test]
fn a_click_then_copy_marks_the_clipboard() -> TestResult {
    let tree = Tree::new("click-copy")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    let (x, y) = app
        .render()
        .text()
        .lines()
        .enumerate()
        .find_map(|(y, line)| {
            line.find("alpha.txt").map(|x| (u16::try_from(x).unwrap_or(0), u16::try_from(y).unwrap_or(0)))
        })
        .expect("alpha");
    app.click(x.saturating_add(2), y.saturating_sub(2));
    app.press("ctrl+c");
    app.advance(Duration::from_millis(300));
    assert!(app.render().text().contains("1 item copied"), "{}", app.render().text());
    Ok(())
}
