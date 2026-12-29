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
    open_page_with(app, tree, style, |_| {})
}

fn open_page_with(
    app: &TestApp,
    tree: &Tree,
    style: UiStyle,
    tweak: impl FnOnce(&mut ContextMenuSettings),
) -> tfm::shell::ShellHandle {
    support::no_open();
    let mut loaded = tree.loaded_style(style);
    tweak(&mut loaded.config.context_menu);
    let handle = tfm::shell::build(
        app,
        &Target { directory: tree.root.clone(), selected: None, explicit: true },
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..9 {
        app.press("down");
    }
    app.press("enter");
    // Test timers ride the manual clock, so walk past both protocol deadline ticks
    // before a test reads an icon cell, then let the rasters land.
    app.advance(Duration::from_millis(320));
    assert!(
        app.wait_until(Duration::from_secs(5), || handle.icons_pending() == 0),
        "the page icons settle:\n{}",
        app.render().text()
    );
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
    assert!(text.contains("(blank)"), "{text}");
    assert!(text.contains("Submenu…"), "{text}");
    assert!(text.contains("New Command…"), "{text}");
    let choice = text.lines().find(|line| line.contains("Divider")).expect("the first Add choice");
    assert!(choice.contains("Remove"), "the Add panel leaves the state column visible: {choice}");
    app.press("escape");
    assert!(!app.render().text().contains("(blank)"));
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

/// Wheel the page until one predicate matches, so tests never depend on where
/// the fixed-height viewport happens to sit.
fn scroll_until(app: &TestApp, down: bool, found: impl Fn(&str) -> bool) -> String {
    for _ in 0..60 {
        let text = app.render().text();
        if found(&text) {
            return text;
        }
        app.scroll(60, 15, down);
        app.advance(Duration::from_millis(20));
    }
    panic!("the row never scrolled into view:\n{}", app.render().text())
}

fn show_new_command(app: &TestApp) {
    app.press("end");
    app.advance(Duration::from_millis(80));
    click_text(app, "New Command…");
}

fn choose_add_choice(app: &TestApp, label: &str) {
    for _ in 0..80 {
        let screen = app.render().text();
        if let Some((x, y)) = cell_of(&screen, label) {
            app.click(x.saturating_add(1), y);
            app.advance(Duration::from_millis(120));
            return;
        }
        let (x, y) = cell_of(&screen, "Divider").unwrap_or_else(|| panic!("the Add panel should show:\n{screen}"));
        app.scroll(x, y, true);
        app.advance(Duration::from_millis(40));
    }
    panic!("{label} never scrolled into the Add panel");
}

fn wait_for_config(tree: &Tree, needle: &str) -> bool {
    // Saves run on their own thread behind a debounce; a loaded machine can
    // take longer than the three seconds this used to allow.
    for _ in 0..600 {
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
        cell_of(&screen, "Reset This Menu").unwrap_or_else(|| panic!("the reset row should render:\n{screen}"));
    assert!(x >= 22, "the row column starts after the category column: {screen}");
    let category = screen.lines().find(|line| line.contains("Right-click")).expect("the category label");
    assert!(category.contains("Right-click "), "the whole category label renders: {category}");
    for line in screen.lines() {
        assert!(
            !(line.contains("Reset This Menu") && (line.contains("Advanced") || line.contains("Optimization"))),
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
        assert!(screen.contains("Restore this surface"), "{style:?}\n{screen}");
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
    for _ in 0..40 {
        if app.render().text().contains("- - - (blank)") {
            break;
        }
        app.press("down");
    }
    assert!(app.render().text().contains("- - - (blank)"), "the ghost previews the slot");
    app.press("enter");
    assert!(!app.render().text().contains("Submenu…"), "the Add panel closes");
    assert!(wait_for_config(&tree, "\"blank\""));
    Ok(())
}

#[test]
fn a_new_submenu_opens_its_label_editor() -> TestResult {
    let tree = Tree::new("submenu-label")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    choose_add_choice(&app, "Submenu…");
    let after_click = app.render().text();
    assert!(after_click.contains("New submenu"), "the submenu editor opens:\n{after_click}");
    assert!(after_click.contains("← Back"));
    // The page re-syncs on every keystroke and a char can land inside that
    // handoff. Type toward the rendered value instead of trusting each press.
    clear_label(&app);
    let mut typed = String::new();
    for character in "Tools".chars() {
        let want = format!("Name: {typed}{character}");
        for _ in 0..20 {
            if app.render().text().contains(&want) {
                break;
            }
            app.press(&character.to_string());
        }
        typed.push(character);
    }
    let final_screen = app.render().text();
    assert!(final_screen.contains("Name: Tools"), "{final_screen}");
    assert!(
        wait_for_config(&tree, "label = \"Tools\""),
        "config after the label edit:\n{}\nscreen at the end:\n{final_screen}",
        fs::read_to_string(&tree.config).unwrap_or_default()
    );
    Ok(())
}

/// Empty the submenu label field of its default text.
fn clear_label(app: &TestApp) {
    for _ in 0..40 {
        if app.render().text().contains("Name: ▏") {
            return;
        }
        app.press("backspace");
    }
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
    choose_add_choice(&app, "Submenu…");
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
    for _ in 0..40 {
        if app.render().text().contains("- - - (blank)") {
            break;
        }
        app.press("down");
    }
    app.press("enter");
    app.advance(Duration::from_millis(200));
    assert!(app.render().text().contains("(blank)"), "{}", app.render().text());
    click_text(&app, "Extras");
    assert!(app.render().text().contains("Reset All Menus…"), "{}", app.render().text());
    for _ in 0..12 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("Reset all menus?")));
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("Reset all menus?")));
    // The dialog returns to the open page, so close and reopen it to read the reset document.
    app.press("escape");
    app.press("down");
    app.press("enter");
    for _ in 0..9 {
        app.press("down");
    }
    app.press("enter");
    assert!(app.wait_until(Duration::from_secs(5), || !app.render().text().contains("(blank)")));
    Ok(())
}

#[test]
fn an_extras_row_toggles_and_saves() -> TestResult {
    let tree = Tree::new("extras-toggle")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    click_row_arrow(&app, "Show icons", '‹');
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
    app.advance(Duration::from_millis(320));
}

#[test]
fn an_extras_chevron_sets_the_switch_state() -> TestResult {
    let tree = Tree::new("extras-chevron")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    click_row_arrow(&app, "Show icons", '‹');
    assert!(wait_for_config(&tree, "show-icons = false"), "the left chevron turns the switch off");
    let text = app.render().text();
    let line = text.lines().find(|line| line.contains("Show icons")).expect("the switch row");
    assert!(line.contains("Off"), "the row paints Off:\n{line}");
    click_row_arrow(&app, "Show icons", '›');
    assert!(wait_for_config(&tree, "show-icons = true"), "the right chevron turns the switch on");
    Ok(())
}

#[test]
fn the_label_count_toggle_defaults_on_and_writes_both_ways() -> TestResult {
    let tree = Tree::new("label-counts")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    let text = app.render().text();
    let line = text.lines().find(|line| line.contains("Count items in labels")).expect("the count row");
    assert!(line.contains("On"), "the count defaults on:\n{line}");
    click_row_arrow(&app, "Count items in labels", '‹');
    assert!(wait_for_config(&tree, "label-counts = false"), "the left chevron turns the count off");
    click_row_arrow(&app, "Count items in labels", '›');
    assert!(wait_for_config(&tree, "label-counts = true"), "the right chevron turns the count on");
    Ok(())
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
fn the_section_titles_start_at_the_page_padding() -> TestResult {
    let tree = Tree::new("gutter")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let screen = app.render().text();
    let (padding, _) = cell_of(&screen, "Layout").expect("the tab row marks the page padding");
    let reorder = screen.lines().find(|line| line.contains("Right-click menu")).expect("the reorder title");
    assert_eq!(reorder.chars().nth(usize::from(padding)), Some('R'), "the reorder title matches: {reorder}");
    let entry = screen.lines().find(|line| line.contains("Copy") && line.contains("Remove")).expect("an entry row");
    assert_eq!(entry.chars().nth(usize::from(padding)), Some('C'), "the label starts at the padding: {entry}");

    // The available block sits below the fold in the ordinary panel height.
    app.press("end");
    app.advance(Duration::from_millis(120));
    let screen = scroll_until(&app, false, |text| text.contains("Available"));
    let available = screen.lines().find(|line| line.contains("Available")).expect("the available title");
    assert!(!available.contains('+'), "the title has no plus prefix: {available}");
    assert_eq!(
        available.chars().nth(usize::from(padding)),
        Some('A'),
        "the title starts at the page padding: {available}"
    );
    Ok(())
}

#[test]
fn the_reorder_block_has_no_fill() -> TestResult {
    let tree = Tree::new("reorder-surface")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let screen = app.render().text();
    let (entry_row, entry) =
        screen.lines().enumerate().find(|(_, line)| line.contains("Copy") && line.contains("Remove")).expect("entry");
    let entry_x = entry[..entry.find("Copy").expect("label")].chars().count();
    let (tabs_x, tabs_row) = cell_of(&screen, "Layout").expect("the tab row");
    let frame = app.render();
    let entry_bg = frame.cell(u32::try_from(entry_x)?, u32::try_from(entry_row)?).expect("entry cell").bg;
    // The gap between the tab labels is bare page surface.
    let page_bg = frame.cell(u32::from(tabs_x) + 6, u32::from(tabs_row)).expect("the page background cell").bg;
    assert_eq!(entry_bg, page_bg, "the reorder block has no separate fill");
    Ok(())
}

#[test]
fn an_add_panel_opened_after_scrolling_stays_visible() -> TestResult {
    let tree = Tree::new("add-scrolled")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("end");
    app.advance(Duration::from_millis(120));
    app.press("insert");
    app.advance(Duration::from_millis(120));
    let screen = app.render().text();
    let (_, tabs) = cell_of(&screen, "Layout").expect("the tabs");
    let (_, divider) = cell_of(&screen, "Divider").expect("the Add panel");
    assert!(divider > tabs, "the panel follows the scrolled slot:\n{screen}");
    assert!(!screen.contains("New Command…\n\n"), "the panel rows stay together:\n{screen}");
    Ok(())
}

#[test]
fn extras_options_start_right_under_the_header() -> TestResult {
    let tree = Tree::new("extras-top")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    app.advance(Duration::from_millis(120));
    let screen = app.render().text();
    let (row, _) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Enable right-click menus"))
        .expect("the first extra row");
    let above = screen.lines().nth(row.saturating_sub(1)).expect("the rule row");
    assert!(above.contains('─'), "no blank row sits above the options:\n{screen}");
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
        screen.lines().enumerate().find(|(_, line)| line.contains("Reset This Menu")).expect("the reset row");
    let above = screen.lines().nth(row.saturating_sub(1)).expect("the gap row");
    // The category column shares these lines, so check only the page's
    // columns: the gap is the blank row between the last item and Reset.
    let reset_x = line[..line.find("Reset").expect("the label")].chars().count();
    let above_page: String = above.chars().skip(reset_x).collect();
    assert!(!above_page.chars().any(char::is_alphanumeric), "a blank gap precedes reset:\n{screen}");
    let reset_fg = app.render().cell(u32::try_from(reset_x)?, u32::try_from(row)?).expect("the reset cell").fg;
    app.press("down");
    app.advance(Duration::from_millis(120));
    let after = app.render().text();
    let moved = after.lines().position(|line| line.contains("Reset This Menu")).expect("the reset row stays rendered");
    assert_eq!(moved, row, "reset is the last focusable row");
    app.press("home");
    app.advance(Duration::from_millis(120));
    let top = app.render();
    let top_text = top.text();
    let (entry_row, entry_line) = top_text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Rename") && line.contains("Remove"))
        .expect("an entry row");
    let entry_x = entry_line[..entry_line.find("Rename").expect("the label")].chars().count();
    let entry_fg = top.cell(u32::try_from(entry_x)?, u32::try_from(entry_row)?).expect("the entry cell").fg;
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
        screen.lines().enumerate().find(|(_, line)| line.contains("Reset All Menus…")).expect("the reset all row");
    let above = screen.lines().nth(row.saturating_sub(1)).expect("the gap row");
    let padding = cell_of(&screen, "Layout").expect("the tab row marks the page padding").0;
    let above_page: String = above.chars().skip(usize::from(padding)).collect();
    assert!(!above_page.chars().any(char::is_alphanumeric), "a blank gap precedes reset all:\n{screen}");
    let capture = app.render();
    let reset_x = line[..line.find("Reset All").expect("the label")].chars().count();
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
fn a_disabled_row_puts_its_hint_in_the_hint_column() -> TestResult {
    let tree = Tree::new("reason-hint")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page_with(&app, &tree, UiStyle::Solid, |settings| settings.set_show_shortcuts(true));
    app.press("escape");
    app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 110, 5);
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("ctrl+v")),
        "the menu opens with the disabled Paste row and its shortcut"
    );
    let screen = app.render().text();
    let line = screen
        .lines()
        .find(|line| line.contains("ctrl+v"))
        .unwrap_or_else(|| panic!("the disabled Paste row should show its hint:\n{screen}"));
    assert!(line.contains("Paste"), "the hint sits beside the label: {line}");
    assert!(!line.contains('·'), "the label stays plain: {line}");
    let label_x = line[..line.find("Paste").expect("the label")].chars().count();
    let hint_x = line[..line.find("ctrl+v").expect("the hint")].chars().count();
    assert!(hint_x > label_x + 4, "the hint sits in the right hint column: {line}");
    Ok(())
}

#[test]
fn advanced_reset_removes_right_click_changes() -> TestResult {
    let tree = Tree::new("advanced-reset")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Copy");
    app.advance(Duration::from_millis(320));
    assert!(
        !app.render()
            .text()
            .lines()
            .any(|line| line.contains("Copy") && line.contains("Remove") && !line.contains("Removed")),
        "Copy left the layout"
    );
    // Tab reaches the category column; Advanced closes the column.
    app.press("tab");
    for _ in 0..4 {
        app.press("down");
    }
    app.press("enter");
    app.press("end");
    app.press("end");
    app.press("enter");
    app.advance(Duration::from_millis(200));
    // Back to the category column, then back to Right-click.
    app.press("backtab");
    for _ in 0..4 {
        app.press("up");
    }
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
fn reset_settings_turns_right_click_back_on() -> TestResult {
    let tree = Tree::new("reset-right-click")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    click_row_arrow(&app, "Enable right-click menus", '‹');
    assert!(wait_for_config(&tree, "enabled = false"), "the fixture joins the disabled path");
    app.press("tab");
    for _ in 0..4 {
        app.press("down");
    }
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("down");
    app.press("enter");
    assert!(wait_for_config(&tree, "enabled = true"), "Reset defaults turns the layer back on");
    app.advance(Duration::from_millis(200));
    app.press("escape");
    app.advance(Duration::from_millis(120));
    let _ = app.render();
    app.mouse(MouseEventKind::Down(MouseButton::Right), 30, 3);
    let mut opened = false;
    for _ in 0..40 {
        app.advance(Duration::from_millis(50));
        if app.render().text().contains("Copy") {
            opened = true;
            break;
        }
    }
    assert!(opened, "right click opens again:\n{}", app.render().text());
    Ok(())
}

#[test]
fn the_available_title_is_not_clickable() -> TestResult {
    let tree = Tree::new("available-title")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    // Bring the available block into the fixed-height viewport.
    app.press("end");
    app.advance(Duration::from_millis(120));
    let _ = scroll_until(&app, false, |text| text.contains("Available"));
    click_text(&app, "Available");
    app.advance(Duration::from_millis(320));
    let text = app.render().text();
    assert!(!text.contains("Submenu…"), "clicking the title leaves the page as is");
    Ok(())
}

#[test]
fn the_arrows_sit_immediately_left_of_remove() -> TestResult {
    let tree = Tree::new("arrow-place")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let frame = app.render();
    let screen = frame.text();
    let row = screen.lines().position(|line| line.contains("Copy") && line.contains("Remove")).expect("an entry row");
    let entry = frame.row(u32::try_from(row).expect("row"));
    assert!(entry.contains("↑↓ Remove"), "both arrows sit against Remove: {entry}");
    let remove_x = entry[..entry.find("Remove").expect("the Remove cell")].chars().count() + "Remove".len();
    let gap = entry.chars().skip(remove_x).take_while(|character| *character == ' ').count();
    assert!(gap >= 3, "the action cell clears the scrollbar by three cells: {entry}");
    let down = entry[..entry.find('↓').expect("the down arrow")].chars().count();
    app.press("end");
    app.advance(Duration::from_millis(120));
    let lower = app.render().text();
    let available = lower.lines().find(|line| line.contains("Add") && !line.contains("Available")).expect("an add row");
    let add = available[..available.find("Add").expect("the add cell")].chars().count();
    assert_eq!(down + 5, add, "available rows reserve the same arrow columns before Add:\n{lower}");
    Ok(())
}

#[test]
fn the_remove_cell_removes_a_submenu_row_instead_of_opening_it() -> TestResult {
    let tree = Tree::new("remove-submenu")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.press("insert");
    choose_add_choice(&app, "Submenu…");
    assert!(app.render().text().contains("Name: New submenu"), "the label editor opens");
    click_text(&app, "← Back");
    app.advance(Duration::from_millis(320));
    // The new submenu row is appended at the end of the entry block.
    app.press("end");
    app.advance(Duration::from_millis(120));
    let screen = scroll_until(&app, false, |text| {
        text.lines().any(|line| line.contains("New submenu") && line.contains("Remove"))
    });
    let (row, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("New submenu") && line.contains("Remove"))
        .unwrap_or_else(|| panic!("the submenu row:\n{screen}"));
    let byte = line.find("Remove").expect("the Remove cell");
    let x = line[..byte].chars().count();
    app.click(u16::try_from(x)?, u16::try_from(row)?);
    app.advance(Duration::from_millis(320));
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
    // The removal toast reads `Removed Copy.`, which contains both words; a row
    // is the line with the label and the Remove cell, not that toast.
    let is_copy_row = |text: &str| {
        text.lines().any(|line| line.contains("Copy") && line.contains("Remove") && !line.contains("Removed"))
    };
    assert!(is_copy_row(&app.render().text()), "the Copy row starts in the layout");
    click_text(&app, "Copy");
    app.advance(Duration::from_millis(320));
    let text = app.render().text();
    assert!(!is_copy_row(&text), "the Copy row left the layout:\n{text}");
    Ok(())
}

#[test]
fn clicking_an_available_row_adds_it() -> TestResult {
    let tree = Tree::new("add")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    // The available block sits below the fold in the ordinary panel height.
    app.press("end");
    app.advance(Duration::from_millis(120));
    let screen = app.render().text();
    let (add, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Add") && !line.contains("New Command…"))
        .expect("an available row");
    let label = line[..line.find("Add").unwrap_or(0)].trim().trim_end_matches("Edit").trim().to_owned();
    let byte = line.find("Add").unwrap_or(0);
    let x = line[..byte].chars().count();
    app.click(u16::try_from(x)?, u16::try_from(add)?);
    app.advance(Duration::from_millis(320));
    app.press("end");
    app.advance(Duration::from_millis(120));
    let text =
        scroll_until(&app, false, |text| text.lines().any(|line| line.contains(&label) && line.contains("Remove")));
    assert!(
        text.lines().any(|line| line.contains(&label) && line.contains("Remove")),
        "the available row {label:?} joined the layout:\n{text}"
    );
    Ok(())
}

#[test]
fn a_new_command_joins_the_layout_and_keeps_the_page() -> TestResult {
    let tree = Tree::new("new-command")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.advance(Duration::from_millis(200));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    assert!(app.render().text().contains("New command"), "the editor opens");
    app.type_text("Test");
    app.press("tab");
    app.type_text("true");
    app.press("enter");
    assert!(wait_for_config(&tree, "label = \"Test\""), "the command saves:\n{}", app.render().text());
    app.advance(Duration::from_millis(200));
    let text = app.render().text();
    assert!(text.contains("Layout"), "the page stays open:\n{text}");
    assert!(
        text.lines().any(|line| line.contains("Test") && line.contains("Remove")),
        "the new command joins the layout:\n{text}"
    );
    Ok(())
}

#[test]
fn the_command_editor_uses_the_native_input_cursor() -> TestResult {
    let tree = Tree::new("command-cursor")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.advance(Duration::from_millis(200));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    app.type_text("Tst");
    app.press("left");
    app.press("left");
    app.type_text("e");
    app.press("tab");
    app.type_text("true");
    app.press("enter");
    assert!(
        wait_for_config(&tree, "label = \"Test\""),
        "Left edits before the last character:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn the_command_editor_actions_take_clicks() -> TestResult {
    let tree = Tree::new("command-click")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.advance(Duration::from_millis(200));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    app.type_text("Test");
    app.press("tab");
    app.type_text("true");
    click_text(&app, "Save");
    assert!(wait_for_config(&tree, "label = \"Test\""), "the clicked Save runs:\n{}", app.render().text());
    Ok(())
}

#[test]
fn a_stale_test_result_does_not_land_in_the_next_editor() -> TestResult {
    let tree = Tree::new("stale-test")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.advance(Duration::from_millis(200));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    app.type_text("A");
    app.press("tab");
    app.type_text("sleep 0.5");
    click_text(&app, "Test");
    app.advance(Duration::from_millis(30));
    assert!(app.render().text().contains("Running…"), "the first test starts");
    click_text(&app, "Cancel");
    app.advance(Duration::from_millis(80));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    let text = app.render().text();
    assert!(text.contains("New command"), "the second editor opens:\n{text}");
    std::thread::sleep(Duration::from_millis(1_200));
    app.advance(Duration::from_millis(200));
    let text = app.render().text();
    assert!(!text.contains("ok:"), "A's old result is dropped:\n{text}");
    Ok(())
}

#[test]
fn an_available_command_edits_from_its_edit_cell() -> TestResult {
    let tree = Tree::new("edit-command")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    app.advance(Duration::from_millis(200));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    app.type_text("Test");
    app.press("tab");
    app.type_text("true");
    app.press("enter");
    assert!(wait_for_config(&tree, "label = \"Test\""), "the command saves");
    app.advance(Duration::from_millis(200));
    let screen = app.render().text();
    let (row, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Test") && line.contains("Remove"))
        .unwrap_or_else(|| panic!("the command row:\n{screen}"));
    let byte = line.find("Remove").expect("the Remove cell");
    let x = line[..byte].chars().count();
    app.click(u16::try_from(x)?, u16::try_from(row)?);
    app.advance(Duration::from_millis(320));
    app.type_text("Test");
    app.advance(Duration::from_millis(320));
    let screen = app.render().text();
    let line = screen.lines().find(|line| line.contains("Test") && line.contains("Edit")).expect("the available row");
    assert!(line.contains("Edit"), "the removed command stays available:\n{screen}");
    let byte = line.find("Edit").expect("the Edit cell");
    let x = line[..byte].chars().count();
    let row = screen.lines().position(|line| line.contains("Test") && line.contains("Edit")).expect("the row");
    app.click(u16::try_from(x)?, u16::try_from(row)?);
    app.advance(Duration::from_millis(320));
    assert!(app.render().text().contains("Edit command"), "the editor opens from Edit");
    app.press("escape");
    app.advance(Duration::from_millis(320));
    assert!(app.render().text().contains("Layout"), "Escape keeps the page open");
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
        click_text(&app, "Extras");
        click_text(&app, "Layout");
    }
    app.advance(Duration::from_millis(320));
    let text = app.render().text();
    assert!(!text.contains("- - -"), "no drag ghost survives a tab click:\n{text}");
    for tab in ["Layout", "Extras"] {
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
    assert!(!text.contains("New Command…"), "no page rows leak over the root menu:\n{text}");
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
    assert!(!text.contains("Customize This Menu"));
    Ok(())
}

fn header_row(app: &TestApp) -> Result<(u16, String), io::Error> {
    let text = app.render().text();
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Layout") && line.contains("Extras"))
        .ok_or_else(|| io::Error::other(format!("the page tabs should render:\n{text}")))?;
    Ok((u16::try_from(row).map_err(io::Error::other)?, line.to_owned()))
}

fn click_header_close(app: &TestApp) -> TestResult {
    let frame = app.render();
    let row = frame
        .text()
        .lines()
        .position(|line| line.contains("Settings"))
        .ok_or_else(|| io::Error::other("the panel header should render"))?;
    let row = u16::try_from(row).map_err(io::Error::other)?;
    let mut column = frame.width.saturating_sub(1);
    while column > 0 && frame.cell(column, u32::from(row)).is_some_and(|cell| cell.symbol.trim().is_empty()) {
        column = column.saturating_sub(1);
    }
    app.click(u16::try_from(column).map_err(io::Error::other)?, row);
    Ok(())
}

#[test]
fn the_header_renders_tabs_and_a_close_icon() -> TestResult {
    let tree = Tree::new("header")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let (row, line) = header_row(&app)?;
    assert!(line.contains("Layout"), "the tab renders on the page side:\n{line}");
    assert!(!line.contains("Right-click"), "the old title row is gone:\n{line}");
    let frame = app.render();
    let icon = (0..frame.width)
        .rev()
        .find(|column| frame.cell(*column, u32::from(row)).is_some_and(|cell| !cell.symbol.trim().is_empty()))
        .expect("the close icon");
    let tab = line[..line.rfind("Layout").expect("the tab")].chars().count();
    assert!(usize::try_from(icon)? > tab, "the X sits at the right edge, past the tabs:\n{line}");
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
    app.advance(Duration::from_millis(320));
    let text = app.render().text();
    assert!(text.contains("Windowed rendering"), "the category column took the arrows:\n{text}");
    assert!(!text.contains("New Command…"), "the Right-click page is gone:\n{text}");
    Ok(())
}

#[test]
fn the_enable_switch_flips_and_saves() -> TestResult {
    let tree = Tree::new("header-toggle")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    let screen = app.render().text();
    let line = screen.lines().find(|line| line.contains("Enable right-click menus")).expect("the master row");
    assert!(line.contains("On"), "the fixture starts on:\n{line}");
    click_row_arrow(&app, "Enable right-click menus", '‹');
    assert!(wait_for_config(&tree, "enabled = false"), "the toggle saves:\n{}", app.render().text());
    let text = app.render().text();
    let line = text.lines().find(|line| line.contains("Enable right-click menus")).expect("the master row");
    assert!(line.contains("Off"), "the toggle paints its new state:\n{line}");
    Ok(())
}

#[test]
fn a_failed_save_is_reported_on_the_page() -> TestResult {
    let mut tree = Tree::new("save-fail")?;
    // Make config.toml's parent a regular file so the save fails with ENOTDIR
    // for root and non-root alike, instead of relying on mode bits.
    let blocked_parent = tree.home.join("blocked-config-parent");
    fs::write(&blocked_parent, b"")?;
    tree.config = blocked_parent.join("config.toml");
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    click_text(&app, "Extras");
    click_row_arrow(&app, "Enable right-click menus", '‹');
    let noticed = app.wait_until(Duration::from_secs(5), || {
        app.advance(Duration::from_millis(20));
        app.render().text().contains("Settings not saved")
    });
    assert!(noticed, "the failed save is visible:\n{}", app.render().text());
    Ok(())
}

#[test]
fn the_active_tab_and_surface_are_lit_and_the_surfaces_sit_on_their_own_row() -> TestResult {
    let tree = Tree::new("surface-fill")?;
    let app = TestApp::new(120, 30);
    let _shell = open_page(&app, &tree);
    let screen = app.render().text();
    let (tab_row, tab_line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Layout") && line.contains("Extras"))
        .expect("the tab row");
    assert!(!tab_line.contains("Files"), "surfaces sit below the tabs:\n{tab_line}");
    let (surface_row, surface_line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Files") && line.contains("Bg"))
        .expect("the surface row");
    assert!(surface_row > tab_row, "the surface row is under the tab row:\n{screen}");
    let layout = u32::try_from(tab_line[..tab_line.find("Layout").expect("the tab")].chars().count())?;
    let extras = u32::try_from(tab_line[..tab_line.find("Extras").expect("the other tab")].chars().count())?;
    let files = u32::try_from(surface_line[..surface_line.find("Files").expect("the files surface")].chars().count())?;
    let background =
        u32::try_from(surface_line[..surface_line.find("Bg").expect("the background surface")].chars().count())?;
    let frame = app.render();
    let layout_fg = frame.cell(layout, u32::try_from(tab_row)?).expect("the selected tab").fg;
    let extras_fg = frame.cell(extras, u32::try_from(tab_row)?).expect("the resting tab").fg;
    assert_ne!(layout_fg, extras_fg, "the active tab is lit on muted text, with no fill");
    let files_fg = frame.cell(files, u32::try_from(surface_row)?).expect("the selected surface").fg;
    let background_fg = frame.cell(background, u32::try_from(surface_row)?).expect("the resting surface").fg;
    assert_ne!(files_fg, background_fg, "the active surface is lit on muted text, with no fill");
    app.click(u16::try_from(background)?, u16::try_from(surface_row)?);
    // Leave the pointer so the new active surface is measured at rest.
    app.mouse(MouseEventKind::Moved, 2, 2);
    app.advance(Duration::from_millis(320));
    let frame = app.render();
    assert_eq!(frame.cell(background, u32::try_from(surface_row)?).expect("the selected surface").fg, files_fg);
    assert_eq!(frame.cell(files, u32::try_from(surface_row)?).expect("the resting surface").fg, background_fg);
    Ok(())
}

#[test]
fn a_remapped_nav_key_still_types_in_a_text_field() -> TestResult {
    use tfm::keys::action::Action;
    let tree = Tree::new("remap-text")?;
    let app = TestApp::new(120, 30);
    let shell = open_page(&app, &tree);
    app.advance(Duration::from_millis(200));
    show_new_command(&app);
    app.advance(Duration::from_millis(320));
    // The Label field is focused and is a text Input.
    shell.set_binding(Action::MoveDown, vec!["j".to_owned()])?;
    app.event(opentui::input::Event::Wake);
    app.type_text("j");
    app.advance(Duration::from_millis(120));
    let text = app.render().text();
    assert!(
        text.lines().any(|line| line.contains("Label") && line.contains('j')),
        "the letter reaches the focused input:\n{text}"
    );
    assert!(
        text.contains("Label: the name shown in the menu."),
        "navigation did not steal the letter, so focus stays on Label:\n{text}"
    );
    Ok(())
}
