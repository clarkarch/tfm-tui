//! The sidebar place sources, its cursor, and the device probe.
//!
//! The probe reads `/sys/block`, `/run/udev/data`, and the mount table in
//! process on a one-worker device pool, so a slow mount table can never block a
//! frame. It answers with a generation, so a stale probe can never replace a
//! newer device list. A failed probe keeps the previous list.

use super::{RuntimeEvent, ShellRuntime};
use crate::places::{self, DeviceProbe, PlacesEnvironment, PlacesState};
use crate::shell::sidebar::SidebarPaint;
use crate::shell::state::{FocusTarget, ShellEvent, WorkspaceRegion};
use crate::shell::surfaces;
use crate::sys::block::read_block_devices;
use crate::sys::mounts::MountTable;
use crate::sys::stat::device_number;
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, Cx};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The directories one device probe reads.
pub(super) struct DeviceSources {
    sys_block: PathBuf,
    udev_data: PathBuf,
}

impl DeviceSources {
    /// The real kernel source roots.
    pub(super) fn from_process() -> Self {
        Self { sys_block: PathBuf::from("/sys/block"), udev_data: PathBuf::from("/run/udev/data") }
    }

    /// Injected roots for a fixture tree.
    #[cfg(test)]
    pub(super) fn new(sys_block: PathBuf, udev_data: PathBuf) -> Self {
        Self { sys_block, udev_data }
    }
}

/// One queued device probe.
pub(super) struct DeviceJob {
    sources: DeviceSources,
    proxy: AppProxy,
    generation: u64,
}

/// Run one probe job on the device worker and answer with its generation.
#[allow(clippy::needless_pass_by_value, reason = "the pool processor contract takes each job by value")]
fn process_device_probe(job: DeviceJob) {
    let outcome = probe_with(&job.sources);
    super::listing::send_must_deliver(&job.proxy, RuntimeEvent::DevicesProbed { generation: job.generation, outcome });
}

impl ShellRuntime {
    /// One page of place rows, from the real sidebar viewport.
    pub(super) fn sidebar_page_size(&self) -> usize {
        let viewport = self.state.viewport();
        let layout = self.state.layout();
        let (_, height) = layout.sidebar_content_size(
            viewport,
            self.state.terminal_space(),
            self.state.ui_style(),
            self.state.sidebar().title(),
        );
        usize::from(height).max(1)
    }

    /// The flattened place under the sidebar cursor, when there is one.
    fn selected_place(&self) -> Option<places::Place> {
        match self.places.cursor() {
            places::Cursor::At(index) => self.places.place_at(index),
            places::Cursor::Absent => None,
        }
    }

    /// Run one device action against the selected sidebar place.
    ///
    /// Mounting reuses the place activation path; eject and disconnect report
    /// the live subsystem state for the selected row instead of the generic
    /// unavailable-action fallback.
    pub(super) fn dispatch_device_action(&mut self, cx: &mut Cx<'_>, action: crate::keys::action::Action) {
        use crate::keys::action::Action;
        let app = cx.app();
        let Some(place) = self.selected_place() else {
            self.push_info(app, "Select a place in the sidebar first.");
            return;
        };
        match action {
            Action::Mount => match place.target {
                places::PlaceTarget::Unmounted { .. } => {
                    let effects = self.places.transition(places::Event::Activate);
                    self.apply_places_effects(app, effects);
                }
                places::PlaceTarget::Openable(_) => {
                    self.push_info(app, &format!("{} is already mounted.", place.label));
                }
            },
            Action::Eject => match place.icon {
                places::PlaceIcon::HardDisk | places::PlaceIcon::Usb => {
                    self.push_info(app, &format!("Can't eject {} yet.", place.label));
                }
                _ => self.push_info(app, &format!("{} isn't a drive.", place.label)),
            },
            Action::Disconnect => self.push_info(app, &format!("Can't disconnect {} yet.", place.label)),
            _ => {}
        }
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
            self.show_notice(app, "No home folder is set; places are unavailable.".to_owned());
            return;
        };
        // A reload keeps the last known devices and free space; the probe refreshes them.
        let data = places::load(&environment)
            .with_devices(self.places.data().devices().to_vec())
            .with_root_free_space(self.places.data().root_free_space());
        let effects =
            self.places.transition(places::Event::Loaded { data, visibility: self.state.sidebar().visibility() });
        self.push_success(app, "Places reloaded; the sidebar refreshed.");
        // Applied after the reload notice so a cursor repair outranks it.
        self.apply_places_effects(app, effects);
        if self.devices_probe {
            self.probe_devices(&app.proxy());
        }
    }

    /// Start one device probe on the device pool.
    ///
    /// A newer probe supersedes an older one by generation, and a send after
    /// the app closed is dropped. The pool is created on the first probe and
    /// lives for the runtime, so the UI thread never joins it.
    pub(super) fn probe_devices(&mut self, proxy: &AppProxy) {
        self.device_generation = self.device_generation.saturating_add(1);
        let generation = self.device_generation;
        let sources = DeviceSources::from_process();
        let Some(pool) = self.ensure_device_pool() else {
            super::listing::send_must_deliver_ui(
                proxy,
                RuntimeEvent::DevicesProbed { generation, outcome: DeviceProbe::Failed },
            );
            return;
        };
        // Only the newest probe matters; drop any older queued probes.
        pool.clear();
        pool.enqueue(DeviceJob { sources, proxy: proxy.clone(), generation }, Priority::Backlog, Duration::ZERO);
    }

    /// The one long-lived device pool, spawned on the first probe.
    fn ensure_device_pool(&mut self) -> Option<std::sync::Arc<WorkPool<DeviceJob>>> {
        if self.device_pool.is_none() {
            self.device_pool =
                WorkPool::try_new(1, std::sync::Arc::new(process_device_probe)).ok().map(std::sync::Arc::new);
        }
        self.device_pool.clone()
    }

    /// Apply one settled probe, dropping stale generations and failures.
    pub(super) fn apply_device_probe(&mut self, app: &App, generation: u64, outcome: DeviceProbe) {
        if generation != self.device_generation {
            return;
        }
        match outcome {
            DeviceProbe::Found { places: devices, root_free_space } => {
                let effects = self.places.transition(places::Event::DevicesChanged { devices, root_free_space });
                self.apply_places_effects(app, effects);
            }
            // A failed probe keeps the previous list; it never reads as
            // "every drive vanished".
            DeviceProbe::Failed => {}
        }
    }

    /// Replace both panes' folder hints and repaint the active file area when
    /// they change.
    pub(super) fn refresh_folder_hints(&mut self, app: &App) {
        let hints = places::FolderHints::from_places(self.places.data());
        let mut changed = false;
        let active = self.active_side();
        for side in [crate::panes::layout::PaneSide::First, crate::panes::layout::PaneSide::Second] {
            let pane = self.pane_mut(side);
            let grid_changed = pane.grid.set_folder_hints(hints.clone());
            let list_changed = pane.list.set_folder_hints(hints.clone());
            if side == active && (grid_changed || list_changed) {
                changed = true;
            }
        }
        if changed {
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
                        self.push_info(app, &format!("Can't mount {device} yet."));
                    }
                },
                places::Effect::CursorRepaired => {
                    if self.state.focus_target() == FocusTarget::Workspace(WorkspaceRegion::Sidebar) {
                        self.push_error(app, "Can't open the selected place: it is no longer available.");
                    }
                }
            }
        }
    }

    /// Sync the sidebar rows, chrome, and cursor scroll with the places state.
    pub(super) fn sync_sidebar(&mut self, app: &App) {
        let viewport = self.state.viewport();
        let layout = self.state.layout();
        let area = layout.sidebar_content_size(
            viewport,
            self.state.terminal_space(),
            self.state.ui_style(),
            self.state.sidebar().title(),
        );
        self.sidebar.set_viewport_height(area.1);
        self.sidebar.set_animation_spec(self.state.animation_spec(crate::config::AnimationSurface::Sidebar));
        let resolved = self.published_theme;
        let current_location = self.active_pane().tabs.browser().location().clone();
        let drop_index = self.dnd_hover.as_ref().and_then(|target| match target {
            crate::dnd::Target::Place { key, .. } => self.places.places().iter().position(|place| place.key() == *key),
            crate::dnd::Target::Folder { .. } | crate::dnd::Target::Terminal | crate::dnd::Target::Tab { .. } => None,
        });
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
            current_location: &current_location,
            drop_index,
            size_units: self.state.size_units(),
            show_free_space: self.state.sidebar().show_free_space(),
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

/// Run one device probe over the sources and derive its places.
///
/// A missing or unreadable `/sys/block` and a failed mount-table read are
/// failures, which keep the previous device list. An unreadable udev record is
/// not: it only leaves that device's label and unmounted type empty.
pub(super) fn probe_with(sources: &DeviceSources) -> DeviceProbe {
    let Ok(devices) = read_block_devices(&sources.sys_block, &sources.udev_data) else {
        return DeviceProbe::Failed;
    };
    let Ok(mounts) = MountTable::read() else {
        return DeviceProbe::Failed;
    };
    // Resolve source paths here, on the probe worker, so the btrfs anonymous
    // device number still attributes a subvolume mount to its real disk.
    let mounts = mounts.with_source_devices(|source| device_number(Path::new(source)).ok());
    let (places, root_free_space) =
        places::attach_free_space(places::places_from(&devices, &mounts), crate::sys::stat::free_space);
    DeviceProbe::Found { places, root_free_space }
}
