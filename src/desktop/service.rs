//! The blocking `org.freedesktop.FileManager1` daemon, name probe, and launch.
//!
//! ## States
//!
//! One service owns one daemon lifecycle: `Running` until one bus event
//! fires the teardown, then `Exited { code }`. A tracked child moves from the
//! launcher to the bounded local reaper.
//!
//! ## Events
//!
//! `ShowItems`, `ShowFolders`, and `ShowItemProperties` arrive as D-Bus method
//! calls and route their plans through `gio launch`. Bus disconnect, bus error,
//! and `NameLost` for our well-known name each request the one exit. Name
//! ownership probes report [`NameOwned`].
//!
//! ## Invariants
//!
//! - The daemon owns [`SERVICE_NAME`] with replace-existing and do-not-queue
//!   flags, and exports methods with signature `ass` and no return value.
//! - Each call launches one plan per deduplicated directory; one failed launch
//!   is logged and never stops the remaining plans or the daemon.
//! - Spawned children are reaped by one bounded local reaper.
//! - The teardown exits once with code `2`; a normal requested stop exits `0`.
//! - Missing entry, missing `gio`, and bad URIs log without taking the daemon
//!   down.

use super::entry::{DesktopEnvironment, DesktopPaths};
use super::filemanager1::{OpenPlan, PathKind, SERVICE_NAME, SERVICE_PATH, plan_show_folders, plan_show_items};
use crate::sys;
use crate::work::{Priority, WorkPool};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The result of asking the user bus whether `SERVICE_NAME` has an owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameOwned {
    /// The bus answered that someone owns the name.
    Owned,
    /// The bus answered that nobody owns the name.
    Free,
    /// The bus could not be reached or the reply could not be read.
    Unknown,
}

impl NameOwned {
    /// The stable word printed by status and hints.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Owned => "yes",
            Self::Free => "no",
            Self::Unknown => "unknown",
        }
    }
}

/// Ask the user bus whether the `FileManager1` name has an owner.
#[must_use]
pub fn probe_name_owner() -> NameOwned {
    let Ok(connection) = zbus::blocking::Connection::session() else {
        return NameOwned::Unknown;
    };
    match connection.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(SERVICE_NAME,),
    ) {
        Ok(reply) => reply
            .body()
            .deserialize::<bool>()
            .map_or(NameOwned::Unknown, |owned| if owned { NameOwned::Owned } else { NameOwned::Free }),
        Err(_) => NameOwned::Unknown,
    }
}

/// The bus events that end the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BusEvent {
    /// The connection closed.
    Disconnected,
    /// The connection reported an error.
    Error,
    /// A `NameLost` signal named the well-known name.
    NameLost(String),
}

impl BusEvent {
    fn ends_daemon(&self) -> bool {
        match self {
            Self::Disconnected | Self::Error => true,
            Self::NameLost(name) => name == SERVICE_NAME,
        }
    }
}

/// The one-shot teardown state.
#[derive(Debug, Default)]
struct ExitOnce {
    exited: bool,
}

impl ExitOnce {
    fn take(&mut self, code: i32) -> Option<i32> {
        if self.exited {
            None
        } else {
            self.exited = true;
            Some(code)
        }
    }
}

/// The daemon lifecycle with injectable logging and exit hooks.
struct Daemon {
    exit: Mutex<ExitOnce>,
    log: Box<dyn Fn(&str) + Send + Sync>,
    on_exit: Box<dyn Fn(i32) + Send + Sync>,
}

impl Daemon {
    fn handle_event(&self, event: &BusEvent) {
        if !event.ends_daemon() {
            return;
        }
        let code = self.exit.lock().ok().and_then(|mut exit| exit.take(2));
        let Some(code) = code else {
            return;
        };
        let message = match event {
            BusEvent::Disconnected => "bus disconnected; exiting so activation restarts a fresh daemon",
            BusEvent::Error => "bus error; exiting so activation restarts a fresh daemon",
            BusEvent::NameLost(_) => {
                "lost the name org.freedesktop.FileManager1; exiting so activation restarts a fresh daemon"
            }
        };
        (self.log)(message);
        (self.on_exit)(code);
    }

    fn normal_stop(&self) {
        let code = self.exit.lock().ok().and_then(|mut exit| exit.take(0));
        if let Some(code) = code {
            (self.on_exit)(code);
        }
    }
}

/// One plan launcher through the installed desktop entry.
#[derive(Debug)]
struct Launcher {
    paths: DesktopPaths,
    reaper: Arc<WorkPool<Child>>,
}

impl Launcher {
    fn new(paths: DesktopPaths) -> Result<Self, String> {
        let processor: Arc<dyn Fn(Child) + Send + Sync> = Arc::new(|mut child: Child| {
            let _ = sys::proc::wait_child(&mut child);
        });
        let reaper = WorkPool::try_new(2, processor).map_err(|error| error.to_string())?;
        Ok(Self { paths, reaper: Arc::new(reaper) })
    }

    fn open(&self, plan: &OpenPlan) -> Result<(), String> {
        let entry = self.paths.desktop_entry();
        if !sys::stat::stat(&entry).is_ok_and(|stat| sys::stat::is_file(&stat)) {
            return Err(format!("{} isn't installed; run 'tfm desktop install'", entry.display()));
        }
        let target = plan.select.as_deref().unwrap_or(&plan.directory);
        let child = Command::new("gio")
            .arg("launch")
            .arg(&entry)
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("open {} failed: {error}", target.display()))?;
        self.reaper.enqueue(child, Priority::Backlog, Duration::ZERO);
        Ok(())
    }
}

fn route(
    plans: &[OpenPlan],
    method: &str,
    mut open: impl FnMut(&OpenPlan) -> Result<(), String>,
    mut log: impl FnMut(&str),
) {
    if plans.is_empty() {
        log(&format!("{method}: no local plans, nothing opened"));
        return;
    }
    for plan in plans {
        if let Err(reason) = open(plan) {
            log(&format!("open {} failed: {reason}", plan.directory.display()));
        }
    }
}

fn probe_kind(path: &Path) -> PathKind {
    match sys::stat::stat(path) {
        Ok(stat) if sys::stat::is_dir(&stat) => PathKind::Directory,
        Ok(_) => PathKind::File,
        Err(_) => PathKind::Missing,
    }
}

/// The exported `FileManager1` interface object.
#[derive(Debug)]
struct FileManagerInterface {
    launcher: Arc<Launcher>,
}

impl FileManagerInterface {
    fn show_items(&self, uris: &[String], startup_id: &str) {
        let _ = startup_id;
        route(
            &plan_show_items(uris),
            "ShowItems",
            |plan| self.launcher.open(plan),
            |message| {
                crate::log::info("filemanager1", message);
            },
        );
    }

    fn show_folders(&self, uris: &[String], startup_id: &str) {
        let _ = startup_id;
        let plans = plan_show_folders(uris, &probe_kind);
        route(
            &plans,
            "ShowFolders",
            |plan| self.launcher.open(plan),
            |message| {
                crate::log::info("filemanager1", message);
            },
        );
    }

    fn show_item_properties(&self, uris: &[String], startup_id: &str) {
        let _ = startup_id;
        crate::log::debug("filemanager1", "ShowItemProperties highlights the selected item");
        self.show_items(uris, startup_id);
    }
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
#[allow(clippy::needless_pass_by_value, reason = "D-Bus interface arguments arrive as owned values")]
impl FileManagerInterface {
    #[zbus(name = "ShowItems")]
    fn dbus_show_items(&self, uris: Vec<String>, startup_id: String) {
        self.show_items(&uris, &startup_id);
    }

    #[zbus(name = "ShowFolders")]
    fn dbus_show_folders(&self, uris: Vec<String>, startup_id: String) {
        self.show_folders(&uris, &startup_id);
    }

    #[zbus(name = "ShowItemProperties")]
    fn dbus_show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        self.show_item_properties(&uris, &startup_id);
    }
}

const NAME_FLAGS: [zbus::fdo::RequestNameFlags; 2] =
    [zbus::fdo::RequestNameFlags::ReplaceExisting, zbus::fdo::RequestNameFlags::DoNotQueue];

fn install_match(connection: &zbus::blocking::Connection) -> zbus::Result<zbus::blocking::MessageIterator> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameLost")?
        .add_arg(SERVICE_NAME)?
        .build();
    zbus::blocking::MessageIterator::for_match_rule(rule, connection, Some(4))
}

/// Run the `FileManager1` daemon until the bus ends it or a signal kills it.
///
/// Returns the process exit status only when the teardown hook did not exit.
#[must_use]
pub fn run() -> i32 {
    let environment = DesktopEnvironment::from_process();
    let paths = match environment.resolve() {
        Ok(paths) => paths,
        Err(error) => {
            crate::log::error("filemanager1", &error.to_string());
            return 2;
        }
    };
    run_with(paths)
}

fn run_with(paths: DesktopPaths) -> i32 {
    let connection = match zbus::blocking::Connection::session() {
        Ok(connection) => connection,
        Err(error) => {
            crate::log::error("filemanager1", &format!("couldn't connect to the user bus: {error}"));
            return 2;
        }
    };
    let launcher = match Launcher::new(paths) {
        Ok(launcher) => Arc::new(launcher),
        Err(error) => {
            crate::log::error("filemanager1", &format!("couldn't start the reaper: {error}"));
            return 2;
        }
    };
    let interface = FileManagerInterface { launcher };
    if let Err(error) = connection.object_server().at(SERVICE_PATH, interface) {
        crate::log::error("filemanager1", &format!("couldn't export {SERVICE_PATH}: {error}"));
        return 2;
    }
    let [replace, no_queue] = NAME_FLAGS;
    let flags = replace | no_queue;
    let reply = match connection.request_name_with_flags(SERVICE_NAME, flags) {
        Ok(reply) => reply,
        Err(error) => {
            crate::log::error("filemanager1", &format!("couldn't request {SERVICE_NAME}: {error}"));
            return 2;
        }
    };
    if !matches!(reply, zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner) {
        crate::log::error(
            "filemanager1",
            &format!("{SERVICE_NAME} is already owned; quit the owner or remove its service file, then retry"),
        );
        return 2;
    }
    let daemon = Arc::new(Daemon {
        exit: Mutex::new(ExitOnce::default()),
        log: Box::new(|line| crate::log::info("filemanager1", line)),
        on_exit: Box::new(|code| std::process::exit(code)),
    });
    let iterator = match install_match(&connection) {
        Ok(iterator) => iterator,
        Err(error) => {
            crate::log::error("filemanager1", &format!("couldn't watch NameLost: {error}"));
            return 2;
        }
    };
    let watch_daemon = Arc::clone(&daemon);
    if let Err(error) = crate::work::spawn_detached("tfm-filemanager1-watch", move || {
        for message in iterator {
            if message.is_ok() {
                watch_daemon.handle_event(&BusEvent::NameLost(SERVICE_NAME.to_owned()));
            } else {
                watch_daemon.handle_event(&BusEvent::Error);
                break;
            }
        }
        watch_daemon.handle_event(&BusEvent::Disconnected);
    }) {
        crate::log::error("filemanager1", &format!("couldn't start the bus watcher: {error}"));
        return 2;
    }
    connection.closed();
    daemon.handle_event(&BusEvent::Disconnected);
    daemon.normal_stop();
    0
}

#[cfg(test)]
mod tests {
    use super::{BusEvent, Daemon, ExitOnce, Launcher, NAME_FLAGS, NameOwned, SERVICE_NAME, route};
    use crate::desktop::entry::{DesktopEnvironment, DesktopPaths};
    use crate::desktop::filemanager1::OpenPlan;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn tree_paths() -> DesktopPaths {
        let root = std::env::temp_dir().join(format!(
            "tfm-service-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DesktopEnvironment {
            xdg_data_home: Some(root.join("data")),
            xdg_state_home: Some(root.join("state")),
            xdg_config_home: Some(root.join("config")),
            xdg_data_dirs: None,
            xdg_config_dirs: None,
            current_desktop: None,
            home: Some(root.join("home")),
        }
        .resolve()
        .expect("paths")
    }

    #[test]
    fn name_labels_cover_all_three_answers() {
        assert_eq!(NameOwned::Owned.label(), "yes");
        assert_eq!(NameOwned::Free.label(), "no");
        assert_eq!(NameOwned::Unknown.label(), "unknown");
    }

    #[test]
    fn replace_existing_and_do_not_queue_are_both_set() {
        assert!(NAME_FLAGS.contains(&zbus::fdo::RequestNameFlags::ReplaceExisting));
        assert!(NAME_FLAGS.contains(&zbus::fdo::RequestNameFlags::DoNotQueue));
    }

    #[test]
    fn route_isolates_one_failed_plan_and_logs_empty_batches() {
        let plans = vec![
            OpenPlan { directory: PathBuf::from("/a"), select: None },
            OpenPlan { directory: PathBuf::from("/b"), select: None },
        ];
        let opened = Mutex::new(Vec::new());
        let logs = Mutex::new(Vec::new());
        route(
            &plans,
            "ShowFolders",
            |plan| {
                opened.lock().expect("opened").push(plan.directory.clone());
                if plan.directory == Path::new("/a") { Err("boom".to_owned()) } else { Ok(()) }
            },
            |message| logs.lock().expect("logs").push(message.to_owned()),
        );
        assert_eq!(*opened.lock().expect("opened"), vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(logs.lock().expect("logs").iter().any(|line| line.contains("boom")));

        let logs = Mutex::new(Vec::new());
        route(&[], "ShowItems", |_| Ok(()), |message| logs.lock().expect("logs").push(message.to_owned()));
        assert!(logs.lock().expect("logs").iter().any(|line| line.contains("no local plans")));
    }

    #[test]
    fn a_missing_entry_is_logged_without_touching_gio() {
        let paths = tree_paths();
        let launcher = Launcher::new(paths).expect("launcher");
        let error =
            launcher.open(&OpenPlan { directory: PathBuf::from("/tmp"), select: None }).expect_err("missing entry");
        assert!(error.contains("tfm.desktop"));
    }

    #[test]
    fn bus_events_exit_once_for_disconnect_error_and_our_name_lost() {
        let exits = Arc::new(Mutex::new(Vec::new()));
        let logs = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&exits);
        let recorded_logs = Arc::clone(&logs);
        let daemon = Daemon {
            exit: Mutex::new(ExitOnce::default()),
            log: Box::new(move |line| recorded_logs.lock().expect("logs").push(line.to_owned())),
            on_exit: Box::new(move |code| recorded.lock().expect("exits").push(code)),
        };
        daemon.handle_event(&BusEvent::NameLost("org.other.Name".to_owned()));
        assert!(exits.lock().expect("exits").is_empty());
        daemon.handle_event(&BusEvent::Error);
        daemon.handle_event(&BusEvent::Disconnected);
        daemon.handle_event(&BusEvent::NameLost(SERVICE_NAME.to_owned()));
        assert_eq!(*exits.lock().expect("exits"), vec![2]);
        assert!(logs.lock().expect("logs").iter().any(|line| line.contains("bus error")));
    }

    #[test]
    fn a_name_lost_signal_exits_once() {
        let exits = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&exits);
        let daemon = Daemon {
            exit: Mutex::new(ExitOnce::default()),
            log: Box::new(|_| {}),
            on_exit: Box::new(move |code| recorded.lock().expect("exits").push(code)),
        };
        daemon.handle_event(&BusEvent::NameLost(SERVICE_NAME.to_owned()));
        daemon.handle_event(&BusEvent::NameLost(SERVICE_NAME.to_owned()));
        assert_eq!(*exits.lock().expect("exits"), vec![2]);
    }

    #[test]
    fn one_normal_stop_exits_zero_and_a_late_event_still_exits_once() {
        let exits = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&exits);
        let daemon = Daemon {
            exit: Mutex::new(ExitOnce::default()),
            log: Box::new(|_| {}),
            on_exit: Box::new(move |code| recorded.lock().expect("exits").push(code)),
        };
        daemon.normal_stop();
        daemon.handle_event(&BusEvent::Disconnected);
        assert_eq!(*exits.lock().expect("exits"), vec![0]);
    }
}
