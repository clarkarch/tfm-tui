//! The sidebar place sources, its cursor, and the device probe.
//!
//! The probe runs off the event loop on a detached thread and answers with a
//! generation, so a stale probe can never replace a newer device list. A
//! failed probe keeps the previous list.

use super::ShellRuntime;
use crate::places::{self, DeviceProbe, PlacesEnvironment, PlacesState};
use crate::shell::layout::ShellLayout;
use crate::shell::sidebar::SidebarPaint;
use crate::shell::state::{FocusTarget, ShellEvent, WorkspaceRegion};
use crate::shell::surfaces;
use opentui::prelude::{App, AppProxy, Cx};
use std::time::{Duration, Instant};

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
        self.show_notice(app, "Places reloaded".to_owned());
        // Applied after the reload notice so a cursor repair outranks it.
        self.apply_places_effects(app, effects);
        if self.devices_probe {
            self.probe_devices(&app.proxy());
        }
    }

    /// Start one device probe on a worker thread with a hard deadline.
    ///
    /// The thread is detached: a wedged `lsblk` is killed at the deadline,
    /// a send after the app closed is dropped, and process exit reaps the
    /// thread. A newer probe supersedes an older one by generation.
    pub(super) fn probe_devices(&mut self, proxy: &AppProxy) {
        self.device_generation = self.device_generation.saturating_add(1);
        let generation = self.device_generation;
        let proxy = proxy.clone();
        let mut command = std::process::Command::new("lsblk");
        command.args(["-P", "-o", "NAME,PATH,RM,TRAN,LABEL,FSTYPE,MOUNTPOINTS,PKNAME"]);
        let _ = std::thread::Builder::new().name("tfm-devices".to_owned()).spawn(move || {
            let outcome = probe_with(command, Duration::from_secs(10));
            let _ = proxy.send(super::RuntimeEvent::DevicesProbed { generation, outcome });
        });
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

    pub(super) fn apply_places_effects(&mut self, app: &App, effects: Vec<places::Effect>) {
        for effect in effects {
            match effect {
                places::Effect::Changed => self.sync_sidebar(app),
                places::Effect::Navigate { target } => match target {
                    places::PlaceTarget::Openable(location) => self.navigate_fresh(app, location, None),
                    places::PlaceTarget::Unmounted { device } => {
                        self.show_notice(app, format!("mounting {device} is not available yet"));
                    }
                },
                places::Effect::CursorRepaired => {
                    if self.state.focus_target() == FocusTarget::Workspace(WorkspaceRegion::Sidebar) {
                        self.show_notice(app, "the selected place is no longer available".to_owned());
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
/// A wedged helper is killed at the deadline instead of stalling the probe
/// forever. Success parses the pairs output; every other outcome is a
/// failed probe, which keeps the previous device list.
pub(super) fn probe_with(mut command: std::process::Command, deadline: Duration) -> DeviceProbe {
    use crate::places::parse_lsblk_pairs;
    let Ok(mut child) = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return DeviceProbe::Failed;
    };
    let deadline = Instant::now() + deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return DeviceProbe::Failed;
                }
                let Some(mut stdout) = child.stdout.take() else {
                    return DeviceProbe::Failed;
                };
                let mut bytes = Vec::new();
                if std::io::Read::read_to_end(&mut stdout, &mut bytes).is_err() {
                    return DeviceProbe::Failed;
                }
                return DeviceProbe::Found(parse_lsblk_pairs(&String::from_utf8_lossy(&bytes)));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return DeviceProbe::Failed;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return DeviceProbe::Failed,
        }
    }
}
