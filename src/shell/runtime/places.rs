//! The sidebar place sources, its cursor, and the device probe.
//!
//! The probe runs on a one-worker device pool and polls `lsblk` output with a
//! hard deadline, so a wedged helper is killed instead of holding a thread. It
//! answers with a generation, so a stale probe can never replace a newer device
//! list. A failed probe keeps the previous list.

use super::ShellRuntime;
use crate::places::{self, DeviceProbe, PlacesEnvironment, PlacesState};
use crate::shell::layout::ShellLayout;
use crate::shell::sidebar::SidebarPaint;
use crate::shell::state::{FocusTarget, ShellEvent, WorkspaceRegion};
use crate::shell::surfaces;
use crate::sys::proc::{self, PollOutcome, ReadState};
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, Cx};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::time::{Duration, Instant};

/// The hard deadline for one `lsblk` probe.
const PROBE_DEADLINE: Duration = Duration::from_secs(10);

/// The probe output cap.
const PROBE_READ_MAX: usize = 1024 * 1024;

/// One queued device probe.
pub(super) struct DeviceJob {
    command: std::process::Command,
    proxy: AppProxy,
    generation: u64,
}

/// Run one probe job on the device worker and answer with its generation.
#[allow(clippy::needless_pass_by_value, reason = "the pool processor contract takes each job by value")]
fn process_device_probe(job: DeviceJob) {
    let outcome = probe_with(&job.command, PROBE_DEADLINE);
    let _ = job.proxy.send(super::RuntimeEvent::DevicesProbed { generation: job.generation, outcome });
}

impl ShellRuntime {
    /// One page of place rows, from the real sidebar viewport.
    pub(super) fn sidebar_page_size(&self) -> usize {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let (_, height) = layout.sidebar_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        usize::from(height).max(1)
    }

    pub(super) fn handle_place_click(&mut self, cx: &mut Cx<'_>, index: usize) {
        // Focus first so the cursor handoff runs, then let the click place
        // the cursor exactly where the pointer landed.
        self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        let effects = self.places.transition(places::Event::Click(index));
        self.apply_places_effects(cx.app(), effects);
    }

    /// Reload the place sources and rebuild the sidebar.
    pub(super) fn reload_places(&mut self, app: &App) {
        let Some(environment) = self.places_environment.clone() else {
            self.show_notice(app, "the home directory is not set; places are unavailable".to_owned());
            return;
        };
        // A reload keeps the last known devices; the probe refreshes them.
        let data = places::load(&environment).with_devices(self.places.data().devices().to_vec());
        let effects =
            self.places.transition(places::Event::Loaded { data, visibility: self.state.sidebar().visibility() });
        self.push_success(app, "Places reloaded", "The sidebar refreshed.");
        // Applied after the reload notice so a cursor repair outranks it.
        self.apply_places_effects(app, effects);
        if self.devices_probe {
            self.probe_devices(&app.proxy());
        }
    }

    /// Start one device probe on the device pool with a hard deadline.
    ///
    /// A newer probe supersedes an older one by generation, and a send after
    /// the app closed is dropped. The pool is created on the first probe and
    /// lives for the runtime, so the UI thread never joins it.
    pub(super) fn probe_devices(&mut self, proxy: &AppProxy) {
        self.device_generation = self.device_generation.saturating_add(1);
        let generation = self.device_generation;
        let mut command = std::process::Command::new("lsblk");
        command.args(["-P", "-o", "NAME,PATH,RM,TRAN,LABEL,FSTYPE,MOUNTPOINTS,PKNAME"]);
        let pool = self.ensure_device_pool();
        pool.enqueue(DeviceJob { command, proxy: proxy.clone(), generation }, Priority::Backlog, Duration::ZERO);
    }

    /// The one long-lived device pool, spawned on the first probe.
    fn ensure_device_pool(&mut self) -> std::sync::Arc<WorkPool<DeviceJob>> {
        self.device_pool
            .get_or_insert_with(|| std::sync::Arc::new(WorkPool::new(1, std::sync::Arc::new(process_device_probe))))
            .clone()
    }

    /// Apply one settled probe, dropping stale generations and failures.
    pub(super) fn apply_device_probe(&mut self, app: &App, generation: u64, outcome: DeviceProbe) {
        if generation != self.device_generation {
            return;
        }
        match outcome {
            DeviceProbe::Found(devices) => {
                let effects = self.places.transition(places::Event::DevicesChanged(devices));
                self.apply_places_effects(app, effects);
            }
            // A failed probe keeps the previous list; it never reads as
            // "every drive vanished".
            DeviceProbe::Failed => {}
        }
    }

    /// Replace both views' folder hints and repaint the file area when they change.
    pub(super) fn refresh_folder_hints(&mut self, app: &App) {
        let hints = places::FolderHints::from_places(self.places.data());
        let grid_changed = self.grid.set_folder_hints(hints.clone());
        let list_changed = self.list.set_folder_hints(hints);
        if grid_changed || list_changed {
            self.sync_file_area(app);
        }
    }

    pub(super) fn apply_places_effects(&mut self, app: &App, effects: Vec<places::Effect>) {
        for effect in effects {
            match effect {
                places::Effect::Changed => {
                    self.refresh_folder_hints(app);
                    self.sync_sidebar(app);
                }
                places::Effect::Navigate { target } => match target {
                    places::PlaceTarget::Openable(location) => self.navigate_unfocused(app, location),
                    places::PlaceTarget::Unmounted { device } => {
                        self.push_info(app, "Mount unavailable", &format!("Mounting {device} is not available yet."));
                    }
                },
                places::Effect::CursorRepaired => {
                    if self.state.focus_target() == FocusTarget::Workspace(WorkspaceRegion::Sidebar) {
                        self.push_error(app, "Place unavailable", "The selected place is no longer available.");
                    }
                }
            }
        }
    }

    /// Sync the sidebar rows, chrome, and cursor scroll with the places state.
    pub(super) fn sync_sidebar(&mut self, app: &App) {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let area = layout.sidebar_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        self.sidebar.set_viewport_height(area.1);
        let resolved = self.published_theme;
        // Outline resting surfaces are transparent; the theme background is
        // the best available backdrop estimate (TD-021). The selected blend
        // uses the same base as the Settings category column.
        let selection_base = surfaces::selection_base(&resolved, self.state.ui_style());
        let resting_base = self.resting_icon_base(selection_base);
        let mut paint = SidebarPaint {
            app,
            icon_runtime: &mut self.icon_runtime,
            icons: self.state.icons(),
            resolved: &resolved,
            wheel_step: self.state.wheel_step(),
            section_titles: self.state.sidebar().section_titles(),
            title_position: self.state.sidebar().title_position(),
            folder_icons: self.state.sidebar().folder_icons(),
            resting_base,
            selection_base,
            area,
            current_location: self.browser.location(),
        };
        self.sidebar.sync(&self.places, &mut paint);
    }
}

/// Load the place sources once at startup.
///
/// Without a home environment the places stay empty and the runtime
/// announces the miss; the sidebar never reads the machine's real home in
/// tests because they inject an environment.
pub(super) fn bootstrap_places(
    places: Option<PlacesEnvironment>,
    visibility: places::SectionVisibility,
) -> (PlacesState, Option<PlacesEnvironment>) {
    let environment = places.or_else(|| PlacesEnvironment::from_process().ok());
    let data = match &environment {
        Some(environment) => places::load(environment),
        None => places::PlacesData::new(places::HomePlace::NotSet, Vec::new(), Vec::new(), places::TrashPlace::Absent),
    };
    (PlacesState::new(data, visibility), environment)
}

/// Run one device probe command under a hard deadline.
///
/// Only the program and args of `command` are used. The child's stdout is
/// polled, read capped at [`PROBE_READ_MAX`], and killed plus reaped on
/// expiry. EOF ends the read. Success parses the pairs output;
/// every other outcome is a failed probe, which keeps the previous device list.
pub(super) fn probe_with(command: &std::process::Command, deadline: Duration) -> DeviceProbe {
    use crate::places::parse_lsblk_pairs;
    let program = command.get_program().to_owned();
    let args: Vec<OsString> = command.get_args().map(OsStr::to_owned).collect();
    let arg_refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let Ok(mut child) = proc::spawn_piped(Path::new(&program), &arg_refs) else {
        return DeviceProbe::Failed;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = proc::kill_and_wait(&mut child);
        return DeviceProbe::Failed;
    };
    if proc::set_nonblock(&stdout).is_err() {
        let _ = proc::kill_and_wait(&mut child);
        return DeviceProbe::Failed;
    }

    let started = Instant::now();
    let mut bytes = Vec::new();
    let mut expired = false;
    loop {
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            expired = true;
            break;
        }
        match proc::poll_deadline(&stdout, remaining) {
            Ok(PollOutcome::TimedOut) => {
                expired = true;
                break;
            }
            Ok(PollOutcome::Ready) => match proc::read_fd_capped(&stdout, &mut bytes, PROBE_READ_MAX) {
                Ok(ReadState::Eof | ReadState::Full) => break,
                Ok(ReadState::WouldBlock) => {}
                Err(_) => {
                    let _ = proc::kill_and_wait(&mut child);
                    return DeviceProbe::Failed;
                }
            },
            Err(_) => {
                let _ = proc::kill_and_wait(&mut child);
                return DeviceProbe::Failed;
            }
        }
    }
    if expired {
        let _ = proc::kill_and_wait(&mut child);
        return DeviceProbe::Failed;
    }
    let remaining = deadline.saturating_sub(started.elapsed());
    match proc::wait_deadline(&mut child, remaining) {
        Ok(Some(status)) if status.success() => DeviceProbe::Found(parse_lsblk_pairs(&String::from_utf8_lossy(&bytes))),
        _ => DeviceProbe::Failed,
    }
}
