//! Transfer submissions: clipboard, pane transfer, duplicate, trash, and drops.

use super::super::clipboard::ClipboardRequest;
use super::super::{RuntimeEvent, ShellRuntime};
use super::batch::{
    Batch, BatchControl, BatchKind, BatchTag, Clipboard, EntryMode, OperationPlace, PreparedEntry, PreparedJob,
    RetryState,
};
use super::landing::{remove_staging, unique_path};
use crate::desktop::clipboard::ClipboardMode;
use crate::fs::location::Location;
use crate::notify::text::{items, path_name};
use crate::notify::{DesktopOutcome, Level, ProgressUnit, ToastDraft};
use crate::ops::{Job, TrashJob};
use crate::sys;
use crate::work::Priority;
use opentui::native::ClipboardOutcome;
use opentui::prelude::{App, Cx};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

impl ShellRuntime {
    /// Cancel every running batch, as the progress toast cancel control does.
    #[cfg(test)]
    pub(in crate::shell::runtime) fn cancel_all_batches(&mut self) {
        for batch in self.batches.values() {
            batch.cancel();
        }
    }

    /// Trash outside the Trash, or delete forever inside it.
    pub(in crate::shell::runtime) fn trash_or_delete(&mut self, cx: &mut Cx<'_>) {
        if self.refuse_archive_write(cx.app(), "Trash") {
            return;
        }
        match self.operation_place() {
            OperationPlace::Trash => self.delete_forever_selection(cx),
            OperationPlace::Virtual => self.push_info(cx.app(), "Can't trash: this place is read-only."),
            OperationPlace::Real => self.trash_selection(cx.app()),
        }
    }

    pub(in crate::shell::runtime) fn mark_clipboard(&mut self, app: &App, mode: ClipboardMode) {
        let action = match mode {
            ClipboardMode::Copy => "Copy",
            ClipboardMode::Cut => "Cut",
        };
        if self.refuse_archive_write(app, action) {
            return;
        }
        let paths = self.operation_paths(app);
        if paths.is_empty() {
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let count = paths.len();
        let verb = match mode {
            ClipboardMode::Copy => "Copied",
            ClipboardMode::Cut => "Cut",
        };
        self.next_clipboard = self.next_clipboard.wrapping_add(1);
        let generation = self.next_clipboard;
        self.clipboard = Some(Clipboard { paths: paths.clone(), mode, generation });
        let published = self.publish_clipboard(app, mode, &paths);
        let notice = if published {
            format!("{verb} {}; press ctrl+v to paste.", items(count))
        } else {
            format!("{verb} {}; paste inside tfm only.", items(count))
        };
        self.push_info(app, &notice);
    }

    /// Ask the desktop clipboard for files, falling back to the internal copy.
    pub(in crate::shell::runtime) fn paste_clipboard(&mut self, app: &App) {
        if self.refuse_archive_write(app, "Paste") {
            return;
        }
        if !self.require_real(app, "Paste") {
            return;
        }
        let Some(destination) = self.directory() else {
            self.push_info(app, "Can't paste: open a folder first.");
            return;
        };
        self.request_clipboard_paste(app, destination);
    }

    fn request_clipboard_paste(&mut self, app: &App, destination: PathBuf) {
        self.next_clipboard_request = self.next_clipboard_request.wrapping_add(1);
        let token = self.next_clipboard_request;
        self.clipboard_request = Some(ClipboardRequest { token, destination });
        self.read_system_clipboard(app, token);
    }

    /// Resolve one host clipboard read result against its request token and
    /// start the copy or move into the snapshot destination.
    pub(in crate::shell::runtime) fn handle_clipboard_read(
        &mut self,
        app: &App,
        token: u64,
        outcome: &ClipboardOutcome,
    ) {
        if self.clipboard_request.as_ref().is_none_or(|request| request.token != token) {
            return;
        }
        let Some(request) = self.clipboard_request.take() else {
            return;
        };
        let exists = |path: &Path| sys::stat::lstat(path).is_ok();
        let system = match outcome {
            ClipboardOutcome::Read { mime_type, data } => crate::desktop::clipboard::parse(mime_type, data, &exists),
            _ => None,
        };
        if let Some(files) = system.filter(|files: &crate::desktop::clipboard::ClipboardFiles| !files.paths.is_empty())
        {
            self.start_paste_files(app, request.destination, files.mode, &files.paths, true);
            return;
        }
        let Some(clipboard) = self.clipboard.clone() else {
            self.push_info(app, "Nothing to paste.");
            return;
        };
        self.start_paste_files(app, request.destination, clipboard.mode, &clipboard.paths, false);
    }

    fn start_paste_files(
        &mut self,
        app: &App,
        destination: PathBuf,
        mode: ClipboardMode,
        sources: &[PathBuf],
        external: bool,
    ) {
        let moving = mode == ClipboardMode::Cut;
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let Some(name) = from.file_name().map(ToOwned::to_owned) else {
                continue;
            };
            entries.push((from.clone(), destination.join(name)));
        }
        if entries.is_empty() {
            self.push_info(app, "Can't paste: the copied items have no names.");
            return;
        }
        let tag = if external { BatchTag::external_paste() } else { BatchTag::default() };
        self.start_batch(
            app,
            if moving { "Moving" } else { "Copying" },
            if moving { "Move" } else { "Copy" },
            if moving { ProgressUnit::Members } else { ProgressUnit::Bytes },
            moving,
            destination,
            entries,
            tag,
        );
    }

    /// Copy or move the active selection into the other pane's folder.
    ///
    /// The shared transfer path carries the conflict dialog, progress, and undo;
    /// only the destination differs from a paste. Virtual, archive, and Trash
    /// sources or destinations are refused with one notice.
    pub(in crate::shell::runtime) fn transfer_to_other_pane(&mut self, app: &App, moving: bool) {
        let verb = if moving { "Move" } else { "Copy" };
        if !self.layout.split_visible() {
            self.push_info(app, &format!("Can't {verb}: turn on dual pane first."));
            return;
        }
        if self.refuse_archive_write(app, verb) || !self.require_real(app, verb) {
            return;
        }
        let other = self.active_side().other();
        let destination = match self.pane(other).tabs.browser().location() {
            Location::Directory(path) if !self.is_trash_path(path) => path.clone(),
            Location::Directory(_) => {
                self.push_info(app, &format!("Can't {verb}: the other pane is in the Trash."));
                return;
            }
            Location::Recent | Location::Starred | Location::Archive { .. } => {
                self.push_info(app, &format!("Can't {verb}: the other pane is not a folder."));
                return;
            }
        };
        let sources = self.operation_paths(app);
        if sources.is_empty() {
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            if moving
                && (from == destination
                    || from.parent() == Some(destination.as_path())
                    || crate::ops::is_within_or_equal(&from, &destination))
            {
                continue;
            }
            let Some(name) = from.file_name().map(ToOwned::to_owned) else {
                continue;
            };
            entries.push((from, destination.join(name)));
        }
        if entries.is_empty() {
            self.push_info(app, "Nothing to do: the selection is already in that folder.");
            return;
        }
        self.start_batch(
            app,
            if moving { "Moving" } else { "Copying" },
            if moving { "Move" } else { "Copy" },
            if moving { ProgressUnit::Members } else { ProgressUnit::Bytes },
            moving,
            destination,
            entries,
            BatchTag::cross_pane(),
        );
    }

    /// Copy the selection beside itself with duplicate names.
    pub(in crate::shell::runtime) fn duplicate_selection(&mut self, app: &App) {
        if self.refuse_archive_write(app, "Duplicate") {
            return;
        }
        if !self.require_real(app, "Duplicate") {
            return;
        }
        let sources = self.operation_paths(app);
        if sources.is_empty() {
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let (Some(parent), Some(name)) = (from.parent(), from.file_name()) else {
                continue;
            };
            let target = parent.join(name);
            let target = unique_path(&target);
            entries.push((from, target));
        }
        let destination = entries.first().and_then(|(_, path)| path.parent().map(Path::to_path_buf));
        let Some(destination) = destination else {
            self.push_info(app, "Can't duplicate: the selection has no destination folder.");
            return;
        };
        self.start_batch(
            app,
            "Copying",
            "Duplicate",
            ProgressUnit::Bytes,
            false,
            destination,
            entries,
            BatchTag::default(),
        );
    }

    /// Move the selection to the user Trash.
    pub(in crate::shell::runtime) fn trash_selection(&mut self, app: &App) {
        if self.operation_place() == OperationPlace::Virtual {
            self.push_info(app, "Can't trash: Recent and Starred are read-only.");
            return;
        }
        let sources = self.operation_paths(app);
        self.trash_paths(app, sources, None);
    }

    /// Move explicit sources to the user Trash.
    #[allow(clippy::too_many_lines, reason = "one submission prepares, forks, and arms the trash batch")]
    pub(in crate::shell::runtime) fn trash_paths(
        &mut self,
        app: &App,
        sources: Vec<PathBuf>,
        staging: Option<PathBuf>,
    ) {
        let mut staging = staging;
        if sources.is_empty() {
            if let Some(staging) = staging.take() {
                remove_staging(&staging);
            }
            self.push_info(app, "Select a file or folder first.");
            return;
        }
        let Some(environment) = self.places_environment.as_ref() else {
            if let Some(staging) = staging.take() {
                remove_staging(&staging);
            }
            self.push_error(app, "Couldn't trash: the home folder is not set.");
            return;
        };
        let data_home = environment.data_home().to_path_buf();
        let home = environment.home().to_path_buf();
        let table = sys::mounts::MountTable::read().unwrap_or_default();
        let mut batches: Vec<(crate::fs::trash::TrashRoot, PathBuf)> = Vec::new();
        for from in sources {
            let place = crate::fs::trash::resolve_place(&home, &table, &from);
            if matches!(place, crate::fs::trash::TrashPlace::Network) {
                self.push_error(app, &format!("Couldn't trash {}: it is on a network drive.", path_name(&from)));
                continue;
            }
            let root = crate::fs::trash::resolve_root(&data_home, &place);
            batches.push((root, from));
        }
        if batches.is_empty() {
            if let Some(staging) = staging.take() {
                remove_staging(&staging);
            }
            return;
        }
        let destination = shared_trash_destination(&data_home, &batches);
        let history_generation = self.undo_history.fork();
        let replay_epoch = self.undo_history.replay_epoch();
        let batch_id = self.next_batch;
        self.next_batch = self.next_batch.wrapping_add(1);
        let control = Arc::new(BatchControl::default());
        let generation = 1;
        let clipboard_generation =
            self.clipboard.as_ref().filter(|clipboard| clipboard.moving()).map(|clipboard| clipboard.generation);
        let timer = {
            let proxy = self.proxy.clone();
            app.set_timeout(Duration::from_millis(400), move |_| {
                let _ = proxy.send(RuntimeEvent::OpToastDue { batch: batch_id, generation });
            })
        };
        let mut batch = Batch {
            verb: "Deleting".to_owned(),
            label: "Trash".to_owned(),
            unit: ProgressUnit::Members,
            moving: true,
            kind: BatchKind::User,
            destination,
            total: batches.len(),
            settled: 0,
            cancelled: false,
            done: 0,
            total_units: u64::try_from(batches.len()).unwrap_or(u64::MAX),
            toast: None,
            timer: None,
            generation,
            control: Arc::clone(&control),
            handles: HashMap::new(),
            paths: HashMap::new(),
            planned: Vec::new(),
            history_label: "Trash".to_owned(),
            history_at: None,
            history_generation,
            redo_epoch: 0,
            replay_epoch,
            job_totals: HashMap::new(),
            job_done: HashMap::new(),
            successes: Vec::new(),
            undo_rename: false,
            undo_create: false,
            restore: false,
            trash: true,
            no_undo: false,
            landed_order: Vec::new(),
            replay: Vec::new(),
            clipboard_generation,
            staging,
            tag: BatchTag::default(),
            quiet: false,
            extract: None,
            failures: Vec::new(),
            warnings: Vec::new(),
            skipped: std::collections::HashSet::new(),
            stashes: Vec::new(),
            retry: RetryState::Native,
            templates: HashMap::new(),
            retry_pending: Vec::new(),
        };
        for (root, from) in batches {
            let guard = sys::stat::lstat(&from).ok().map_or(crate::ops::Guard::None, |stat| {
                crate::ops::Guard::Same(crate::fs::identity::FileId::from_stat(&stat))
            });
            let mut trash = TrashJob::new(from.clone(), root);
            trash.guard = guard;
            let job = Job::Trash(trash);
            let template = job.clone();
            let handle = self.ops.submit(job, Priority::Visible(0));
            control.push(handle.controls());
            batch.paths.insert(handle.id(), from.clone());
            batch.templates.insert(
                handle.id(),
                PreparedJob { job: template, from: from.clone(), to: from, replay_index: None, partial_success: false },
            );
            batch.handles.insert(handle.id(), handle);
        }
        batch.timer = Some(timer);
        self.batches.insert(batch_id, batch);
    }

    /// Move a dropped payload into one destination folder.
    pub(in crate::shell::runtime) fn move_into(
        &mut self,
        app: &App,
        destination: PathBuf,
        payload: &crate::dnd::Payload,
    ) {
        self.drop_into(app, destination, payload, true);
    }

    /// Copy a dropped payload into one destination folder.
    pub(in crate::shell::runtime) fn copy_into(
        &mut self,
        app: &App,
        destination: PathBuf,
        payload: &crate::dnd::Payload,
    ) {
        self.drop_into(app, destination, payload, false);
    }

    /// Submit one self-drop as a move or a copy batch, after the shared guards.
    ///
    /// A move skips a source already directly in the destination and one that
    /// contains it: neither can land as a move, and both read as "already here"
    /// rather than as the ops ancestor failure. A copy keeps both, so a
    /// duplicate and a nested copy are still possible.
    fn drop_into(&mut self, app: &App, destination: PathBuf, payload: &crate::dnd::Payload, moving: bool) {
        let is_dir = sys::stat::lstat(&destination).is_ok_and(|stat| sys::stat::is_dir(&stat));
        if !is_dir {
            self.push_info(app, "Can't drop: the target is not a folder.");
            return;
        }
        let Some((home, data_home)) = self
            .places_environment
            .as_ref()
            .map(|environment| (environment.home().to_path_buf(), environment.data_home().to_path_buf()))
        else {
            self.push_error(app, "Couldn't move: the home folder is not set.");
            return;
        };
        let table = sys::mounts::MountTable::read().unwrap_or_default();
        if crate::fs::trash::is_in_trash_files(&home, &data_home, &table, &destination) {
            self.push_info(app, "Can't move into the Trash: choose a folder outside it.");
            return;
        }
        let mut entries = Vec::new();
        for from in payload.paths() {
            if moving
                && (from == destination
                    || from.parent() == Some(destination.as_path())
                    || crate::ops::is_within_or_equal(&from, &destination))
            {
                continue;
            }
            let Some(name) = from.file_name().map(ToOwned::to_owned) else {
                continue;
            };
            entries.push((from, destination.join(name)));
        }
        if entries.is_empty() {
            self.push_info(app, "Nothing to do: the selection is already in this folder.");
            return;
        }
        if moving {
            self.start_batch(
                app,
                "Moving",
                "Move",
                ProgressUnit::Members,
                true,
                destination,
                entries,
                BatchTag::default(),
            );
        } else {
            self.start_batch(
                app,
                "Copying",
                "Copy",
                ProgressUnit::Bytes,
                false,
                destination,
                entries,
                BatchTag::default(),
            );
        }
    }

    /// Submit one already-resolved drop as a copy batch.
    ///
    /// The staging directory, when there is one, moves into the batch so only
    /// its last settle removes it.
    pub(in crate::shell::runtime) fn drop_paths(
        &mut self,
        app: &App,
        destination: PathBuf,
        entries: Vec<(PathBuf, PathBuf)>,
        staging: Option<PathBuf>,
    ) {
        if entries.is_empty() {
            if let Some(staging) = staging {
                remove_staging(&staging);
            }
            return;
        }
        let prepared =
            entries.into_iter().map(|(from, to)| PreparedEntry { from, to, mode: EntryMode::Exact }).collect();
        let _ = self.submit_batch_inner(
            app,
            "Copying",
            "Drop",
            ProgressUnit::Bytes,
            false,
            destination,
            prepared,
            staging,
            BatchTag::default(),
        );
    }

    /// Sweep crash-orphaned temp and stage names from every open folder once.
    pub(in crate::shell::runtime) fn sweep_orphan_temps(&mut self) {
        let mut directories = Vec::new();
        for pane in &self.panes {
            for tab in pane.tabs.iter() {
                if let Location::Directory(path) = tab.browser().location()
                    && !directories.contains(path)
                {
                    directories.push(path.clone());
                }
            }
        }
        if directories.is_empty() {
            return;
        }
        let job = crate::ops::SweepTempsJob::new(directories);
        let _ = self.ops.submit(Job::SweepTemps(job), Priority::Backlog);
    }
}

impl ShellRuntime {
    pub(in crate::shell::runtime) fn operation_paths(&mut self, app: &App) -> Vec<PathBuf> {
        self.seed_file_focus_for_operation(app);
        let selected: Vec<PathBuf> = self.active_pane_mut().tabs.browser().selection().iter().cloned().collect();
        if !selected.is_empty() {
            return selected;
        }
        match self.active_pane_mut().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => vec![path.clone()],
            crate::browser::Focus::None => Vec::new(),
        }
    }

    fn seed_file_focus_for_operation(&mut self, app: &App) {
        if matches!(self.active_pane_mut().tabs.browser().focus(), crate::browser::Focus::None) {
            self.apply_browser_event(app, crate::browser::Event::FocusFirst);
        }
    }

    pub(in crate::shell::runtime) fn directory(&self) -> Option<PathBuf> {
        match self.active_pane().tabs.browser().location() {
            Location::Directory(path) => Some(path.clone()),
            Location::Recent | Location::Starred | Location::Archive { .. } => None,
        }
    }

    /// Refuse one mutating action inside an archive with one visible notice.
    ///
    /// This is the third read-only layer: the typed location has no writable
    /// path, member entries are synthetic and `ReadOnly`, and every mutating
    /// entry point asks here first.
    pub(in crate::shell::runtime) fn refuse_archive_write(&mut self, app: &App, action: &str) -> bool {
        if self.active_pane_mut().tabs.browser().location().is_archive().is_none() {
            return false;
        }
        crate::log::info("archive", &format!("write refused: {action}"));
        self.push_info(
            app,
            &format!(
                "Can't {}: archive items are read-only; extract the archive to change them.",
                action.to_lowercase()
            ),
        );
        true
    }

    /// Apply one interface style to the mounted stack and the card geometry.
    pub(in crate::shell::runtime) fn apply_toast_ui_style(&mut self, app: &App, ui_style: crate::config::UiStyle) {
        self.toasts.apply_ui_style(ui_style);
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let effects = self.notify.set_border(crate::shell::notify_view::toast_border(ui_style), &measure);
        self.apply_toast_effects(app, effects);
    }

    /// Push one Style B sentence at the given level.
    fn push_sentence(&mut self, app: &App, level: Level, text: &str, outcome: Option<DesktopOutcome>) {
        let (width, height) = app.size();
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let mut draft = ToastDraft::sentence(level, text);
        if let Some(outcome) = outcome {
            draft = draft.with_outcome(outcome);
        }
        let effects = self.notify.push(draft, width, height, &measure);
        self.apply_toast_effects(app, effects);
    }

    pub(in crate::shell::runtime) fn push_info(&mut self, app: &App, text: &str) {
        self.push_sentence(app, Level::Info, text, None);
    }

    pub(in crate::shell::runtime) fn push_error(&mut self, app: &App, text: &str) {
        self.push_sentence(app, Level::Error, text, Some(DesktopOutcome::Failed));
    }

    pub(in crate::shell::runtime) fn push_success(&mut self, app: &App, text: &str) {
        self.push_sentence(app, Level::Success, text, Some(DesktopOutcome::Done));
    }

    /// Push command output: the documented exception keeps the command label
    /// as a title and the output as its body.
    pub(in crate::shell::runtime) fn push_command_output(&mut self, app: &App, label: &str, output: &str) {
        let (width, height) = app.size();
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let effects = self.notify.push(ToastDraft::new(Level::Info, label, output), width, height, &measure);
        self.apply_toast_effects(app, effects);
    }
}
/// Name one destination folder only when every trashed path shares one root.
///
/// A selection spanning mount points lands in more than one trash root, so
/// there is no single folder to activate or report; the batch names none.
fn shared_trash_destination(data_home: &Path, batches: &[(crate::fs::trash::TrashRoot, PathBuf)]) -> PathBuf {
    let Some((first, _)) = batches.first() else {
        return data_home.join("Trash").join("files");
    };
    if batches.iter().all(|(root, _)| root.files == first.files) { first.files.clone() } else { PathBuf::new() }
}

#[cfg(test)]
mod tests {
    use super::shared_trash_destination;
    use crate::fs::trash::TrashRoot;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_multi_root_trash_batch_names_no_single_destination() {
        let data = Path::new("/data");
        let home = TrashRoot::home(data);
        let mount = TrashRoot { files: PathBuf::from("/mnt/usb/.Trash-1000/files"), info: PathBuf::new() };
        assert_eq!(
            shared_trash_destination(data, &[(home.clone(), PathBuf::from("/a"))]),
            home.files,
            "one root is the destination"
        );
        assert_eq!(
            shared_trash_destination(
                data,
                &[(home.clone(), PathBuf::from("/a")), (mount, PathBuf::from("/mnt/usb/b"))]
            ),
            PathBuf::new(),
            "two roots share no folder"
        );
    }
}
