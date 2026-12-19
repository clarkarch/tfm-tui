//! File-view repaints and worker settles.

use super::super::ShellRuntime;
use opentui::prelude::App;

pub(crate) fn spinner_tick(runtime: &mut ShellRuntime, app: &App) {
    let pane = runtime.active_pane_mut();
    pane.spinner_timer = None;
    pane.spinner_frame = pane.spinner_frame.wrapping_add(1);
    runtime.sync_file_area(app);
}

pub(crate) fn thumbnail_settled(runtime: &mut ShellRuntime, app: &App, result: &crate::thumbs::pool::ThumbnailResult) {
    runtime.apply_thumbnail_settle(app, result);
}

pub(crate) fn raster_settled(runtime: &mut ShellRuntime, app: &App, result: &crate::icons::runtime::RasterResult) {
    // Settle even when the result is dropped: a stale or cancelled request
    // leaves its slot pending, and the pixels it did compute are cached.
    let _ = runtime.icon_runtime.settle_raster(result.clone());
    repaint_icons_once(runtime, app);
}

pub(crate) fn disk_settled(runtime: &mut ShellRuntime, app: &App, result: &crate::icons::runtime::DiskResult) {
    let _ = runtime.icon_runtime.settle_disk(result.clone());
    repaint_icons_once(runtime, app);
}

/// Repaint the icon surfaces once per settled burst.
///
/// Every settle used to walk every icon surface, so loading a folder
/// repainted once per icon and the visits grew with the square of the visible
/// set. A settle caches its pixels before this runs, so waiting for the last
/// outstanding raster still mounts all of them in the single repaint that
/// follows. A request that never settles delays only that repaint; the next
/// unrelated sync presents the cached icons anyway.
fn repaint_icons_once(runtime: &mut ShellRuntime, app: &App) {
    if !runtime.icon_runtime.has_pending() {
        runtime.repaint_icon_surfaces(app);
    }
}
