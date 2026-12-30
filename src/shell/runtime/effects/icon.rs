//! Sync the validated icon effect settings into the icon runtime.
//!
//! The runtime owns the generation and keeps settled coverage and final
//! variants, so a change only needs a repaint of the mounted icon surfaces.

use super::super::ShellRuntime;
use crate::config::IconEffectSettings;
use opentui::prelude::App;

/// Apply the current `[appearance]` icon effect and published accent to the
/// icon runtime, repainting when either changes.
pub(in crate::shell::runtime) fn sync(runtime: &mut ShellRuntime, app: &App) {
    let settings: IconEffectSettings = runtime.state.icons().effect();
    let effect_changed = runtime.icon_runtime.set_icon_effect(settings);
    let accent_changed = runtime.icon_runtime.set_accent(runtime.published_theme.accent);
    if effect_changed || accent_changed {
        runtime.repaint_icon_surfaces(app);
    }
}
