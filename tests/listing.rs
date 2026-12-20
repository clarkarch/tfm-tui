//! Check that listings run off the UI thread and the placeholder delay works.
//!
//! Every test injects a backend so a scan can be held on demand, and asserts on
//! rendered cells or the shell's settle counter.

use opentui::testing::TestApp;
use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tfm::fs::listing::{Entry, ListingError, scan_names, scan_names_with_stats_cancel, stat_paths};
use tfm::fs::location::Location;
use tfm::launch::Target;
use tfm::places::PlacesEnvironment;
use tfm::shell::{ListingBackend, ShellHandle};

mod support;

static NEXT: AtomicU64 = AtomicU64::new(0);

type TestResult = Result<(), Box<dyn Error>>;

#[allow(dead_code, reason = "one wrapper set stays uniform across the test binaries")]
fn shell_with_places(app: &TestApp, target: &Target, places: PlacesEnvironment) -> ShellHandle {
    support::no_open();
    tfm::shell::build(
        app,
        target,
        tfm::shell::ShellOptions { places: Some(places), root_label: Some("Root".to_owned()), ..Default::default() },
    )
}

#[allow(dead_code, reason = "one wrapper set stays uniform across the test binaries")]
fn shell_with_loaded(
    app: &TestApp,
    target: &Target,
    loaded: &tfm::config::LoadedConfig,
    places: Option<PlacesEnvironment>,
) -> ShellHandle {
    support::no_open();
    tfm::shell::build(app, target, tfm::shell::ShellOptions { loaded: Some(loaded), places, ..Default::default() })
}

#[allow(dead_code, reason = "one wrapper set stays uniform across the test binaries")]
fn shell_with_backend(
    app: &TestApp,
    target: &Target,
    loaded: &tfm::config::LoadedConfig,
    places: PlacesEnvironment,
    backend: Arc<dyn ListingBackend>,
) -> ShellHandle {
    support::no_open();
    tfm::shell::build(
        app,
        target,
        tfm::shell::ShellOptions {
            loaded: Some(loaded),
            places: Some(places),
            listing_backend: Some(backend),
            ..Default::default()
        },
    )
}

struct TempTree {
    root: PathBuf,
    places_home: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let root = std::env::temp_dir().join(format!("tfm-listing-{label}-{}-{id}-{nanos}", std::process::id()));
        let places_home =
            std::env::temp_dir().join(format!("tfm-listing-{label}-{}-{id}-{nanos}-home", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::create_dir_all(places_home.join(".config"))?;
        Ok(Self { root, places_home })
    }

    fn places(&self) -> PlacesEnvironment {
        PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
    }

    fn file(&self, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        fs::write(&path, bytes)?;
        Ok(path)
    }

    fn dir(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.root.join(name);
        fs::create_dir(&path)?;
        Ok(path)
    }

    fn target(&self) -> Target {
        Target { directory: self.root.clone(), selected: None, explicit: false }
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.places_home);
    }
}

/// A backend that can hold its scans on a channel.
struct HoldBackend {
    release: Mutex<Receiver<()>>,
    stat_release: Option<Mutex<Receiver<()>>>,
    calls: AtomicUsize,
    stat_calls: AtomicUsize,
    hold_all: bool,
}

impl HoldBackend {
    fn new(hold_all: bool) -> (Arc<Self>, Sender<()>) {
        let (sender, receiver) = channel();
        (
            Arc::new(Self {
                release: Mutex::new(receiver),
                stat_release: None,
                calls: AtomicUsize::new(0),
                stat_calls: AtomicUsize::new(0),
                hold_all,
            }),
            sender,
        )
    }

    fn new_holding_stats() -> (Arc<Self>, Sender<()>, Sender<()>) {
        let (scan_sender, scan_receiver) = channel();
        let (stats_sender, stats_receiver) = channel();
        let backend = Arc::new(Self {
            release: Mutex::new(scan_receiver),
            stat_release: Some(Mutex::new(stats_receiver)),
            calls: AtomicUsize::new(0),
            stat_calls: AtomicUsize::new(0),
            hold_all: false,
        });
        (backend, scan_sender, stats_sender)
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn stat_calls(&self) -> usize {
        self.stat_calls.load(Ordering::SeqCst)
    }

    fn hold(&self, call: usize) {
        if (self.hold_all || call == 0)
            && let Ok(receiver) = self.release.lock()
        {
            let _ = receiver.recv_timeout(Duration::from_secs(5));
        }
    }
}

impl ListingBackend for HoldBackend {
    fn scan_stream(
        &self,
        location: &Location,
        _places: Option<&PlacesEnvironment>,
        cancel: &AtomicBool,
        stats: bool,
        emit: &mut dyn FnMut(Vec<Entry>, bool),
    ) -> Result<(), ListingError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        self.hold(call);
        let Location::Directory(path) = location else {
            emit(Vec::new(), true);
            return Ok(());
        };
        // A size or modified sort expects the scan itself to carry the
        // metadata, exactly like the production stream.
        let entries = if stats { scan_names_with_stats_cancel(path, cancel)? } else { scan_names(path)? };
        emit(entries, true);
        Ok(())
    }

    fn stats(&self, dir: &Path, names: &[std::ffi::OsString]) -> Vec<tfm::fs::listing::StatUpdate> {
        self.stat_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(receiver) = &self.stat_release
            && let Ok(receiver) = receiver.lock()
        {
            let _ = receiver.recv_timeout(Duration::from_secs(5));
        }
        stat_paths(dir, names)
    }
}

/// A backend whose scan always fails, pinning the error path.
struct FailingBackend;

impl ListingBackend for FailingBackend {
    fn scan_stream(
        &self,
        location: &Location,
        _places: Option<&PlacesEnvironment>,
        _cancel: &AtomicBool,
        _stats: bool,
        _emit: &mut dyn FnMut(Vec<Entry>, bool),
    ) -> Result<(), ListingError> {
        let path = match location {
            Location::Directory(path) => path.clone(),
            _ => PathBuf::from("/"),
        };
        Err(ListingError::Open { path, source: rustix::io::Errno::ACCESS })
    }

    fn stats(&self, _dir: &Path, _names: &[std::ffi::OsString]) -> Vec<tfm::fs::listing::StatUpdate> {
        Vec::new()
    }
}

fn config_file(label: &str, text: &str) -> io::Result<(TempTree, PathBuf)> {
    let tree = TempTree::new(label)?;
    let path = tree.file("config.toml", text.as_bytes())?;
    Ok((tree, path))
}

fn settle(app: &TestApp, shell: &ShellHandle) {
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0), "the listing settles");
    let _ = app.render();
    assert!(app.wait_until(Duration::from_secs(5), || shell.icons_pending() == 0), "the icons settle");
}

fn row_with<'a>(text: &'a str, needle: &str) -> Option<&'a str> {
    text.lines().find(|line| line.contains(needle))
}

#[test]
fn escape_opens_the_menu_while_a_scan_is_held() -> TestResult {
    let tree = TempTree::new("escape")?;
    tree.file("one.txt", b"1")?;
    let (_cfg, config) = config_file("escape-cfg", "[behavior]\nloading-delay-ms = 0\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let (backend, release) = HoldBackend::new(true);
    let app = TestApp::new(120, 24);
    let shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), backend.clone());

    let text = app.render().text();
    assert!(text.contains("Loading "), "the placeholder paints at once:\n{text}");
    app.press("escape");
    let menu = app.render().text();
    assert!(menu.contains("Settings"), "Escape opened the menu while the scan is held:\n{menu}");

    release.send(())?;
    settle(&app, &shell);
    assert!(app.render().text().contains("one.txt"), "the release renders the listing");
    Ok(())
}

#[test]
fn navigating_away_drops_a_held_old_scan() -> TestResult {
    let tree = TempTree::new("stale")?;
    tree.file("old.txt", b"old")?;
    let sub = tree.dir("sub")?;
    fs::write(sub.join("new.txt"), b"new")?;
    let (_cfg, config) = config_file("stale-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let (backend, release) = HoldBackend::new(false);
    let app = TestApp::new(120, 24);
    let shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), backend.clone());
    assert!(app.wait_until(Duration::from_secs(5), || backend.calls() == 1), "the first scan is in flight");

    shell.navigate(Location::Directory(sub))?;
    settle(&app, &shell);
    assert!(app.render().text().contains("new.txt"), "the new folder renders:\n{}", app.render().text());

    release.send(())?;
    assert!(app.wait_until(Duration::from_secs(1), || !app.render().text().contains("old.txt")));
    let text = app.render().text();
    assert!(text.contains("new.txt"), "the stale entries never replace the new folder:\n{text}");
    Ok(())
}

#[test]
fn a_zero_delay_paints_the_placeholder_at_once() -> TestResult {
    let tree = TempTree::new("zero")?;
    tree.file("one.txt", b"1")?;
    let (_cfg, config) = config_file("zero-cfg", "[behavior]\nloading-delay-ms = 0\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let (backend, release) = HoldBackend::new(true);
    let app = TestApp::new(120, 24);
    let _shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), backend);

    let text = app.render().text();
    let name = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
    assert!(text.contains(&format!("Loading {name}…")), "the placeholder shows immediately:\n{text}");
    release.send(())?;
    Ok(())
}

#[test]
fn a_delay_holds_the_placeholder_until_it_elapses() -> TestResult {
    let tree = TempTree::new("delay")?;
    tree.file("one.txt", b"1")?;
    let (_cfg, config) = config_file("delay-cfg", "[behavior]\nloading-delay-ms = 1000\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let (backend, release) = HoldBackend::new(true);
    let app = TestApp::new(120, 24);
    let _shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), backend);

    assert!(!app.render().text().contains("Loading "), "the placeholder waits out the delay");
    app.advance(Duration::from_millis(500));
    assert!(!app.render().text().contains("Loading "), "half the delay is still quiet");
    app.advance(Duration::from_millis(600));
    assert!(app.render().text().contains("Loading "), "the elapsed delay paints the placeholder");
    release.send(())?;
    Ok(())
}

#[test]
fn the_list_view_shows_size_and_time_only_after_stats_settle() -> TestResult {
    let tree = TempTree::new("stats")?;
    tree.file("a.txt", b"abc")?;
    let (_cfg, config) = config_file("stats-cfg", "[file-view]\nview = \"list\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle(&app, &shell);

    let before = app.render().text();
    let row = row_with(&before, "a.txt").expect("the row is mounted");
    assert!(row.contains("a.txt ") || row.contains("a.txt"), "the name is mounted:\n{before}");
    assert!(!row.contains("3 B"), "no size before the stats:\n{before}");
    assert!(!row.contains("just now"), "no time before the stats:\n{before}");

    app.advance(Duration::from_millis(150));
    assert!(
        app.wait_until(Duration::from_secs(5), || row_with(&app.render().text(), "a.txt")
            .is_some_and(|row| row.contains("3 B") && row.contains("just now"))),
        "the settled stats paint the size and time:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn a_list_view_queues_one_window_stat_pass() -> TestResult {
    let tree = TempTree::new("onepass")?;
    for index in 0..5 {
        tree.file(&format!("f{index}.txt"), b"x")?;
    }
    let (_cfg, config) = config_file("onepass-cfg", "[file-view]\nview = \"list\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_loaded(&app, &tree.target(), &loaded, Some(tree.places()));
    settle(&app, &shell);

    app.advance(Duration::from_millis(150));
    assert!(
        app.wait_until(Duration::from_secs(5), || row_with(&app.render().text(), "f0.txt")
            .is_some_and(|row| { row.contains("1 B") })),
        "the window stats land"
    );
    // A later sync for the same rows must not queue a second pass.
    app.advance(Duration::from_millis(500));
    let text = app.render().text();
    assert_eq!(text.matches("1 B").count(), 5, "exactly one pass over the visible rows:\n{text}");
    Ok(())
}

#[test]
fn a_selected_grid_path_fetches_its_stats() -> TestResult {
    let tree = TempTree::new("selectstats")?;
    tree.file("a.txt", b"abc")?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_places(&app, &tree.target(), tree.places());
    settle(&app, &shell);

    let frame = app.render();
    let y = (0..frame.height).find(|y| frame.row(*y).contains("a.txt")).expect("the tile is painted");
    app.click(25, u16::try_from(y).expect("a row fits a u16"));
    app.advance(Duration::from_millis(150));
    assert!(
        app.wait_until(Duration::from_secs(5), || app.render().text().contains("1 selected (3 B)")),
        "the selected size lands:\n{}",
        app.render().text()
    );
    Ok(())
}

#[test]
fn a_size_sort_loads_metadata_before_the_order_is_shown() -> TestResult {
    let tree = TempTree::new("sizesort")?;
    tree.file("z_small.txt", b"x")?;
    tree.file("m_big.txt", &[b'x'; 5000])?;
    tree.file("a_mid.txt", &[b'x'; 100])?;
    let (_cfg, config) = config_file("sizesort-cfg", "[file-view]\nsort = \"size\"\nsort-direction = \"ascending\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let (backend, release) = HoldBackend::new(false);
    let app = TestApp::new(120, 24);
    let shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), backend.clone());
    assert!(app.wait_until(Duration::from_secs(5), || backend.calls() == 1), "the scan starts");
    release.send(())?;
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0), "the listing settles");
    let text = app.render().text();
    let big = text.find("m_big.txt").expect("the big file paints");
    let mid = text.find("a_mid.txt").expect("the mid file paints");
    let small = text.find("z_small.txt").expect("the small file paints");
    assert!(big < mid && mid < small, "descending size order:\n{text}");
    assert_eq!(backend.stat_calls(), 0, "the scan carried the pass, with no window stat job");
    app.advance(Duration::from_millis(500));
    let _ = app.render();
    assert_eq!(backend.stat_calls(), 0, "a later sync queues no second pass");
    Ok(())
}

#[test]
fn repeated_syncs_keep_one_window_stat_job_in_flight() -> TestResult {
    let tree = TempTree::new("inflight")?;
    for index in 0..5 {
        tree.file(&format!("f{index}.txt"), b"x")?;
    }
    let (_cfg, config) = config_file("inflight-cfg", "[file-view]\nview = \"list\"\n")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let (backend, scan_release, stats_release) = HoldBackend::new_holding_stats();
    let app = TestApp::new(120, 24);
    let shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), backend.clone());
    assert!(app.wait_until(Duration::from_secs(5), || backend.calls() == 1), "the scan starts");
    scan_release.send(())?;
    settle(&app, &shell);
    let _ = app.render();
    app.advance(Duration::from_millis(100));
    let _ = app.render();
    app.advance(Duration::from_millis(100));
    assert!(app.wait_until(Duration::from_secs(5), || backend.stat_calls() == 1), "the window stat starts");

    // Fire several syncs while the stat is held; none may queue a second pass.
    for _ in 0..5 {
        app.press("down");
        app.advance(Duration::from_millis(80));
    }
    assert_eq!(backend.stat_calls(), 1, "the in-flight window pass is not queued again");

    stats_release.send(())?;
    assert!(
        app.wait_until(Duration::from_secs(5), || row_with(&app.render().text(), "f0.txt")
            .is_some_and(|row| row.contains("1 B"))),
        "the released stats land"
    );
    Ok(())
}

#[test]
fn a_failed_scan_reports_and_settles() -> TestResult {
    let tree = TempTree::new("fail")?;
    tree.file("one.txt", b"1")?;
    let (_cfg, config) = config_file("fail-cfg", "")?;
    let loaded = tfm::config::load_startup(Some(&config))?;
    let app = TestApp::new(120, 24);
    let shell = shell_with_backend(&app, &tree.target(), &loaded, tree.places(), Arc::new(FailingBackend));
    assert!(app.wait_until(Duration::from_secs(5), || shell.settled_count() > 0), "the failed scan settles");
    let noticed = app.wait_until(Duration::from_secs(5), || app.render().text().contains("Permission denied"));
    assert!(noticed, "the read error is reported instead of a stuck placeholder:\n{}", app.render().text());
    Ok(())
}
