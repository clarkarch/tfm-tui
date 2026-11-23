//! Throwaway diagnostic: render `TestApp` frames to PPM for visual review.
//!
//! Convert with any PPM-to-PNG tool; the repo keeps no image-format dependency.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use opentui::testing::TestApp;
use std::fs;
use std::time::Duration;
use tfm::launch::Target;
use tiny_skia::{Color, Paint, Pixmap, Rect, Transform};

const CELL_W: f32 = 8.0;
const CELL_H: f32 = 16.0;

fn draw_cell(pixmap: &mut Pixmap, x: f32, y: f32, symbol: &str, fg: (u8, u8, u8), bg: (u8, u8, u8)) {
    let px = x * CELL_W;
    let py = y * CELL_H;
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(bg.0, bg.1, bg.2, 255));
    if let Some(rect) = Rect::from_xywh(px, py, CELL_W, CELL_H) {
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
    paint.set_color(Color::from_rgba8(fg.0, fg.1, fg.2, 255));
    // Half-block and quadrant glyphs: draw the lit subregions.
    let half_w = CELL_W / 2.0;
    let half_h = CELL_H / 2.0;
    let quads: &[(f32, f32)] = match symbol {
        "█" => &[(0.0, 0.0), (half_w, 0.0), (0.0, half_h), (half_w, half_h)],
        "▀" => &[(0.0, 0.0), (half_w, 0.0)],
        "▄" => &[(0.0, half_h), (half_w, half_h)],
        "▌" => &[(0.0, 0.0), (0.0, half_h)],
        "▐" => &[(half_w, 0.0), (half_w, half_h)],
        "▘" => &[(0.0, 0.0)],
        "▝" => &[(half_w, 0.0)],
        "▖" => &[(0.0, half_h)],
        "▗" => &[(half_w, half_h)],
        "▛" => &[(0.0, 0.0), (half_w, 0.0), (0.0, half_h)],
        "▜" => &[(0.0, 0.0), (half_w, 0.0), (half_w, half_h)],
        "▙" => &[(0.0, 0.0), (0.0, half_h), (half_w, half_h)],
        "▟" => &[(half_w, 0.0), (0.0, half_h), (half_w, half_h)],
        "▚" => &[(0.0, 0.0), (half_w, half_h)],
        "▞" => &[(half_w, 0.0), (0.0, half_h)],
        _ => &[],
    };
    let is_block = !quads.is_empty();
    for (qx, qy) in quads {
        if let Some(rect) = Rect::from_xywh(px + qx, py + qy, half_w, half_h) {
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
    if !is_block && symbol != " " && !symbol.is_empty() {
        // Text placeholder: a small dot so labels stay visible in reviews.
        if let Some(rect) = Rect::from_xywh(px + 2.0, py + 5.0, CELL_W - 4.0, CELL_H - 10.0) {
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
}

fn save(app: &TestApp, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let frame = app.render();
    let width = u16::try_from(frame.width).unwrap_or(u16::MAX);
    let height = u16::try_from(frame.height).unwrap_or(u16::MAX);
    let mut pixmap = Pixmap::new(u32::from(width) * 8, u32::from(height) * 16).ok_or("pixmap allocation")?;
    for y in 0..height {
        for x in 0..width {
            if let Some(cell) = frame.cell(u32::from(x), u32::from(y)) {
                draw_cell(
                    &mut pixmap,
                    f32::from(x),
                    f32::from(y),
                    &cell.symbol,
                    (cell.fg.r, cell.fg.g, cell.fg.b),
                    (cell.bg.r, cell.bg.g, cell.bg.b),
                );
            }
        }
    }
    let mut bytes = format!("P6\n{} {}\n255\n", pixmap.width(), pixmap.height()).into_bytes();
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        bytes.extend_from_slice(&[c.red(), c.green(), c.blue()]);
    }
    fs::write(path, bytes)?;
    println!("saved {path}");
    Ok(())
}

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
    save(&app, "/tmp/opencode/shot-grid.ppm")?;

    app.press("tab");
    app.press("down");
    app.press("down");
    save(&app, "/tmp/opencode/shot-sidebar-cursor.ppm")?;
    app.press("enter");
    save(&app, "/tmp/opencode/shot-sidebar-navigated.ppm")?;

    app.press("right");
    app.press("down");
    app.press("down");
    save(&app, "/tmp/opencode/shot-selection.ppm")?;

    app.press("escape");
    save(&app, "/tmp/opencode/shot-menu.ppm")?;

    app.press("down");
    app.press("enter");
    save(&app, "/tmp/opencode/shot-settings.ppm")?;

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
    save(&keys, "/tmp/opencode/shot-keys-capture.ppm")?;

    let search = TestApp::new(120, 24);
    let _search_shell = tfm::shell::build_with_places(&search, &target, places.clone());
    search.press("/");
    search.type_text("rep");
    search.advance(Duration::from_millis(200));
    save(&search, "/tmp/opencode/shot-search-hit.ppm")?;
    search.press("escape");

    let empty = TestApp::new(120, 24);
    let _empty_shell = tfm::shell::build_with_places(&empty, &target, places.clone());
    empty.press("/");
    empty.type_text("zz");
    empty.advance(Duration::from_millis(200));
    save(&empty, "/tmp/opencode/shot-search-empty.ppm")?;

    let short = TestApp::new(120, 16);
    let _short_shell = tfm::shell::build_with_places(&short, &target, places.clone());
    short.press("escape");
    short.press("down");
    short.press("enter");
    for _ in 0..13 {
        short.press("down");
    }
    save(&short, "/tmp/opencode/shot-settings-short.ppm")?;

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&places_home);
    Ok(())
}
