//! The one modal-scrim owner.
//!
//! The floating menu and every dialog paint the same scrim, and raster
//! placements under it must dim with the cells. Both layers report through
//! here instead of each keeping its own alpha and icon handling.

use super::super::ShellRuntime;
use crate::shell::surfaces::MODAL_SCRIM_ALPHA;
use opentui::prelude::App;

/// Report the topmost modal scrim to the icon runtime.
///
/// Returns whether the scrim changed. A change repaints every icon surface,
/// which also re-syncs each view, so the caller can skip its own sync.
pub(super) fn sync(runtime: &mut ShellRuntime, app: &App) -> bool {
    let active = runtime.state.dialog().is_some() || runtime.state.menu_view().is_some();
    let alpha = active.then_some(MODAL_SCRIM_ALPHA);
    let changed = runtime.icon_runtime.set_scrim_dim(alpha);
    if changed {
        runtime.repaint_icon_surfaces(app);
    }
    changed
}
