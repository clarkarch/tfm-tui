//! Check that the file grid paints real directory entries.

use opentui::testing::TestApp;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tfm::launch::Target;

static NEXT: AtomicU64 = AtomicU64::new(0);

type TestResult = Result<(), Box<dyn Error>>;

struct TempTree {
    root: PathBuf,
}

impl TempTree {
    fn new() -> Result<Self, Box<dyn Error>> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-grid-{}-{id}", std::process::id()));
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_grid_paints_directory_entries_and_moves_focus() -> TestResult {
    let tree = TempTree::new()?;
    fs::write(tree.root.join("alpha.txt"), b"a")?;
    fs::write(tree.root.join("beta.rs"), b"b")?;
    fs::create_dir(tree.root.join("folder"))?;

    let app = TestApp::new(120, 24);
    let target = Target { directory: tree.root.clone(), selected: None, explicit: false };
    let _shell = tfm::shell::build(&app, &target);

    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("alpha.txt"), "the first tile should paint:\n{text}");
    assert!(text.contains("beta.rs"), "the second tile should paint:\n{text}");
    assert!(text.contains("folder"), "the folder tile should paint:\n{text}");
    assert!(text.contains("alpha.txt"), "the focused path should be in the status bar:\n{text}");

    app.press("down");
    let moved = app.render().text();
    assert!(moved.contains("beta.rs"), "the focused path should advance:\n{moved}");

    Ok(())
}

#[test]
fn the_yazi_preset_uses_its_own_movement_keys() -> TestResult {
    let tree = TempTree::new()?;
    fs::write(tree.root.join("alpha.txt"), b"a")?;
    fs::write(tree.root.join("beta.rs"), b"b")?;

    let config_path = tree.root.join("config.toml");
    fs::write(&config_path, "[keys]\npreset = \"yazi\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config_path))?;

    let app = TestApp::new(120, 24);
    let target = Target { directory: tree.root.clone(), selected: None, explicit: false };
    let _shell = tfm::shell::build_with_loaded_config(&app, &target, &loaded);

    assert!(app.render().text().contains("alpha.txt"));
    app.press("j");
    let moved = app.render().text();
    assert!(moved.contains("beta.rs"), "yazi j should move focus down:\n{moved}");

    Ok(())
}

#[test]
fn a_custom_binding_overrides_the_preset() -> TestResult {
    let tree = TempTree::new()?;
    fs::write(tree.root.join("alpha.txt"), b"a")?;
    fs::write(tree.root.join("beta.rs"), b"b")?;

    let config_path = tree.root.join("config.toml");
    fs::write(&config_path, "[keys]\n\"move.next\" = [\"n\"]\n")?;
    let loaded = tfm::config::load_startup(Some(&config_path))?;

    let app = TestApp::new(120, 24);
    let target = Target { directory: tree.root.clone(), selected: None, explicit: false };
    let _shell = tfm::shell::build_with_loaded_config(&app, &target, &loaded);

    app.press("n");
    assert!(app.render().text().contains("beta.rs"));

    Ok(())
}
