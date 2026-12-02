//! Context Settings page, Add panel, search, and Extras.
#![allow(clippy::panic, clippy::expect_used, reason = "test helpers report a failed settle directly")]

use opentui::input::{MouseButton, MouseEventKind};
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
                context_menu: {
                    let mut c = ContextMenuSettings::default();
                    c.set_enabled(true);
                    c
                },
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
    assert!(choice.contains("Remove"), "the Add panel leaves the state column visible: {choice}");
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
        if let Some(byte) = line.find(needle) {
            let x = line[..byte].chars().count();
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
        assert!(screen.contains("Shift+↑/↓ move"), "the instruction row stays above the footer: {screen}");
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
fn the_add_panel_sits_below_the_tabs_and_takes_a_click() -> TestResult {
    let tree = Tree::new("add-panel")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    app.advance(Duration::from_millis(80));
    let screen = app.render().text();
    let (_, tabs) = cell_of(&screen, "Layout").expect("the tabs");
    let (_, divider) = cell_of(&screen, "Divider").expect("the Add panel");
    assert!(divider > tabs, "the panel opens under the tab strip:\n{screen}");
    click_text(&app, "Submenu...");
    app.advance(Duration::from_millis(120));
    let text = app.render().text();
    assert!(text.contains("Name: New submenu"), "a click on the choice inserts it:\n{text}");
    assert!(text.contains("← Back"), "the label editor opens:\n{text}");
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
    app.advance(Duration::from_millis(200));
    assert!(app.render().text().contains("Blank row"), "{}", app.render().text());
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

fn click_row_arrow(app: &TestApp, needle: &str, arrow: char) {
    let screen = app.render().text();
    let (index, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(needle) && line.contains(arrow))
        .unwrap_or_else(|| panic!("{needle} with {arrow} should be visible:\n{screen}"));
    let byte = line.find(arrow).unwrap_or(0);
    let x = line[..byte].chars().count();
    app.click(
        u16::try_from(x).expect("the arrow column fits a cell"),
        u16::try_from(index).expect("the row fits a cell"),
    );
    app.advance(Duration::from_millis(160));
}

#[test]
fn the_down_button_reorders_a_row() -> TestResult {
    let tree = Tree::new("move")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_row_arrow(&app, "Copy", '↓');
    let screen = app.render().text();
    let row_line = |needle: &str| {
        screen.lines().position(|line| line.contains(needle) && (line.contains('↑') || line.contains('↓')))
    };
    let copy = row_line("Copy").unwrap_or_else(|| panic!("the Copy row survives:\n{screen}"));
    let cut = row_line("Cut").expect("the Cut row");
    assert!(copy > cut, "the Copy row moved below Cut:\n{screen}");
    Ok(())
}

#[test]
fn only_the_available_rule_carries_the_plus_gutter() -> TestResult {
    let tree = Tree::new("gutter")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let screen = app.render().text();
    let (padding, _) = cell_of(&screen, "Layout").expect("the tab row marks the page padding");
    let available = screen.lines().find(|line| line.contains("Available")).expect("the available rule");
    let plus = available[..available.find('+').expect("the plus prefix")].chars().count();
    assert_eq!(plus, usize::from(padding), "the plus starts at the page padding:\n{screen}");
    let entry = screen.lines().find(|line| line.contains("Copy") && line.contains("Remove")).expect("an entry row");
    assert!(!entry.contains('+'), "the entry row has no blank gutter: {entry}");
    let icon_gap = entry.chars().nth(usize::from(padding) + 2);
    let label = entry.chars().nth(usize::from(padding) + 3);
    assert_eq!(icon_gap, Some(' '), "the icon slot ends before the label: {entry}");
    assert_ne!(label, Some(' '), "the label starts right after the icon, not after a gutter: {entry}");
    Ok(())
}

#[test]
fn reset_is_the_last_focusable_row_behind_a_gap() -> TestResult {
    let tree = Tree::new("reset-last")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    for _ in 0..40 {
        app.press("down");
    }
    app.advance(Duration::from_millis(120));
    let screen = app.render().text();
    let (row, line) =
        screen.lines().enumerate().find(|(_, line)| line.contains("Reset this menu")).expect("the reset row");
    let above = screen.lines().nth(row.saturating_sub(1)).expect("the gap row");
    assert!(!above.chars().any(char::is_alphanumeric), "a blank gap precedes reset:\n{screen}");
    app.press("down");
    app.advance(Duration::from_millis(120));
    let after = app.render().text();
    let moved = after.lines().position(|line| line.contains("Reset this menu")).expect("the reset row stays rendered");
    assert_eq!(moved, row, "reset is the last focusable row");
    let capture = app.render();
    let reset_x = line[..line.find("Reset").expect("the label")].chars().count();
    let (entry_row, entry_line) = after
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Rename") && line.contains("Remove"))
        .expect("an entry row");
    let entry_x = entry_line[..entry_line.find("Rename").expect("the label")].chars().count();
    let reset_fg = capture.cell(u32::try_from(reset_x)?, u32::try_from(row)?).expect("the reset cell").fg;
    let entry_fg = capture.cell(u32::try_from(entry_x)?, u32::try_from(entry_row)?).expect("the entry cell").fg;
    assert_eq!(reset_fg, entry_fg, "reset uses the normal text color, not the muted one");
    Ok(())
}

#[test]
fn the_extras_reset_row_sits_behind_a_gap_at_full_strength() -> TestResult {
    let tree = Tree::new("reset-all-row")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    app.advance(Duration::from_millis(120));
    let screen = app.render().text();
    let (row, line) =
        screen.lines().enumerate().find(|(_, line)| line.contains("Reset all menus...")).expect("the reset all row");
    let above = screen.lines().nth(row.saturating_sub(1)).expect("the gap row");
    let padding = cell_of(&screen, "Layout").expect("the tab row marks the page padding").0;
    let above_page: String = above.chars().skip(usize::from(padding)).collect();
    assert!(!above_page.chars().any(char::is_alphanumeric), "a blank gap precedes reset all:\n{screen}");
    let capture = app.render();
    let reset_x = line[..line.find("Reset all").expect("the label")].chars().count();
    let (extra_row, extra_line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Enable right-click menus"))
        .expect("an ordinary extras row");
    let extra_x = extra_line[..extra_line.find("Enable").expect("the label")].chars().count();
    let reset_fg = capture.cell(u32::try_from(reset_x)?, u32::try_from(row)?).expect("the reset cell").fg;
    let extra_fg = capture.cell(u32::try_from(extra_x)?, u32::try_from(extra_row)?).expect("the extra cell").fg;
    assert_eq!(reset_fg, extra_fg, "reset all uses the normal text color, not the muted one");
    Ok(())
}

#[test]
fn the_reorder_animation_finishes_and_stops_ticking() -> TestResult {
    let tree = Tree::new("animate-stop")?;
    let app = TestApp::new(120, 30);
    let shell = open_page(&app, &tree);
    click_row_arrow(&app, "Copy", '↓');
    let screen = app.render().text();
    let copy = screen
        .lines()
        .position(|line| line.contains("Copy") && (line.contains('↑') || line.contains('↓')))
        .expect("the Copy row");
    let cut = screen
        .lines()
        .position(|line| line.contains("Cut") && (line.contains('↑') || line.contains('↓')))
        .expect("the Cut row");
    assert!(copy > cut, "the row reached its final slot:\n{screen}");
    app.advance(Duration::from_millis(400));
    // The close icon and the moved rows can still be rasterizing. Settle those
    // jobs first so the drain measures the ticker alone.
    assert!(
        app.wait_until(Duration::from_secs(5), || shell.icons_pending() == 0),
        "the icons settle before the idle check"
    );
    // The ticker may paint one last frame while it drains. A finished
    // animation then leaves an idle app with no frames to request.
    let mut drained = false;
    for _ in 0..8 {
        if app.idle(Duration::from_millis(500)).frames == 0 {
            drained = true;
            break;
        }
    }
    assert!(drained, "the finished animation no longer requests frames");
    Ok(())
}

#[test]
fn a_disabled_row_puts_its_reason_in_the_hint_column() -> TestResult {
    let tree = Tree::new("reason-hint")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("escape");
    app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 110, 5);
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("Copy or cut")),
        "the menu opens with the disabled Paste row"
    );
    let screen = app.render().text();
    let line = screen
        .lines()
        .find(|line| line.contains("Copy or cut"))
        .unwrap_or_else(|| panic!("the disabled Paste row should show its reason:\n{screen}"));
    assert!(line.contains("Paste"), "the reason sits beside the label: {line}");
    assert!(!line.contains('·'), "the label stays plain: {line}");
    let label_x = line[..line.find("Paste").expect("the label")].chars().count();
    let reason_x = line[..line.find("Copy or cut").expect("the reason")].chars().count();
    assert!(reason_x > label_x + 4, "the reason sits in the right hint column: {line}");
    Ok(())
}

#[test]
fn advanced_reset_removes_right_click_changes() -> TestResult {
    let tree = Tree::new("advanced-reset")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Copy");
    app.advance(Duration::from_millis(160));
    assert!(
        !app.render().text().lines().any(|line| line.contains("Copy") && line.contains("Remove")),
        "Copy left the layout"
    );
    // Tab reaches the category column; two steps down reach Advanced.
    app.press("tab");
    app.press("down");
    app.press("down");
    app.press("enter");
    app.press("end");
    app.press("enter");
    app.advance(Duration::from_millis(200));
    // Back to the category column, then back to Right-click.
    app.press("backtab");
    app.press("up");
    app.press("up");
    app.press("enter");
    app.advance(Duration::from_millis(200));
    let text = app.render().text();
    assert!(
        text.lines().any(|line| line.contains("Copy") && line.contains("Remove")),
        "Reset defaults restored the right-click layout:\n{text}"
    );
    Ok(())
}

#[test]
fn the_arrows_sit_immediately_left_of_remove() -> TestResult {
    let tree = Tree::new("arrow-place")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let screen = app.render().text();
    let entry = screen.lines().find(|line| line.contains("Copy") && line.contains("Remove")).expect("an entry row");
    assert!(entry.contains("↑↓ Remove"), "both arrows sit against Remove: {entry}");
    let down = entry[..entry.find('↓').expect("the down arrow")].chars().count();
    let available =
        screen.lines().find(|line| line.contains("Add") && !line.contains("Available")).expect("an add row");
    let add = available[..available.find("Add").expect("the add cell")].chars().count();
    assert_eq!(down + 5, add, "available rows reserve the same arrow columns before Add:\n{screen}");
    Ok(())
}

#[test]
fn the_remove_cell_removes_a_submenu_row_instead_of_opening_it() -> TestResult {
    let tree = Tree::new("remove-submenu")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    for _ in 0..3 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.render().text().contains("Name: New submenu"), "the label editor opens");
    click_text(&app, "← Back");
    app.advance(Duration::from_millis(160));
    let screen = app.render().text();
    let (row, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("New submenu") && line.contains("Remove"))
        .unwrap_or_else(|| panic!("the submenu row:\n{screen}"));
    let byte = line.find("Remove").expect("the Remove cell");
    let x = line[..byte].chars().count();
    app.click(u16::try_from(x)?, u16::try_from(row)?);
    app.advance(Duration::from_millis(160));
    let text = app.render().text();
    assert!(
        !text.lines().any(|line| line.contains("New submenu") && (line.contains('↑') || line.contains('↓'))),
        "the submenu row left the layout:\n{text}"
    );
    assert!(!text.contains("← Back"), "the submenu did not open:\n{text}");
    Ok(())
}

#[test]
fn clicking_an_enabled_row_removes_it() -> TestResult {
    let tree = Tree::new("remove")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let before = app.render().text().matches("Remove").count();
    click_text(&app, "Copy");
    app.advance(Duration::from_millis(160));
    let after = app.render().text().matches("Remove").count();
    assert_eq!(after, before - 1, "one enabled row left the layout");
    Ok(())
}

#[test]
fn clicking_an_available_row_adds_it() -> TestResult {
    let tree = Tree::new("add")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    for _ in 0..12 {
        app.press("down");
    }
    app.advance(Duration::from_millis(120));
    let screen = app.render().text();
    let (add, line) = screen.lines().enumerate().find(|(_, line)| line.contains("Add")).expect("an available row");
    let removes = screen.matches("Remove").count();
    let byte = line.find("Add").unwrap_or(0);
    let x = line[..byte].chars().count();
    app.click(u16::try_from(x)?, u16::try_from(add)?);
    app.advance(Duration::from_millis(160));
    let text = app.render().text();
    assert_eq!(text.matches("Remove").count(), removes + 1, "the available row joined the layout:\n{text}");
    Ok(())
}

#[test]
fn outline_rows_sit_on_the_panel_surface() -> TestResult {
    let tree = Tree::new("outline-surface")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page_style(&app, &tree, UiStyle::Outline);
    let screen = app.render().text();
    let (index, line) =
        screen.lines().enumerate().find(|(_, line)| line.contains("Open") && line.contains('↓')).expect("the Open row");
    let byte = line.find('↓').expect("the down button");
    let x = line[..byte].chars().count();
    let (_, tab_row) = cell_of(&screen, "Layout").expect("the tab row");
    let row = u16::try_from(index)?;
    let down = u16::try_from(x)?;
    let capture = app.render();
    let row_bg = capture.cell(u32::from(down), u32::from(row)).expect("the row cell").bg;
    let header_bg =
        capture.cell(u32::from(down), u32::from(tab_row.saturating_add(1))).expect("the header rule cell").bg;
    assert_eq!(row_bg, header_bg, "the page body is transparent like the header surface");
    Ok(())
}

#[test]
fn cycling_tabs_leaves_no_ghost_over_the_header() -> TestResult {
    let tree = Tree::new("tab-cycle")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    for _ in 0..2 {
        click_text(&app, "Commands");
        click_text(&app, "Layout");
        click_text(&app, "Extras");
    }
    app.advance(Duration::from_millis(160));
    let text = app.render().text();
    assert!(!text.contains("- - -"), "no drag ghost survives a tab click:\n{text}");
    for tab in ["Layout", "Commands", "Extras"] {
        assert!(text.contains(tab), "the tab strip still renders {tab}:\n{text}");
    }
    Ok(())
}

#[test]
fn the_page_stays_hidden_when_the_root_menu_reopens() -> TestResult {
    let tree = Tree::new("hidden-root")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    assert!(app.render().text().contains("Layout"));
    app.press("escape");
    app.press("escape");
    let text = app.render().text();
    assert!(text.contains("Settings"), "the root menu reopened:\n{text}");
    assert!(!text.contains("Enable right-click menus"), "no page rows leak over the root menu:\n{text}");
    assert!(!text.contains("Commands"), "no page tabs leak over the root menu:\n{text}");
    Ok(())
}

#[test]
fn a_right_click_replaces_an_open_dialog() -> TestResult {
    let tree = Tree::new("dialog-right")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    for _ in 0..12 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Reset all menus?")));
    app.mouse(MouseEventKind::Down(MouseButton::Right), 110, 5);
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("New File")), "the menu opens");
    assert!(!app.render().text().contains("Reset all menus?"), "the dialog is gone");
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

fn header_row(app: &TestApp) -> Result<(u16, String), io::Error> {
    let text = app.render().text();
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Right-click") && (line.contains("On") || line.contains("Off")))
        .ok_or_else(|| io::Error::other(format!("the page title should render:\n{text}")))?;
    Ok((u16::try_from(row).map_err(io::Error::other)?, line.to_owned()))
}

fn click_header_close(app: &TestApp) -> TestResult {
    let (row, _) = header_row(app)?;
    let frame = app.render();
    let mut column = frame.width.saturating_sub(1);
    while column > 0 && frame.cell(column, u32::from(row)).is_some_and(|cell| cell.symbol.trim().is_empty()) {
        column = column.saturating_sub(1);
    }
    app.click(u16::try_from(column).map_err(io::Error::other)?, row);
    Ok(())
}

fn click_header_text(app: &TestApp, needle: &str) -> TestResult {
    let (row, line) = header_row(app)?;
    let byte = line
        .rfind(needle)
        .ok_or_else(|| io::Error::other(format!("{needle:?} should sit on the title row:\n{line}")))?;
    let column = line[..byte].chars().count();
    app.click(u16::try_from(column).map_err(io::Error::other)?, row);
    Ok(())
}

#[test]
fn the_header_renders_a_title_a_toggle_and_a_close_icon() -> TestResult {
    let tree = Tree::new("header")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let (row, line) = header_row(&app)?;
    assert!(line.contains("Right-click"), "the title renders on the page side:\n{line}");
    assert!(line.contains("On"), "the master toggle starts on:\n{line}");
    let frame = app.render();
    let icon = (0..frame.width)
        .rev()
        .find(|column| frame.cell(*column, u32::from(row)).is_some_and(|cell| !cell.symbol.trim().is_empty()))
        .expect("the close icon");
    let toggle = line[..line.rfind("On").expect("the toggle")].chars().count();
    assert!(usize::try_from(icon)? > toggle, "the X sits at the right edge, past the toggle:\n{line}");
    Ok(())
}

#[test]
fn the_close_icon_returns_focus_to_the_category_column() -> TestResult {
    let tree = Tree::new("close-focus")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_header_close(&app)?;
    app.advance(Duration::from_millis(120));
    assert!(app.render().text().contains("Layout"), "the page tabs stay rendered:\n{}", app.render().text());
    // With the category column focused, one step down lands on Performance.
    app.press("down");
    app.press("enter");
    app.advance(Duration::from_millis(160));
    let text = app.render().text();
    assert!(text.contains("Windowed rendering"), "the category column took the arrows:\n{text}");
    assert!(!text.contains("Commands"), "the Right-click tabs are gone:\n{text}");
    Ok(())
}

#[test]
fn the_master_toggle_flips_and_saves() -> TestResult {
    let tree = Tree::new("header-toggle")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    assert!(app.render().text().contains("On"), "the fixture starts on");
    click_header_text(&app, "On")?;
    assert!(wait_for_config(&tree, "enabled = false"), "the toggle saves:\n{}", app.render().text());
    let (_, line) = header_row(&app)?;
    assert!(line.contains("Off"), "the toggle paints its new state:\n{line}");
    Ok(())
}

#[test]
fn surface_selection_paints_the_accent_fill() -> TestResult {
    let tree = Tree::new("surface-fill")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let screen = app.render().text();
    let (row, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Layout") && line.contains("Files"))
        .expect("the tab and surface row");
    let row = u16::try_from(row)?;
    let tab = u32::try_from(line[..line.find("Layout").expect("the tab")].chars().count())?;
    let files = u32::try_from(line[..line.find("Files").expect("the files surface")].chars().count())?;
    let background = u32::try_from(line[..line.find("Bg").expect("the background surface")].chars().count())?;
    let accent = app.render().cell(tab, u32::from(row)).expect("the selected tab").bg;
    assert_eq!(
        app.render().cell(files, u32::from(row)).expect("the selected surface").bg,
        accent,
        "Files at {files} vs tab {tab}: {line}"
    );
    app.click(u16::try_from(background)?, row);
    // Leave the pointer so the accent fill is not masked by the hover fill.
    app.mouse(MouseEventKind::Moved, 2, 2);
    app.advance(Duration::from_millis(160));
    let frame = app.render();
    assert_eq!(frame.cell(background, u32::from(row)).expect("the selected surface").bg, accent);
    assert_ne!(frame.cell(files, u32::from(row)).expect("the resting surface").bg, accent);
    Ok(())
}
