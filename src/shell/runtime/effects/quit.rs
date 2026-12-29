//! Quit and the config-save retry timer.

use super::super::ShellRuntime;
use opentui::prelude::{App, Cx};
use std::time::Duration;

/// Stop every worker and end the app through the framework context.
///
/// Repeated calls are safe: the teardown runs once and every later call only
/// re-requests the quit.
pub(crate) fn quit(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.shutdown_work(cx.app());
    cx.quit();
}

/// The same teardown when the sink has only an `App`.
///
/// Repeated calls are safe: the teardown runs once and every later call only
/// re-requests the quit.
pub(crate) fn deferred(runtime: &mut ShellRuntime, app: &App) {
    runtime.shutdown_work(app);
    app.quit();
}

/// The delay before a failed save retries.
const CONFIG_RETRY_MS: u64 = 2_000;

/// Arm one one-shot retry for a failed save.
pub(crate) fn schedule_config_retry(runtime: &mut ShellRuntime, app: &App) {
    if runtime.config_retry.is_some() {
        return;
    }
    let proxy = runtime.proxy.clone();
    let timer = app.set_timeout(Duration::from_millis(CONFIG_RETRY_MS), move |_| {
        super::super::listing::send_must_deliver_ui(&proxy, super::super::RuntimeEvent::ConfigRetry);
    });
    runtime.config_retry = Some(timer);
}

/// Cancel the armed retry, if any.
pub(crate) fn cancel_config_retry(runtime: &mut ShellRuntime, app: &App) {
    if let Some(timer) = runtime.config_retry.take() {
        app.cancel_timer(timer);
    }
}
