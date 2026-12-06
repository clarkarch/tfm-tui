//! Quit and the config-save retry timer.

use super::super::ShellRuntime;
use opentui::prelude::{App, Cx};
use std::time::Duration;

/// Stop every worker, wait for the pending save, and end the app.
///
/// Repeated calls are safe: the teardown runs once and every later call
/// only re-requests the quit.
pub(crate) fn quit(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.shutdown_work(cx.app());
    cx.quit();
}

/// The sink reaches `Quit` only through `apply_shell_effects`, which already
/// called [`quit`], so the widget-only path keeps it a no-op.
pub(crate) fn deferred(_runtime: &mut ShellRuntime, _app: &App) {}

/// The delay before a failed save retries.
const CONFIG_RETRY_MS: u64 = 2_000;

/// Arm one one-shot retry for a failed save.
pub(crate) fn schedule_config_retry(runtime: &mut ShellRuntime, app: &App) {
    if runtime.config_retry.is_some() {
        return;
    }
    let proxy = runtime.proxy.clone();
    let timer = app.set_timeout(Duration::from_millis(CONFIG_RETRY_MS), move |_| {
        let _ = proxy.send(super::super::RuntimeEvent::ConfigRetry);
    });
    runtime.config_retry = Some(timer);
}

/// Cancel the armed retry, if any.
pub(crate) fn cancel_config_retry(runtime: &mut ShellRuntime, app: &App) {
    if let Some(timer) = runtime.config_retry.take() {
        app.cancel_timer(timer);
    }
}
