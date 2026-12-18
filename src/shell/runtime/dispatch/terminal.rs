//! Terminal resize, pixel-resolution, and embedded-session events.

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

/// One embedded shell exited; the session settles it by id.
pub(crate) fn exited(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, id: u64, status: crate::terminal::session::Exit) {
    let app = cx.app();
    for notice in runtime.terminal.exited(id, status) {
        runtime.push_error(
            app,
            &format!("Couldn't open the terminal: {}", super::super::notify_ops::ended(&notice.message)),
        );
    }
    runtime.view.set_terminal_title(&runtime.terminal.title());
    if runtime.terminal.is_exited() && !runtime.state.terminal().keep_open_on_exit() {
        runtime.apply_state_event(cx, ShellEvent::CloseTerminal);
    }
}

/// The terminal widget gained native focus, so the shell router follows.
pub(crate) fn pane_focus(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.apply_state_event(cx, ShellEvent::FocusTerminal);
}
