//! Sync the validated icon effect settings into the icon runtime.
//!
//! The runtime owns the generation and keeps settled coverage and final
//! variants, so a change only needs a repaint of the mounted icon surfaces.

use super::super::ShellRuntime;
use crate::config::IconEffectSettings;
use opentui::prelude::App;

/// Apply the current `[fun]` icon effect to the runtime and repaint on change.
pub(in crate::shell::runtime) fn sync(runtime: &mut ShellRuntime, app: &App) {
    let settings: IconEffectSettings = runtime.state.fun().icon_effect();
    if runtime.icon_runtime.set_icon_effect(settings) {
        runtime.repaint_icon_surfaces(app);
    }
}
