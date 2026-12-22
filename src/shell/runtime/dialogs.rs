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
        self.dialog_view.set_animation_max_items(self.state.animation_max_items());
        self.dialog_view.set_scrim_fades(self.state.scrim().style() == crate::config::scrim::ScrimStyle::Fill);
        self.dialog_view.sync(
            app,
            &dialog,
            &resolved,
            &self.proxy,
            viewport,
            &mut self.icon_runtime,
            icon_settings,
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
                            let job = crate::ops::MoveJob::new(
                                pair.from.clone(),
                                to.clone(),
                                false,
                                crate::ops::Landing::Exact,
                                crate::ops::Conflict::Fail,
                            );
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
                if index == 1
                    && let Some(followup) = self.pending_dialog.take()
                {
                    self.run_followup(cx, followup);
                }
                self.close_dialog(cx);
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
                let format = picker.selected_choice();
                let sources = picker.sources().to_vec();
                self.close_dialog(cx);
                if let Some(format) = format {
                    self.start_compression(cx.app(), sources, format);
                }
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
                match editor.validate() {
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
                for effect in self.state.transition(ShellEvent::OpenDialog(Dialog::confirm(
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
        for effect in self.state.transition(ShellEvent::CloseDialog) {
            self.apply_effect(cx.app(), effect);
        }
        for effect in self.state.transition(ShellEvent::OpenDialog(dialog)) {
            self.apply_effect(cx.app(), effect);
        }
    }

    pub(super) fn close_dialog(&mut self, cx: &mut Cx<'_>) {
        // Drop any in-flight command test: its editor is going away.
        self.test_generation = self.test_generation.wrapping_add(1);
        // A chmod follow-up belongs to the dialog that asked for it; a closed
        // dialog must never run it against a later one.
        self.props_followup = None;
        for effect in self.state.transition(ShellEvent::CloseDialog) {
            self.apply_effect(cx.app(), effect);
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
