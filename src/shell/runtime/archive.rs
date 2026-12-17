//! Archive extraction and compression triggers, landing, and the format
//! picker glue.
//!
//! Extract and compress are two engine jobs: an extraction prelude stages its
//! members on the pool, then this module turns the stages into an ordinary
//! move batch so the same conflict prompt, progress toast, cancel, and undo
//! machinery as a drop applies. Compression has no conflict (the output name
//! is unique), so its job writes and lands the archive itself.
//!
//! ## States
//!
//! - `Idle`: no extraction prelude is staged.
//! - `Staging`: an extraction batch runs; its `Staged` events collect the
//!   stage directories and temp files.
//! - `Landing`: the staged entries move into the destination with
//!   [`super::notify_ops::LandingPolicy::Extracted`], so undo removes them.
//!
//! ## Invariants
//!
//! - Inside an archive the file-area menu stays disabled; `f7` is the
//!   single-member path and targets the archive file's real parent.
//! - Archive members are never compression sources.
//! - A stage is only handed to the landing batch after its extraction job
//!   settled successfully.
//! - Opening a member runs the same extraction prelude as `f7`, so the landing
//!   registers the same undo step.
//! - The UI thread reads stage directory names, never archive bytes.

use super::ShellRuntime;
use super::notify_ops::{BatchKind, BatchTag, ExtractBatch, StageSource};
use crate::dnd::{Payload, Target, protocol};
use crate::fs::archive::{is_archive_path, scheme, write};
use crate::notify::ProgressUnit;
use crate::ops::{ArchiveJob, CompressJob, ExtractJob, ExtractMembers, Job, OpId};
use crate::shell::dialog::Dialog;
use crate::shell::state::ShellEvent;
use crate::sys;
use opentui::prelude::{App, Cx};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

impl ShellRuntime {
    /// `f7`: extract the selected archives here, or one member from the open
    /// archive to the archive file's real parent.
    pub(super) fn extract_action(&mut self, cx: &mut Cx<'_>) {
        let app = cx.app();
        if let Some((archive_file, _)) = self.browser.location().is_archive() {
            let archive_file = archive_file.to_path_buf();
            let Some(member) = self.focused_member() else {
                self.push_info(app, "Nothing to extract", "Focus an item first.");
                return;
            };
            let destination = archive_file.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            self.start_extract_batch(app, vec![archive_file], destination, &ExtractMembers::One(member));
            return;
        }
        if self.operation_place() != super::notify_ops::OperationPlace::Real {
            self.push_info(app, "Can't extract here", "Open a folder first.");
            return;
        }
        let paths = self.operation_paths(app);
        let archives: Vec<PathBuf> = paths.iter().filter(|path| is_archive_path(path)).cloned().collect();
        if archives.is_empty() {
            self.push_info(app, "Nothing to extract", "Select an archive first.");
            return;
        }
        let skipped = paths.len().saturating_sub(archives.len());
        let Some(destination) = self.directory() else {
            self.push_info(app, "Can't extract here", "Open a folder first.");
            return;
        };
        self.start_extract_batch(app, archives, destination, &ExtractMembers::All);
        if skipped > 0 {
            self.push_info(
                app,
                &format!("Skipped {skipped} item{}", if skipped == 1 { "" } else { "s" }),
                "Only archives can be extracted.",
            );
        }
    }

    /// `f8`: choose a format, then compress the real selection into one archive.
    pub(super) fn compress_action(&mut self, cx: &mut Cx<'_>) {
        let app = cx.app();
        if self.browser.location().is_archive().is_some() {
            self.push_info(app, "Can't compress here", "Extract the archive first.");
            return;
        }
        if self.operation_place() != super::notify_ops::OperationPlace::Real {
            self.push_info(app, "Can't compress here", "Open a folder first.");
            return;
        }
        let sources: Vec<PathBuf> =
            self.operation_paths(app).into_iter().filter(|path| !scheme::is_archive_address(path)).collect();
        if sources.is_empty() {
            self.push_info(app, "Nothing to compress", "Select an item first.");
            return;
        }
        let dialog = Dialog::archive_format(sources, self.last_archive_format);
        for effect in self.state.transition(ShellEvent::OpenDialog(dialog)) {
            self.apply_effect(app, effect);
        }
    }

    /// The focused archive member's inner path.
    fn focused_member(&self) -> Option<PathBuf> {
        let path = match self.browser.focus() {
            crate::browser::Focus::Entry { path, .. } => path,
            crate::browser::Focus::None => return None,
        };
        if !path.as_os_str().as_encoded_bytes().starts_with(scheme::SCHEME.as_bytes()) {
            return None;
        }
        let text = path.to_str()?;
        let (_, inner) = scheme::parse(text).ok()?;
        Some(inner)
    }

    /// Submit one extraction prelude for the given archives.
    pub(super) fn start_extract_batch(
        &mut self,
        app: &App,
        archives: Vec<PathBuf>,
        destination: PathBuf,
        members: &ExtractMembers,
    ) {
        let jobs: Vec<(Job, PathBuf, PathBuf)> = archives
            .into_iter()
            .map(|archive| {
                let job = ExtractJob {
                    id: OpId::new(0),
                    archive: archive.clone(),
                    members: members.clone(),
                    destination: destination.clone(),
                };
                (Job::Archive(ArchiveJob::Extract(job)), archive, destination.clone())
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let batch_id = self.next_batch;
        self.start_job_batch(
            app,
            "Extracting",
            "Extract",
            ProgressUnit::Bytes,
            true,
            jobs,
            &[],
            false,
            false,
            BatchKind::User,
            true,
        );
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            batch.tag = BatchTag::extracted(Vec::new());
            batch.extract = Some(ExtractBatch { destination, sources: Vec::new(), members: 0, skipped: 0 });
        }
    }

    /// Extract dragged members, one reader pass per source archive.
    pub(super) fn extract_member_groups(&mut self, app: &App, destination: &Path, payload: &Payload) {
        for (archive, members) in payload.member_groups() {
            self.start_extract_batch(app, vec![archive], destination.to_path_buf(), &ExtractMembers::Some(members));
        }
    }

    /// Land the stages one finished extraction prelude reported.
    pub(super) fn begin_landing(&mut self, app: &App, extract: ExtractBatch) {
        let mut entries = Vec::new();
        let mut stages = Vec::new();
        for (stage, final_path) in extract.sources {
            if let Some(final_path) = final_path {
                entries.push((stage.clone(), final_path));
                stages.push(StageSource::Temp(stage));
                continue;
            }
            let Ok(directory) = sys::dir::open_dir(&stage) else {
                stages.push(StageSource::Stage(stage));
                continue;
            };
            let mut buffer = Vec::new();
            let mut names = Vec::new();
            if sys::dir::read_names(&directory, &mut buffer, &mut names).is_err() {
                stages.push(StageSource::Stage(stage));
                continue;
            }
            for entry in &names {
                let name = OsStr::from_bytes(entry.name().to_bytes());
                entries.push((stage.join(name), extract.destination.join(name)));
            }
            stages.push(StageSource::Stage(stage));
        }
        if entries.is_empty() {
            let _ = super::notify_ops::clean_stages(stages, false);
            self.push_info(app, "Nothing extracted", "The archive had no items.");
            return;
        }
        let mut tag = BatchTag::extracted(stages);
        if extract.skipped > 0 {
            tag.notes.push(format!("{} items skipped.", extract.skipped));
        }
        self.start_batch(app, "Extracting", "Extract", ProgressUnit::Members, true, extract.destination, entries, tag);
    }

    /// Start one compression batch and remember the format for the session.
    pub(super) fn start_compression(&mut self, app: &App, sources: Vec<PathBuf>, format: write::CompressChoice) {
        self.last_archive_format = format;
        let root = write::common_parent(&sources);
        let name = write::output_name_for(&sources, &root, format);
        let output = super::notify_ops::unique_path(&root.join(name), "archive");
        let job = CompressJob { id: OpId::new(0), sources, root, format, output: output.clone() };
        let batch_id = self.next_batch;
        self.start_job_batch(
            app,
            "Compressing",
            "Compress",
            ProgressUnit::Bytes,
            false,
            vec![(Job::Archive(ArchiveJob::Compress(job)), output.clone(), output)],
            &[],
            false,
            false,
            BatchKind::User,
            true,
        );
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            batch.tag = BatchTag::compressed();
        }
    }
}

/// Finish or refuse one self-drop whose payload carries archive members.
///
/// A member is extracted into a real directory only. Dropping it back inside
/// its archive, onto a member URI, or on the Trash is refused, and a mixed
/// payload never splits. Another application can never receive the member: the
/// serve path refuses the synthetic URI.
pub(super) fn member_self_drop(
    runtime: &mut ShellRuntime,
    app: &App,
    target: &Target,
    destination: &Path,
    payload: &Payload,
) {
    let real_dir = !scheme::is_archive_address(destination)
        && sys::stat::stat(destination).is_ok_and(|metadata| sys::stat::is_dir(&metadata));
    if !payload.all_members() || target.is_trash() || !real_dir {
        runtime.dnd.log("member self drop refused");
        runtime.push_info(app, "Can't drop here", "Drop archive items into a folder to extract them.");
        super::dnd::write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
        return;
    }
    runtime.dnd.log(&format!("member self drop into {}", destination.display()));
    super::dnd::write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
    runtime.extract_member_groups(app, destination, payload);
}

/// Refuse to hand one archive member to another application.
pub(super) fn refuse_member_serve(runtime: &mut ShellRuntime, app: &App, index: u32) {
    runtime.dnd.log(&format!("serve {index} is an archive member, refused"));
    runtime.push_info(app, "Can't drag out", "Extract the item first.");
    super::dnd::write_frame(runtime, app, &protocol::serve_error("EINVAL"), "serve member refused");
}
