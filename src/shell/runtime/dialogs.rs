//! Dialog routing and completion.
//!
//! The dialog owns its cursor and validation. This module paints it and turns an
//! activation into the real action.
//!
//! ## Invariants
//!
//! - A conflict Escape answers Skip.
//! - A command Save validates first and keeps the dialog open on failure.
//! - A bulk Rename submits one undoable batch and lands only a valid plan.

use super::notify_ops::BatchKind;
use super::{RuntimeEvent, ShellRuntime};
use crate::shell::dialog::{ConflictChoice, Dialog, DialogKind};
use crate::shell::state::ShellEvent;
use opentui::prelude::{App, AppProxy, Cx};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

type TestJob = (u64, AppProxy, Vec<OsString>, PathBuf, std::time::Duration);
type TestPool = Mutex<crate::work::WorkPool<TestJob>>;

fn test_pool() -> &'static TestPool {
    static POOL: OnceLock<TestPool> = OnceLock::new();
    POOL.get_or_init(|| {
        Mutex::new(crate::work::WorkPool::new(
            1,
            Arc::new(|job: (u64, AppProxy, Vec<OsString>, PathBuf, std::time::Duration)| {
                let (generation, proxy, argv, directory, timeout) = job;
                let outcome = crate::ops::run_once_with_timeout(&argv, &directory, timeout);
                let output = if outcome.stderr.trim().is_empty() {
                    format!("ok: {}", outcome.stdout.trim())
                } else {
                    outcome.stderr
                };
                let _ = proxy.send(RuntimeEvent::CommandTested { generation, output });
            }),
        ))
    })
}

/// The action a confirm dialog will run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DialogFollowup {
    /// Delete the frozen paths permanently.
    DeleteForever(Vec<PathBuf>),
    /// Empty every trash root.
    EmptyTrash,
    /// Run the prepared custom command specs.
    Command,
    /// Delete one custom command and every reference.
    DeleteCommand(crate::config::CustomCommandId),
    /// Reset every menu and remove every custom command.
    ResetAllMenus,
    /// Install one confirmed update release.
    Update(crate::update::Version),
    /// Answer the default-manager boot offer.
    DesktopOffer {
        /// The offering generation the dialog belongs to.
        generation: u64,
    },
    /// Add execute bits to a file and run it.
    MakeExecutableAndRun(PathBuf),
}

impl ShellRuntime {
    pub(super) fn dialog_state(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        for effect in self.state.transition(event) {
            self.apply_effect(cx.app(), effect);
        }
    }

    pub(super) fn sync_dialog(&mut self, app: &App) {
        let Some(dialog) = self.state.dialog().cloned() else {
            self.dialog_view.hide();
            self.dialog_gate.set(false);
            return;
        };
        self.dialog_gate.set(true);
        let resolved = self.published_theme;
        let viewport = app.size();
        let icon_settings = self.state.settings_context().icons();
        let phase = self.state.dialog_phase().unwrap_or(crate::shell::state::OverlayPhase::Open);
        self.dialog_view.set_phase(phase);
        self.dialog_view.set_animation_spec(self.state.animation_spec(crate::config::AnimationSurface::Dialog));
        self.dialog_view.set_scrim_fades(self.state.scrim().style() == crate::config::scrim::ScrimStyle::Fill);
        self.dialog_view.sync(
            app,
            &dialog,
            &resolved,
            &self.proxy,
            viewport,
            &mut self.icon_runtime,
            icon_settings,
            self.state.size_units(),
            &self.dialog_gate,
        );
    }

    pub(super) fn hide_dialog(&mut self) {
        self.dialog_view.hide();
        self.dialog_gate.set(false);
    }

    /// Escape answers Skip on a conflict and closes every other dialog.
    pub(super) fn escape_dialog(&mut self, cx: &mut Cx<'_>) {
        if self.state.dialog_phase().is_some_and(crate::shell::state::OverlayPhase::is_closing) {
            self.close_dialog(cx);
            return;
        }
        if let Some(answer) = self.state.dialog().and_then(Dialog::escape_conflict) {
            self.answer_conflict(cx, answer);
            return;
        }
        if self.state.dialog().is_some_and(Dialog::is_password) {
            self.credential_cancel(cx);
            return;
        }
        let Some(mut dialog) = self.state.dialog().cloned() else {
            return;
        };
        match dialog.escape() {
            crate::shell::dialog::EscapeOutcome::PopupClosed => self.replace_dialog(cx, dialog),
            crate::shell::dialog::EscapeOutcome::Closed => {
                self.state.clear_pending_insert();
                self.close_dialog(cx);
            }
        }
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive activation table covers every dialog kind")]
    pub(super) fn activate_dialog(&mut self, cx: &mut Cx<'_>, index: usize) {
        if self.state.dialog_phase().is_some_and(crate::shell::state::OverlayPhase::is_closing) {
            return;
        }
        let Some(dialog) = self.state.dialog().cloned() else {
            return;
        };
        let requested = index;
        let index = if index == usize::MAX { dialog.selected() } else { index };
        match dialog.kind().clone() {
            DialogKind::Command(editor) => {
                // Enter in a text field is a Save shortcut. On an action it
                // activates that action; on any other field it does nothing.
                let index = if requested == usize::MAX {
                    if editor.focus.is_text() {
                        1
                    } else if editor.focus.is_action() {
                        editor.action_index().unwrap_or(0)
                    } else {
                        return;
                    }
                } else {
                    index
                };
                self.activate_editor(cx, index, dialog);
            }
            DialogKind::BulkRename { .. } => {
                if index == 1 {
                    if let Some(plan) = dialog.bulk_plan().cloned() {
                        let mut jobs = Vec::with_capacity(plan.pairs.len());
                        for pair in plan.pairs {
                            let to = pair
                                .from
                                .parent()
                                .map_or_else(|| PathBuf::from(&pair.to), |parent| parent.join(Path::new(&pair.to)));
                            let mut job = crate::ops::MoveJob::new(
                                pair.from.clone(),
                                to.clone(),
                                false,
                                crate::ops::Landing::Exact,
                                crate::ops::Conflict::Fail,
                            );
                            job.guard =
                                crate::sys::stat::lstat(&pair.from).ok().map_or(crate::ops::Guard::None, |stat| {
                                    crate::ops::Guard::Same(crate::fs::identity::FileId::from_stat(&stat))
                                });
                            jobs.push((crate::ops::Job::Move(job), pair.from, to));
                        }
                        let batch_id = self.next_batch;
                        self.start_job_batch(
                            cx.app(),
                            "Renaming",
                            "Rename",
                            crate::notify::ProgressUnit::Members,
                            true,
                            jobs,
                            &[],
                            false,
                            false,
                            BatchKind::User,
                            true,
                        );
                        if let Some(batch) = self.batches.get_mut(&batch_id) {
                            batch.undo_rename = true;
                        }
                        self.close_dialog(cx);
                    } else {
                        self.dialog_state(cx, ShellEvent::BulkAttempt);
                    }
                } else if index == 0 {
                    self.close_dialog(cx);
                }
            }
            DialogKind::Conflict { .. } => {
                let answer =
                    if requested == usize::MAX { dialog.conflict_choice() } else { dialog.conflict_choice_at(index) };
                self.conflict_answer(cx, answer);
            }
            DialogKind::Confirm { .. } => {
                if index == 1 {
                    // The action is affirmative: never return to the stacked
                    // editor afterwards.
                    self.state.discard_stacked_dialog();
                    if let Some(followup) = self.pending_dialog.take() {
                        self.run_followup(cx, followup);
                    }
                } else if matches!(self.pending_dialog, Some(DialogFollowup::DesktopOffer { .. })) {
                    // The Cancel button is the offer's explicit No answer;
                    // dismissal through Escape or a scrim stays unanswered.
                    if let Some(DialogFollowup::DesktopOffer { generation }) = self.pending_dialog.take() {
                        self.desktop_answer(cx, generation, false);
                    }
                }
                self.close_dialog(cx);
            }
            DialogKind::Password(_) => {
                if index == 0 {
                    self.credential_cancel(cx);
                } else {
                    self.credential_submit(cx);
                }
            }
            DialogKind::Picker(_) => {
                let picked = (requested != usize::MAX).then_some(index);
                self.launch_picker_choice(cx, picked);
            }
            DialogKind::Properties(_) => self.activate_property(cx, (requested != usize::MAX).then_some(index)),
            DialogKind::Palette(palette) => self.run_palette_action(cx, requested, palette),
            DialogKind::ArchiveFormat(mut picker) => {
                if requested != usize::MAX {
                    picker.select(index);
                }
                let Some(format) = picker.selected_choice() else {
                    // No visible match: keep the picker open so the cursor or
                    // filter can be fixed instead of dropping the choice.
                    return;
                };
                let sources = picker.sources().to_vec();
                self.close_dialog(cx);
                self.start_compression(cx.app(), sources, format);
            }
        }
    }

    fn activate_editor(&mut self, cx: &mut Cx<'_>, index: usize, mut dialog: Dialog) {
        match index {
            0 => {
                let Some(editor) = dialog.editor() else {
                    return;
                };
                self.test_generation = self.test_generation.wrapping_add(1);
                let generation = self.test_generation;
                let directory = self
                    .active_pane_mut()
                    .tabs
                    .browser()
                    .location()
                    .as_path()
                    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
                let argv = editor.preview_argv();
                let timeout = std::time::Duration::from_millis(u64::from(editor.command.timeout_ms));
                if let Ok(pool) = test_pool().lock() {
                    pool.enqueue(
                        (generation, self.proxy.clone(), argv, directory, timeout),
                        crate::work::Priority::Visible(0),
                        std::time::Duration::ZERO,
                    );
                }
                if let Some(editor) = dialog.editor_mut() {
                    editor.test = Some("Running…".to_owned());
                }
                self.replace_dialog(cx, dialog);
            }
            1 => {
                let Some(editor) = dialog.editor_mut() else {
                    return;
                };
                let existing: Vec<&str> =
                    self.state.context_settings().commands().iter().map(|command| command.id.as_str()).collect();
                editor.assign_unique_slug(&existing);
                match editor.validate_against(&existing) {
                    Ok(command) => {
                        let label = command.label.clone();
                        let session = command.session;
                        crate::shell::dialog::save_command(self.state.context_settings_mut(), command);
                        if let Some(slot) = self.state.take_pending_insert() {
                            let mut focus = None;
                            if let Some(page) = self.state.context_page().cloned() {
                                let mut document = self.state.context_settings().clone();
                                let mut page = page;
                                let _ = page.insert(
                                    &mut document,
                                    slot,
                                    crate::shell::context_settings::InsertChoice::Custom(session),
                                );
                                focus = page.focus();
                                self.state.set_context_document(document);
                            }
                            for effect in self.state.transition(ShellEvent::CloseContextInsert) {
                                self.apply_effect(cx.app(), effect);
                            }
                            // The inserted row takes the cursor so the viewport
                            // follows it instead of staying at the bottom.
                            if focus.is_some() {
                                for effect in self.state.transition(ShellEvent::FocusContextRow(focus)) {
                                    self.apply_effect(cx.app(), effect);
                                }
                            }
                        }
                        let document = self.state.context_settings().clone();
                        self.close_dialog(cx);
                        let effects = self
                            .state
                            .apply_config_change(crate::config::writer::ConfigChange::ContextMenuDocument(document));
                        self.apply_shell_effects(cx, effects);
                        self.push_success(cx.app(), &format!("Saved the '{label}' command."));
                    }
                    Err(_) => self.replace_dialog(cx, dialog),
                }
            }
            2 if dialog.editor().is_some_and(|editor| editor.existing) => {
                let Some(id) = dialog.editor().map(|editor| editor.command.session) else {
                    return;
                };
                let label = dialog.editor().map_or_else(String::new, |editor| editor.command.label.clone());
                self.pending_dialog = Some(DialogFollowup::DeleteCommand(id));
                // Stack the confirm over the editor: cancelling restores the
                // whole draft, not a fresh editor.
                for effect in self.state.transition(ShellEvent::OpenDialog(Dialog::confirm_over(
                    dialog,
                    "Delete command?",
                    &format!("'{label}' is removed from every menu."),
                    "Delete",
                ))) {
                    self.apply_effect(cx.app(), effect);
                }
            }
            _ => {
                self.state.clear_pending_insert();
                self.close_dialog(cx);
            }
        }
    }

    pub(super) fn replace_dialog(&mut self, cx: &mut Cx<'_>, dialog: Dialog) {
        // A followup belongs to the dialog being replaced.
        self.dismiss_pending_followup();
        for effect in self.state.transition(ShellEvent::CloseDialog) {
            self.apply_effect(cx.app(), effect);
        }
        for effect in self.state.transition(ShellEvent::OpenDialog(dialog)) {
            self.apply_effect(cx.app(), effect);
        }
    }

    pub(super) fn close_dialog(&mut self, cx: &mut Cx<'_>) {
        self.discard_dialog_followups();
        self.state.clear_pending_insert();
        for effect in self.state.transition(ShellEvent::CloseDialog) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Close the dialog at once, skipping its exit animation.
    ///
    /// A chained action follows in the same step (a palette command), so
    /// leaving the dialog `Closing` would drop it.
    pub(super) fn close_dialog_now(&mut self, cx: &mut Cx<'_>) {
        self.discard_dialog_followups();
        self.state.clear_pending_insert();
        for effect in self.state.close_overlay_now() {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Route a raw `CloseDialog` (scrim click or header X) through the dialog
    /// cleanup that Escape and the action buttons use.
    pub(super) fn close_dialog_raw(&mut self, cx: &mut Cx<'_>) {
        if self.state.dialog_phase().is_some_and(crate::shell::state::OverlayPhase::is_closing) {
            self.close_dialog(cx);
            return;
        }
        let Some(kind) = self.state.dialog().map(|dialog| dialog.kind().clone()) else {
            return;
        };
        match kind {
            DialogKind::Password(_) => self.credential_cancel(cx),
            DialogKind::Conflict { .. } => {
                if self.pending_entries.is_some() {
                    self.answer_conflict(cx, ConflictChoice::Skip);
                } else {
                    self.state.clear_pending_insert();
                    self.close_dialog(cx);
                }
            }
            DialogKind::Confirm { .. }
            | DialogKind::BulkRename { .. }
            | DialogKind::Command(_)
            | DialogKind::Picker(_)
            | DialogKind::Properties(_)
            | DialogKind::ArchiveFormat(_)
            | DialogKind::Palette(_) => {
                self.state.clear_pending_insert();
                self.close_dialog(cx);
            }
        }
    }

    /// Drop the per-dialog followups before either close path.
    fn discard_dialog_followups(&mut self) {
        // Drop any in-flight command test: its editor is going away.
        self.test_generation = self.test_generation.wrapping_add(1);
        // A chmod follow-up belongs to the dialog that asked for it; a closed
        // dialog must never run it against a later one.
        self.props_followup = None;
        self.props_pending_chmod = None;
        // The same rule for a confirm's followup: a canceled confirm must not
        // leave a destructive action armed for the next one.
        self.dismiss_pending_followup();
        self.pending_commands = None;
    }

    /// Drop one pending confirm follow-up, settling a desktop offer as a
    /// dismissal without recording an answer.
    fn dismiss_pending_followup(&mut self) {
        if let Some(DialogFollowup::DesktopOffer { generation }) = self.pending_dialog.take() {
            self.desktop_dismissed(generation);
        }
    }

    fn conflict_answer(&mut self, cx: &mut Cx<'_>, answer: Option<ConflictChoice>) {
        let Some(answer) = answer else {
            return;
        };
        self.answer_conflict(cx, answer);
    }

    fn run_followup(&mut self, cx: &mut Cx<'_>, followup: DialogFollowup) {
        match followup {
            DialogFollowup::DeleteForever(paths) => self.delete_forever(cx, paths),
            DialogFollowup::EmptyTrash => self.empty_trash(cx),
            DialogFollowup::Command => {
                if let Some(specs) = self.pending_commands.take() {
                    let label = specs
                        .first()
                        .and_then(|spec| spec.argv.first())
                        .map_or_else(|| "Command".to_owned(), |word| word.to_string_lossy().into_owned());
                    self.submit_command_specs(cx.app(), specs, &label);
                }
            }
            DialogFollowup::DeleteCommand(id) => {
                let _ = self.state.context_settings_mut().delete_command(id);
                let document = self.state.context_document().clone();
                self.state.set_context_document(document.clone());
                let effects =
                    self.state.apply_config_change(crate::config::writer::ConfigChange::ContextMenuDocument(document));
                self.apply_shell_effects(cx, effects);
                self.push_info(cx.app(), "Deleted the command; every menu was updated.");
            }
            DialogFollowup::Update(latest) => self.start_update_install(cx.app(), latest),
            DialogFollowup::DesktopOffer { generation } => self.desktop_answer(cx, generation, true),
            DialogFollowup::MakeExecutableAndRun(path) => self.make_executable_and_run(cx, &path),
            DialogFollowup::ResetAllMenus => {
                let count = self.state.context_settings().commands().len();
                let _ = self
                    .state
                    .context_page()
                    .cloned()
                    .map(|mut page| page.reset_all(self.state.context_settings_mut()));
                let document = self.state.context_document().clone();
                self.state.set_context_document(document.clone());
                let effects =
                    self.state.apply_config_change(crate::config::writer::ConfigChange::ContextMenuDocument(document));
                self.apply_shell_effects(cx, effects);
                self.push_info(cx.app(), &format!("Menus reset; removed {}.", crate::text::plural(count, "command")));
            }
        }
    }

    /// Opens a confirm.
    pub(super) fn open_confirm(
        &mut self,
        cx: &mut Cx<'_>,
        title: &str,
        body: &str,
        verb: &'static str,
        followup: DialogFollowup,
    ) {
        self.pending_dialog = Some(followup);
        for effect in self.state.transition(ShellEvent::OpenDialog(Dialog::confirm(title, body, verb))) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Settles one command test.
    pub(super) fn command_tested(&mut self, cx: &mut Cx<'_>, generation: u64, output: String) {
        if generation != self.test_generation {
            return;
        }
        let Some(dialog) = self.state.dialog().cloned() else {
            return;
        };
        let mut dialog = dialog;
        if let Some(editor) = dialog.editor_mut() {
            editor.test = Some(output);
        }
        self.replace_dialog(cx, dialog);
    }

    /// Opens the command editor for one command id.
    ///
    /// The dispatch and effect paths both resolve the id against the live
    /// context document here, so they can never drift.
    pub(super) fn open_command_editor_by_id(&mut self, app: &App, id: Option<crate::config::CustomCommandId>) {
        let command = id.and_then(|id| self.state.context_settings().command(id).cloned());
        self.open_command_editor(app, command);
    }

    /// Opens the command editor.
    pub(super) fn open_command_editor(&mut self, app: &App, command: Option<crate::config::CustomCommand>) {
        // A test still running for the previous editor must not land here.
        self.test_generation = self.test_generation.wrapping_add(1);
        let mut editor =
            command.map_or_else(crate::shell::dialog::CommandEditor::new, crate::shell::dialog::CommandEditor::edit);
        if !editor.existing
            && let Some(page) = self.state.context_page()
        {
            editor.command.surfaces = vec![page.surface()];
        }
        for effect in self.state.transition(ShellEvent::OpenDialog(Dialog::command(editor))) {
            self.apply_effect(app, effect);
        }
    }

    /// Opens the bulk rename dialog.
    pub(super) fn open_bulk_rename(&mut self, cx: &mut Cx<'_>, paths: Vec<PathBuf>) {
        for effect in self.state.transition(ShellEvent::OpenDialog(Dialog::bulk(paths))) {
            self.apply_effect(cx.app(), effect);
        }
    }
}

impl ShellRuntime {
    pub(super) fn delete_forever(&mut self, cx: &mut Cx<'_>, paths: Vec<PathBuf>) {
        let mut jobs = Vec::new();
        for path in paths {
            let info = path.parent().and_then(|files| files.parent()).map(|root| {
                root.join("info").join(format!(
                    "{}.trashinfo",
                    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
                ))
            });
            let identity =
                crate::sys::stat::lstat(&path).ok().map(|stat| crate::fs::identity::FileId::from_stat(&stat));
            let mut job = crate::ops::DeleteForeverJob::new(path.clone(), info);
            if let Some(identity) = identity {
                job.guard = crate::ops::Guard::Same(identity);
            }
            jobs.push((crate::ops::Job::DeleteForever(job), path.clone(), path));
        }
        self.start_job_batch(
            cx.app(),
            "Deleting",
            "Delete forever",
            crate::notify::ProgressUnit::Members,
            true,
            jobs,
            &[],
            false,
            true,
            BatchKind::User,
            true,
        );
    }

    pub(super) fn empty_trash(&mut self, cx: &mut Cx<'_>) {
        let Some(environment) = self.places_environment.as_ref() else {
            self.push_error(cx.app(), "Couldn't empty the Trash: the home folder is not set.");
            return;
        };
        let table = crate::sys::mounts::MountTable::read().unwrap_or_default();
        let roots = crate::fs::trash::all_roots(environment.home(), environment.data_home(), &table);
        let job = crate::ops::EmptyTrashJob::new(roots);
        self.start_job_batch(
            cx.app(),
            "Emptying",
            "Empty Trash",
            crate::notify::ProgressUnit::Members,
            true,
            vec![(crate::ops::Job::EmptyTrash(job), PathBuf::new(), PathBuf::new())],
            &[],
            false,
            true,
            BatchKind::User,
            true,
        );
    }

    pub(super) fn restore_entries(&mut self, cx: &mut Cx<'_>, entries: Vec<PathBuf>) {
        let mut jobs = Vec::new();
        let mut unreadable = 0_usize;
        for entry in entries {
            let Some(files) = entry.parent() else {
                continue;
            };
            let Some(info) = files.parent().map(|root| root.join("info")) else {
                continue;
            };
            let root = crate::fs::trash::TrashRoot { files: files.to_path_buf(), info };
            let Some(name) = entry.file_name() else {
                continue;
            };
            let Ok(trash_info) = crate::fs::trash::read_info(&root, name) else {
                unreadable = unreadable.saturating_add(1);
                continue;
            };
            let Ok(original) = trash_info.original() else {
                unreadable = unreadable.saturating_add(1);
                continue;
            };
            let identity =
                crate::sys::stat::lstat(&entry).ok().map(|stat| crate::fs::identity::FileId::from_stat(&stat));
            let mut job = crate::ops::RestoreJob::new(root, PathBuf::from(name));
            if let Some(identity) = identity {
                job.guard = crate::ops::Guard::Same(identity);
            }
            jobs.push((crate::ops::Job::Restore(job), entry, original));
        }
        let unreadable_message = (unreadable > 0).then(|| {
            if unreadable == 1 {
                format!("{unreadable} item has no Trash record.")
            } else {
                format!("{unreadable} items have no Trash record.")
            }
        });
        if jobs.is_empty() {
            if let Some(message) = unreadable_message.as_deref() {
                self.push_error(cx.app(), &format!("Couldn't restore: {}", super::notify_ops::ended(message)));
            } else {
                self.push_info(cx.app(), "Nothing to restore: the selection has no Trash item.");
            }
            return;
        }
        if let Some(message) = unreadable_message.as_deref() {
            self.push_info(cx.app(), &format!("Skipped some items: {}", super::notify_ops::ended(message)));
        }
        self.start_job_batch(
            cx.app(),
            "Restoring",
            "Restore",
            crate::notify::ProgressUnit::Members,
            true,
            jobs,
            &[],
            true,
            false,
            BatchKind::User,
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::DialogFollowup;
    use crate::shell::dialog::Dialog;
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::state::ShellEvent;
    use opentui::testing::TestApp;
    use std::time::Duration;

    fn send(app: &TestApp, event: RuntimeEvent) {
        app.proxy().send(event).expect("the event sends");
        app.advance(Duration::ZERO);
    }

    #[test]
    fn cancelling_the_delete_confirm_returns_to_the_editor_draft() {
        use crate::shell::dialog::DialogKind;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let mut command = crate::config::CustomCommand::new("draft".to_owned(), "Draft".to_owned(), "true".to_owned());
        command.label = "Draft".to_owned();
        {
            let mut runtime = runtime.borrow_mut();
            runtime.state.context_settings_mut().upsert_command(command.clone());
            runtime.open_command_editor(&app, Some(command));
        }

        // Type into the focused label field, then open the delete confirm.
        send(&app, RuntimeEvent::DialogType('!'));
        send(&app, RuntimeEvent::DialogActivate(2));
        assert!(
            matches!(runtime.borrow().state.dialog().map(Dialog::kind), Some(DialogKind::Confirm { .. })),
            "delete stacks a confirm over the editor"
        );

        // Escape the confirm. A skipped exit takes one more press; stop as
        // soon as the editor is back so the editor itself stays open.
        for _ in 0..3 {
            if matches!(runtime.borrow().state.dialog().map(Dialog::kind), Some(DialogKind::Command(_))) {
                break;
            }
            send(&app, RuntimeEvent::DialogEscape);
        }

        let runtime = runtime.borrow();
        let editor = runtime.state.dialog().and_then(Dialog::editor);
        assert_eq!(editor.map(|editor| editor.command.label.as_str()), Some("Draft!"), "the draft survives");
        assert!(matches!(runtime.state.dialog().map(Dialog::kind), Some(DialogKind::Command(_))), "the editor is back");
    }

    #[test]
    fn confirming_the_delete_confirm_deletes_the_command() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let command = crate::config::CustomCommand::new("gone".to_owned(), "Gone".to_owned(), "true".to_owned());
        {
            let mut runtime = runtime.borrow_mut();
            runtime.state.context_settings_mut().upsert_command(command.clone());
            runtime.open_command_editor(&app, Some(command.clone()));
        }

        send(&app, RuntimeEvent::DialogActivate(2));
        send(&app, RuntimeEvent::DialogActivate(1));

        let runtime = runtime.borrow();
        assert!(runtime.state.dialog().is_none(), "the confirm and its stacked editor close");
        assert!(runtime.state.context_settings().command(command.session).is_none(), "the command is deleted");
    }

    #[test]
    fn a_canceled_confirm_drops_its_followup() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let victim = tree.root.join("victim");
        std::fs::write(&victim, "x").expect("the victim file");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.pending_dialog = Some(DialogFollowup::DeleteForever(vec![victim.clone()]));
            let _ = runtime.state.transition(ShellEvent::OpenDialog(Dialog::confirm(
                "Delete forever?",
                "It can't be recovered.",
                "Delete",
            )));
        }

        // Escape starts the exit; the second Escape skips it.
        send(&app, RuntimeEvent::DialogEscape);
        send(&app, RuntimeEvent::DialogEscape);
        assert!(runtime.borrow().pending_dialog.is_none(), "the cancel clears the followup");
        assert!(runtime.borrow().state.dialog().is_none(), "the confirm is closed");

        // A later confirm with no followup must not inherit the stale one.
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenDialog(Dialog::confirm(
            "Later?",
            "Unrelated.",
            "OK",
        )));
        send(&app, RuntimeEvent::DialogActivate(1));
        assert!(runtime.borrow().pending_dialog.is_none());
        assert!(runtime.borrow().batches.is_empty(), "no destructive followup ran");
        assert!(victim.exists(), "the stale delete did not touch the file");
    }

    #[test]
    fn a_replaced_dialog_stays_open_with_the_exit_animation_on() {
        use crate::config::animation::{AnimationSurface, AnimationValue};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let mut animations = crate::config::AnimationSettings::default();
        animations.set(AnimationSurface::Dialog, AnimationValue::Enabled(true));
        send(&app, RuntimeEvent::State(ShellEvent::AnimationsChanged(animations)));

        runtime.borrow_mut().open_command_editor(&app, None);
        let generation = runtime.borrow().test_generation;
        send(&app, RuntimeEvent::CommandTested { generation, output: "ok".to_owned() });

        let runtime = runtime.borrow();
        assert!(runtime.state.dialog().is_some(), "the replacement dialog stays open");
        assert_eq!(
            runtime.state.dialog_phase(),
            Some(crate::shell::state::OverlayPhase::Open),
            "the chained open is not dropped by the closing exit"
        );
    }

    #[test]
    fn the_commands_palette_opens_over_a_closing_menu() {
        use crate::config::animation::{AnimationSurface, AnimationValue};
        use crate::shell::state::{MenuOpenSource, RootMenuItem};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let mut animations = crate::config::AnimationSettings::default();
        animations.set(AnimationSurface::Menu, AnimationValue::Enabled(true));
        send(&app, RuntimeEvent::State(ShellEvent::AnimationsChanged(animations)));

        send(
            &app,
            RuntimeEvent::State(ShellEvent::OpenMenu {
                source: MenuOpenSource::Escape,
                settings: crate::theme::ThemeSettings::default(),
            }),
        );
        send(&app, RuntimeEvent::State(ShellEvent::ActivateRoot(RootMenuItem::Commands)));

        let runtime = runtime.borrow();
        assert!(runtime.state.dialog().is_some(), "the palette opens");
        assert!(runtime.state.menu_view().is_none(), "the menu exit finished first");
    }
    #[test]
    fn a_raw_close_on_a_confirm_drops_its_followup() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let victim = tree.root.join("victim");
        std::fs::write(&victim, "x").expect("the victim file");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.pending_dialog = Some(DialogFollowup::DeleteForever(vec![victim.clone()]));
            let _ = runtime.state.transition(ShellEvent::OpenDialog(Dialog::confirm(
                "Delete forever?",
                "It can't be recovered.",
                "Delete",
            )));
        }

        send(&app, RuntimeEvent::State(ShellEvent::CloseDialog));

        assert!(runtime.borrow().state.dialog().is_none());
        assert!(runtime.borrow().pending_dialog.is_none(), "a raw close discards the followup");
        assert!(victim.exists());
    }

    #[test]
    fn a_raw_close_on_a_conflict_answers_skip() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let from = tree.root.join("a");
            runtime.pending_entries = Some(crate::shell::runtime::notify_ops::PendingConflict::Rename(
                crate::shell::runtime::notify_ops::RenamePrep {
                    from: from.clone(),
                    to: from,
                    destination: tree.root.clone(),
                    queued: Vec::new(),
                },
            ));
            let _ = runtime.state.transition(ShellEvent::OpenDialog(Dialog::conflict("a", false)));
        }

        send(&app, RuntimeEvent::State(ShellEvent::CloseDialog));

        assert!(runtime.borrow().state.dialog().is_none());
        assert!(runtime.borrow().pending_entries.is_none(), "the raw close answers the conflict and drops it");
    }

    #[test]
    fn a_raw_close_on_the_password_prompt_cancels_the_gate() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let waiter = crate::shell::credential::Waiter::OpenDefault { path: tree.root.join("a") };
            let _ = runtime.credential.need(waiter);
            let effects = runtime.credential.cached(false);
            runtime.apply_credential_effects(&app, effects);
            assert!(runtime.state.dialog().is_some_and(Dialog::is_password));
        }

        send(&app, RuntimeEvent::State(ShellEvent::CloseDialog));

        let runtime = runtime.borrow();
        assert!(runtime.state.dialog().is_none());
        assert_eq!(runtime.credential.state(), &crate::shell::credential::CredentialState::Idle);
    }

    #[test]
    fn a_raw_close_on_the_command_editor_drops_a_pending_insert() {
        use crate::config::schema::SettingsCategory;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let settings = crate::theme::ThemeSettings::default();
            let _ = runtime
                .state
                .transition(ShellEvent::OpenMenu { source: crate::shell::state::MenuOpenSource::Escape, settings });
            let _ = runtime.state.transition(ShellEvent::ActivateRoot(crate::shell::state::RootMenuItem::Settings));
            let _ = runtime.state.transition(ShellEvent::SelectCategory(SettingsCategory::ContextMenu));
            let _ = runtime.state.transition(ShellEvent::InsertContext {
                slot: 0,
                choice: crate::shell::context_settings::InsertChoice::CustomCommand,
            });
            runtime.open_command_editor(&app, None);
            assert_eq!(
                runtime.state.context_page().and_then(crate::shell::context_settings::ContextPage::pending_insert),
                Some(0)
            );
        }

        send(&app, RuntimeEvent::State(ShellEvent::CloseDialog));

        assert!(runtime.borrow().state.dialog().is_none());
        assert_eq!(
            runtime.borrow().state.context_page().and_then(crate::shell::context_settings::ContextPage::pending_insert),
            None,
            "closing the editor drops the pending insert slot"
        );
    }
    #[test]
    fn enter_on_an_archive_picker_with_no_match_keeps_the_dialog() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let dialog = Dialog::archive_format(
                vec![tree.root.join("a.txt")],
                crate::fs::archive::write::CompressChoice::default_choice(),
            );
            let effects = runtime.state.transition(ShellEvent::OpenDialog(dialog));
            for effect in effects {
                runtime.apply_effect(&app, effect);
            }
        }
        send(&app, RuntimeEvent::ChoiceQuery("no-such-format".to_owned()));
        send(&app, RuntimeEvent::DialogActivate(usize::MAX));
        let runtime = runtime.borrow();
        let dialog = runtime.state.dialog().expect("the picker stays open");
        assert!(matches!(dialog.kind(), crate::shell::dialog::DialogKind::ArchiveFormat(_)));
        assert!(runtime.batches.is_empty(), "no compression started");
    }
}
