//! Right-click selection, menu opening, and Settings category coverage.
#![allow(clippy::panic, reason = "test helpers report a missing cell directly")]
#![allow(clippy::indexing_slicing, reason = "the tar fixture writes fixed header offsets")]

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
                fun: tfm::config::FunSettings::default(),
                context_menu: {
                    let mut c = tfm::config::ContextMenuSettings::default();
                    c.set_enabled(true);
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
    tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    )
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
    assert!(!app.render().text().contains("Customize This Menu…"), "the customize row stays off by default");
    app.press("escape");
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("Move to Trash"));
    Ok(())
}

#[test]
fn a_disabled_right_click_changes_nothing() -> TestResult {
    let tree = Tree::new("disabled")?;
    let app = TestApp::new(100, 30);
    support::no_open();
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_enabled(false);
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("down");
    app.advance(Duration::from_millis(80));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    let _ = app.wait_until(Duration::from_millis(400), || false);
    let text = app.render().text();
    assert!(!text.contains("Copy"), "no menu row appears:\n{text}");
    assert!(text.contains("1 selected"), "the right click does not re-select:\n{text}");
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
    assert!(wait(&app, "Copy 2 Items"), "the labels show the count");
    Ok(())
}

#[test]
fn the_count_toggle_off_keeps_plain_labels() -> TestResult {
    let tree = Tree::new("plain-labels")?;
    let app = TestApp::new(100, 30);
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_label_counts(false);
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+a");
    app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    let _ = wait(&app, "Copy");
    let text = app.render().text();
    assert!(text.contains("Move to Trash"), "{text}");
    assert!(!text.contains("Copy 2 Items"), "no count reaches the labels:\n{text}");
    Ok(())
}

/// Whether either icon cell before one menu row label is painted.
///
/// The row icon is two cells wide with one gap before the label, so the icon
/// sits at `label_column - 2` and `label_column - 3`. A pending raster leaves
/// those cells blank, so any symbol there proves a presentation arrived.
fn menu_icon_present(app: &TestApp, label: &str) -> bool {
    let frame = app.render();
    let text = frame.text();
    let Some(row) = text.lines().position(|line| line.contains(label)) else {
        return false;
    };
    let Some(source) = text.lines().nth(row) else {
        return false;
    };
    let Some(byte) = source.find(label) else {
        return false;
    };
    let column = u16::try_from(source[..byte].chars().count()).unwrap_or(0);
    let row = u16::try_from(row).unwrap_or(0);
    [3_u16, 2].into_iter().any(|offset| {
        frame
            .cell(u32::from(column.saturating_sub(offset)), u32::from(row))
            .is_some_and(|cell| !cell.symbol.trim().is_empty())
    })
}

#[test]
fn a_settled_menu_raster_reaches_its_slot() -> TestResult {
    let tree = Tree::new("menu-icons")?;
    let app = TestApp::new(100, 30);
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_show_icons(true);
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    // Test timers ride the manual clock, so walk past the protocol deadline.
    app.advance(Duration::from_millis(320));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    // The anchored menu is not one of the surfaces the raster settle repaints
    // by default, so only its own re-sync can fill the slot.
    assert!(
        app.wait_until(Duration::from_secs(5), || menu_icon_present(&app, "Copy")),
        "the settled menu raster reaches its slot:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn the_settings_category_shows_the_tabs() -> TestResult {
    let tree = Tree::new("settings")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..9 {
        app.press("down");
    }
    app.press("enter");
    let text = app.render().text();
    assert!(text.contains("Pick a surface"), "the category help shows:\n{text}");
    assert!(text.contains("Layout"), "the Layout tab shows:\n{text}");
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
    app.mouse(MouseEventKind::Down(MouseButton::Right), 10, 5);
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
    assert!(wait(&app, "Copy"), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("Move to Trash"));
    Ok(())
}

#[test]
fn a_right_click_elsewhere_retargets_the_menu() -> TestResult {
    let tree = Tree::new("retarget")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 50, 20);
    assert!(wait(&app, "New File"), "the menu retargets to the background");
    Ok(())
}

fn cell_of(app: &TestApp, needle: &str) -> (u16, u16) {
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let source = text.lines().nth(line).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let byte = source.find(needle).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    (u16::try_from(source[..byte].chars().count()).unwrap_or(0), u16::try_from(line).unwrap_or(0))
}

fn right_click_text(app: &TestApp, needle: &str) {
    let (column, row) = cell_of(app, needle);
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 2, row);
}

#[test]
fn a_right_click_on_a_menu_row_runs_it() -> TestResult {
    let tree = Tree::new("row")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    right_click_text(&app, "Copy");
    app.advance(Duration::from_millis(80));
    assert!(!app.render().text().contains("Move to Trash"), "the menu closes");
    assert!(wait(&app, "Copied 1 item"), "the row ran");
    Ok(())
}

/// Opens the Open flyout for one right-clicked entry.
fn open_flyout(app: &TestApp, needle: &str) {
    let (column, row) = cell_of(app, needle);
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 2, row);
    // A held right button captures the pointer, so hover updates need the Up.
    app.mouse(MouseEventKind::Up(MouseButton::Right), column + 2, row);
    assert!(wait(app, "Open"), "the menu opens");
    let (open_column, open_row) = cell_of(app, "Open");
    app.hover(open_column + 2, open_row);
}

#[test]
fn the_open_flyout_hides_open_with_default_app_on_a_folder() -> TestResult {
    let tree = Tree::new("open-default-dir")?;
    fs::create_dir(tree.root.join("folder"))?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "folder"), "the listing settles");

    open_flyout(&app, "folder");
    assert!(wait(&app, "Open in New Tab"), "the flyout opens:\n{}", app.render().text());
    assert!(
        !app.render().text().contains("Open With Default App"),
        "a folder is not opened with an app:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn open_in_new_tab_opens_the_clicked_folder_in_a_second_tab() -> TestResult {
    let tree = Tree::new("new-tab-click")?;
    fs::create_dir(tree.root.join("folder"))?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "folder"), "the listing settles");

    open_flyout(&app, "folder");
    assert!(wait(&app, "Open in New Tab"), "the flyout opens:\n{}", app.render().text());
    click_text(&app, "Open in New Tab");
    app.advance(Duration::from_millis(80));

    assert!(wait(&app, "Tab 2/2"), "a second tab opens at the folder:\n{}", app.render().text());
    Ok(())
}

#[test]
fn open_in_new_pane_turns_on_the_split_and_shows_the_folder() -> TestResult {
    let tree = Tree::new("new-pane-click")?;
    fs::create_dir(tree.root.join("folder"))?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "folder"), "the listing settles");

    open_flyout(&app, "folder");
    assert!(wait(&app, "Open in New Pane"), "the flyout opens:\n{}", app.render().text());
    click_text(&app, "Open in New Pane");
    app.advance(Duration::from_millis(120));

    let text = app.render().text();
    assert!(text.contains("alpha.txt"), "the first pane stays at the root:\n{text}");
    assert!(text.contains("This folder is empty"), "the other pane shows the folder:\n{text}");
    Ok(())
}

#[test]
fn open_with_default_app_on_a_file_closes_the_menu() -> TestResult {
    let tree = Tree::new("open-default-file")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");

    open_flyout(&app, "alpha.txt");
    assert!(wait(&app, "Open With Default App"), "the flyout opens:\n{}", app.render().text());
    click_text(&app, "Open With Default App");
    app.advance(Duration::from_millis(80));

    let text = app.render().text();
    assert!(!text.contains("Open With Default App"), "the menu closes:\n{text}");
    assert!(text.contains("beta.txt"), "the listing stays:\n{text}");
    Ok(())
}

/// The first painted divider cell inside the menu.
fn divider_cell(app: &TestApp) -> (u16, u16) {
    let text = app.render().text();
    let line = text
        .lines()
        .position(|line| line.matches('─').count() >= 10)
        .unwrap_or_else(|| panic!("a divider is visible:\n{text}"));
    let source = text.lines().nth(line).unwrap_or_else(|| panic!("divider line:\n{text}"));
    let byte = source.find('─').unwrap_or_else(|| panic!("divider column:\n{text}"));
    let column = u16::try_from(source[..byte].chars().count()).unwrap_or(0);
    (column + 3, u16::try_from(line).unwrap_or(0))
}

#[test]
fn a_left_click_on_a_divider_keeps_the_menu_open() -> TestResult {
    let tree = Tree::new("divider")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    let (column, row) = divider_cell(&app);
    app.click(column, row);
    app.advance(Duration::from_millis(80));
    assert!(app.render().text().contains("Move to Trash"), "the menu stays open after a divider click");
    Ok(())
}

#[test]
fn a_right_click_on_a_divider_keeps_the_menu_open() -> TestResult {
    let tree = Tree::new("right-divider")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    let (column, row) = divider_cell(&app);
    app.mouse(MouseEventKind::Down(MouseButton::Right), column, row);
    app.advance(Duration::from_millis(80));
    assert!(app.render().text().contains("Move to Trash"), "the menu stays open after a divider right click");
    Ok(())
}

#[test]
fn a_right_click_on_the_menu_padding_closes_the_menu() -> TestResult {
    let tree = Tree::new("padding")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 62, 10);
    app.advance(Duration::from_millis(80));
    assert!(!app.render().text().contains("New File"), "the menu closes after a padding right click");
    Ok(())
}

#[test]
fn a_left_click_on_a_disabled_row_keeps_the_menu_open() -> TestResult {
    let tree = Tree::new("disabled-row")?;
    support::no_open();
    let mut loaded = tree.loaded();
    let mut command =
        tfm::config::context_menu::CustomCommand::new("item".to_owned(), "Item Only".to_owned(), "true".to_owned());
    command.targets = tfm::config::context_menu::CommandTargets::Each;
    command.surfaces = vec![tfm::config::context_menu::MenuSurface::Background];
    let id = command.session;
    loaded.config.context_menu.upsert_command(command);
    loaded.config.context_menu.layout_mut().background.push(tfm::config::context_menu::MenuEntry::custom(id));
    let app = TestApp::new(100, 30);
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the background menu opens");
    assert!(wait(&app, "Item Only"), "the disabled custom row shows");
    click_text(&app, "Item Only");
    app.advance(Duration::from_millis(80));
    assert!(app.render().text().contains("New File"), "the menu stays open after a disabled row click");
    Ok(())
}

#[test]
fn a_left_click_on_a_submenu_blank_keeps_it_open() -> TestResult {
    let tree = Tree::new("blank")?;
    let app = TestApp::new(100, 30);
    let mut loaded = tree.loaded();
    let mut submenu = tfm::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
    submenu.entries.push(tfm::config::MenuEntry::blank());
    submenu.entries.push(tfm::config::MenuEntry::builtin(tfm::config::context_menu::BuiltinCommand::NewFile));
    submenu.surfaces = vec![tfm::config::MenuSurface::Background];
    let id = submenu.session;
    loaded.config.context_menu.add_submenu(submenu);
    loaded.config.context_menu.layout_mut().files.insert(0, tfm::config::MenuEntry::Submenu(id));
    loaded.config.context_menu.layout_mut().background.insert(0, tfm::config::MenuEntry::Submenu(id));
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 95, 14);
    app.mouse(MouseEventKind::Up(MouseButton::Right), 95, 14);
    assert!(wait(&app, "Open with"), "the menu opens");
    let (column, row) = cell_of(&app, "Open with");
    app.hover(column, row.saturating_sub(2));
    app.advance(Duration::from_millis(40));
    app.hover(column, row);
    let _ = app.wait_until(Duration::from_millis(400), || false);
    let opened = app.render().text();
    assert!(opened.matches("New File").count() > 1, "the submenu opens:\n{opened}");
    let (blank_column, blank) = {
        let text = app.render().text();
        let (position, line) = text
            .lines()
            .enumerate()
            .filter(|(_, line)| line.contains("New File"))
            .last()
            .unwrap_or_else(|| panic!("the submenu New File row:\n{text}"));
        let byte = line.rfind("New File").unwrap_or_default();
        (u16::try_from(line[..byte].chars().count()).unwrap_or(0), u16::try_from(position).unwrap_or(0) - 1)
    };
    app.click(blank_column, blank);
    app.advance(Duration::from_millis(80));
    let text = app.render().text();
    assert!(text.matches("New File").count() > 1, "the submenu stays open:\n{text}");
    Ok(())
}

#[test]
fn a_click_on_a_submenu_painted_near_the_edge_keeps_it_open() -> TestResult {
    let tree = Tree::new("edge-submenu")?;
    let app = TestApp::new(100, 20);
    let mut loaded = tree.loaded();
    let mut submenu = tfm::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
    submenu.entries.push(tfm::config::MenuEntry::blank());
    submenu.entries.push(tfm::config::MenuEntry::builtin(tfm::config::context_menu::BuiltinCommand::NewFile));
    submenu.surfaces = vec![tfm::config::MenuSurface::Background];
    let id = submenu.session;
    loaded.config.context_menu.add_submenu(submenu);
    loaded.config.context_menu.layout_mut().files.insert(0, tfm::config::MenuEntry::Submenu(id));
    loaded.config.context_menu.layout_mut().background.insert(0, tfm::config::MenuEntry::Submenu(id));
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    // Open near the bottom right so the panel clamps and the submenu paints
    // away from the raw pointer.
    app.mouse(MouseEventKind::Down(MouseButton::Right), 95, 14);
    app.mouse(MouseEventKind::Up(MouseButton::Right), 95, 14);
    assert!(wait(&app, "Open with"), "the menu opens:\n{}", app.render().text());
    let (column, row) = cell_of(&app, "Open with");
    app.hover(column.saturating_add(2), row.saturating_sub(2));
    app.advance(Duration::from_millis(40));
    app.hover(column.saturating_add(2), row);
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().matches("New File").count() > 1),
        "the submenu opens:\n{}",
        app.render().text()
    );
    let (submenu_column, submenu_row) = {
        let text = app.render().text();
        let (row, line) = text
            .lines()
            .enumerate()
            .filter(|(_, line)| line.contains("New File"))
            .last()
            .unwrap_or_else(|| panic!("the submenu New File row:\n{text}"));
        // The row line can contain both panels. The submenu is the last
        // occurrence when it paints left of the clamped panel. The entry above
        // the command is the blank row this test clicks.
        let byte = line.rfind("New File").unwrap_or_default();
        (u16::try_from(line[..byte].chars().count()).unwrap_or(0), u16::try_from(row).unwrap_or(0).saturating_sub(1))
    };
    app.click(submenu_column, submenu_row);
    app.advance(Duration::from_millis(80));
    let text = app.render().text();
    assert!(text.matches("New File").count() > 1, "the submenu stays open:\n{text}");
    Ok(())
}

#[test]
fn right_clicking_the_background_keeps_the_selection() -> TestResult {
    let tree = Tree::new("keep")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+a");
    app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the background menu opens");
    assert!(app.render().text().contains("2 selected"), "the selection survives");
    Ok(())
}

#[test]
fn a_left_click_outside_the_menu_also_acts() -> TestResult {
    let tree = Tree::new("through")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    app.click(5, 5);
    let _ = app.wait_until(Duration::from_millis(400), || false);
    let first = app.render().text().lines().next().unwrap_or_default().to_owned();
    assert!(first.contains("Home"), "the Home place opened: {first}");
    Ok(())
}

#[test]
fn an_outside_click_on_back_still_navigates() -> TestResult {
    let tree = Tree::new("pass-back")?;
    fs::create_dir_all(tree.root.join("child"))?;
    let app = TestApp::new(100, 24);
    let shell = build(&app, &tree);
    assert!(wait(&app, "child"), "the listing settles");
    let settled = shell.settled_count();
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "the child loads");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 15);
    assert!(wait(&app, "New File"), "the background menu opens");
    let settled = shell.settled_count();
    app.click(25, 0);
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > settled), "back loads the root");
    let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(app.render().row(0).contains(&base), "the root crumb returns:\n{}", app.render().text());
    Ok(())
}

#[test]
fn an_outside_click_on_the_status_bar_applies_its_action() -> TestResult {
    let tree = Tree::new("pass-status")?;
    let app = TestApp::new(100, 24);
    let mut loaded = tree.loaded();
    let defaults = tfm::config::StatusBarSettings::default();
    loaded.config.status_bar = tfm::config::StatusBarSettings::new(
        defaults.enabled(),
        defaults.align(),
        defaults.padding(),
        defaults.surface(),
        defaults.count(),
        defaults.show_size(),
        defaults.show_hidden(),
        defaults.show_breakdown(),
        defaults.show_sort(),
        defaults.show_view(),
        tfm::config::StatusClick::ClearSelection,
        defaults.position(),
        defaults.transient(),
        defaults.transient_ms(),
        defaults.transient_navigation(),
    );
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+a");
    app.render();
    assert!(app.render().text().contains("2 selected"), "the selection is visible");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the background menu opens");
    let (column, row) = cell_of(&app, "2 selected");
    app.click(column, row);
    let _ = app.wait_until(Duration::from_millis(400), || false);
    assert!(app.render().text().contains("0 selected"), "the status click clears the selection");
    Ok(())
}

#[test]
fn a_right_click_cancels_an_inline_rename() -> TestResult {
    let tree = Tree::new("cancel-edit")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.click(30, 3);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("x");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("alpha.txtx"), "the editor opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    assert!(!app.render().text().contains("alpha.txtx"), "the editor is gone");
    Ok(())
}

#[test]
fn a_left_click_on_empty_area_cancels_an_inline_rename() -> TestResult {
    let tree = Tree::new("cancel-empty")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.click(30, 3);
    app.press("f2");
    app.advance(Duration::from_millis(40));
    app.press("x");
    app.advance(Duration::from_millis(40));
    assert!(app.render().text().contains("alpha.txtx"), "the editor opens");
    app.click(60, 25);
    app.advance(Duration::from_millis(40));
    assert!(!app.render().text().contains("alpha.txtx"), "the editor is gone");
    assert!(tree.root.join("alpha.txt").exists(), "the rename was cancelled");
    assert!(!tree.root.join("alpha.txtx").exists());
    Ok(())
}

#[test]
fn a_right_click_on_the_sort_control_retargets_to_the_popup() -> TestResult {
    let tree = Tree::new("sort")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    // The sort control is the second icon cluster in from the right edge.
    app.mouse(MouseEventKind::Down(MouseButton::Right), 94, 0);
    assert!(wait(&app, "Modified"), "the sort popup opens");
    assert!(!app.render().text().contains("New File"), "the file menu is gone");
    Ok(())
}

#[test]
fn a_folder_menu_offers_paste() -> TestResult {
    let tree = Tree::new("paste")?;
    fs::create_dir_all(tree.root.join("folder"))?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "folder"), "the listing settles");
    let (column, row) = cell_of(&app, "folder");
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 1, row);
    assert!(wait(&app, "Open"), "the menu opens");
    let text = app.render().text();
    assert!(text.contains("Paste"), "{text}");
    assert!(!text.contains("into folder"), "{text}");
    Ok(())
}

fn click_text(app: &TestApp, needle: &str) {
    let text = app.render().text();
    let line = text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let source = text.lines().nth(line).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let byte = source.find(needle).unwrap_or_else(|| panic!("{needle}:\n{text}"));
    let column = source[..byte].chars().count();
    app.click(u16::try_from(column).unwrap_or(0) + 2, u16::try_from(line).unwrap_or(0));
}

#[test]
fn toggling_row_options_remounts_the_next_menu() -> TestResult {
    let tree = Tree::new("remount")?;
    let app = TestApp::new(120, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.advance(Duration::from_millis(30));
    app.press("down");
    app.advance(Duration::from_millis(30));
    app.press("enter");
    app.advance(Duration::from_millis(60));
    for _ in 0..9 {
        app.press("down");
        app.advance(Duration::from_millis(20));
    }
    app.press("enter");
    app.advance(Duration::from_millis(60));
    assert!(wait(&app, "Layout"), "the page opens");
    click_text(&app, "Extras");
    app.advance(Duration::from_millis(60));
    assert!(wait(&app, "Show icons"), "the Extras tab opens");
    click_text(&app, "Show icons");
    app.press("enter");
    app.advance(Duration::from_millis(60));
    // Shortcut hints start off, so turn them on to prove the remount follows
    // the toggle, then off again for the assertion below.
    click_text(&app, "Show shortcut hints");
    app.press("enter");
    app.advance(Duration::from_millis(60));
    click_text(&app, "Show shortcut hints");
    app.press("enter");
    app.press("escape");
    app.advance(Duration::from_millis(80));
    let _ = app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.advance(Duration::from_millis(100));
    assert!(wait(&app, "Move to Trash"), "the menu reopens");
    let text = app.render().text();
    assert!(!text.contains("ctrl+c"), "shortcut hints remount off:\n{text}");
    assert!(text.contains("Move to Trash"), "the row fits without stale icon space:\n{text}");
    Ok(())
}

#[test]
fn a_customize_row_click_opens_the_settings_page() -> TestResult {
    let tree = Tree::new("customize")?;
    let app = TestApp::new(120, 30);
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_show_customize_row(true);
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Copy"), "the menu opens");
    click_text(&app, "Customize This Menu…");
    app.advance(Duration::from_millis(80));
    assert!(wait(&app, "Pick a surface"), "the settings page opens:\n{}", app.render().text());
    Ok(())
}

#[test]
fn the_header_shortcuts_and_customize_row_paint_when_enabled() -> TestResult {
    let tree = Tree::new("menu-options")?;
    let app = TestApp::new(120, 30);
    let mut loaded = tree.loaded();
    loaded.config.context_menu.set_show_header(true);
    loaded.config.context_menu.set_show_customize_row(true);
    loaded.config.context_menu.set_show_shortcuts(true);
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 20);
    assert!(wait(&app, "New File"), "the background menu opens");
    let text = app.render().text();
    assert!(text.contains("tfm-context-"), "the target header shows the directory:\n{text}");
    assert!(text.contains("Customize This Menu…"), "the customize row shows:\n{text}");
    assert!(text.contains("ctrl+n"), "shortcut hints show:\n{text}");
    Ok(())
}

#[test]
fn a_right_click_outside_keeps_the_escape_menu_open() -> TestResult {
    let tree = Tree::new("rc-root")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("escape");
    app.advance(Duration::from_millis(60));
    assert!(wait(&app, "Settings"), "the root menu opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 90, 20);
    app.advance(Duration::from_millis(100));
    let text = app.render().text();
    assert!(text.contains("Settings"), "the root menu survives the outside right click:\n{text}");
    assert!(!text.contains("Move to Trash"), "no file menu replaces it:\n{text}");
    Ok(())
}

#[test]
fn a_right_click_during_a_search_opens_the_menu() -> TestResult {
    let tree = Tree::new("rc-search")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+f");
    assert!(wait(&app, "Search"), "the search box opens");
    app.press("a");
    app.advance(Duration::from_millis(60));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_right_click_during_inline_create_cancels_the_create() -> TestResult {
    let tree = Tree::new("rc-create")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+n");
    assert!(wait(&app, "Untitled.txt"), "the create placeholder opens");
    app.advance(Duration::from_millis(40));
    app.press("x");
    assert!(wait(&app, "Untitled.txtx"), "the editor opens");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    assert!(!app.render().text().contains("Untitled.txtx"), "the create editor is gone");
    assert!(!tree.root.join("Untitled.txt").exists(), "the placeholder was removed");
    Ok(())
}

#[test]
fn a_right_click_during_path_edit_opens_the_menu() -> TestResult {
    let tree = Tree::new("rc-path")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.press("ctrl+l");
    let editor = app.wait_until(Duration::from_secs(5), || !app.render().row(0).contains("Root"));
    assert!(editor, "the path editor opens:\n{}", app.render().text());
    app.press("x");
    app.advance(Duration::from_millis(40));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens:\n{}", app.render().text());
    Ok(())
}

#[test]
fn shift_delete_outside_the_trash_reports_and_a_right_click_still_opens() -> TestResult {
    let tree = Tree::new("rc-delete-forever")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.click(30, 3);
    app.press("shift+delete");
    // Toasts enter from the right, so keep the clock moving for the text to
    // reach the frame.
    // The toast card caps its width, so the long title is truncated: check the
    // visible prefix together with the body it carries.
    let noticed = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        let text = app.render().text();
        text.contains("Can't delete") && text.contains("Trash first.")
    });
    assert!(noticed, "the notice shows:\n{}", app.render().text());
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu still opens:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_left_click_on_empty_workspace_closes_the_menu() -> TestResult {
    let tree = Tree::new("lc-empty-space")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 60, 10);
    assert!(wait(&app, "New File"), "the menu opens");
    app.click(90, 24);
    let _ = app.wait_until(Duration::from_millis(400), || false);
    assert!(!app.render().text().contains("New File"), "the menu closes on an empty click");
    Ok(())
}

fn text_background(app: &TestApp, needle: &str) -> Result<opentui::prelude::Color, Box<dyn Error>> {
    let frame = app.render();
    let text = frame.text();
    let missing = || io::Error::other(format!("{needle} is visible:\n{text}"));
    let line = text.lines().position(|line| line.contains(needle)).ok_or_else(missing)?;
    let source = text.lines().nth(line).ok_or_else(missing)?;
    let byte = source.find(needle).ok_or_else(missing)?;
    let column = u16::try_from(source[..byte].chars().count()).unwrap_or(0);
    let row = u16::try_from(line).unwrap_or(0);
    let cell = frame.cell(u32::from(column), u32::from(row)).ok_or_else(|| io::Error::other("the menu cell exists"))?;
    Ok(cell.bg)
}

#[test]
fn hovering_a_second_menu_row_clears_the_first_highlight() -> TestResult {
    let tree = Tree::new("hover-one")?;
    let app = TestApp::new(140, 30);
    let mut loaded = tree.loaded();
    let mut submenu = tfm::config::context_menu::Submenu::new("tools".to_owned(), "Tools".to_owned());
    submenu.surfaces = vec![tfm::config::MenuSurface::Files];
    submenu.entries.push(tfm::config::MenuEntry::builtin(tfm::config::context_menu::BuiltinCommand::Duplicate));
    let id = submenu.session;
    loaded.config.context_menu.add_submenu(submenu);
    loaded.config.context_menu.layout_mut().files.insert(0, tfm::config::MenuEntry::Submenu(id));
    support::no_open();
    let _shell = tfm::shell::build(
        &app,
        &tree.target(),
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    app.mouse(MouseEventKind::Up(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Tools"), "the menu opens:\n{}", app.render().text());

    let resting = text_background(&app, "Properties…")?;
    let (tools_column, tools_row) = cell_of(&app, "Tools");
    app.hover(tools_column, tools_row);
    app.advance(Duration::from_millis(40));
    assert_ne!(
        text_background(&app, "Tools")?,
        resting,
        "the first row takes the cursor on hover:\n{}",
        app.render().text()
    );

    let (rename_column, rename_row) = cell_of(&app, "Rename");
    app.hover(rename_column, rename_row);
    app.advance(Duration::from_millis(40));

    assert_ne!(text_background(&app, "Rename")?, resting, "the row under the pointer highlights");
    assert_eq!(
        text_background(&app, "Tools")?,
        resting,
        "the previously hovered row drops its highlight when the pointer moves on:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn clicking_move_to_trash_in_the_menu_moves_the_file() -> TestResult {
    let tree = Tree::new("menu-trash")?;
    let app = TestApp::new(100, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    assert!(wait(&app, "Move to Trash"), "the menu opens");
    click_text(&app, "Move to Trash");
    assert!(app.wait_until(Duration::from_secs(5), || !tree.root.join("alpha.txt").exists()), "the file is trashed");
    assert!(tree.root.join("beta.txt").exists(), "its neighbor stays");
    assert!(!app.render().text().contains("Move to Trash"), "the menu closed");
    Ok(())
}

/// One minimal ustar archive with a single regular member.
fn write_tar(path: &std::path::Path, name: &str, data: &[u8]) -> io::Result<()> {
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size = format!("{:011o}\0", data.len());
    header[124..136].copy_from_slice(size.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[156] = b'0';
    for byte in &mut header[148..156] {
        *byte = b' ';
    }
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let checksum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());
    let mut out = header.to_vec();
    out.extend_from_slice(data);
    out.resize(512 + data.len().div_ceil(512) * 512, 0);
    out.extend_from_slice(&[0u8; 1024]);
    fs::write(path, out)
}

#[test]
fn the_extract_and_compress_menu_rows_dispatch() -> TestResult {
    let tree = Tree::new("archive-rows")?;
    write_tar(&tree.root.join("a.tar"), "inside.txt", b"member")?;
    let app = TestApp::new(110, 30);
    let _shell = build(&app, &tree);
    assert!(wait(&app, "alpha.txt"), "the listing settles");

    let (column, row) = cell_of(&app, "a.tar");
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 1, row);
    assert!(wait(&app, "Extract Here"), "the extract row is offered for an archive");
    let (row_column, row_row) = cell_of(&app, "Extract Here");
    app.click(row_column + 2, row_row);
    assert!(
        app.wait_until(Duration::from_secs(10), || tree.root.join("inside.txt").is_file()),
        "the Extract row extracts instead of reporting Not available yet"
    );

    let (column, row) = cell_of(&app, "alpha.txt");
    app.mouse(MouseEventKind::Down(MouseButton::Right), column + 1, row);
    assert!(wait(&app, "Compress To…"), "the compress row is offered for a real file");
    let (row_column, row_row) = cell_of(&app, "Compress To…");
    app.click(row_column + 2, row_row);
    assert!(wait(&app, "Compress"), "the format picker opens from the row");
    assert!(!app.render().text().contains("Compress To…"), "the menu closes behind the picker");
    app.press("escape");
    Ok(())
}
