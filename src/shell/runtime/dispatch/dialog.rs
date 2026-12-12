//! Dialog cursor, field, action, and bulk-rename events.

use super::super::ShellRuntime;
use crate::config::CustomCommandId;
use crate::fs::bulk_rename::NumberStyle;
use crate::shell::dialog::EditorField;
use crate::shell::state::ShellEvent;
use opentui::prelude::Cx;

pub(crate) fn move_cursor(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, down: bool) {
    runtime.dialog_state(cx, ShellEvent::MoveDialog(down));
}

pub(crate) fn focus(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, down: bool) {
    runtime.dialog_state(cx, ShellEvent::FocusDialogField(down));
}

pub(crate) fn text(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, field: EditorField, value: &str) {
    runtime.dialog_state(cx, ShellEvent::SetDialogText { field, value: value.to_owned() });
}

pub(crate) fn toggle(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, forward: bool) {
    runtime.dialog_state(cx, ShellEvent::DialogToggle(forward));
}

pub(crate) fn type_char(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, character: char) {
    runtime.dialog_state(cx, ShellEvent::DialogType(character));
}

pub(crate) fn backspace(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.dialog_state(cx, ShellEvent::DialogBackspace);
}

pub(crate) fn activate(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: usize) {
    runtime.activate_dialog(cx, index);
}

pub(crate) fn picker_query(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, value: &str) {
    runtime.picker_query(cx, value);
}

pub(crate) fn picker_retry(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.picker_retry(cx);
}

pub(crate) fn picker_apps(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    outcome: crate::shell::picker::PickerOutcome,
) {
    runtime.picker_apps(cx, generation, outcome);
}

pub(crate) fn props_choice(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, choice: usize) {
    runtime.props_choice(cx, choice);
}

pub(crate) fn props_settled(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    outcome: crate::shell::properties::PropsOutcome,
) {
    runtime.props_settled(cx, generation, outcome);
}

pub(crate) fn escape(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.escape_dialog(cx);
}

pub(crate) fn stem(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, stem: &str) {
    runtime.dialog_state(cx, ShellEvent::SetBulkStem(stem.to_owned()));
}

pub(crate) fn style(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, style: NumberStyle) {
    runtime.dialog_state(cx, ShellEvent::SetBulkStyle(style));
}

pub(crate) fn cycle_style(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, backwards: bool) {
    runtime.dialog_state(cx, ShellEvent::CycleBulkStyle(backwards));
}

pub(crate) fn copy(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    if let Some(text) = runtime.dialog_view.bulk_selection() {
        cx.app().copy_to_clipboard(&text);
    } else if let Some(field) =
        runtime.state.dialog().and_then(crate::shell::dialog::Dialog::editor).map(|editor| editor.focus)
        && let Some(text) = runtime.dialog_view.editor_selection(field)
    {
        cx.app().copy_to_clipboard(&text);
    }
}

pub(crate) fn open_command_editor(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, id: Option<CustomCommandId>) {
    let command = id.and_then(|id| runtime.state.context_settings().command(id).cloned());
    runtime.open_command_editor(cx.app(), command);
}

pub(crate) fn command_tested(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64, output: &str) {
    runtime.command_tested(cx, generation, output.to_owned());
}
