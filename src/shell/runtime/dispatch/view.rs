//! File-view repaints and worker settles.

use super::super::ShellRuntime;
use opentui::prelude::App;

pub(crate) fn spinner_tick(runtime: &mut ShellRuntime, app: &App) {
    runtime.spinner_timer = None;
    runtime.spinner_frame = runtime.spinner_frame.wrapping_add(1);
    runtime.sync_file_area(app);
}

pub(crate) fn thumbnail_settled(runtime: &mut ShellRuntime, app: &App, result: &crate::thumbs::pool::ThumbnailResult) {
    runtime.apply_thumbnail_settle(app, result);
}

pub(crate) fn raster_settled(runtime: &mut ShellRuntime, app: &App, result: &crate::icons::runtime::RasterResult) {
    // Repaint even when the settle is dropped: a stale or cancelled
    // request leaves its slot pending, and nothing else re-presents
    // it, so the slot would sit empty until an unrelated sync.
    let _ = runtime.icon_runtime.settle_raster(result.clone());
    runtime.repaint_icon_surfaces(app);
}

pub(crate) fn disk_settled(runtime: &mut ShellRuntime, app: &App, result: &crate::icons::runtime::DiskResult) {
    // A raster settle already repaints; only a probe that mounted new
    // coverage needs a second walk.
    if runtime.icon_runtime.settle_disk(result.clone()) {
        runtime.repaint_icon_surfaces(app);
    }
}
