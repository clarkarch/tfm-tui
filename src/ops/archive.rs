//! Archive jobs on the operation engine's pool: staged extraction and atomic
//! compression.
//!
//! ## States
//!
//! - `Extract`: the job stages the selected members into a private stage
//!   directory, or one file member into an exclusive temp sibling, then
//!   settles. The shell owns the landing batch and its conflict prompt.
//! - `Compress`: the job walks the selection, writes an exclusive temp
//!   sibling, syncs it, renames it, and syncs the directory, so the final
//!   archive appears atomically or not at all.
//!
//! ## Events
//!
//! Each job emits `Started`, coalesced `Progress`, `Landed` when a final name
//! appears (compression), and one `Settled`.
//!
//! ## Invariants
//!
//! - The UI thread never reads or writes archive bytes; both jobs run here.
//! - Cancel and pause are checked between members and between copy chunks.
//! - A failed or cancelled extraction removes its stage.
//! - A stage is private to one archive and one operation.
//! - Compression leaves no final archive until its temp is complete and
//!   synced.

use super::{EventSink, Fault, OpControls, OpEvent, OpId, ProgressUnit};
use crate::fs::archive::extract::{Stage, TempFile, check_free_space};
use crate::fs::archive::index::{ArchiveIdentity, ArchiveIndex};
use crate::fs::archive::member::{MemberChunk, Selection};
use crate::fs::archive::reader::{ArchiveError, open_archive};
use crate::fs::archive::write::write_archive;
use crate::fs::name;
use crate::sys::{dir, file};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// How many bytes between progress events.
const PROGRESS_STEP: u64 = 1 << 20;

/// One archive job.
#[derive(Debug, Clone)]
pub enum ArchiveJob {
    /// Extract one archive into a stage or temp.
    Extract(ExtractJob),
    /// Compress a selection into one archive.
    Compress(CompressJob),
}

impl ArchiveJob {
    /// The job id.
    #[must_use]
    pub fn id(&self) -> OpId {
        match self {
            Self::Extract(job) => job.id,
            Self::Compress(job) => job.id,
        }
    }

    /// Stamp the id the engine assigned.
    pub fn set_id(&mut self, id: OpId) {
        match self {
            Self::Extract(job) => job.id = id,
            Self::Compress(job) => job.id = id,
        }
    }
}

/// Which members one extraction streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractMembers {
    /// Every member of the archive.
    All,
    /// A directory subtree, without the directory row itself.
    Under(PathBuf),
    /// Exactly one member.
    One(PathBuf),
    /// An explicit deduped member set from one archive.
    Some(BTreeSet<PathBuf>),
}

/// One staged extraction.
#[derive(Debug, Clone)]
pub struct ExtractJob {
    /// The id stamped by the engine.
    pub id: OpId,
    /// The archive file.
    pub archive: PathBuf,
    /// The members to stream.
    pub members: ExtractMembers,
    /// The destination directory.
    pub destination: PathBuf,
}

/// One compression.
#[derive(Debug, Clone)]
pub struct CompressJob {
    /// The id stamped by the engine.
    pub id: OpId,
    /// The real source paths.
    pub sources: Vec<PathBuf>,
    /// The common parent, the archive root.
    pub root: PathBuf,
    /// The chosen format.
    pub format: crate::fs::archive::write::CompressChoice,
    /// The final archive path; it does not exist yet.
    pub output: PathBuf,
}

/// Run one archive job.
pub(super) fn run(sink: &EventSink, controls: &OpControls, job: &ArchiveJob) -> Result<(), Fault> {
    match job {
        ArchiveJob::Extract(job) => run_extract(sink, controls, job),
        ArchiveJob::Compress(job) => run_compress(sink, controls, job),
    }
}

/// The selection, strip prefix, expected bytes, and single-file landing for
/// one extraction.
fn plan(job: &ExtractJob, index: &ArchiveIndex) -> (Selection, PathBuf, u64, Option<PathBuf>) {
    let strip = match &job.members {
        ExtractMembers::All => PathBuf::new(),
        ExtractMembers::Under(prefix) => prefix.clone(),
        ExtractMembers::One(member) => member.parent().map_or_else(PathBuf::new, Path::to_path_buf),
        ExtractMembers::Some(members) => {
            let list: Vec<PathBuf> = members.iter().cloned().collect();
            crate::fs::archive::write::common_parent(&list)
        }
    };
    let mut expected = 0_u64;
    let mut paths = BTreeSet::new();
    let mut single_file = None;
    for (path, meta) in index.members() {
        let selected = match &job.members {
            ExtractMembers::All => true,
            ExtractMembers::Under(prefix) => path != prefix && path.starts_with(prefix),
            ExtractMembers::One(member) => {
                path == member || (meta.kind == crate::fs::archive::MemberKind::Directory && path.starts_with(member))
            }
            ExtractMembers::Some(members) => {
                members.contains(path)
                    || members.iter().any(|member| {
                        index
                            .members()
                            .find(|(candidate, _)| *candidate == member)
                            .is_some_and(|(_, root)| root.kind == crate::fs::archive::MemberKind::Directory)
                            && path.starts_with(member)
                    })
            }
        };
        if !selected {
            continue;
        }
        if meta.kind == crate::fs::archive::MemberKind::File {
            expected = expected.saturating_add(meta.size.unwrap_or(0));
        }
        if let ExtractMembers::One(member) = &job.members
            && path == member
            && meta.kind == crate::fs::archive::MemberKind::File
        {
            single_file = member.file_name().map(PathBuf::from);
        }
        paths.insert(path.clone());
    }
    match job.members {
        ExtractMembers::All => (Selection::All, strip, expected, single_file),
        ExtractMembers::Under(_) | ExtractMembers::One(_) | ExtractMembers::Some(_) => {
            (Selection::Only(paths), strip, expected, single_file)
        }
    }
}

fn run_extract(sink: &EventSink, controls: &OpControls, job: &ExtractJob) -> Result<(), Fault> {
    controls.checkpoint()?;
    let destination = crate::sys::stat::stat(&job.destination)?;
    if !crate::sys::stat::is_dir(&destination) {
        return Err(Fault::Failed(format!("{} is not a folder.", job.destination.display())));
    }
    let cancel = controls.cancel_flag();
    let file = crate::sys::path::canonicalize(&job.archive).unwrap_or_else(|_| job.archive.clone());
    // An exotic tar filter has no in-process codec, so its decompression is
    // external and everything after it is the ordinary tar path.
    if crate::fs::archive::format::is_exotic_tar(&file) {
        // Only decompression is external: the filter's stdout feeds the same
        // in-process tar walk and no-follow stage as every other format.
        let source =
            crate::fs::archive::external::open_exotic_tar(&file, controls.cancel_token()).map_err(archive_fault)?;
        check_free_space(&job.destination, 0).map_err(archive_fault)?;
        let stage = Stage::create(&file, &job.destination).map_err(archive_fault)?;
        return run_stage(sink, controls, job.id, stage, source, &Selection::All, PathBuf::new(), 0);
    }
    let metadata = crate::sys::stat::stat(&file)?;
    let identity = ArchiveIdentity {
        file: file.clone(),
        size: metadata.st_size.cast_unsigned(),
        modified: crate::sys::stat::modified_time(&metadata),
    };
    // The member table is built here, on the pool, never on the UI thread.
    let index = crate::fs::archive::index::build(&file, identity, cancel).map_err(archive_fault)?;
    let (selection, strip, expected, single_file) = plan(job, &index);
    if let ExtractMembers::One(member) = &job.members
        && !index.members().any(|(path, _)| path == member)
    {
        return Err(archive_fault(ArchiveError::NoSuchFolder));
    }
    check_free_space(&job.destination, expected).map_err(archive_fault)?;
    let source = open_archive(&file).map_err(archive_fault)?;
    if let Some(final_name) = single_file {
        return run_single_file(sink, controls, job, source, &selection, final_name, expected);
    }
    let stage = Stage::create(&file, &job.destination).map_err(archive_fault)?;
    run_stage(sink, controls, job.id, stage, source, &selection, strip, expected)
}

/// Stream one member into an exclusive temp sibling.
fn run_single_file(
    sink: &EventSink,
    controls: &OpControls,
    job: &ExtractJob,
    mut source: Box<dyn crate::fs::archive::reader::MemberSource>,
    selection: &Selection,
    final_name: PathBuf,
    expected: u64,
) -> Result<(), Fault> {
    let cancel = controls.cancel_flag();
    let temp_path = job.destination.join(name::temp_name(final_name.as_os_str(), std::process::id()));
    let mut temp = TempFile::create(&temp_path).map_err(archive_fault)?;
    let result = source.read_selected(selection, cancel, &mut |chunk| match chunk {
        MemberChunk::Member(entry) => {
            temp.member(entry);
            Ok(())
        }
        MemberChunk::Data(bytes) => {
            controls.checkpoint().map_err(|_| ArchiveError::Cancelled)?;
            temp.data(bytes)
        }
        MemberChunk::End => temp.end(),
    });
    let read = match result {
        Ok(read) => read,
        Err(error) => {
            temp.remove();
            return Err(archive_fault(error));
        }
    };
    progress(sink, job.id, read.bytes, expected);
    (sink)(OpEvent::Staged {
        id: job.id,
        stage: temp_path,
        final_path: Some(job.destination.join(final_name)),
        members: read.members,
        skipped: read.skipped,
    });
    Ok(())
}

/// Stream one source into a stage, then report the stage for landing.
fn run_stage(
    sink: &EventSink,
    controls: &OpControls,
    id: OpId,
    mut stage: Stage,
    mut source: Box<dyn crate::fs::archive::reader::MemberSource>,
    selection: &Selection,
    strip: PathBuf,
    expected: u64,
) -> Result<(), Fault> {
    stage.set_strip(strip);
    let cancel = controls.cancel_flag();
    let mut last = 0_u64;
    let result = source.read_selected(selection, cancel, &mut |chunk| match chunk {
        MemberChunk::Member(entry) => stage.member(entry),
        MemberChunk::Data(bytes) => {
            controls.checkpoint().map_err(|_| ArchiveError::Cancelled)?;
            stage.data(bytes)?;
            let now = stage.report().bytes;
            if now.saturating_sub(last) >= PROGRESS_STEP {
                last = now;
                progress(sink, id, now, expected);
            }
            Ok(())
        }
        MemberChunk::End => stage.end(),
    });
    if let Err(error) = result {
        stage.remove();
        return Err(archive_fault(error));
    }
    let stage_path = stage.path().to_path_buf();
    let report = stage.finish();
    progress(sink, id, report.bytes, expected);
    (sink)(OpEvent::Staged {
        id,
        stage: stage_path,
        final_path: None,
        members: report.members,
        skipped: report.skipped().saturating_add(report.failed),
    });
    Ok(())
}

fn run_compress(sink: &EventSink, controls: &OpControls, job: &CompressJob) -> Result<(), Fault> {
    let (parent, name) = super::split(&job.output)?;
    let parent_fd = dir::open_dir(&parent)?;
    controls.checkpoint()?;
    let temp = Path::new(&name::temp_name(name.as_os_str(), std::process::id())).to_path_buf();
    let cancel = controls.cancel_flag();
    let result = match job.format {
        crate::fs::archive::write::CompressChoice::InProcess(format) => {
            let mut last = 0_u64;
            write_archive(&parent_fd, &temp, &job.sources, &job.root, format, cancel, &mut |done, total| {
                controls.checkpoint().map_err(|_| ArchiveError::Cancelled)?;
                if done.saturating_sub(last) >= PROGRESS_STEP {
                    last = done;
                    progress(sink, job.id, done, total);
                }
                Ok(())
            })
            .map(|_| ())
        }
        crate::fs::archive::write::CompressChoice::External(filter) => {
            compress_external(&parent_fd, &parent, &temp, job, filter, cancel, sink)
        }
    };
    if let Err(error) = result {
        let _ = dir::remove_file_at(&parent_fd, &temp);
        return Err(archive_fault(error));
    }
    controls.checkpoint()?;
    if let Err(error) = dir::rename_noreplace_at(&parent_fd, &temp, &parent_fd, &name) {
        let _ = dir::remove_file_at(&parent_fd, &temp);
        return Err(Fault::from(error));
    }
    // The rename already published the archive. A failing directory sync is a
    // durability warning, not a lost result, so it settles `Partial` after the
    // landing is recorded instead of reporting the whole compression failed.
    let synced = file::fsync_dir(&parent_fd);
    if let Ok(identity) = super::identity_at(&parent_fd, &name) {
        (sink)(OpEvent::Landed { id: job.id, path: job.output.clone(), identity });
    }
    if let Err(error) = synced {
        return Err(Fault::Partial(format!(
            "{} was saved, but the folder could not be synced: {error}",
            job.output.display()
        )));
    }
    Ok(())
}

/// Write one exotic-filter tar into the claimed temp with one external process.
fn compress_external(
    parent_fd: &rustix::fd::OwnedFd,
    parent: &Path,
    temp: &Path,
    job: &CompressJob,
    filter: crate::fs::archive::external::ExternalFilter,
    cancel: &std::sync::atomic::AtomicBool,
    sink: &EventSink,
) -> Result<(), ArchiveError> {
    {
        // Claim the temp exclusively first; tar then writes into its own file.
        let _claimed = file::create_exclusive_at(parent_fd, temp).map_err(ArchiveError::Io)?;
    }
    let mut names: Vec<PathBuf> = job
        .sources
        .iter()
        .filter_map(|source| source.strip_prefix(&job.root).ok().map(Path::to_path_buf))
        .filter(|name| !name.as_os_str().is_empty())
        .collect();
    names.sort();
    let output = parent.join(temp);
    crate::fs::archive::external::create_tar(&output, &job.root, &names, filter, cancel)?;
    let fd = file::open_read(&output).map_err(ArchiveError::Io)?;
    file::fsync(&fd).map_err(ArchiveError::Io)?;
    let size = crate::sys::stat::stat(&output).map_or(0, |metadata| metadata.st_size.cast_unsigned());
    progress(sink, job.id, size, size);
    Ok(())
}

/// Emit one coalesced extraction or compression progress event.
fn progress(sink: &EventSink, id: OpId, done: u64, total: u64) {
    (sink)(OpEvent::Progress { id, copied: done, total, unit: ProgressUnit::Bytes });
}

/// The fault one archive error settles as, with the spec's honest message.
fn archive_fault(error: ArchiveError) -> Fault {
    match error {
        ArchiveError::Cancelled => Fault::Cancelled,
        ArchiveError::TooLarge => Fault::Failed("This archive is too large.".to_owned()),
        ArchiveError::Encrypted => Fault::Failed("This archive needs a password.".to_owned()),
        ArchiveError::Unsupported => Fault::Failed("This file type can't be opened.".to_owned()),
        ArchiveError::Corrupt => Fault::Failed("This archive is damaged or incomplete.".to_owned()),
        other => Fault::Failed(other.to_string()),
    }
}
