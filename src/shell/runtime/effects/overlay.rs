//! The debug overlay and its sampler.

use super::super::ShellRuntime;
use crate::config::OverlayCorner;
use opentui::prelude::App;
use std::time::Duration;

pub(crate) fn apply(runtime: &mut ShellRuntime, app: &App, visible: bool, corner: OverlayCorner) {
    app.set_debug_overlay(visible.then_some(corner.to_native()));
    if visible {
        if runtime.memory_timer.is_none() {
            runtime.memory_timer =
                Some(app.set_interval(Duration::from_secs(1), |cx| super::super::memory::report(cx.app())));
            super::super::memory::report(app);
        }
    } else if let Some(timer) = runtime.memory_timer.take() {
        app.cancel_timer(timer);
    }
}
