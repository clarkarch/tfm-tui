//! Terminal resize and pixel-resolution events.

use super::super::ShellRuntime;
use crate::shell::state::ShellEvent;
use opentui::prelude::Cx;

pub(crate) fn resized(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, width: u16, height: u16) {
    runtime.apply_state_event(cx, ShellEvent::ViewportResized { width, height });
    runtime.icon_runtime.set_terminal_cells(width, height);
    runtime.sync_thumbnail_cell();
    runtime.repaint_icon_surfaces(cx.app());
    let measure = |text: &str| crate::shell::label::width_of(cx.app(), text);
    let effects = runtime.notify.relayout(width, height, &measure);
    runtime.apply_toast_effects(cx.app(), effects);
}

pub(crate) fn pixel_resolution(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, width: u32, height: u32) {
    let metrics = runtime.icon_runtime.metrics();
    runtime.icon_runtime.set_terminal_metrics(metrics.columns(), metrics.rows(), Some((width, height)));
    runtime.sync_thumbnail_cell();
    runtime.repaint_icon_surfaces(cx.app());
}
