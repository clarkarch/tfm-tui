//! Toast pushes, timers, pointer input, and operation events.

use super::super::ShellRuntime;
use crate::notify::{HoldReason, ProgressEvent, ToastDraft, ToastId, ToastKind};
use crate::ops::OpEvent;
use crate::shell::notify_view::ProgressAction;
use opentui::prelude::App;
use std::sync::Arc;
use std::time::Instant;

pub(crate) fn push(runtime: &mut ShellRuntime, app: &App, draft: ToastDraft) {
    let (width, height) = app.size();
    let measure = |text: &str| crate::shell::label::width_of(app, text);
    let effects = runtime.notify.push(draft, width, height, &measure);
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn progress_start(
    runtime: &mut ShellRuntime,
    app: &App,
    verb: String,
    unit: crate::notify::ProgressUnit,
    total: Option<u64>,
    control: Arc<dyn crate::notify::ProgressControl>,
) {
    let (width, height) = app.size();
    let measure = |text: &str| crate::shell::label::width_of(app, text);
    let (_, effects) = runtime.notify.progress_started(crate::notify::ProgressStart {
        verb,
        unit,
        total,
        control,
        width,
        height,
        measure: &measure,
    });
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn dismiss(runtime: &mut ShellRuntime, app: &App, id: ToastId) {
    let effects = runtime.notify.dismiss(id);
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn dismiss_all(runtime: &mut ShellRuntime, app: &App) {
    let effects = runtime.notify.dismiss_all();
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn dismiss_newest(runtime: &mut ShellRuntime, app: &App) {
    if let Some(id) = runtime.notify.model().newest_visible() {
        let effects = runtime.notify.dismiss(id);
        runtime.apply_toast_effects(app, effects);
    }
}

pub(crate) fn hover(runtime: &mut ShellRuntime, app: &App, id: ToastId, hovered: bool) {
    // Expansion and hover both cancel the expiry entry. Fall back to the
    // model's frozen remainder so a second hold reason cannot pass zero and
    // wipe it.
    let remaining = runtime.toast_expiry.get(&id).map_or_else(
        || runtime.notify.model().remaining_ms(id).unwrap_or(0),
        |(_, deadline, _)| u64::try_from(deadline.saturating_duration_since(Instant::now()).as_millis()).unwrap_or(0),
    );
    let effects = if hovered {
        runtime.notify.hold(id, HoldReason::Pointer, remaining)
    } else {
        runtime.notify.release(id, HoldReason::Pointer)
    };
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn click(runtime: &mut ShellRuntime, app: &App, id: ToastId) {
    let Some(toast) = runtime.notify.model().toasts().iter().find(|toast| toast.id() == id) else {
        return;
    };
    if matches!(toast.kind(), ToastKind::Progress { .. }) {
        let settled = matches!(
            toast.kind(),
            ToastKind::Progress {
                status: crate::notify::ProgressStatus::Failed
                    | crate::notify::ProgressStatus::Done
                    | crate::notify::ProgressStatus::Cancelled,
                ..
            }
        );
        if !settled {
            return;
        }
        let effects = runtime.notify.dismiss(id);
        runtime.apply_toast_effects(app, effects);
        return;
    }
    let effects = if toast.body().can_expand() { runtime.notify.toggle_expand(id) } else { runtime.notify.dismiss(id) };
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn expire(runtime: &mut ShellRuntime, app: &App, id: ToastId, generation: u64) {
    // A timer that already fired can still be queued after a hold
    // rearmed the same toast. Only the matching generation owns
    // the live deadline entry.
    if runtime.toast_expiry.get(&id).is_some_and(|(_, _, armed)| *armed == generation) {
        runtime.toast_expiry.remove(&id);
    }
    let effects = runtime.notify.expire(id, generation);
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn collapse(runtime: &mut ShellRuntime, app: &App, id: ToastId, generation: u64) {
    if runtime.toast_collapse.get(&id).is_some_and(|(_, armed)| *armed == generation) {
        runtime.toast_collapse.remove(&id);
    }
    let effects = runtime.notify.collapse(id, generation);
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn fade_finished(runtime: &mut ShellRuntime, app: &App, id: ToastId, token: u64) {
    let effects = runtime.notify.fade_finished(id, token);
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn progress(runtime: &mut ShellRuntime, app: &App, id: ToastId, action: ProgressAction) {
    let Some(toast) = runtime.notify.model().toasts().iter().find(|toast| toast.id() == id) else {
        return;
    };
    let ToastKind::Progress { control, .. } = toast.kind() else {
        return;
    };
    let control = Arc::clone(control);
    let measure = |text: &str| crate::shell::label::width_of(app, text);
    let effect = match action {
        ProgressAction::Toggle => {
            if control.paused() {
                control.resume();
                ProgressEvent::Resumed
            } else {
                control.pause();
                ProgressEvent::Paused
            }
        }
        ProgressAction::Cancel => {
            control.cancel();
            return;
        }
    };
    let effects = runtime.notify.progress(id, effect, &measure);
    runtime.apply_toast_effects(app, effects);
}

pub(crate) fn op(runtime: &mut ShellRuntime, app: &App, event: &OpEvent) {
    runtime.handle_op(app, event);
}

pub(crate) fn op_toast_due(runtime: &mut ShellRuntime, app: &App, batch: u64, generation: u64) {
    runtime.handle_op_toast_due(app, batch, generation);
}
