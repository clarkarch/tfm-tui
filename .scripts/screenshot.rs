//! Throwaway diagnostic: render `TestApp` frames to PPM for visual review.
//!
//! Convert with any PPM-to-PNG tool; the repo keeps no image-format dependency.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use opentui::testing::TestApp;
use std::fs;
use std::time::Duration;
use tfm::launch::Target;

mod shot;

#[allow(clippy::too_many_lines, reason = "one throwaway review sequence")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join("tfm-screenshot");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    for name in ["main.rs", "lib.rs", "notes.md", "photo.png", "archive.zip", "song.mp3", "data.json", "report.pdf"] {
        fs::write(root.join(name), b"hello world")?;
    }
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("assets"))?;

    // Injected places home so the review shots are deterministic.
    let places_home = std::env::temp_dir().join("tfm-screenshot-home");
    let _ = fs::remove_dir_all(&places_home);
    for name in ["Documents", "Downloads", "Music", "projects"] {
        fs::create_dir_all(places_home.join(name))?;
    }
    fs::create_dir_all(places_home.join(".config/gtk-3.0"))?;
    fs::write(
        places_home.join(".config/user-dirs.dirs"),
        "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"$HOME/Music\"\n",
    )?;
    fs::write(
        places_home.join(".config/gtk-3.0/bookmarks"),
        format!("file://{} projects\n", places_home.join("projects").display()),
    )?;
    let data_home = places_home.join(".local/share");
    let state_home = places_home.join(".local/state");
    fs::create_dir_all(data_home.join("Trash/files"))?;
    fs::create_dir_all(state_home.join("tfm"))?;
    fs::write(root.join("opened.md"), b"opened")?;
    fs::write(root.join("pinned.rs"), b"pinned")?;
    fs::write(data_home.join("Trash/files/old.txt"), b"old")?;
    fs::write(
        data_home.join("recently-used.xbel"),
        format!(
            "<xbel><bookmark href=\"file://{}\" modified=\"2026-11-20T10:00:00Z\"/></xbel>",
            root.join("opened.md").display()
        ),
    )?;
    fs::write(state_home.join("tfm/starred.list"), format!("{}\n", root.join("pinned.rs").display()))?;
    let places = tfm::places::PlacesEnvironment::new(places_home.clone(), places_home.join(".config"));

    let app = TestApp::new(120, 24);
    let target = Target { directory: root.clone(), selected: None, explicit: false };
    let _shell = tfm::shell::build_with_places(&app, &target, places.clone());
    shot::save(&app, "/tmp/opencode/shot-grid.ppm")?;
    app.press("f2");
    app.advance(Duration::from_millis(50));
    shot::save(&app, "/tmp/opencode/shot-rename.ppm")?;
    app.press("escape");

    app.press("tab");
    app.press("down");
    app.press("down");
    shot::save(&app, "/tmp/opencode/shot-sidebar-cursor.ppm")?;
    app.press("enter");
    shot::save(&app, "/tmp/opencode/shot-sidebar-navigated.ppm")?;

    app.press("right");
    app.press("down");
    app.press("down");
    shot::save(&app, "/tmp/opencode/shot-selection.ppm")?;

    app.press("escape");
    shot::save(&app, "/tmp/opencode/shot-menu.ppm")?;

    app.press("down");
    app.press("enter");
    shot::save(&app, "/tmp/opencode/shot-settings.ppm")?;

    let keys = TestApp::new(120, 24);
    let _keys_shell = tfm::shell::build_with_places(&keys, &target, places.clone());
    keys.press("escape");
    keys.press("down");
    keys.press("enter");
    keys.press("tab");
    for _ in 0..3 {
        keys.press("down");
    }
    keys.press("enter");
    keys.press("down");
    keys.press("down");
    keys.press("enter");
    shot::save(&keys, "/tmp/opencode/shot-keys-capture.ppm")?;

    let search = TestApp::new(120, 24);
    let _search_shell = tfm::shell::build_with_places(&search, &target, places.clone());
    search.press("/");
    search.type_text("rep");
    search.advance(Duration::from_millis(200));
    shot::save(&search, "/tmp/opencode/shot-search-hit.ppm")?;
    search.press("escape");

    let empty = TestApp::new(120, 24);
    let _empty_shell = tfm::shell::build_with_places(&empty, &target, places.clone());
    empty.press("/");
    empty.type_text("zz");
    empty.advance(Duration::from_millis(200));
    shot::save(&empty, "/tmp/opencode/shot-search-empty.ppm")?;

    let short = TestApp::new(120, 16);
    let _short_shell = tfm::shell::build_with_places(&short, &target, places.clone());
    short.press("escape");
    short.press("down");
    short.press("enter");
    for _ in 0..13 {
        short.press("down");
    }
    shot::save(&short, "/tmp/opencode/shot-settings-short.ppm")?;

    let bulk = TestApp::new(120, 24);
    let _bulk_shell = tfm::shell::build_with_places(&bulk, &target, places.clone());
    bulk.press("ctrl+a");
    bulk.press("f2");
    bulk.type_text("trip");
    bulk.advance(Duration::from_millis(50));
    shot::save(&bulk, "/tmp/opencode/shot-bulk-rename.ppm")?;

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&places_home);
    Ok(())
}
