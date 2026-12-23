//! Notification view, stack, desktop policy, and progress integration.

use opentui::testing::{Capture, TestApp};
use opentui::widget::Widget;
use std::error::Error;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tfm::config::{
    AdvancedSettings, BehaviorSettings, BrowserSettings, Config, DesktopNoticePolicy, NotificationSettings,
    PerformanceSettings, PreviewSettings, SidebarSettings, StatusBarSettings, UiSettings,
};
use tfm::icons::IconSettings;
use tfm::keys::config::KeyConfig;
use tfm::launch::Target;
use tfm::notify::{DesktopOutcome, Level, ProgressControl, ProgressUnit, SimpleControl};
use tfm::theme::{ThemeMode, ThemeName, ThemeSettings};

mod support;

static NEXT: AtomicU64 = AtomicU64::new(0);

type TestResult = Result<(), Box<dyn Error>>;

struct TempTree {
    root: PathBuf,
    home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-notify-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-notify-{label}-{}-{id}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(home.join(".config"))?;
        Ok(Self { root, home })
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: true }
    }

    fn places(&self) -> tfm::places::PlacesEnvironment {
        tfm::places::PlacesEnvironment::new(self.home.clone(), self.home.join(".config"))
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn loaded(notifications: NotificationSettings) -> tfm::config::LoadedConfig {
    tfm::config::LoadedConfig {
        config: Config {
            browser: BrowserSettings::default(),
            behavior: BehaviorSettings::default(),
            preview: PreviewSettings::default(),
            terminal: tfm::config::TerminalSettings::default(),
            keys: KeyConfig::default(),
            theme: ThemeSettings::default(),
            ui: UiSettings::default(),
            sidebar: SidebarSettings::default(),
            icons: IconSettings::default(),
            status_bar: StatusBarSettings::default(),
            advanced: AdvancedSettings::default(),
            performance: PerformanceSettings::default(),
            notifications,
            animations: tfm::config::AnimationSettings::default(),
            fun: tfm::config::FunSettings::default(),
            context_menu: tfm::config::ContextMenuSettings::default(),
        },
        location: tfm::config::ConfigLocation {
            path: PathBuf::from("/nonexistent/tfm/config.toml"),
            origin: tfm::config::ConfigOrigin::Default,
        },
        warnings: Vec::new(),
    }
}

fn quiet() -> NotificationSettings {
    NotificationSettings::new(3000, DesktopNoticePolicy::Auto, false)
}

#[allow(clippy::unnecessary_wraps, reason = "one fixture shape keeps every test's `?` uniform")]
fn build(app: &TestApp, tree: &TempTree, notifications: NotificationSettings) -> io::Result<tfm::shell::ShellHandle> {
    support::no_open();
    Ok(tfm::shell::build(
        app,
        &tree.target(),
        tfm::shell::ShellOptions {
            loaded: Some(&loaded(notifications)),
            places: Some(tree.places()),
            ..Default::default()
        },
    ))
}

fn wait_listing(app: &TestApp) {
    for _ in 0..500 {
        app.render();
        app.advance(Duration::from_millis(5));
        if app.render().text().contains("0 selected") {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn find(frame: &Capture, needle: &str) -> io::Result<(u16, u16)> {
    for y in 0..frame.height {
        if let Some(byte) = frame.row(y).find(needle) {
            let mut start = 0;
            for column in 0..frame.width {
                let cell = frame.cell(column, y).ok_or_else(|| io::Error::other("cell"))?;
                let end = start + cell.symbol.len();
                if byte >= start && byte < end {
                    return Ok((
                        u16::try_from(column).map_err(io::Error::other)?,
                        u16::try_from(y).map_err(io::Error::other)?,
                    ));
                }
                start = end;
            }
        }
    }
    Err(io::Error::other(format!("{needle:?} is not visible:\n{}", frame.text())))
}

fn wait_text(app: &TestApp, needle: &str) -> bool {
    for _ in 0..200 {
        app.advance(Duration::from_millis(25));
        if app.render().text().contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn the_overflow_row_survives_a_card_removal() -> TestResult {
    let app = TestApp::new(60, 15);
    let tree = TempTree::new("overflow")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    for index in 0..8 {
        handle.notify(Level::Info, &format!("Card{index}"), "body")?;
    }
    app.render();
    assert!(find(&app.render(), "earlier").is_ok(), "the overflow row shows");
    let frame = app.render();
    let (x, y) = find(&frame, "Card7")?;
    app.click(x, y);
    app.advance(Duration::from_millis(200));
    app.render();
    assert!(find(&app.render(), "earlier").is_ok(), "removing a card keeps the overflow row mounted");
    Ok(())
}

#[test]
fn a_bottom_right_stack_anchors_to_the_bottom_edge() -> TestResult {
    use tfm::config::notification::{BarStyle, NotificationVerbosity, ToastPosition};

    let app = TestApp::new(80, 20);
    let tree = TempTree::new("bottom-right")?;
    let settings =
        quiet().with_presentation(NotificationVerbosity::All, ToastPosition::BottomRight, BarStyle::Blocks, false);
    let handle = build(&app, &tree, settings)?;
    wait_listing(&app);
    handle.notify(Level::Info, "", "Anchored at the bottom.")?;
    app.advance(Duration::from_millis(250));
    let frame = app.render();
    let (_, y) = find(&frame, "Anchored at the bottom.")?;
    assert!(y >= 17, "the toast sits at the bottom edge, not the top: row {y}");
    Ok(())
}

#[test]
fn clicks_reach_the_menu_below_a_visible_toast() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("below-menu")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    app.press("escape");
    app.render();
    handle.notify(Level::Info, "Over", "scrim")?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Settings")?;
    app.click(x, y);
    app.render();
    assert!(find(&app.render(), "Appearance").is_ok(), "the menu still receives clicks");
    Ok(())
}

#[test]
fn level_cards_share_the_accent_surface_and_color_the_title() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("fills")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    let fill = opentui::prelude::Color::rgb(0x29, 0x2e, 0x42);
    let expected = [
        (Level::Info, "InfoCard", opentui::prelude::Color::rgb(0xc0, 0xca, 0xf5)),
        (Level::Success, "SuccessCard", opentui::prelude::Color::rgb(0x9e, 0xce, 0x6a)),
        (Level::Error, "ErrorCard", opentui::prelude::Color::rgb(0xf7, 0x76, 0x8e)),
    ];
    for (level, title, fg) in expected {
        handle.notify(level, title, "body")?;
        app.render();
        let frame = app.render();
        let (x, y) = find(&frame, title)?;
        let cell = frame.cell(u32::from(x), u32::from(y)).ok_or("cell")?;
        assert_eq!(cell.bg, fill, "{title} keeps the shared accent surface");
        assert_eq!(cell.fg, fg, "{title} colors the title from the theme role");
    }
    Ok(())
}

#[test]
fn a_level_card_tints_its_icon_beside_the_title_and_mutes_the_body() -> TestResult {
    use tfm::config::notification::{BarStyle, NotificationVerbosity, ToastPosition};

    let app = TestApp::new(120, 30);
    let tree = TempTree::new("icon")?;
    let settings =
        quiet().with_presentation(NotificationVerbosity::All, ToastPosition::TopRight, BarStyle::Blocks, true);
    let handle = build(&app, &tree, settings)?;
    wait_listing(&app);
    // Test timers ride the manual clock, so walk past both protocol deadline ticks
    // before any icon cell is read.
    app.advance(Duration::from_millis(320));
    handle.notify(Level::Success, "Saved", "body")?;
    let mut quiet = 0_u8;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        let _ = app.render();
        app.advance(Duration::from_millis(4));
        std::thread::sleep(Duration::from_millis(2));
        if handle.icons_pending() == 0 {
            quiet += 1;
            if quiet == 3 {
                break;
            }
        } else {
            quiet = 0;
        }
    }
    let frame = app.render();
    let fill = opentui::prelude::Color::rgb(0x29, 0x2e, 0x42);
    let tint = opentui::prelude::Color::rgb(0x9e, 0xce, 0x6a);
    let (x, y) = find(&frame, "Saved")?;
    let icon_tinted = [x.saturating_sub(1), x.saturating_sub(2), x.saturating_sub(3)]
        .into_iter()
        .filter_map(|column| frame.cell(u32::from(column), u32::from(y)))
        .any(|cell| cell.fg == tint || cell.bg == tint);
    assert!(icon_tinted, "the level icon sits left of the title and carries the level tint");
    let (body_x, body_y) = find(&frame, "body")?;
    let body = frame.cell(u32::from(body_x), u32::from(body_y)).ok_or("body cell")?;
    assert_eq!(body.bg, fill, "the body keeps the accent surface");
    assert_ne!(body.fg, tint, "the body stays muted instead of taking the level color");
    Ok(())
}

#[test]
fn a_card_paints_at_the_top_right_above_an_open_menu() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("paint")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Info, "Hello", "Body text")?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Hello")?;
    assert!(y <= 2, "the card starts at the top inset");
    assert!(x > 80, "the card sits at the right edge");
    let before_focus = app.focused().map(|widget| widget.id());
    handle.notify(Level::Info, "Focus", "body")?;
    app.render();
    assert_eq!(app.focused().map(|widget| widget.id()), before_focus, "no focus is taken");
    handle.dismiss_all_notifications()?;
    app.advance(Duration::from_millis(200));
    app.render();
    app.press("escape");
    app.render();
    let frame = app.render();
    assert!(find(&frame, "Menu").is_ok(), "the menu opened");
    handle.notify(Level::Info, "Over", "the scrim")?;
    app.render();
    let frame = app.render();
    assert!(find(&frame, "Over").is_ok(), "the card paints above the menu scrim:\n{}", frame.text());
    handle.dismiss_all_notifications()?;
    Ok(())
}

#[test]
fn an_unheld_toast_expires_and_survivors_reflow() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("expire")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Info, "First", "one")?;
    app.render();
    let (_, first_y) = find(&app.render(), "First")?;
    app.advance(Duration::from_millis(2_000));
    handle.notify(Level::Info, "Second", "two")?;
    app.render();
    let (_, second_y) = find(&app.render(), "Second")?;
    assert!(second_y > first_y);
    app.advance(Duration::from_millis(1_100));
    app.advance(Duration::from_millis(200));
    app.render();
    let frame = app.render();
    assert!(find(&frame, "First").is_err(), "the first toast expired");
    let (_, moved_y) = find(&frame, "Second")?;
    assert_eq!(moved_y, first_y, "the survivor reflowed to the top");
    Ok(())
}

#[test]
fn hover_holds_past_the_duration_and_leaving_resumes() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("hover")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Info, "Held", "body")?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Held")?;
    app.hover(x, y);
    app.advance(Duration::from_millis(4_000));
    app.render();
    assert!(find(&app.render(), "Held").is_ok(), "hover held the toast");
    app.hover(1, 29);
    app.advance(Duration::from_millis(3_100));
    app.advance(Duration::from_millis(200));
    app.render();
    assert!(find(&app.render(), "Held").is_err(), "leaving resumed the clock");
    Ok(())
}

#[test]
fn an_expanded_toast_keeps_its_remainder_across_a_focus_cycle() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("expand-focus")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    let message = format!("start {} tail-marker", "word ".repeat(30));
    handle.notify(Level::Error, "Freeze", &message)?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Freeze")?;
    app.click(x, y);
    app.render();
    assert!(find(&app.render(), "tail-marker").is_ok(), "the card is expanded");

    // Expansion and focus both cancel the expiry entry. Neither hold may
    // overwrite the frozen remainder with zero.
    handle.set_terminal_focus(false)?;
    app.advance(Duration::from_millis(100));
    handle.set_terminal_focus(true)?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Freeze")?;
    app.click(x, y);
    app.render();
    assert!(find(&app.render(), "tail-marker").is_err(), "the card collapsed");
    // The pointer still rests on the card; leaving releases the last hold.
    app.hover(1, 29);
    app.render();

    app.advance(Duration::from_millis(2_500));
    app.render();
    assert!(find(&app.render(), "Freeze").is_ok(), "the collapse resumed the frozen remainder, not zero");
    app.advance(Duration::from_millis(1_500));
    app.render();
    assert!(find(&app.render(), "Freeze").is_err(), "the resumed clock still expires the card");
    Ok(())
}

#[test]
fn clicking_a_cut_card_expands_it_and_clicking_again_collapses() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("expand")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    let message = format!("start {} tail-marker", "word ".repeat(30));
    handle.notify(Level::Error, "Cut", &message)?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Cut")?;
    assert!(find(&frame, "tail-marker").is_err(), "the compact card is cut");
    app.click(x, y);
    app.render();
    assert!(find(&app.render(), "tail-marker").is_ok(), "the click expanded it");
    let frame = app.render();
    let (x, y) = find(&frame, "Cut")?;
    app.click(x, y);
    app.render();
    assert!(find(&app.render(), "tail-marker").is_err(), "the next click collapsed it");
    Ok(())
}

#[test]
fn clicking_a_fitting_card_dismisses_it_and_escape_dismisses_before_the_menu() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("dismiss")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Info, "Fits", "short")?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Fits")?;
    app.click(x, y);
    app.advance(Duration::from_millis(200));
    app.render();
    assert!(find(&app.render(), "Fits").is_err(), "a fitting card dismisses");

    handle.notify(Level::Info, "Second", "short")?;
    app.render();
    app.press("escape");
    app.advance(Duration::from_millis(200));
    app.render();
    let frame = app.render();
    assert!(find(&frame, "Second").is_err(), "Escape dismissed the toast");
    assert!(find(&frame, "Menu").is_err(), "the menu stayed closed");
    app.press("escape");
    app.render();
    assert!(find(&app.render(), "Menu").is_ok(), "the next Escape opens the menu");
    Ok(())
}

#[test]
fn a_live_theme_change_recolors_a_mounted_card() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("theme")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Info, "Done", "body")?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Done")?;
    let before = frame.cell(u32::from(x), u32::from(y)).ok_or("cell")?.bg;
    let changed = ThemeSettings::new(
        ThemeName::parse("github").map_err(io::Error::other)?,
        ThemeMode::Light,
        tfm::theme::ThemeOverrides::default(),
    );
    handle.set_theme(&changed)?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Done")?;
    let after = frame.cell(u32::from(x), u32::from(y)).ok_or("cell")?.bg;
    assert_ne!(before, after, "the card follows the live theme");
    Ok(())
}

#[test]
fn animation_off_paints_the_final_position_in_one_frame() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("static")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Info, "Static", "body")?;
    app.render();
    let frame = app.render();
    let (x, _) = find(&frame, "Static")?;
    assert!(x >= 86, "the card is already at its final x");
    Ok(())
}

#[test]
fn focus_loss_sends_auto_desktop_notices_and_focus_gain_keeps_the_toast() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("desktop")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.set_terminal_focus(false)?;
    handle.notify_desktop(DesktopOutcome::Failed, "Copy failed", "EACCES")?;
    app.render();
    assert_eq!(handle.desktop_sent(), vec!["EACCES".to_owned()]);
    handle.set_terminal_focus(true)?;
    handle.notify_desktop(DesktopOutcome::Done, "Copy complete", "done")?;
    app.render();
    assert_eq!(handle.desktop_sent().len(), 1, "a focused auto notice does not send");
    handle.set_terminal_focus(false)?;
    handle.notify(Level::Info, "Kept", "body")?;
    app.render();
    app.advance(Duration::from_millis(4_000));
    app.render();
    assert!(find(&app.render(), "Kept").is_ok(), "a toast pushed while unfocused holds");
    handle.set_terminal_focus(true)?;
    Ok(())
}

#[test]
fn off_and_cancel_never_send_a_desktop_notice() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("desktop-off")?;
    let handle = build(&app, &tree, NotificationSettings::new(3000, DesktopNoticePolicy::Off, false))?;
    wait_listing(&app);
    handle.set_terminal_focus(false)?;
    handle.notify_desktop(DesktopOutcome::Failed, "Copy failed", "EACCES")?;
    handle.notify_desktop(DesktopOutcome::Cancelled, "Copy cancelled", "cancelled")?;
    app.render();
    assert_eq!(handle.desktop_sent(), Vec::<String>::new());
    Ok(())
}

#[test]
fn always_sends_while_focused() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("desktop-always")?;
    let handle = build(&app, &tree, NotificationSettings::new(3000, DesktopNoticePolicy::Always, false))?;
    wait_listing(&app);
    handle.notify_desktop(DesktopOutcome::Done, "Copy complete", "done")?;
    app.render();
    assert_eq!(handle.desktop_sent(), vec!["done".to_owned()]);
    Ok(())
}

#[test]
fn a_partial_copy_failure_names_the_surviving_path() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("partial")?;
    fs::write(tree.root.join("good.txt"), b"good")?;
    let locked = tree.root.join("locked.txt");
    fs::write(&locked, b"locked")?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    let _handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    app.render();
    app.press("ctrl+a");
    app.render();
    app.press("ctrl+d");
    assert!(wait_text(&app, "Couldn't duplicate"), "the failure toast appears");
    let frame = app.render();
    assert!(frame.text().contains("good.txt"), "the body names the surviving path:\n{}", frame.text());
    assert!(frame.text().contains("locked.txt"), "the body names the failed path");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

#[test]
fn an_empty_and_single_cell_viewport_still_holds_a_card() -> TestResult {
    for (width, height) in [(1, 1), (8, 10)] {
        let app = TestApp::new(width, height);
        let tree = TempTree::new("narrow")?;
        let handle = build(&app, &tree, quiet())?;
        wait_listing(&app);
        handle.notify(Level::Info, "Hi", "body")?;
        app.render();
        let frame = app.render();
        assert!(frame.cell(0, 0).is_some(), "{width}x{height} paints a cell");
        if width > 1 {
            assert!(frame.text().contains('H'), "the title shows in {width} columns");
        }
    }
    Ok(())
}

#[test]
fn a_progress_card_shows_bar_counts_and_plain_controls() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("progress")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    let control = Arc::new(SimpleControl::default());
    let concrete = Arc::clone(&control);
    let progress_control: Arc<dyn ProgressControl> = concrete;
    handle.notify_progress("Copying", ProgressUnit::Members, Some(10), progress_control)?;
    app.render();
    let frame = app.render();
    assert!(find(&frame, "Copying").is_ok());
    assert!(find(&frame, "0 of 10 items").is_ok());
    assert!(find(&frame, "Pause").is_ok(), "pause label:\n{}", frame.text());
    assert!(find(&frame, "Cancel").is_ok());
    assert!(frame.text().contains('█') || frame.text().contains('░'), "a block bar is painted");
    let (x, y) = find(&frame, "Pause")?;
    app.click(x, y);
    app.render();
    assert!(control.paused(), "the pause label paused the control");
    assert!(find(&app.render(), "Resume").is_ok());
    let frame = app.render();
    let (x, y) = find(&frame, "Cancel")?;
    app.click(x, y);
    app.render();
    assert!(control.cancelled(), "the cancel label cancelled the control");
    Ok(())
}

#[test]
fn a_single_item_failure_uses_singular_grammar() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("single-failure")?;
    let locked = tree.root.join("locked.txt");
    fs::write(&locked, b"locked")?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    let _handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    app.render();
    app.press("ctrl+a");
    app.render();
    app.press("ctrl+d");
    assert!(wait_text(&app, "Couldn't duplicate"));
    let frame = app.render();
    assert!(frame.text().contains("1 item"), "{}", frame.text());
    assert!(!frame.text().contains("1 items"), "{}", frame.text());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

#[test]
fn clicking_a_running_progress_card_keeps_it() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("progress-click")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    let control: Arc<dyn ProgressControl> = Arc::new(SimpleControl::default());
    handle.notify_progress("Copying", ProgressUnit::Members, Some(4), control)?;
    app.render();
    let frame = app.render();
    let (x, y) = find(&frame, "Copying")?;
    app.click(x, y);
    app.advance(Duration::from_millis(200));
    app.render();
    assert!(find(&app.render(), "Copying").is_ok(), "a running progress card stays");
    Ok(())
}

#[test]
fn duplicate_notices_coalesce_with_a_count() -> TestResult {
    let app = TestApp::new(120, 30);
    let tree = TempTree::new("coalesce")?;
    let handle = build(&app, &tree, quiet())?;
    wait_listing(&app);
    handle.notify(Level::Error, "Same", "same body")?;
    handle.notify(Level::Error, "Same", "same body")?;
    app.render();
    let frame = app.render();
    assert!(frame.text().contains("×2"));
    let _ = frame;
    Ok(())
}
