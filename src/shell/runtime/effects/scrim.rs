//! The one modal-scrim owner.
//!
//! The floating menu and every dialog report through here. One plan decides
//! the fill alpha, the workspace opacity, and the raster shade together, so
//! the three layers can never paint half a scrim.
//!
//! States: the active modal (menu or dialog) and the validated scrim settings.
//! The plan is the identity while no modal is open. Invariant: the scrim views
//! stay mounted in every style; `none` makes them transparent instead of
//! removing them, so outside-click dismissal keeps its hit target.

use super::super::ShellRuntime;
use crate::config::ScrimPlan;
use crate::shell::surfaces::scrim_fill;
use opentui::prelude::App;

/// Apply the current scrim plan to the fill views, the workspace, and rasters.
///
/// Returns whether the raster shade changed. A change repaints every icon
/// surface, which also re-syncs each view, so the caller can skip its own sync.
pub(in crate::shell::runtime) fn sync(runtime: &mut ShellRuntime, app: &App) -> bool {
    let active = runtime.state.dialog().is_some() || runtime.state.menu_view().is_some();
    let plan = if active { runtime.state.scrim().plan() } else { ScrimPlan::identity() };
    let fill = scrim_fill(plan.fill_alpha());
    runtime.menu.set_scrim(fill);
    runtime.dialog_view.set_scrim(fill);
    runtime.view.set_content_opacity(plan.content_opacity());
    let changed = runtime.icon_runtime.set_scrim_shade(plan.shade());
    if changed {
        runtime.repaint_icon_surfaces(app);
        // The preview image mounts raw cached pixels too, so it needs the same
        // remount the file rows get from the generation bump.
        runtime.remount_preview_thumbnail();
    }
    changed
}
