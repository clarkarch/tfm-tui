//! Path resolution and config save/watch events.

use super::super::ShellRuntime;
use crate::shell::state::ShellEvent;
use opentui::prelude::Cx;

pub(crate) fn path_resolved(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    result: &Result<crate::fs::location::Location, String>,
) {
    if let Some(result) = runtime.resolve.settle(generation, result.clone()) {
        match result {
            Ok(location) => runtime.apply_state_event(cx, ShellEvent::CommitPathEditor { location }),
            Err(error) => {
                runtime.push_error(cx.app(), &format!("Couldn't open: {}", super::super::notify_ops::ended(&error)));
            }
        }
    }
}

pub(crate) fn saved(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64, result: &Result<(), String>) {
    if let Some(result) = runtime.save.settle(generation, result.clone()) {
        let error = runtime.save.last_error().map(str::to_owned);
        let event = match result {
            Ok(()) => match error {
                Some(error) => {
                    ShellEvent::SaveFailed(format!("Settings not saved: {}", super::super::notify_ops::ended(&error)))
                }
                None => ShellEvent::SaveSucceeded,
            },
            Err(error) => {
                ShellEvent::SaveFailed(format!("Settings not saved: {}", super::super::notify_ops::ended(&error)))
            }
        };
        runtime.apply_state_event(cx, event);
        if runtime.save.last_error().is_some() {
            super::super::effects::quit::schedule_config_retry(runtime, cx.app());
        } else {
            super::super::effects::quit::cancel_config_retry(runtime, cx.app());
        }
    }
    // The worker wrote the file even when a newer submission already made this
    // settle stale. Refresh both signatures so the watcher ignores the write.
    if result.is_ok() {
        runtime.refresh_written_config();
    }
}

pub(crate) fn watch(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.handle_config_watch(cx);
}

pub(crate) fn retry(runtime: &mut ShellRuntime, _cx: &mut Cx<'_>) {
    runtime.config_retry = None;
    runtime.save.retry();
}
