//! Elevated job execution through the sudo runner.
//!
//! ## States
//!
//! An elevated job runs as a short sequence of child commands; each command is
//! `Finished`, `Cancelled`, `TimedOut`, or failed with a typed [`OpFailure`].
//!
//! ## Events
//!
//! Each `run_*` function performs its one prepared operation under
//! [`super::Elevation::Sudo`], emits the same [`OpEvent`]s as the native path,
//! and returns a [`Fault`] the engine maps to an [`Outcome`].
//!
//! ## Invariants
//!
//! - The job specification is never mutated by a retry.
//! - A privileged copy stages in a sibling temp and removes the temp after.
//! - A cross-device move copies first and keeps the source on failure; a failed
//!   source removal is a partial whose remaining work is only source removal.
//! - Identities come from the root stat helper when the user cannot stat.
//! - Every child is cancelled and reaped by the shared runner.

use super::{
    Conflict, CopyJob, CreateJob, CreateKind, DeleteForeverJob, DeleteJob, Elevation, EmptyTrashJob, Fault, Guard,
    Landing, MoveJob, OpControls, OpEvent, OpFailure, PartialFailure, ProgressUnit, Remaining, RestoreJob, TrashJob,
    split,
};
use crate::fs::trash::{self, TrashRoot};
use crate::sudo::helper::{self, RootStat};
use crate::sudo::runner::{self, JOB_DEADLINE, RunOutput};
use crate::sudo::{
    copy_argv, copy_follow_argv, create_file_argv, first_stderr_line, mkdir_argv, mkdir_parents_argv,
    move_noreplace_argv, remove_argv, stat_helper_argv,
};
use crate::sys::{dir, proc, stat};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn failure(operation: &str, output: &RunOutput) -> Fault {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let failure = crate::sudo::failure_from_stderr(operation, &stderr);
    if failure.is_privilege() {
        Fault::Failed(failure)
    } else if let Some(line) = first_stderr_line(&stderr) {
        Fault::Failed(OpFailure::Message(line))
    } else if let Some(code) = output.code {
        Fault::Failed(OpFailure::Message(format!("Stopped with exit {code}.")))
    } else {
        Fault::Failed(failure)
    }
}

fn run_sudo(argv: &[OsString], controls: &OpControls, deadline: Duration) -> Result<RunOutput, Fault> {
    let output = runner::run(argv, None, deadline, Some(controls.cancel_flag()));
    let output = match output {
        Ok(output) => output,
        Err(runner::RunError::Unavailable) => return Err(Fault::message("sudo isn't available.")),
        Err(runner::RunError::Io(reason)) => return Err(Fault::message(reason)),
    };
    if output.cancelled {
        return Err(Fault::Cancelled);
    }
    if output.timed_out {
        return Err(Fault::TimedOut);
    }
    if output.success { Ok(output) } else { Err(failure("sudo", &output)) }
}

fn current_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Reads one identity and mode, preferring a direct stat and falling back to
/// the root helper when the parent directory is not searchable by the user.
fn root_stat_checked(path: &Path, controls: &OpControls) -> Result<RootStat, Fault> {
    if let Ok(identity) = stat::identity_path(path)
        && let Ok(metadata) = stat::lstat(path)
    {
        return Ok(RootStat { identity, mode: metadata.st_mode & 0o7777 });
    }
    let exe = current_exe().ok_or_else(|| Fault::message("Couldn't find the helper executable."))?;
    let output = run_sudo(&stat_helper_argv(&exe, path), controls, Duration::from_secs(10))?;
    helper::parse_stat(&output.stdout)
        .ok_or_else(|| Fault::message(format!("Couldn't read the identity of {}.", path.display())))
}

fn root_stat(path: &Path, controls: &OpControls) -> Option<RootStat> {
    root_stat_checked(path, controls).ok()
}

/// Whether a root-helper failure means the path is genuinely absent.
fn is_absent_failure(failure: &OpFailure) -> bool {
    let text = failure.text().to_ascii_lowercase();
    text.contains("no such file") || text.contains("not a directory")
}

fn path_exists(path: &Path, controls: &OpControls) -> Result<bool, Fault> {
    match stat::lstat(path) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(false),
        Err(Errno::ACCESS | Errno::PERM) => match root_stat_checked(path, controls) {
            Ok(_) => Ok(true),
            Err(Fault::Failed(failure)) if is_absent_failure(&failure) => Ok(false),
            Err(error) => Err(error),
        },
        Err(error) => Err(Fault::from(error)),
    }
}

fn unique_privileged_name(parent: &Path, base: &OsStr, controls: &OpControls) -> Result<OsString, Fault> {
    let candidate = parent.join(base);
    if !path_exists(&candidate, controls)? {
        return Ok(base.to_os_string());
    }
    for attempt in 1..=10_000_u32 {
        let name = crate::fs::name::copy_name(base, attempt);
        if !path_exists(&parent.join(&name), controls)? {
            return Ok(name);
        }
    }
    Err(Fault::message(format!("No free name for {}.", base.to_string_lossy())))
}

fn emit_landed(sink: &super::EventSink, job_id: super::OpId, path: PathBuf, controls: &OpControls) {
    if let Some(stat) = root_stat(&path, controls) {
        (sink)(OpEvent::Landed { id: job_id, path, identity: stat.identity });
    }
}

fn emit_members(sink: &super::EventSink, job_id: super::OpId, done: u64, total: u64) {
    (sink)(OpEvent::Progress { id: job_id, copied: done, total, unit: ProgressUnit::Members });
}

fn guard_matches(path: &Path, guard: Guard, controls: &OpControls) -> Result<(), Fault> {
    let Guard::Same(expected) = guard else {
        return Ok(());
    };
    match stat::identity_path(path) {
        Ok(identity) if expected.matches_id(&identity) => Ok(()),
        Ok(_) => Err(Fault::Skipped),
        Err(_) => match root_stat(path, controls) {
            Some(stat) if expected.matches_id(&stat.identity) => Ok(()),
            Some(_) => Err(Fault::Skipped),
            None => Err(Fault::Skipped),
        },
    }
}

fn cleanup(path: &Path, controls: &OpControls) {
    // A cancelled job still removes its private temp, so the cleanup does not
    // observe the job's cancel flag.
    let _ = controls;
    let _ = runner::run(&remove_argv(path), None, Duration::from_secs(30), None);
}

/// Stashes a privileged replacement victim in the user's Trash before landing.
fn stash_victim(
    victim: &Path,
    original: &Path,
    base: &OsStr,
    root: &TrashRoot,
    sink: &super::EventSink,
    job_id: super::OpId,
    controls: &OpControls,
) -> Result<(), Fault> {
    root.ensure().map_err(Fault::from)?;
    let claim = trash::claim(root, original, base).map_err(Fault::from)?;
    let trashed = root.files.join(&claim.files_name);
    let before = match root_stat_checked(victim, controls) {
        Ok(stat) => stat,
        Err(error) => {
            let _ = trash::remove_info(root, &claim.files_name);
            return Err(error);
        }
    };
    if let Err(error) = run_sudo(&move_noreplace_argv(victim, &trashed), controls, JOB_DEADLINE) {
        let _ = trash::remove_info(root, &claim.files_name);
        return Err(error);
    }
    let moved = root_stat_checked(&trashed, controls).ok();
    let victim_present = path_exists(victim, controls).unwrap_or(true);
    let same_object = moved.is_some_and(|moved| {
        moved.identity.device != before.identity.device || moved.identity.matches_id(&before.identity)
    });
    if victim_present || !same_object {
        let _ = trash::remove_info(root, &claim.files_name);
        return Err(Fault::message(format!("That name is taken: {}", trashed.display())));
    }
    (sink)(OpEvent::VictimStashed { id: job_id, original: original.to_path_buf(), trashed });
    Ok(())
}

/// Copies one source through a sibling stage and lands it at the final name.
fn stage_copy(
    source: &Path,
    dst_parent: &Path,
    final_name: &OsStr,
    controls: &OpControls,
    follow: bool,
) -> Result<PathBuf, Fault> {
    let final_path = dst_parent.join(final_name);
    let temp = dst_parent.join(crate::fs::name::temp_name(final_name, proc::pid()));
    if let Err(error) = run_sudo(&mkdir_argv(&temp), controls, JOB_DEADLINE) {
        cleanup(&temp, controls);
        return Err(error);
    }
    let staged = temp.join(final_name);
    let copy = if follow { copy_follow_argv(source, &staged) } else { copy_argv(source, &staged) };
    if let Err(error) = run_sudo(&copy, controls, JOB_DEADLINE) {
        cleanup(&temp, controls);
        return Err(error);
    }
    let staged_stat = match root_stat_checked(&staged, controls) {
        Ok(stat) => stat,
        Err(error) => {
            cleanup(&temp, controls);
            return Err(error);
        }
    };
    if let Err(error) = run_sudo(&move_noreplace_argv(&staged, &final_path), controls, JOB_DEADLINE) {
        cleanup(&temp, controls);
        return Err(error);
    }
    // `mv -nT` reports success even when a racing writer took the target and
    // the staged entry stayed behind. Prove the staged identity really landed
    // before the caller ever removes the source.
    let landed = root_stat_checked(&final_path, controls).ok();
    let staged_present = path_exists(&staged, controls).unwrap_or(true);
    let landed_ok = landed.is_some_and(|landed| landed.identity.matches_id(&staged_stat.identity));
    if staged_present || !landed_ok {
        cleanup(&temp, controls);
        return Err(Fault::message(format!("That name is taken: {}", final_path.display())));
    }
    cleanup(&temp, controls);
    Ok(final_path)
}

/// Moves one source on one device and proves the source name vanished and the
/// destination carries the source identity.
fn move_same_device(source: &Path, target: &Path, controls: &OpControls) -> Result<(), Fault> {
    let before = root_stat_checked(source, controls)?;
    run_sudo(&move_noreplace_argv(source, target), controls, JOB_DEADLINE)?;
    let swapped = path_exists(source, controls).unwrap_or(true);
    let landed = root_stat_checked(target, controls).ok();
    if swapped || !landed.is_some_and(|landed| landed.identity.matches_id(&before.identity)) {
        return Err(Fault::message(format!("That name is taken: {}", target.display())));
    }
    Ok(())
}

/// Prepares one chosen destination against an existing name or replacement.
fn prepare_destination(
    sink: &super::EventSink,
    id: super::OpId,
    controls: &OpControls,
    final_path: &Path,
    original: &Path,
    base: &OsStr,
    conflict: Conflict,
    trash_root: Option<&TrashRoot>,
) -> Result<(), Fault> {
    if !path_exists(final_path, controls)? {
        return Ok(());
    }
    match conflict {
        Conflict::Fail => Err(Fault::message(format!("That name is taken: {}", final_path.display()))),
        Conflict::Replace => {
            let Some(root) = trash_root else {
                return Err(Fault::message("No Trash is available to replace it."));
            };
            stash_victim(final_path, original, base, root, sink, id, controls)
        }
    }
}

/// Runs one copy with sudo.
pub(super) fn run_copy(sink: &super::EventSink, controls: &OpControls, job: &CopyJob) -> Result<(), Fault> {
    let (dst_parent, dst_name) = split(&job.to)?;
    let Some(base) = dst_name.file_name() else {
        return Err(Fault::message(format!("The destination has no name: {}", dst_name.display())));
    };
    controls.checkpoint()?;
    guard_matches(&job.from, job.guard, controls)?;
    let source_is_dir = if job.follow {
        stat::stat(&job.from).is_ok_and(|metadata| stat::is_dir(&metadata))
    } else {
        stat::lstat(&job.from).is_ok_and(|metadata| stat::is_dir(&metadata))
    };
    if source_is_dir {
        super::refuse_descendant(&job.from, &job.to)?;
    }
    let final_name = match job.landing {
        Landing::Unique => unique_privileged_name(&dst_parent, base, controls)?,
        Landing::Exact => base.to_os_string(),
    };
    let final_path = dst_parent.join(&final_name);
    prepare_destination(sink, job.id, controls, &final_path, &job.to, base, job.conflict, job.trash_root.as_ref())?;
    let final_path = stage_copy(&job.from, &dst_parent, &final_name, controls, job.follow)?;
    emit_landed(sink, job.id, final_path, controls);
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Runs one move with sudo.
pub(super) fn run_move(sink: &super::EventSink, controls: &OpControls, job: &MoveJob) -> Result<(), Fault> {
    controls.checkpoint()?;
    guard_matches(&job.from, job.guard, controls)?;
    if job.from == job.to {
        if !path_exists(&job.from, controls)? {
            return Err(Fault::message(format!("The source is missing: {}", job.from.display())));
        }
        emit_landed(sink, job.id, job.to.clone(), controls);
        emit_members(sink, job.id, 1, 1);
        return Ok(());
    }
    let (dst_parent, dst_name) = split(&job.to)?;
    let Some(base) = dst_name.file_name() else {
        return Err(Fault::message(format!("The destination has no name: {}", dst_name.display())));
    };
    let final_name = match job.landing {
        Landing::Unique => unique_privileged_name(&dst_parent, base, controls)?,
        Landing::Exact => base.to_os_string(),
    };
    let final_path = dst_parent.join(&final_name);
    // Re-prove the source guard right before the first destination mutation.
    guard_matches(&job.from, job.guard, controls)?;
    prepare_destination(sink, job.id, controls, &final_path, &job.to, base, job.conflict, job.trash_root.as_ref())?;
    let across_devices = cross_device(&job.from, &dst_parent, controls)?;
    if !across_devices {
        guard_matches(&job.from, job.guard, controls)?;
        move_same_device(&job.from, &final_path, controls)?;
        emit_landed(sink, job.id, final_path, controls);
        emit_members(sink, job.id, 1, 1);
        return Ok(());
    }
    let final_path = stage_copy(&job.from, &dst_parent, &final_name, controls, job.follow)?;
    emit_landed(sink, job.id, final_path.clone(), controls);
    if controls.cancelled() {
        return Ok(());
    }
    guard_matches(&job.from, job.guard, controls).map_err(|error| match error {
        Fault::Skipped => Fault::partial(format!("{} landed; the source changed and was kept.", final_path.display())),
        other => other,
    })?;
    if let Err(error) = run_sudo(&remove_argv(&job.from), controls, JOB_DEADLINE) {
        if matches!(error, Fault::Cancelled | Fault::TimedOut) {
            return Err(error);
        }
        let cause = match error {
            Fault::Failed(failure) if failure.is_privilege() => failure,
            other => OpFailure::Message(match other {
                Fault::Failed(failure) => failure.text(),
                Fault::Partial(partial) => partial.message,
                _ => "couldn't remove the source".to_owned(),
            }),
        };
        let summary = format!("{} stays; couldn't remove the source: {cause}", final_path.display());
        let remaining = if cause.is_privilege() { Remaining::SourceRemoval } else { Remaining::None };
        return Err(Fault::Partial(Box::new(PartialFailure::from_failure(summary, cause, remaining))));
    }
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Whether root-visible device ids prove source and destination parent differ.
fn cross_device(source: &Path, destination_parent: &Path, controls: &OpControls) -> Result<bool, Fault> {
    let source_dev = root_stat_checked(source, controls)?.identity.device;
    let dest_dev = root_stat_checked(destination_parent, controls)?.identity.device;
    Ok(source_dev != dest_dev)
}

/// Runs one Trash move with sudo.
pub(super) fn run_trash(sink: &super::EventSink, controls: &OpControls, job: &TrashJob) -> Result<(), Fault> {
    guard_matches(&job.path, job.guard, controls)?;
    job.root.ensure().map_err(Fault::from)?;
    let Some(name) = job.path.file_name() else {
        return Err(Fault::message(format!("The path has no name: {}", job.path.display())));
    };
    let claim = trash::claim(&job.root, &job.path, name).map_err(Fault::from)?;
    let target = job.root.files.join(&claim.files_name);
    let mut move_job = MoveJob::new(job.path.clone(), target.clone(), false, Landing::Exact, Conflict::Fail);
    move_job.id = job.id;
    move_job.guard = job.guard;
    move_job.elevation = Elevation::Sudo;
    let target_present = || path_exists(&target, controls).unwrap_or(true);
    match run_move(sink, controls, &move_job) {
        Ok(()) => {
            emit_members(sink, job.id, 1, 1);
            Ok(())
        }
        Err(Fault::Failed(failure)) if target_present() => {
            let summary = format!("{} stays in Trash; couldn't remove the source: {failure}", target.display());
            let remaining = if failure.is_privilege() { Remaining::SourceRemoval } else { Remaining::None };
            Err(Fault::Partial(Box::new(PartialFailure::from_failure(summary, failure, remaining))))
        }
        Err(Fault::Partial(partial)) if target_present() => Err(Fault::Partial(Box::new(PartialFailure {
            message: format!("{} stays in Trash; couldn't remove the source: {}", target.display(), partial.message),
            ..*partial
        }))),
        Err(Fault::Cancelled) => {
            // A landed target is still restorable; its info must survive a
            // cancel that only stopped the source removal.
            if !target_present() {
                let _ = trash::remove_info(&job.root, &claim.files_name);
            }
            Err(Fault::Cancelled)
        }
        Err(error) => {
            if !target_present() {
                let _ = trash::remove_info(&job.root, &claim.files_name);
            }
            Err(error)
        }
    }
}

/// Runs one restore with sudo.
pub(super) fn run_restore(sink: &super::EventSink, controls: &OpControls, job: &RestoreJob) -> Result<(), Fault> {
    let files = dir::open_dir(&job.root.files).map_err(Fault::from)?;
    if let Guard::Same(expected) = job.guard {
        let identity = stat::identity_at(&files, &job.files_name).map_err(Fault::from)?;
        if !expected.matches_id(&identity) {
            return Err(Fault::Skipped);
        }
    }
    let info = trash::read_info(&job.root, job.files_name.as_os_str()).map_err(Fault::from)?;
    let original = info.original().map_err(|()| Fault::message("The Trash record is damaged."))?;
    let (parent_path, name) = split(&original)?;
    let source = job.root.files.join(&job.files_name);
    if stat::lstat(&source).is_ok_and(|metadata| stat::is_dir(&metadata)) {
        let target = parent_path.join(&name);
        super::refuse_descendant(&source, &target)?;
    }
    run_sudo(&mkdir_parents_argv(&parent_path), controls, JOB_DEADLINE)?;
    let mut move_job = MoveJob::new(source, original.clone(), false, Landing::Unique, Conflict::Fail);
    move_job.id = job.id;
    move_job.guard = job.guard;
    move_job.elevation = Elevation::Sudo;
    run_move(sink, controls, &move_job)?;
    let info_cleanup = trash::remove_info(&job.root, job.files_name.as_os_str());
    emit_members(sink, job.id, 1, 1);
    match info_cleanup {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => {
            Err(Fault::partial(format!("Restored {}, but its Trash info stayed: {error}", original.display())))
        }
    }
}

/// Runs one create with sudo.
pub(super) fn run_create(sink: &super::EventSink, controls: &OpControls, job: &CreateJob) -> Result<(), Fault> {
    controls.checkpoint()?;
    if path_exists(&job.path, controls)? {
        return Err(Fault::message(format!("That name is taken: {}", job.path.display())));
    }
    match job.kind {
        CreateKind::Folder => run_sudo(&mkdir_argv(&job.path), controls, JOB_DEADLINE)?,
        CreateKind::File => run_sudo(&create_file_argv(&job.path), controls, JOB_DEADLINE)?,
    };
    emit_landed(sink, job.id, job.path.clone(), controls);
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Runs one recursive delete with sudo.
pub(super) fn run_delete(sink: &super::EventSink, controls: &OpControls, job: &DeleteJob) -> Result<(), Fault> {
    guard_matches(&job.path, job.guard, controls)?;
    controls.checkpoint()?;
    run_sudo(&remove_argv(&job.path), controls, JOB_DEADLINE)?;
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Runs one permanent delete with sudo.
pub(super) fn run_delete_forever(
    sink: &super::EventSink,
    controls: &OpControls,
    job: &DeleteForeverJob,
) -> Result<(), Fault> {
    guard_matches(&job.path, job.guard, controls)?;
    controls.checkpoint()?;
    run_sudo(&remove_argv(&job.path), controls, JOB_DEADLINE)?;
    if let Some(info) = &job.info
        && let Err(error) = run_sudo(&remove_argv(info), controls, JOB_DEADLINE)
    {
        emit_members(sink, job.id, 1, 1);
        let reason = match error {
            Fault::Failed(failure) => failure.text(),
            Fault::Partial(partial) => partial.message,
            Fault::Cancelled => "cancelled".to_owned(),
            Fault::TimedOut => "timed out".to_owned(),
            Fault::Skipped => "skipped".to_owned(),
        };
        return Err(Fault::partial(format!("Deleted, but the Trash info stayed: {reason}")));
    }
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Records one remote child failure, keeping timeout distinct from a plain
/// error so an all-timeout empty still settles `TimedOut`.
fn record_empty_failure(first: &mut Option<OpFailure>, error: Fault, timed_out: &mut bool) -> Result<(), Fault> {
    match error {
        Fault::Cancelled => Err(Fault::Cancelled),
        Fault::TimedOut => {
            *timed_out = true;
            first.get_or_insert_with(|| OpFailure::Message("It took too long and was stopped.".to_owned()));
            Ok(())
        }
        Fault::Failed(failure) => {
            first.get_or_insert(failure);
            Ok(())
        }
        Fault::Partial(partial) => {
            first.get_or_insert(partial.failure);
            Ok(())
        }
        Fault::Skipped => Ok(()),
    }
}

/// Runs one empty-trash with sudo.
pub(super) fn run_empty_trash(
    sink: &super::EventSink,
    controls: &OpControls,
    job: &EmptyTrashJob,
) -> Result<(), Fault> {
    let mut removed = 0_u64;
    let mut first_error: Option<OpFailure> = None;
    let mut timed_out = false;
    for root in &job.roots {
        controls.checkpoint()?;
        if let Err(error) = root.ensure() {
            first_error.get_or_insert_with(|| OpFailure::Message(format!("{}: {error}", root.files.display())));
            continue;
        }
        let files = match dir::open_dir(&root.files) {
            Ok(files) => files,
            Err(error) => {
                first_error.get_or_insert_with(|| OpFailure::Message(format!("{}: {error}", root.files.display())));
                continue;
            }
        };
        let mut buffer = Vec::new();
        let mut names = Vec::new();
        if let Err(error) = dir::read_names(&files, &mut buffer, &mut names) {
            first_error.get_or_insert_with(|| OpFailure::Message(format!("{}: {error}", root.files.display())));
        } else {
            for name in &names {
                controls.checkpoint()?;
                let path = root.files.join(Path::new(OsStr::from_bytes(name.name().to_bytes())));
                match run_sudo(&remove_argv(&path), controls, JOB_DEADLINE) {
                    Ok(_) => {
                        removed = removed.saturating_add(1);
                        emit_members(sink, job.id, removed, 0);
                    }
                    Err(error) => record_empty_failure(&mut first_error, error, &mut timed_out)?,
                }
            }
        }
        let info = match dir::open_dir(&root.info) {
            Ok(info) => info,
            Err(error) => {
                first_error.get_or_insert_with(|| OpFailure::Message(format!("{}: {error}", root.info.display())));
                continue;
            }
        };
        let mut info_buffer = Vec::new();
        let mut info_names = Vec::new();
        if let Err(error) = dir::read_names(&info, &mut info_buffer, &mut info_names) {
            first_error.get_or_insert_with(|| OpFailure::Message(format!("{}: {error}", root.info.display())));
            continue;
        }
        for entry in &info_names {
            controls.checkpoint()?;
            let bytes = entry.name().to_bytes();
            let Some(stem) = bytes.strip_suffix(b".trashinfo") else {
                continue;
            };
            let sibling = root.files.join(Path::new(OsStr::from_bytes(stem)));
            match path_exists(&sibling, controls) {
                Ok(false) => {}
                Ok(true) => continue,
                Err(error) => {
                    if let Fault::Cancelled = error {
                        return Err(Fault::Cancelled);
                    }
                    if let Fault::Failed(failure) = error {
                        first_error.get_or_insert(failure);
                    } else {
                        first_error
                            .get_or_insert_with(|| OpFailure::Message("Couldn't check a Trash entry.".to_owned()));
                    }
                    continue;
                }
            }
            let path = root.info.join(Path::new(OsStr::from_bytes(bytes)));
            match run_sudo(&remove_argv(&path), controls, JOB_DEADLINE) {
                Ok(_) => {
                    removed = removed.saturating_add(1);
                    emit_members(sink, job.id, removed, 0);
                }
                Err(error) => record_empty_failure(&mut first_error, error, &mut timed_out)?,
            }
        }
    }
    match first_error {
        Some(failure) if removed == 0 && timed_out && failure.text() == "It took too long and was stopped." => {
            Err(Fault::TimedOut)
        }
        Some(failure) if removed == 0 => Err(Fault::Failed(failure)),
        Some(failure) => Err(Fault::Partial(Box::new(PartialFailure::from_failure(
            format!("Removed {removed} items. {}", failure.text()),
            failure,
            Remaining::None,
        )))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Conflict, CopyJob, CreateJob, CreateKind, DeleteJob, Elevation, Engine, EventSink, Job, Landing, MoveJob,
        OpEvent, Outcome, Remaining,
    };
    use crate::sudo::auth::ValidateOutcome;
    use crate::sudo::runner::validate_password;
    use crate::work::Priority;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct FakeSudo {
        _guard: std::sync::MutexGuard<'static, ()>,
        original_path: Option<std::ffi::OsString>,
        log: PathBuf,
        stdin: PathBuf,
        root: PathBuf,
    }

    impl FakeSudo {
        fn new(label: &str) -> Self {
            let guard = ENV.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let root = std::env::temp_dir().join(format!("tfm-sudo-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("the fake sudo root");
            let script = root.join("sudo");
            let log = root.join("log");
            let stdin = root.join("stdin");
            std::fs::write(
                &script,
                "#!/bin/sh\n\
                 printf '%s\\n' \"$*\" >> \"$TFM_SUDO_LOG\"\n\
                 if [ \"$1\" = \"-S\" ] && [ \"$2\" = \"-v\" ]; then\n\
                   IFS= read -r pass\n\
                   printf '%s' \"$pass\" >> \"$TFM_SUDO_STDIN\"\n\
                   if [ \"$pass\" = \"$TFM_SUDO_PASSWORD\" ]; then\n\
                     exit 0\n\
                   fi\n\
                   echo 'sudo: 1 incorrect password attempt' >&2\n\
                   exit 1\n\
                 fi\n\
                 case \"$1\" in -n) shift;; esac\n\
                 if [ \"${TFM_SUDO_FAIL_RM:-0}\" = \"1\" ] && [ \"$1\" = \"rm\" ]; then\n\
                   echo 'rm: Permission denied' >&2\n\
                   exit 1\n\
                 fi\n\
                 if [ \"$1\" = \"rm\" ] && [ -n \"${TFM_SUDO_FAIL_RM_MATCH:-}\" ]; then\n\
                   case \"$*\" in *\"$TFM_SUDO_FAIL_RM_MATCH\"*) echo 'rm: Permission denied' >&2; exit 1;; esac\n\
                 fi\n\
                 cmd=\"$1\"; shift; exec \"$cmd\" \"$@\"\n",
            )
            .expect("the fake sudo writes");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("the fake sudo mode");
            let original_path = std::env::var_os("PATH");
            let mut path = std::ffi::OsString::from(root.as_os_str());
            if let Some(original) = &original_path {
                path.push(":");
                path.push(original);
            }
            // Test-only environment mutation; guarded by ENV.
            #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
            unsafe {
                std::env::set_var("PATH", path);
                std::env::set_var("TFM_SUDO_LOG", &log);
                std::env::set_var("TFM_SUDO_STDIN", &stdin);
                std::env::set_var("TFM_SUDO_PASSWORD", "secret");
            }
            Self { _guard: guard, original_path, log, stdin, root }
        }

        fn log(&self) -> String {
            std::fs::read_to_string(&self.log).unwrap_or_default()
        }
    }

    impl Drop for FakeSudo {
        fn drop(&mut self) {
            #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
            unsafe {
                match &self.original_path {
                    Some(path) => std::env::set_var("PATH", path),
                    None => std::env::remove_var("PATH"),
                }
                std::env::remove_var("TFM_SUDO_LOG");
                std::env::remove_var("TFM_SUDO_STDIN");
                std::env::remove_var("TFM_SUDO_PASSWORD");
                std::env::remove_var("TFM_SUDO_FAIL_RM_MATCH");
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn run_job(job: Job) -> (Outcome, Vec<crate::fs::identity::FileId>) {
        let (sender, receiver) = channel();
        let sink: EventSink = Arc::new(move |event| {
            let _ = sender.send(event);
        });
        let engine = Engine::new(1, sink);
        let _ = engine.submit(job, Priority::Visible(0));
        let mut identities = Vec::new();
        loop {
            match receiver.recv_timeout(Duration::from_secs(20)) {
                Ok(OpEvent::Landed { identity, .. }) => identities.push(identity),
                Ok(OpEvent::Settled { outcome, .. }) => return (outcome, identities),
                Ok(_) => {}
                Err(error) => panic!("the job should settle: {error}"),
            }
        }
    }

    #[test]
    fn elevated_jobs_use_the_exact_sudo_recipes_and_keep_identities() {
        let fake = FakeSudo::new("jobs");
        assert_eq!(validate_password("secret", None), ValidateOutcome::Valid);
        assert_eq!(
            validate_password("wrong", None),
            ValidateOutcome::AuthFailed("sudo: 1 incorrect password attempt".to_owned())
        );
        let log = fake.log();
        assert!(!log.contains("secret"), "the password never appears in argv");
        assert_eq!(
            std::fs::read_to_string(&fake.stdin).expect("the fake stdin log"),
            "secretwrong",
            "both passwords travel on stdin"
        );

        let source = fake.root.join("source.txt");
        let dest = fake.root.join("dest.txt");
        std::fs::write(&source, b"payload").expect("the source writes");
        let mut copy = CopyJob::new(source.clone(), dest.clone(), false, Landing::Exact, Conflict::Fail);
        copy.elevation = Elevation::Sudo;
        let (outcome, identities) = run_job(Job::Copy(copy));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(std::fs::read(&dest).expect("the copy reads"), b"payload");
        assert_eq!(identities.len(), 1, "the signed copy reports its root identity");
        let log = fake.log();
        assert!(log.contains("mkdir -- "), "{log}");
        assert!(log.contains("cp -a -- "), "{log}");
        assert!(log.contains("mv -nT -- "), "{log}");
        assert!(log.contains("rm -rf -- "), "{log}");

        let moved = fake.root.join("moved.txt");
        let mut move_job = MoveJob::new(source.clone(), moved.clone(), false, Landing::Exact, Conflict::Fail);
        move_job.elevation = Elevation::Sudo;
        let (outcome, _) = run_job(Job::Move(move_job));
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(std::fs::read(&moved).expect("the move reads"), b"payload");
        assert!(!source.exists(), "the source moved");
        assert!(fake.log().matches("mv -nT -- ").count() >= 2, "copy stage and move are no-clobber");

        let existing = fake.root.join("existing.txt");
        std::fs::write(&existing, b"keep").expect("the existing file");
        let mut create = CreateJob::new(existing.clone(), CreateKind::File);
        create.elevation = Elevation::Sudo;
        let (outcome, _) = run_job(Job::Create(create));
        assert!(matches!(outcome, Outcome::Failed(_)), "an existing name fails");
        assert_eq!(std::fs::read(&existing).expect("the content survives"), b"keep");
        let folder = fake.root.join("folder");
        let mut create = CreateJob::new(folder.clone(), CreateKind::Folder);
        create.elevation = Elevation::Sudo;
        assert_eq!(run_job(Job::Create(create)).0, Outcome::Done);
        assert!(folder.is_dir());

        let mut delete = DeleteJob::new(moved.clone());
        delete.elevation = Elevation::Sudo;
        assert_eq!(run_job(Job::Delete(delete)).0, Outcome::Done);
        assert!(!moved.exists());

        // A cross-device move whose source removal fails is a privilege partial
        // whose remaining work is only source removal.
        let shm = PathBuf::from("/dev/shm").join(format!("tfm-sudo-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&shm);
        if std::fs::create_dir_all(&shm).is_ok() {
            let src = fake.root.join("cross.txt");
            let target_path = shm.join("cross.txt");
            std::fs::write(&src, b"cross").expect("the cross source");
            if std::fs::metadata(&src).expect("src stat").len() > 0
                && std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(&src).expect("src stat"))
                    != std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(&shm).expect("shm stat"))
            {
                #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
                unsafe {
                    std::env::set_var("TFM_SUDO_FAIL_RM", "1");
                }
                let mut move_job =
                    MoveJob::new(src.clone(), target_path.clone(), false, Landing::Exact, Conflict::Fail);
                move_job.elevation = Elevation::Sudo;
                let (outcome, _) = run_job(Job::Move(move_job));
                let Outcome::Partial(partial) = outcome else {
                    panic!("the partial move reports: {outcome:?}");
                };
                assert_eq!(partial.remaining, Remaining::SourceRemoval);
                assert!(partial.privilege().is_some(), "the privilege cause survives");
                assert!(src.exists(), "the source stays");
                assert_eq!(std::fs::read(&target_path).expect("the destination landed"), b"cross");
                let mut retry = DeleteJob::new(src.clone());
                retry.elevation = Elevation::Sudo;
                #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
                unsafe {
                    std::env::remove_var("TFM_SUDO_FAIL_RM");
                }
                assert_eq!(run_job(Job::Delete(retry)).0, Outcome::Done);
                assert!(!src.exists());
                assert_eq!(std::fs::read(&target_path).expect("the destination is untouched"), b"cross");
            }
            let _ = std::fs::remove_dir_all(&shm);
        }
    }

    #[test]
    fn elevated_copy_follows_links_guards_and_refuses_descendants() {
        let fake = FakeSudo::new("copy-rules");
        let target = fake.root.join("target.txt");
        std::fs::write(&target, b"linked").expect("the target writes");
        let link = fake.root.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("the link writes");
        let dest = fake.root.join("dest.txt");

        let mut copy = CopyJob::new(link.clone(), dest.clone(), true, Landing::Exact, Conflict::Fail);
        copy.elevation = Elevation::Sudo;
        assert_eq!(run_job(Job::Copy(copy)).0, Outcome::Done);
        assert_eq!(std::fs::read(&dest).expect("the copy reads"), b"linked");
        assert!(!std::fs::symlink_metadata(&dest).expect("dest stat").file_type().is_symlink());
        assert!(fake.log().contains("cp -a -L -- "), "{}", fake.log());

        let other = fake.root.join("other.txt");
        std::fs::write(&other, b"other").expect("the other writes");
        let other_stat = crate::sys::stat::lstat(&other).expect("the other stats");
        let mut guarded =
            CopyJob::new(link.clone(), fake.root.join("guarded.txt"), true, Landing::Exact, Conflict::Fail);
        guarded.elevation = Elevation::Sudo;
        guarded.guard = super::super::Guard::Same(crate::fs::identity::FileId::from_stat(&other_stat));
        assert_eq!(run_job(Job::Copy(guarded)).0, Outcome::Skipped);

        std::fs::create_dir_all(fake.root.join("tree/sub")).expect("the tree");
        std::fs::write(fake.root.join("tree/file"), b"x").expect("the tree file");
        let mut descendant = CopyJob::new(
            fake.root.join("tree"),
            fake.root.join("tree/sub/inside"),
            false,
            Landing::Exact,
            Conflict::Fail,
        );
        descendant.elevation = Elevation::Sudo;
        assert!(matches!(run_job(Job::Copy(descendant)).0, Outcome::Failed(_)));
        assert!(!fake.root.join("tree/sub/inside").exists());
    }

    #[test]
    fn a_racing_target_keeps_both_the_source_and_the_existing_entry() {
        let fake = FakeSudo::new("race");
        let source = fake.root.join("source.txt");
        let target = fake.root.join("target.txt");
        std::fs::write(&source, b"new").expect("the source");
        std::fs::write(&target, b"old").expect("the target");
        let controls = super::super::OpControls::new();

        let error = super::stage_copy(&source, &fake.root, std::ffi::OsStr::new("target.txt"), &controls, false)
            .expect_err("the racing target refuses the landing");
        assert!(matches!(error, crate::ops::Fault::Failed(_)));
        assert_eq!(std::fs::read(&target).expect("the target stays"), b"old");
        assert_eq!(std::fs::read(&source).expect("the source stays"), b"new");
        let temp_left = std::fs::read_dir(&fake.root)
            .expect("root reads")
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".tfm-part-"));
        assert!(!temp_left, "the race stage is removed");

        let moved = fake.root.join("moved.txt");
        let target2 = fake.root.join("taken.txt");
        std::fs::write(&target2, b"keep").expect("the taken target");
        let error =
            super::move_same_device(&source, &target2, &controls).expect_err("mv -nT does not clobber a racing target");
        assert!(matches!(error, crate::ops::Fault::Failed(_)));
        assert_eq!(std::fs::read(&target2).expect("the target stays"), b"keep");
        assert_eq!(std::fs::read(&source).expect("the source stays"), b"new");
        super::move_same_device(&source, &moved, &controls).expect("a free target moves");
        assert_eq!(std::fs::read(&moved).expect("the move lands"), b"new");
        assert!(!source.exists());
    }

    #[test]
    fn elevated_empty_trash_keeps_the_info_of_an_entry_that_stayed() {
        use crate::ops::EmptyTrashJob;
        let fake = FakeSudo::new("empty-trash");
        let root = crate::fs::trash::TrashRoot::home(&fake.root.join("data"));
        root.ensure().expect("the trash");
        std::fs::write(root.files.join("keep"), b"x").expect("the entry");
        std::fs::write(root.info.join("keep.trashinfo"), "[Trash Info]\n").expect("its info");
        std::fs::write(root.info.join("orphan.trashinfo"), "[Trash Info]\n").expect("an orphan");
        #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
        unsafe {
            std::env::set_var("TFM_SUDO_FAIL_RM_MATCH", "files/keep");
        }
        let mut job = EmptyTrashJob::new(vec![root.clone()]);
        job.elevation = Elevation::Sudo;
        let (outcome, _) = run_job(Job::EmptyTrash(job));
        assert!(matches!(outcome, Outcome::Partial(_)), "the orphan was removed: {outcome:?}");
        assert!(root.files.join("keep").is_file());
        assert!(root.info.join("keep.trashinfo").is_file(), "a surviving entry keeps its restore info");
        assert!(!root.info.join("orphan.trashinfo").exists(), "an orphan info is still removed");
    }
}
