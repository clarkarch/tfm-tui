//! A second undo/redo cycle of a copy still recreates it.
#![allow(clippy::panic, clippy::expect_used, clippy::print_stdout, reason = "the probe prints the replay")]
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
        let root = std::env::temp_dir().join(format!("tfm-probe-{label}-{}-{id}", std::process::id()));
        let home = std::env::temp_dir().join(format!("tfm-probe-{label}-{}-{id}-home", std::process::id()));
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
                fun: tfm::config::FunSettings::default(),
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

fn wait_for_batch(app: &TestApp, operation: &str) -> bool {
    // A settled batch toast is a past-tense success or a failure naming the
    // operation, so match each terminal title exactly.
    let (done, base) = match operation {
        "Undo" => ("Undid", "undo"),
        "Redo" => ("Redid", "redo"),
        other => (other, other),
    };
    let terminals = [done.to_owned(), format!("Couldn't {base}"), format!("Cancelled {base}")];
    app.advance(Duration::from_millis(700));
    app.wait_until(Duration::from_secs(10), || {
        app.advance(Duration::from_millis(20));
        let text = app.render().text();
        terminals.iter().any(|end| text.contains(end))
    })
}

fn press_until(app: &TestApp, key: &str, condition: impl Fn() -> bool) -> bool {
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

#[test]
fn a_second_redo_cycle_of_a_copy_still_recreates_it() -> TestResult {
    let tree = Tree::new("redo-twice")?;
    let app = TestApp::new(120, 30);
    support::no_open();
    let loaded = tree.loaded();
    let _shell = tfm::shell::build(
        &app,
        &Target { directory: tree.0.clone(), selected: None, explicit: true },
        tfm::shell::ShellOptions { loaded: Some(&loaded), places: Some(tree.places()), ..Default::default() },
    );
    assert!(app.wait_until(Duration::from_secs(5), || app.render().text().contains("alpha.txt")));
    app.press("ctrl+c");
    app.press("ctrl+v");
    assert!(app.wait_until(Duration::from_secs(5), || tree.0.join("alpha (copy).txt").exists()));
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("alpha (copy).txt").exists()), "first undo");
    assert!(press_until(&app, "ctrl+shift+z", || tree.0.join("alpha (copy).txt").exists()), "first redo");
    let names = || {
        fs::read_dir(&tree.0)
            .map(|entries| entries.filter_map(Result::ok).map(|e| e.file_name()).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    println!("after first redo: {:?}", names());
    assert!(wait_for_batch(&app, "Redo"), "first redo settles");
    assert!(press_until(&app, "ctrl+z", || !tree.0.join("alpha (copy).txt").exists()), "second undo");
    assert!(wait_for_batch(&app, "Undo"), "second undo settles");
    println!("after second undo: {:?}", names());
    assert!(
        press_until(&app, "ctrl+shift+z", || tree.0.join("alpha (copy).txt").exists()),
        "second redo must recreate the copy; names {:?}",
        names()
    );
    Ok(())
}
