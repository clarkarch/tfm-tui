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
use crate::sys::{dir, file, proc};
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
    // A selected directory stands for its whole subtree, so resolve every
    // selected directory root once instead of scanning the index per member.
    let dir_roots: BTreeSet<PathBuf> = match &job.members {
        ExtractMembers::Some(members) => members
            .iter()
            .filter(|member| {
                index.member(member).is_some_and(|meta| meta.kind == crate::fs::archive::MemberKind::Directory)
            })
            .cloned()
            .collect(),
        ExtractMembers::All | ExtractMembers::Under(_) | ExtractMembers::One(_) => BTreeSet::new(),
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
                members.contains(path) || path.ancestors().skip(1).any(|ancestor| dir_roots.contains(ancestor))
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
    let metadata = crate::sys::stat::stat(&file)?;
    let identity = ArchiveIdentity {
        file: file.clone(),
        size: metadata.st_size.cast_unsigned(),
        modified: crate::sys::stat::modified_time(&metadata),
    };
    // An exotic tar filter has no in-process codec, so its decompression is
    // external and everything after it is the ordinary tar path. Its stream is
    // indexed first so the same selection, strip, and size estimate apply.
    let exotic = crate::fs::archive::format::is_exotic_tar(&file);
    let index = if exotic {
        let mut source =
            crate::fs::archive::external::open_exotic_tar(&file, controls.cancel_token()).map_err(archive_fault)?;
        ArchiveIndex::from_source(file.clone(), identity.clone(), source.as_mut(), cancel).map_err(archive_fault)?
    } else {
        // The member table is built here, on the pool, never on the UI thread.
        crate::fs::archive::index::build(&file, identity.clone(), cancel).map_err(archive_fault)?
    };
    let (selection, strip, expected, single_file) = checked_plan(job, &index)?;
    check_free_space(&job.destination, expected).map_err(archive_fault)?;
    let source = if exotic {
        crate::fs::archive::external::open_exotic_tar(&file, controls.cancel_token()).map_err(archive_fault)?
    } else {
        open_archive(&file).map_err(archive_fault)?
    };
    // The archive is opened again by path: a file swapped since the index was
    // built would stream members the plan never saw.
    let reopened = crate::sys::stat::stat(&file)?;
    if !unchanged(&metadata, &reopened) {
        return Err(archive_fault(ArchiveError::SourceChanged));
    }
    if let Some(final_name) = single_file {
        return run_single_file(sink, controls, job, source, &selection, final_name, expected);
    }
    let stage = Stage::create(&file, &job.destination).map_err(archive_fault)?;
    run_stage(sink, controls, job.id, stage, source, &selection, strip, expected)
}

/// The plan for one extraction, refusing an exact member the archive lacks.
fn checked_plan(job: &ExtractJob, index: &ArchiveIndex) -> Result<(Selection, PathBuf, u64, Option<PathBuf>), Fault> {
    let planned = plan(job, index);
    if let ExtractMembers::One(member) = &job.members
        && !index.members().any(|(path, _)| path == member)
    {
        return Err(archive_fault(ArchiveError::NoSuchFolder));
    }
    Ok(planned)
}

/// Whether `after` still describes the archive `before` did.
///
/// The index is built from one open of the file and the member stream from
/// another, so the reopen is compared by identity, size, and modification time.
fn unchanged(before: &rustix::fs::Stat, after: &rustix::fs::Stat) -> bool {
    before.st_dev == after.st_dev
        && before.st_ino == after.st_ino
        && before.st_size == after.st_size
        && before.st_mtime == after.st_mtime
        && before.st_mtime_nsec == after.st_mtime_nsec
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
    let temp_path = job.destination.join(name::temp_name(final_name.as_os_str(), proc::pid()));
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
    let temp = Path::new(&name::temp_name(name.as_os_str(), proc::pid())).to_path_buf();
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
            compress_external(&parent_fd, &temp, job, filter, cancel, sink)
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

/// Prove `name` below `parent_fd` still names the file `fd` owns, returning the
/// opened metadata.
///
/// An exclusive claim and the later write are separate steps, so a swapped
/// name must be detected before the caller publishes anything.
fn verify_claimed(
    parent_fd: &rustix::fd::OwnedFd,
    name: &Path,
    fd: &rustix::fd::OwnedFd,
) -> Result<rustix::fs::Stat, ArchiveError> {
    let named = crate::sys::stat::stat_at(parent_fd, name).map_err(ArchiveError::Io)?;
    let opened = rustix::fs::fstat(fd).map_err(ArchiveError::Io)?;
    if named.st_dev != opened.st_dev || named.st_ino != opened.st_ino {
        return Err(ArchiveError::Io(rustix::io::Errno::EXIST));
    }
    Ok(opened)
}

/// Write one exotic-filter tar into the claimed temp with one external process.
fn compress_external(
    parent_fd: &rustix::fd::OwnedFd,
    temp: &Path,
    job: &CompressJob,
    filter: crate::fs::archive::external::ExternalFilter,
    cancel: &std::sync::atomic::AtomicBool,
    sink: &EventSink,
) -> Result<(), ArchiveError> {
    // Claim the temp once and write every byte through this descriptor; the
    // external tool streams to stdout, so no path is reopened for writing.
    let claimed = file::create_exclusive_at(parent_fd, temp).map_err(ArchiveError::Io)?;
    let mut names: Vec<PathBuf> = job
        .sources
        .iter()
        .filter_map(|source| source.strip_prefix(&job.root).ok().map(Path::to_path_buf))
        .filter(|name| !name.as_os_str().is_empty())
        .collect();
    names.sort();
    crate::fs::archive::external::create_tar(&claimed, &job.root, &names, filter, cancel)?;
    file::fsync(&claimed).map_err(ArchiveError::Io)?;
    // The name must still be the claimed inode before the caller publishes it.
    let opened = verify_claimed(parent_fd, temp, &claimed)?;
    let size = opened.st_size.cast_unsigned();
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

#[cfg(test)]
mod tests {
    use super::{ExtractJob, ExtractMembers, plan};
    use crate::fs::archive::MemberKind;
    use crate::fs::archive::index::{ArchiveIdentity, ArchiveIndex};
    use crate::fs::archive::member::Selection;
    use crate::fs::archive::reader::{ArchiveError, MemberSource, RawMember};
    use crate::ops::OpId;
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    struct Source(Vec<RawMember>);

    impl MemberSource for Source {
        fn for_each_member(
            &mut self,
            _cancel: &AtomicBool,
            sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
        ) -> Result<(), ArchiveError> {
            for member in self.0.drain(..) {
                sink(member)?;
            }
            Ok(())
        }
    }

    impl crate::fs::archive::member::MemberData for Source {
        fn read_selected(
            &mut self,
            _selection: &Selection,
            _cancel: &AtomicBool,
            _sink: &mut dyn FnMut(crate::fs::archive::member::MemberChunk<'_>) -> Result<(), ArchiveError>,
        ) -> Result<crate::fs::archive::member::ReadReport, ArchiveError> {
            Err(ArchiveError::Unsupported)
        }
    }

    fn index(names: &[(&str, MemberKind)]) -> ArchiveIndex {
        let members = names
            .iter()
            .map(|(name, kind)| RawMember {
                name: std::ffi::OsString::from(name),
                kind: *kind,
                size: Some(1),
                modified: None,
                mode: None,
            })
            .collect();
        let identity = ArchiveIdentity { file: PathBuf::from("/tmp/a.zip"), size: 1, modified: None };
        ArchiveIndex::from_source(PathBuf::from("/tmp/a.zip"), identity, &mut Source(members), &AtomicBool::new(false))
            .expect("the index builds")
    }

    fn job(members: ExtractMembers) -> ExtractJob {
        ExtractJob {
            id: OpId::new(1),
            archive: PathBuf::from("/tmp/a.zip"),
            members,
            destination: PathBuf::from("/tmp"),
        }
    }

    #[test]
    fn a_selected_directory_root_selects_its_subtree_once() {
        let index = index(&[
            ("dir", MemberKind::Directory),
            ("dir/a", MemberKind::File),
            ("dir/sub", MemberKind::Directory),
            ("dir/sub/b", MemberKind::File),
            ("other", MemberKind::File),
        ]);
        let wanted: BTreeSet<PathBuf> = [PathBuf::from("dir"), PathBuf::from("other")].into();

        let (selection, strip, expected, single) = plan(&job(ExtractMembers::Some(wanted)), &index);

        let Selection::Only(paths) = selection else {
            panic!("a finite member set is an explicit selection");
        };
        let expected_paths: BTreeSet<PathBuf> = [
            PathBuf::from("dir"),
            PathBuf::from("dir/a"),
            PathBuf::from("dir/sub"),
            PathBuf::from("dir/sub/b"),
            PathBuf::from("other"),
        ]
        .into();
        assert_eq!(paths, expected_paths, "the directory root selects its whole subtree");
        assert_eq!(strip, PathBuf::new(), "the common parent of the selected rows");
        assert_eq!(expected, 3, "every selected regular file counts its size");
        assert_eq!(single, None);
    }

    #[test]
    fn a_reopened_archive_must_still_be_the_indexed_one() {
        let root = std::env::temp_dir().join(format!("tfm-ops-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the temp tree");
        let path = root.join("a.zip");
        std::fs::write(&path, b"first").expect("the archive");
        let before = crate::sys::stat::stat(&path).expect("the stat");
        let same = crate::sys::stat::stat(&path).expect("the stat again");
        assert!(super::unchanged(&before, &same), "the same file is unchanged");

        std::fs::write(&path, b"a much longer second").expect("the rewrite");
        let after = crate::sys::stat::stat(&path).expect("the stat");
        assert!(!super::unchanged(&before, &after), "a rewritten archive is not the indexed one");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_exotic_tar_extracts_only_the_selection() {
        use crate::fs::archive::external::{self, ExternalFilter};
        use crate::ops::{EventSink, OpControls};
        use std::sync::{Arc, Mutex};

        if !ExternalFilter::Lz4.available() || !external::tar_available() {
            // The lz4 filter is a real external program; without it this path
            // cannot be exercised at all.
            return;
        }
        let root = std::env::temp_dir().join(format!("tfm-ops-exotic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("out")).expect("the destination");
        std::fs::create_dir_all(root.join("payload/dir")).expect("the tree");
        std::fs::write(root.join("payload/dir/a.txt"), b"a").expect("the file");
        std::fs::write(root.join("payload/other.txt"), b"other").expect("the file");
        let parent = crate::sys::dir::open_dir(&root).expect("the parent");
        let claimed =
            crate::sys::file::create_exclusive_at(&parent, std::path::Path::new("a.tar.lz4")).expect("the claim");
        external::create_tar(
            &claimed,
            &root.join("payload"),
            &[PathBuf::from("dir"), PathBuf::from("other.txt")],
            ExternalFilter::Lz4,
            &AtomicBool::new(false),
        )
        .expect("the exotic tar");
        drop(claimed);

        let stages = Arc::new(Mutex::new(Vec::new()));
        let collected = Arc::clone(&stages);
        let sink: EventSink = Arc::new(move |event| {
            if let crate::ops::OpEvent::Staged { stage, .. } = event {
                collected.lock().expect("the stage list").push(stage);
            }
        });
        let job = ExtractJob {
            id: OpId::new(1),
            archive: root.join("a.tar.lz4"),
            members: ExtractMembers::Under(PathBuf::from("dir")),
            destination: root.join("out"),
        };

        super::run_extract(&sink, &OpControls::new(), &job).expect("the extraction");

        let stage = stages.lock().expect("the stage list").first().cloned().expect("one stage");
        assert!(stage.join("a.txt").is_file(), "the selected member lands");
        assert!(!stage.join("other.txt").exists(), "an unselected member is never extracted");
        let _ = std::fs::remove_dir_all(&stage);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_temp_name_swapped_after_its_claim_is_not_the_claimed_file() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("tfm-ops-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the temp tree");
        let parent = crate::sys::dir::open_dir(&root).expect("the parent");
        let name = PathBuf::from("temp.tar");
        let claimed = crate::sys::file::create_exclusive_at(&parent, &name).expect("the claim");
        assert!(super::verify_claimed(&parent, &name, &claimed).is_ok(), "the fresh claim matches");

        std::fs::rename(root.join(&name), root.join("moved")).expect("the move");
        symlink(root.join("outside"), root.join(&name)).expect("the link");
        assert!(super::verify_claimed(&parent, &name, &claimed).is_err(), "a swapped name is refused");

        std::fs::remove_dir_all(&root).expect("the cleanup");
    }
}
