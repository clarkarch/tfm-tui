//! Throwaway diagnostic: render the context menu, its Settings page, the Add
//! panel, and the dialogs in both interface styles and two sizes.
//!
//! PPM frames are converted to PNG with `magick` under `/tmp/opencode`.
#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::panic,
    unsafe_code,
    reason = "throwaway diagnostic harness"
)]

use opentui::input::{MouseButton, MouseEventKind};
use opentui::testing::TestApp;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use tfm::config::{
    BrowserSettings, Config, ConfigLocation, ConfigOrigin, ContextMenuSettings, LoadedConfig, UiSettings, UiStyle,
};
use tfm::icons::IconSettings;
use tfm::keys::config::KeyConfig;
use tfm::launch::Target;
use tfm::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

mod shot;

const OUT: &str = "/tmp/opencode";

struct Tree {
    root: PathBuf,
    home: PathBuf,
}

impl Tree {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tfm-shot-{label}-{}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-shot-{label}-{}-home", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(home.join(".config")).unwrap();
        for name in ["alpha.txt", "beta.txt", "notes.md", "photo.png", "archive.zip", "main.rs", "lib.rs"] {
            fs::write(root.join(name), b"hello").unwrap();
        }
        fs::create_dir(root.join("dst")).unwrap();
        fs::write(root.join("dst/alpha.txt"), b"victim").unwrap();
        Self { root, home }
    }

    fn conflict(label: &str) -> Self {
        let tree = Self::new(label);
        let _ = fs::remove_dir_all(&tree.root);
        fs::create_dir_all(&tree.root).unwrap();
        fs::create_dir_all(tree.root.join("dst")).unwrap();
        fs::write(tree.root.join("alpha.txt"), b"hello").unwrap();
        fs::write(tree.root.join("dst/alpha.txt"), b"victim").unwrap();
        tree
    }

    fn loaded(&self, style: UiStyle) -> LoadedConfig {
        let mut context = ContextMenuSettings::default();
        let mut submenu = tfm::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries.push(tfm::config::MenuEntry::builtin(tfm::config::context_menu::BuiltinCommand::Copy));
        submenu.entries.push(tfm::config::MenuEntry::builtin(tfm::config::context_menu::BuiltinCommand::Cut));
        let id = submenu.session;
        context.add_submenu(submenu);
        context.layout_mut().files.insert(0, tfm::config::MenuEntry::Submenu(id));
        LoadedConfig {
            config: Config {
                browser: BrowserSettings::default(),
                behavior: tfm::config::BehaviorSettings::default(),
                preview: tfm::config::PreviewSettings::default(),
                terminal: tfm::config::TerminalSettings::default(),
                keys: KeyConfig::default(),
                theme: ThemeSettings::new(ThemeName::default(), ThemeMode::Dark, ThemeOverrides::default()),
                ui: UiSettings::new(style, tfm::config::TransparentBg::Off),
                sidebar: tfm::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                status_bar: tfm::config::StatusBarSettings::default(),
                advanced: tfm::config::AdvancedSettings::default(),
                performance: tfm::config::PerformanceSettings::default(),
                notifications: tfm::config::NotificationSettings::default(),
                animations: tfm::config::AnimationSettings::default(),
                fun: tfm::config::FunSettings::default(),
                context_menu: context,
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

fn style_name(style: UiStyle) -> &'static str {
    match style {
        UiStyle::Solid => "solid",
        UiStyle::Outline => "outline",
    }
}

fn save(app: &TestApp, name: &str) {
    let ppm = format!("{OUT}/{name}.ppm");
    shot::save(app, &ppm).unwrap();
    let png = format!("{OUT}/{name}.png");
    let status = std::process::Command::new("magick").arg(&ppm).arg(&png).status().unwrap();
    assert!(status.success());
    let _ = fs::remove_file(ppm);
}

fn wait(app: &TestApp, needle: &str) {
    assert!(app.wait_until(Duration::from_secs(10), || app.render().text().contains(needle)), "{needle}");
}

fn cell_of(app: &TestApp, needle: &str) -> (u16, u16) {
    let frame = app.render();
    let text = frame.text();
    for row in 0..frame.height {
        let line = text.lines().nth(usize::try_from(row).unwrap_or(usize::MAX)).unwrap_or("");
        if let Some(byte) = line.find(needle) {
            let column = line[..byte].chars().count();
            return (u16::try_from(column).unwrap(), u16::try_from(row).unwrap());
        }
    }
    panic!("{needle} not found");
}

fn click_text(app: &TestApp, needle: &str) {
    let (x, y) = cell_of(app, needle);
    app.mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    app.mouse(MouseEventKind::Up(MouseButton::Left), x, y);
}

fn open_menu(app: &TestApp) {
    let (x, y) = cell_of(app, "alpha.txt");
    app.mouse(MouseEventKind::Down(MouseButton::Right), x + 4, y);
    wait(app, "Customize this menu...");
}

fn open_settings(app: &TestApp) {
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..7 {
        app.press("down");
    }
    app.press("enter");
    wait(app, "Layout");
}

fn render_style(style: UiStyle, width: u16, height: u16) {
    let name = style_name(style);
    let size = format!("{width}x{height}");

    let menu_tree = Tree::new(&format!("menu-{name}-{size}"));
    let menu_app = TestApp::new(width, height);
    let menu_loaded = menu_tree.loaded(style);
    let _menu_shell = tfm::shell::build_with_loaded_config_and_places(
        &menu_app,
        &menu_tree.target(),
        &menu_loaded,
        Some(menu_tree.places()),
    );
    wait(&menu_app, "alpha.txt");
    open_menu(&menu_app);
    click_text(&menu_app, "Open with");
    menu_app.advance(Duration::from_millis(120));

    save(&menu_app, &format!("context-{name}-{size}-menu"));

    let page_tree = Tree::new(&format!("page-{name}-{size}"));
    let page_app = TestApp::new(width, height);
    let page_loaded = page_tree.loaded(style);
    let _page_shell = tfm::shell::build_with_loaded_config_and_places(
        &page_app,
        &page_tree.target(),
        &page_loaded,
        Some(page_tree.places()),
    );
    wait(&page_app, "alpha.txt");
    open_settings(&page_app);
    page_app.advance(Duration::from_millis(120));

    save(&page_app, &format!("context-{name}-{size}-page"));
    page_app.press("insert");
    page_app.advance(Duration::from_millis(80));
    save(&page_app, &format!("context-{name}-{size}-add"));

    click_text(&page_app, "Commands");
    page_app.advance(Duration::from_millis(80));
    click_text(&page_app, "New command...");
    wait(&page_app, "Label");
    page_app.advance(Duration::from_millis(80));
    save(&page_app, &format!("context-{name}-{size}-editor"));
    page_app.press("escape");
    page_app.advance(Duration::from_millis(80));

    let confirm_tree = Tree::new(&format!("confirm-{name}-{size}"));
    let confirm_app = TestApp::new(width, height);
    let confirm_loaded = confirm_tree.loaded(style);
    let _confirm_shell = tfm::shell::build_with_loaded_config_and_places(
        &confirm_app,
        &confirm_tree.target(),
        &confirm_loaded,
        Some(confirm_tree.places()),
    );
    wait(&confirm_app, "alpha.txt");
    open_settings(&confirm_app);
    click_text(&confirm_app, "Extras");
    confirm_app.advance(Duration::from_millis(80));
    click_text(&confirm_app, "Reset all menus...");
    wait(&confirm_app, "Reset all menus?");

    confirm_app.advance(Duration::from_millis(80));
    save(&confirm_app, &format!("context-{name}-{size}-confirm"));

    let conflict_tree = Tree::conflict(&format!("conflict-{name}-{size}"));
    let conflict_app = TestApp::new(width, height);
    let conflict_loaded = conflict_tree.loaded(style);
    let _conflict_shell = tfm::shell::build_with_loaded_config_and_places(
        &conflict_app,
        &conflict_tree.target(),
        &conflict_loaded,
        Some(conflict_tree.places()),
    );
    wait(&conflict_app, "alpha.txt");
    click_text(&conflict_app, "alpha.txt");
    conflict_app.press("shift+right");
    conflict_app.press("ctrl+c");
    conflict_app.advance(Duration::from_millis(300));
    conflict_app.press("ctrl+l");
    conflict_app.type_text(&conflict_tree.root.join("dst").display().to_string());
    conflict_app.press("enter");
    wait(&conflict_app, "→ dst");
    conflict_app.press("ctrl+v");
    conflict_app.advance(Duration::from_millis(500));

    wait(&conflict_app, "Keep Both");
    conflict_app.advance(Duration::from_millis(80));
    save(&conflict_app, &format!("context-{name}-{size}-conflict"));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[allow(unsafe_code, reason = "the harness sets the same test gate integration tests use")]
    unsafe {
        std::env::set_var("TFM_NO_OPEN", "1");
    }
    fs::create_dir_all(OUT)?;
    for style in [UiStyle::Solid, UiStyle::Outline] {
        for (width, height) in [(120_u16, 32_u16), (80, 24)] {
            render_style(style, width, height);
        }
    }
    Ok(())
}
