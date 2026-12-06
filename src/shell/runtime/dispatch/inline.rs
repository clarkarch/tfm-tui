//! Inline rename and create editor events.

use super::super::ShellRuntime;
use crate::shell::state::ShellEvent;
use opentui::prelude::Cx;

pub(crate) fn copy(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.copy_inline(cx.app());
}

pub(crate) fn changed(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, draft: &str) {
    runtime.apply_inline_edit(cx, ShellEvent::InlineDraft(draft.to_owned()));
}

pub(crate) fn type_char(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, character: char) {
    runtime.apply_inline_edit(cx, ShellEvent::TypeInline(character));
}

pub(crate) fn backspace(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.apply_inline_edit(cx, ShellEvent::BackspaceInline);
}

pub(crate) fn paste(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, text: &str) {
    let focused = runtime.view.focus_adapter().inline_focused();
    if !focused && runtime.state.inline_edit().is_some() {
        runtime.apply_inline_edit(cx, ShellEvent::PasteInline(text.to_owned()));
    }
}
