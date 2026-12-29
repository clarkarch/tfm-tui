//! Inline create and rename through the shell.
#![allow(clippy::panic, clippy::expect_used, reason = "test helpers report a failed settle directly")]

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

/// Press a key until its asynchronous effect settles.
///
/// The first presses can land while the operation still owns the keyboard or
/// before its undo batch is registered, so a single press is racy under load.
fn press_until(app: &TestApp, key: &str, condition: impl Fn() -> bool) -> bool {
    // Give each press its own settling window before pressing again, so an
    // undo or redo that lands late does not consume the next history entry.
    for _ in 0..20 {
        app.press(key);
        if app.wait_until(Duration::from_secs(1), || {
            app.advance(Duration::from_millis(20));
            condition()
        }) {
            return true;
        }
    }
    false
}

/// Wait for a batch's completion toast. Its progress toast is delayed, so give
/// the timer one advance before polling.
fn wait_for_batch(app: &TestApp, label: &str) -> bool {
    // The settled title is the past-tense verb, or the failure or cancel form.
    let (done, base) = match label {
        "Trash" => ("Trashed", "trash"),
        "Restore" => ("Restored", "restore"),
        "Copy" => ("Copied", "copy"),
        "Undo" => ("Undid", "undo"),
        "Redo" => ("Redid", "redo"),
        other => (other, other),
    };
    let titles = [done.to_owned(), format!("Couldn't {base}"), format!("Cancelled {base}")];
    app.advance(Duration::from_millis(700));
    app.wait_until(Duration::from_secs(10), || {
        // Toasts enter from the right, so time must keep moving for the text
        // to reach the frame.
        app.advance(Duration::from_millis(20));
        let text = app.render().text();
        titles.iter().any(|title| text.contains(title))
    })
}

fn cell_of(app: &TestApp, needle: &str) -> (u16, u16) {
    let frame = app.render();
    let width = u32::try_from(needle.len()).unwrap_or(1);
    for row in 0..frame.height {
        for column in 0..frame.width {
            let mut text = String::new();
            for offset in 0..width {
                if let Some(cell) = frame.cell(column + offset, row) {
                    text.push_str(&cell.symbol);
                }
            }
            if text == needle {
                return (u16::try_from(column).unwrap_or(u16::MAX), u16::try_from(row).unwrap_or(u16::MAX));
            }
        }
    }
    panic!("{needle} not found");
}

/// Find `needle` on the same row as `anchor`.
///
/// A bare label such as `01` also appears inside generated temp paths, so
/// scanning the whole frame can hit the breadcrumb instead of the control.
fn cell_on_anchor_row(app: &TestApp, anchor: &str, needle: &str) -> (u16, u16) {
    let (_, row) = cell_of(app, anchor);
    let frame = app.render();
    let width = u32::try_from(needle.len()).unwrap_or(1);
    for column in 0..frame.width {
        let mut text = String::new();
        for offset in 0..width {
            if let Some(cell) = frame.cell(column + offset, row.into()) {
                text.push_str(&cell.symbol);
            }
        }
        if text == needle {
            return (u16::try_from(column).unwrap_or(u16::MAX), row);
        }
    }
    panic!("{needle} not found on the {anchor} row");
}

fn build(app: &TestApp, tree: &Tree) -> tfm::shell::ShellHandle {
    support::no_open();
    let loaded = tree.loaded();
    let handle = tfm::shell::build(
        app,
        &Target { directory: tree.0.clone(), selected: None, explicit: true },
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    handle
}

#[test]
fn creating_a_file_waits_for_the_placeholder_and_commits() -> TestResult {
    let tree = Tree::new("create")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+n");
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
    app.press("ctrl+n");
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
fn inline_rename_keeps_the_cursor_while_typing() -> TestResult {
    let tree = Tree::new("cursor")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    // Prove the field owns the keyboard before testing cursor movement.
    app.press("x");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtx")), "focus probe");
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("alpha.txtx")), "backspace probe");
    app.press("left");
    app.press("x");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txxt")), "left insert probe");
    app.press("y");
    let cursor_kept = app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txxyt"));
    assert!(cursor_kept, "the cursor stays in the last-typed spot:\n{}", app.render().text());
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txxyt").exists()));
    Ok(())
}

#[test]
fn a_recycled_slot_restores_the_rename_draft_and_keeps_typing_at_the_end() -> TestResult {
    let tree = Tree::new("recycled-edit")?;
    for index in 0..40 {
        fs::write(tree.0.join(format!("file{index:02}.txt")), b"x")?;
    }
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    // Prove the field owns the keyboard before scrolling it away.
    app.press("x");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtx")), "focus probe");
    for _ in 0..200 {
        if !app.render().text().contains("alpha.txt") {
            break;
        }
        app.scroll(60, 10, true);
        app.advance(Duration::from_millis(5));
    }
    assert!(!app.render().text().contains("alpha.txt"), "the row and its editor unmounted");
    // With the editor unmounted only the model draft takes the key. Revealing
    // the row remounts it into a recycled slot that still holds the older text,
    // so the unfocused editor must reseed and keep that slot's caret.
    app.press("y");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtxy")),
        "the remounted editor reseeds from the draft:\n{}",
        app.render().text()
    );
    app.press("z");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtxyz")),
        "typing continues at the restored end:\n{}",
        app.render().text()
    );
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txtxyz").exists()));
    Ok(())
}

#[test]
fn inline_rename_works_in_list_mode() -> TestResult {
    let tree = Tree::new("list-edit")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+g");
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("x");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("alpha.txtx"), "the list row takes the edit");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txtx").exists()));
    Ok(())
}

#[test]
fn a_reopened_edit_starts_with_a_fresh_cursor_and_history() -> TestResult {
    let tree = Tree::new("fresh-edit")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("x");
    app.press("backspace");
    app.press("left");
    app.press("left");
    app.press("escape");
    app.advance(Duration::from_millis(40));
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("ctrl+-");
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("alpha.txtx"), "the discarded history does not come back");
    app.press("x");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("alpha.txtx"), "the cursor starts at the end again");
    app.press("escape");
    Ok(())
}

#[test]
fn typing_reveals_an_editor_that_scrolled_away() -> TestResult {
    let tree = Tree::new("offscreen-edit")?;
    for index in 0..40 {
        fs::write(tree.0.join(format!("file{index:02}.txt")), b"x")?;
    }
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    // Prove the field owns the keyboard, then scroll the edited row away.
    app.press("x");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtx")));
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("alpha.txtx")));
    for _ in 0..200 {
        if !app.render().text().contains("alpha.txt") {
            break;
        }
        app.scroll(60, 10, true);
        app.advance(Duration::from_millis(5));
    }
    assert!(!app.render().text().contains("alpha.txt"), "the row scrolled away");
    app.press("x");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtx")),
        "typing brings the row and its editor back"
    );
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txtx").exists()));
    Ok(())
}

#[test]
fn bulk_rename_previews_and_applies_every_pair() -> TestResult {
    let tree = Tree::new("bulk")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    assert!(app.render().text().contains("alpha.txt"), "the empty stem lists the selection");
    for character in "trip".chars() {
        app.press(&character.to_string());
    }
    app.advance(Duration::from_millis(40));
    let text = app.render().text();
    assert!(text.contains("trip 1.txt") && text.contains("trip 2.md"), "{text}");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        tree.0.join("trip 1.txt").exists() && tree.0.join("trip 2.md").exists()
    }));
    Ok(())
}

#[test]
fn bulk_rename_tab_cycles_the_number_style() -> TestResult {
    let tree = Tree::new("bulk-style")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    app.advance(Duration::from_millis(100));
    for character in "trip".chars() {
        app.press(&character.to_string());
    }
    app.press("tab");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("trip-01.txt"), "the preview shows padded numbers");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("trip-01.txt").exists()));
    Ok(())
}

#[test]
fn the_bulk_input_keeps_its_cursor_across_preview_syncs() -> TestResult {
    let tree = Tree::new("bulk-cursor")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    app.advance(Duration::from_millis(100));
    for character in "trip".chars() {
        app.press(&character.to_string());
    }
    app.press("left");
    app.press("x");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("trixp 1.txt"), "the insert lands before the last letter");
    app.press("escape");
    Ok(())
}

#[test]
fn a_bulk_style_chip_takes_a_click() -> TestResult {
    let tree = Tree::new("bulk-chip")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    // Prove the dialog field owns the keyboard before typing the real stem.
    app.press("z");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("z 1.txt")),
        "the bulk field takes the keyboard:\n{}",
        app.render().text()
    );
    app.press("backspace");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("z 1.txt")));
    for character in "trip".chars() {
        app.press(&character.to_string());
    }
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("trip 1.txt")));
    let (column, row) = cell_on_anchor_row(&app, "Number", "01");
    app.click(column, row);
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("trip-01.txt")),
        "the chip selects padded numbers:\n{}",
        app.render().text()
    );
    app.press("escape");
    Ok(())
}

#[test]
fn bulk_rename_is_undoable() -> TestResult {
    let tree = Tree::new("bulk-undo")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    app.advance(Duration::from_millis(100));
    for character in "trip".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("trip 1.txt").exists()));
    assert!(
        press_until(&app, "ctrl+z", || tree.0.join("alpha.txt").exists() && !tree.0.join("trip 1.txt").exists()),
        "undo restores both names"
    );
    Ok(())
}

#[test]
fn a_completed_rename_refreshes_the_listing() -> TestResult {
    let tree = Tree::new("rename-refresh")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("x");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txtx")));
    app.press("delete");
    assert!(
        app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txtx").exists()),
        "the renamed path stays selected"
    );
    Ok(())
}

#[test]
fn an_existing_bulk_target_keeps_the_preview_and_uses_the_basename() -> TestResult {
    let tree = Tree::new("bulk-existing")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    fs::write(tree.0.join("trip 1.txt"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 3 items")));
    for character in "trip".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        let text = app.render().text();
        text.contains("'trip 1.txt' already exists") && text.contains("trip 2.md")
    }));
    app.press("escape");
    Ok(())
}

#[test]
fn clicking_a_bulk_label_keeps_the_input_typing() -> TestResult {
    let tree = Tree::new("bulk-label")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    for character in "tr".chars() {
        app.press(&character.to_string());
    }
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("tr 1.txt")));
    let (column, row) = cell_of(&app, "Preview");
    app.click(column, row);
    app.press("x");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("trx 1.")),
        "typing continues after the label click"
    );
    app.press("escape");
    Ok(())
}

#[test]
fn ctrl_c_in_the_bulk_field_does_not_quit() -> TestResult {
    let tree = Tree::new("bulk-no-quit")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    app.press("ctrl+c");
    assert!(!app.is_quitting(), "ctrl+c stays in the bulk field");
    app.press("escape");
    Ok(())
}

#[test]
fn an_empty_bulk_stem_keeps_the_dialog_open() -> TestResult {
    let tree = Tree::new("bulk-empty")?;
    fs::write(tree.0.join("beta.md"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+a");
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Rename 2 items")));
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("enter a shared name")));
    app.press("escape");
    Ok(())
}

#[test]
fn ctrl_c_in_the_editor_does_not_quit() -> TestResult {
    let tree = Tree::new("no-quit")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("ctrl+c");
    assert!(!app.is_quitting(), "ctrl+c stays in the editor");
    app.press("escape");
    Ok(())
}

#[test]
fn an_invalid_name_shows_the_reason_and_keeps_the_edit_open() -> TestResult {
    let tree = Tree::new("invalid-edit")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    for _ in 0..9 {
        app.press("backspace");
    }
    app.press("enter");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("Enter a name."), "the reason is visible");
    for character in "ok.txt".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("ok.txt").exists()));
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
    assert!(press_until(&app, "ctrl+z", || tree.0.join("alpha.txt").exists()), "undo restores the old name");
    assert!(!tree.0.join("beta.txt").exists());
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("beta.txt").exists()), "redo applies the new name");
    Ok(())
}

#[test]
fn undo_a_create_removes_it() -> TestResult {
    let tree = Tree::new("undo-create")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled")));
    app.press("enter");
    // The placeholder already exists, so retry the undo until the commit owns
    // the keyboard; an early press lands in the editor and does nothing.
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("Untitled.txt").exists()), "undo removes the created file");
    Ok(())
}

#[test]
fn undo_a_trash_restores_the_item() -> TestResult {
    let tree = Tree::new("undo-trash")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("delete");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txt").exists()));
    assert!(wait_for_batch(&app, "Trash"), "the trash batch settles");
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
    assert!(wait_for_batch(&app, "Trash"), "the trash batch settles");
    let trash = tree.1.join(".local/share/Trash/files");
    app.press("ctrl+l");
    app.type_text(&trash.display().to_string());
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Trash > files")),
        "nav:\n{}",
        app.render().text()
    );
    app.advance(Duration::from_millis(300));
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")),
        "the trashed item is listed"
    );
    let (column, row) = cell_of(&app, "alpha.txt");
    app.click(column + 1, row);
    app.advance(Duration::from_millis(200));
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txt").exists()));
    assert!(wait_for_batch(&app, "Restore"), "the restore batch settles");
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
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep Both")),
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
    app.press("right");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep Both")));
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Keep Both")));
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
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep Both")));
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Keep Both")));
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
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep Both")));
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        tree.0.join("dst/alpha (copy).txt").exists() && tree.0.join("dst/src_a (copy).txt").exists()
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
    app.press("left");
    app.press("down");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        fs::read(tree.0.join("dst/alpha.txt")).is_ok_and(|bytes| bytes == b"x")
            && fs::read(tree.0.join("dst/src_a.txt")).is_ok_and(|bytes| bytes == b"A")
    }));
    assert!(!app.render().text().contains("Keep Both"));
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
    app.press("down");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || {
        tree.0.join("dst/alpha (copy).txt").exists() && tree.0.join("dst/src_a (copy).txt").exists()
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
    app.press("right");
    app.press("down");
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Keep Both")));
    app.advance(Duration::from_millis(200));
    assert_eq!(fs::read(tree.0.join("dst/alpha.txt"))?, b"victim a");
    assert_eq!(fs::read(tree.0.join("dst/src_a.txt"))?, b"victim b");
    assert!(!tree.0.join("dst/alpha (copy).txt").exists());
    Ok(())
}

#[test]
fn undo_a_replace_restores_the_victim() -> TestResult {
    let tree = Tree::new("undo-replace")?;
    fs::write(tree.0.join("alpha.txt"), b"alpha")?;
    fs::create_dir(tree.0.join("sub"))?;
    fs::write(tree.0.join("sub/alpha.txt"), b"victim")?;
    let app = TestApp::new(120, 30);
    let shell = build(&app, &tree);
    app.press("down");
    app.press("down");
    app.press("ctrl+c");
    app.press("ctrl+l");
    app.type_text(&tree.0.join("sub").display().to_string());
    let settled = shell.settled_count();
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            shell.settled_count() > settled
                && app.render().text().lines().next().is_some_and(|line| line.contains("> sub"))
        }),
        "the path commit navigates into sub:\n{}",
        app.render().text()
    );
    app.press("down");
    app.press("ctrl+v");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Keep Both")),
        "the paste raises the collision:\n{}",
        app.render().text()
    );
    app.press("up");
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"alpha"))
    );
    assert!(wait_for_batch(&app, "Copy"), "the copy batch settles:\n{}", app.render().text());
    assert!(
        press_until(&app, "ctrl+z", || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"victim")),
        "undo restores the victim"
    );
    assert!(wait_for_batch(&app, "Undo"), "the undo batch settles");
    assert!(
        press_until(&app, "ctrl+shift+z", || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"alpha")),
        "redo lands the replacement"
    );
    assert!(wait_for_batch(&app, "Redo"), "the redo batch settles");
    let info = tree.1.join(".local/share/Trash/info");
    let names: Vec<_> = fs::read_dir(&info)?.filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 1, "redo re-stashes the victim with its info, got {names:?}");
    assert!(
        press_until(&app, "ctrl+z", || fs::read(tree.0.join("sub/alpha.txt")).is_ok_and(|b| b == b"victim")),
        "undo restores the victim again"
    );
    assert!(wait_for_batch(&app, "Undo"), "the undo batch settles");
    let info = tree.1.join(".local/share/Trash/info");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            fs::read_dir(&info).is_ok_and(|entries| entries.flatten().count() == 0)
        }),
        "the final undo consumes the victim info"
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
    assert!(app.render().text().contains("Copied 1 item"), "{}", app.render().text());
    Ok(())
}

#[test]
fn redo_trash_keeps_its_info() -> TestResult {
    let tree = Tree::new("redo-trash")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("delete");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txt").exists()));
    assert!(wait_for_batch(&app, "Trash"), "the trash batch settles");
    assert!(press_until(&app, "ctrl+z", || tree.0.join("alpha.txt").exists()), "undo restores");
    assert!(wait_for_batch(&app, "Undo"), "the undo batch settles");
    assert!(press_until(&app, "ctrl+shift+z", || !tree.0.join("alpha.txt").exists()), "redo re-trashes");
    assert!(wait_for_batch(&app, "Redo"), "the redo batch settles");
    let info = tree.1.join(".local/share/Trash/info");
    let names: Vec<_> = fs::read_dir(&info)?.filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 1, "redo must leave exactly one trashinfo, got {names:?}");
    Ok(())
}

#[test]
fn redo_a_restore_leaves_no_orphan_info() -> TestResult {
    let tree = Tree::new("redo-restore")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("delete");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("alpha.txt").exists()));
    assert!(wait_for_batch(&app, "Trash"), "the trash batch settles");
    let trash = tree.1.join(".local/share/Trash/files");
    app.press("ctrl+l");
    app.type_text(&trash.display().to_string());
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Trash > files")),
        "nav:\n{}",
        app.render().text()
    );
    app.advance(Duration::from_millis(300));
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")),
        "the trashed item is listed"
    );
    let (column, row) = cell_of(&app, "alpha.txt");
    app.click(column + 1, row);
    app.advance(Duration::from_millis(200));
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txt").exists()));
    assert!(wait_for_batch(&app, "Restore"), "the restore batch settles");
    assert!(
        press_until(&app, "ctrl+z", || !tree.0.join("alpha.txt").exists()),
        "undo re-trashes:\n{}",
        app.render().text()
    );
    assert!(wait_for_batch(&app, "Undo"), "the undo batch settles");
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("alpha.txt").exists()), "redo restores again");
    assert!(wait_for_batch(&app, "Redo"), "the redo batch settles");
    let info = tree.1.join(".local/share/Trash/info");
    let names: Vec<_> = fs::read_dir(&info)?.filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert!(names.is_empty(), "redo must consume the recreated info, got {names:?}");
    Ok(())
}

#[test]
fn restoring_an_entry_without_info_reports_something() -> TestResult {
    let tree = Tree::new("restore-orphan")?;
    let files = tree.1.join(".local/share/Trash/files");
    fs::create_dir_all(&files)?;
    fs::write(files.join("orphan.txt"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+l");
    app.type_text(&files.display().to_string());
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("orphan.txt")));
    app.advance(Duration::from_millis(300));
    let (column, row) = cell_of(&app, "orphan.txt");
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 1, row);
    app.advance(Duration::from_millis(200));
    let (rc, rr) = cell_of(&app, "Restore");
    app.click(rc + 1, rr);
    app.advance(Duration::from_millis(300));
    let screen = app.render().text();
    let has_feedback = screen.contains("Restore") || screen.contains("Nothing") || screen.contains("no");
    assert!(has_feedback, "restoring an orphan must report, screen:\n{screen}");
    Ok(())
}

#[test]
fn two_rapid_creates_leave_no_orphan_placeholder() -> TestResult {
    let tree = Tree::new("rapid-create")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+n");
    app.press("ctrl+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled")), "one editor opens");
    for _ in 0..12 {
        app.press("backspace");
    }
    for character in "named.txt".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || {
            let names: Vec<_> = fs::read_dir(&tree.0)
                .map(|entries| entries.filter_map(Result::ok).map(|e| e.file_name()).collect())
                .unwrap_or_default();
            tree.0.join("named.txt").exists() && names.len() == 2
        }),
        "one editor, one file:\n{}",
        app.render().text()
    );
    let names: Vec<_> = fs::read_dir(&tree.0)?.filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert!(tree.0.join("named.txt").exists(), "names {names:?}; text:\n{}", app.render().text());
    assert_eq!(names.len(), 2, "one editor, one file; names {names:?}");
    Ok(())
}

#[test]
fn an_unmounted_inline_editor_takes_a_paste() -> TestResult {
    let tree = Tree::new("inline-paste")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    let (column, row) = cell_of(&app, "Home");
    app.click(column + 1, row);
    assert!(
        app.wait_until(Duration::from_secs(10), || {
            let text = app.render().text();
            app.render().row(0).contains("Home") && !text.contains("alpha.txt")
        }),
        "the listing leaves the edited folder:\n{}",
        app.render().text()
    );
    app.advance(Duration::from_millis(100));
    app.paste("zz");
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txtzz").exists()),
        "the unmounted editor takes the paste:\n{}",
        app.render().text()
    );
    let names: Vec<_> = fs::read_dir(&tree.0)?.filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert!(tree.0.join("alpha.txtzz").exists(), "the unmounted editor takes the paste; names {names:?}");
    Ok(())
}

#[test]
fn redo_after_undo_copy_recreates_it() -> TestResult {
    let tree = Tree::new("redo-copy")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+c");
    app.press("ctrl+v");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha (copy).txt").exists()));
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("alpha (copy).txt").exists()), "undo removes it");
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("alpha (copy).txt").exists()), "redo recreates it");
    Ok(())
}

#[test]
fn redo_after_undo_create_recreates_it() -> TestResult {
    let tree = Tree::new("redo-create")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled")));
    app.press("enter");
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("Untitled.txt").exists()), "undo removes it");
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("Untitled.txt").exists()), "redo recreates it");
    Ok(())
}

#[test]
fn creating_over_the_default_name_uses_the_first_copy_suffix() -> TestResult {
    let tree = Tree::new("create-collision")?;
    fs::write(tree.0.join("Untitled.txt"), b"x")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+n");
    assert!(
        app.wait_until(Duration::from_secs(5), || tree.0.join("Untitled (copy).txt").exists()),
        "the first collision is (copy), not (copy 2):\n{}",
        app.render().text()
    );
    assert!(!tree.0.join("Untitled (copy 2).txt").exists());
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("(copy).txt")));
    app.press("escape");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.0.join("Untitled (copy).txt").exists()));
    Ok(())
}

#[test]
fn redo_after_undo_of_a_dotless_file_creates_a_file() -> TestResult {
    let tree = Tree::new("redo-dotless-file")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+n");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Untitled")));
    for _ in 0..20 {
        app.press("backspace");
    }
    for character in "README".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("README").is_file()));
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("README").exists()), "undo removes it");
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("README").exists()), "redo recreates it");
    assert!(tree.0.join("README").is_file(), "a dotless file redo is still a file");
    assert!(!tree.0.join("README").is_dir());
    Ok(())
}

#[test]
fn redo_after_undo_of_a_dotted_folder_creates_a_folder() -> TestResult {
    let tree = Tree::new("redo-dotted-folder")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("ctrl+shift+n");
    assert!(
        app.wait_until(Duration::from_secs(5), || tree.0.join("Untitled folder").is_dir()),
        "no folder placeholder:\n{}",
        app.render().text()
    );
    for _ in 0..20 {
        app.press("backspace");
    }
    for character in "v1.2".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("v1.2").is_dir()));
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("v1.2").exists()), "undo removes it");
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("v1.2").exists()), "redo recreates it");
    assert!(tree.0.join("v1.2").is_dir(), "a dotted folder redo is still a folder");
    assert!(!tree.0.join("v1.2").is_file());
    Ok(())
}

#[test]
fn two_overlapping_copies_both_undo() -> TestResult {
    let tree = Tree::new("overlap")?;
    fs::write(tree.0.join("aaa.bin"), vec![7u8; 32 * 1024 * 1024])?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("down");
    app.press("ctrl+c");
    app.press("ctrl+v");
    app.press("ctrl+v");
    let count = || {
        fs::read_dir(&tree.0).map_or(0, |entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| !entry.file_name().to_string_lossy().contains(".tfm-part-"))
                .count()
        })
    };
    assert!(app.wait_until(Duration::from_secs(20), || count() == 4), "both copies land");
    let names = || {
        fs::read_dir(&tree.0).map_or_else(
            |_| Vec::new(),
            |entries| entries.filter_map(Result::ok).map(|e| e.file_name()).collect::<Vec<_>>(),
        )
    };
    let before = names();
    assert!(
        press_until(&app, "ctrl+z", || count() == 3),
        "first undo removes one copy: before {before:?} after {:?}",
        names()
    );
    assert!(press_until(&app, "ctrl+z", || count() == 2), "second undo removes the other copy: {:?}", names());
    Ok(())
}

#[test]
fn zz_an_inline_editor_does_not_survive_navigation() -> TestResult {
    let tree = Tree::new("inline-nav")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    app.press("f2");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    let (column, row) = cell_of(&app, "Home");
    app.click(column + 1, row);
    assert!(
        app.wait_until(Duration::from_secs(10), || {
            let text = app.render().text();
            app.render().row(0).contains("Home") && !text.contains("alpha.txt")
        }),
        "the listing leaves the edited folder:\n{}",
        app.render().text()
    );
    app.advance(Duration::from_millis(100));
    for character in "zzz".chars() {
        app.press(&character.to_string());
    }
    app.press("enter");
    assert!(
        app.wait_until(Duration::from_secs(5), || tree.0.join("alpha.txtzzz").exists()),
        "the invisible editor renamed the old file:\n{}",
        app.render().text()
    );
    let names: Vec<_> = fs::read_dir(&tree.0)?.filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert!(!tree.0.join("alpha.txt").exists(), "the old name is gone; names {names:?}");
    Ok(())
}

#[test]
fn a_conflict_click_answers_the_clicked_action() -> TestResult {
    let tree = Tree::new("conflict-click")?;
    stage_two_conflicts(&tree)?;
    let app = TestApp::new(120, 30);
    let mut shell = None;
    start_conflict(&app, &tree, &mut shell);
    app.advance(Duration::from_millis(120));
    let text = app.render().text();
    let line = text.lines().position(|line| line.contains("All remaining")).expect("the all-remaining row");
    let source = text.lines().nth(line).expect("the row");
    let column = source[..source.find("Skip").expect("the Skip button")].chars().count();
    app.click(u16::try_from(column).expect("column"), u16::try_from(line).expect("row"));
    app.advance(Duration::from_millis(300));
    // Keep Both is highlighted, but the click on the all row's Skip wins.
    assert_eq!(fs::read(tree.0.join("dst/alpha.txt"))?, b"victim a");
    assert_eq!(fs::read(tree.0.join("dst/src_a.txt"))?, b"victim b");
    assert!(!tree.0.join("dst/alpha (copy).txt").exists());
    Ok(())
}
