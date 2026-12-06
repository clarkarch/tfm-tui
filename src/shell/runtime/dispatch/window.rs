//! Terminal focus changes.

use super::super::ShellRuntime;
use crate::notify::ToastId;
use opentui::prelude::App;
use std::time::Instant;

pub(crate) fn terminal_focus(runtime: &mut ShellRuntime, app: &App, focused: bool) {
    let now = Instant::now();
    let mut remainders: std::collections::HashMap<ToastId, u64> = runtime
        .toast_expiry
        .iter()
        .map(|(id, (_, deadline, _))| {
            let left = u64::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or(0);
            (*id, left)
        })
        .collect();
    // An expanded toast has no expiry entry. Keep its model remainder
    // instead of freezing zero.
    for id in runtime.notify.model().toasts().iter().map(crate::notify::model::Toast::id) {
        if !remainders.contains_key(&id)
            && let Some(left) = runtime.notify.model().remaining_ms(id)
        {
            remainders.insert(id, left);
        }
    }
    let remaining = |id: ToastId| remainders.get(&id).copied().unwrap_or(0);
    let effects = runtime.notify.focus_changed(focused, &remaining);
    runtime.apply_toast_effects(app, effects);
}
