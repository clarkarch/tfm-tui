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
    copy_argv, create_file_argv, first_stderr_line, mkdir_argv, mkdir_parents_argv, move_argv, move_noreplace_argv,
    remove_argv, stat_helper_argv,
};
use crate::sys::{dir, proc};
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
fn root_stat(path: &Path, controls: &OpControls) -> Option<RootStat> {
    if let Ok(identity) = crate::sys::stat::identity_path(path)
        && let Ok(metadata) = crate::sys::stat::lstat(path)
    {
        return Some(RootStat { identity, mode: metadata.st_mode & 0o7777 });
    }
    let exe = current_exe()?;
    let output = run_sudo(&stat_helper_argv(&exe, path), controls, Duration::from_secs(10)).ok()?;
    helper::parse_stat(&output.stdout)
}

fn path_exists(path: &Path, controls: &OpControls) -> bool {
    match crate::sys::stat::lstat(path) {
        Ok(_) => true,
        Err(Errno::NOENT) => false,
        Err(Errno::ACCESS | Errno::PERM) => root_stat(path, controls).is_some(),
        Err(_) => false,
    }
}

fn unique_privileged_name(parent: &Path, base: &OsStr, controls: &OpControls) -> OsString {
    let candidate = parent.join(base);
    if !path_exists(&candidate, controls) {
        return base.to_os_string();
    }
    for attempt in 1..=10_000_u32 {
        let name = crate::fs::name::copy_name(base, attempt);
        if !path_exists(&parent.join(&name), controls) {
            return name;
        }
    }
    base.to_os_string()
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
    match crate::sys::stat::identity_path(path) {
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
    if let Err(error) = run_sudo(&move_argv(victim, &trashed), controls, JOB_DEADLINE) {
        let _ = trash::remove_info(root, &claim.files_name);
        return Err(error);
    }
    (sink)(OpEvent::VictimStashed { id: job_id, original: original.to_path_buf(), trashed });
    Ok(())
}

/// Copies one source through a sibling stage and lands it at the final name.
fn stage_copy(source: &Path, dst_parent: &Path, final_name: &OsStr, controls: &OpControls) -> Result<PathBuf, Fault> {
    let final_path = dst_parent.join(final_name);
    let temp = dst_parent.join(crate::fs::name::temp_name(final_name, proc::pid()));
    if let Err(error) = run_sudo(&mkdir_argv(&temp), controls, JOB_DEADLINE) {
        cleanup(&temp, controls);
        return Err(error);
    }
    let staged = temp.join(final_name);
    if let Err(error) = run_sudo(&copy_argv(source, &staged), controls, JOB_DEADLINE) {
        cleanup(&temp, controls);
        return Err(error);
    }
    if let Err(error) = run_sudo(&move_noreplace_argv(&staged, &final_path), controls, JOB_DEADLINE) {
        cleanup(&temp, controls);
        return Err(error);
    }
    cleanup(&temp, controls);
    Ok(final_path)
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
    if !path_exists(final_path, controls) {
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
    let final_name = match job.landing {
        Landing::Unique => unique_privileged_name(&dst_parent, base, controls),
        Landing::Exact => base.to_os_string(),
    };
    let final_path = dst_parent.join(&final_name);
    prepare_destination(sink, job.id, controls, &final_path, &job.to, base, job.conflict, job.trash_root.as_ref())?;
    let final_path = stage_copy(&job.from, &dst_parent, &final_name, controls)?;
    emit_landed(sink, job.id, final_path, controls);
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Runs one move with sudo.
pub(super) fn run_move(sink: &super::EventSink, controls: &OpControls, job: &MoveJob) -> Result<(), Fault> {
    controls.checkpoint()?;
    guard_matches(&job.from, job.guard, controls)?;
    if job.from == job.to {
        if !path_exists(&job.from, controls) {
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
        Landing::Unique => unique_privileged_name(&dst_parent, base, controls),
        Landing::Exact => base.to_os_string(),
    };
    let final_path = dst_parent.join(&final_name);
    prepare_destination(sink, job.id, controls, &final_path, &job.to, base, job.conflict, job.trash_root.as_ref())?;
    let across_devices = cross_device(&job.from, &dst_parent, controls);
    if !across_devices {
        run_sudo(&move_argv(&job.from, &final_path), controls, JOB_DEADLINE)?;
        emit_landed(sink, job.id, final_path, controls);
        emit_members(sink, job.id, 1, 1);
        return Ok(());
    }
    let final_path = stage_copy(&job.from, &dst_parent, &final_name, controls)?;
    emit_landed(sink, job.id, final_path.clone(), controls);
    if let Err(error) = run_sudo(&remove_argv(&job.from), controls, JOB_DEADLINE) {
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
fn cross_device(source: &Path, destination_parent: &Path, controls: &OpControls) -> bool {
    let source_dev = root_stat(source, controls).map(|stat| stat.identity.device);
    let dest_dev = root_stat(destination_parent, controls).map(|stat| stat.identity.device);
    matches!((source_dev, dest_dev), (Some(left), Some(right)) if left != right)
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
    match run_move(sink, controls, &move_job) {
        Ok(()) => {
            emit_members(sink, job.id, 1, 1);
            Ok(())
        }
        Err(Fault::Failed(failure)) if path_exists(&target, controls) => {
            let summary = format!("{} stays in Trash; couldn't remove the source: {failure}", target.display());
            let remaining = if failure.is_privilege() { Remaining::SourceRemoval } else { Remaining::None };
            Err(Fault::Partial(Box::new(PartialFailure::from_failure(summary, failure, remaining))))
        }
        Err(Fault::Partial(partial)) if path_exists(&target, controls) => {
            Err(Fault::Partial(Box::new(PartialFailure {
                message: format!(
                    "{} stays in Trash; couldn't remove the source: {}",
                    target.display(),
                    partial.message
                ),
                ..*partial
            })))
        }
        Err(error) => {
            let _ = trash::remove_info(&job.root, &claim.files_name);
            Err(error)
        }
    }
}

/// Runs one restore with sudo.
pub(super) fn run_restore(sink: &super::EventSink, controls: &OpControls, job: &RestoreJob) -> Result<(), Fault> {
    let files = dir::open_dir(&job.root.files).map_err(Fault::from)?;
    if let Guard::Same(expected) = job.guard {
        let identity = crate::sys::stat::identity_at(&files, &job.files_name).map_err(Fault::from)?;
        if !expected.matches_id(&identity) {
            return Err(Fault::Skipped);
        }
    }
    let info = trash::read_info(&job.root, job.files_name.as_os_str()).map_err(Fault::from)?;
    let original = info.original().map_err(|()| Fault::message("The Trash record is damaged."))?;
    let (parent_path, _) = split(&original)?;
    run_sudo(&mkdir_parents_argv(&parent_path), controls, JOB_DEADLINE)?;
    let mut move_job =
        MoveJob::new(job.root.files.join(&job.files_name), original.clone(), false, Landing::Unique, Conflict::Fail);
    move_job.id = job.id;
    move_job.guard = job.guard;
    move_job.elevation = Elevation::Sudo;
    run_move(sink, controls, &move_job)?;
    trash::remove_info(&job.root, job.files_name.as_os_str()).map_err(Fault::from)?;
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Runs one create with sudo.
pub(super) fn run_create(sink: &super::EventSink, controls: &OpControls, job: &CreateJob) -> Result<(), Fault> {
    controls.checkpoint()?;
    if path_exists(&job.path, controls) {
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
    if let Some(info) = &job.info {
        let _ = run_sudo(&remove_argv(info), controls, JOB_DEADLINE);
    }
    emit_members(sink, job.id, 1, 1);
    Ok(())
}

/// Runs one empty-trash with sudo.
pub(super) fn run_empty_trash(
    sink: &super::EventSink,
    controls: &OpControls,
    job: &EmptyTrashJob,
) -> Result<(), Fault> {
    let mut removed = 0_u64;
    let mut first_error: Option<OpFailure> = None;
    for root in &job.roots {
        controls.checkpoint()?;
        for directory in [&root.files, &root.info] {
            let Ok(fd) = dir::open_dir(directory) else {
                continue;
            };
            let mut buffer = Vec::new();
            let mut names = Vec::new();
            if dir::read_names(&fd, &mut buffer, &mut names).is_err() {
                continue;
            }
            for name in names {
                controls.checkpoint()?;
                let path = directory.join(Path::new(OsStr::from_bytes(name.name().to_bytes())));
                match run_sudo(&remove_argv(&path), controls, JOB_DEADLINE) {
                    Ok(_) => {
                        removed = removed.saturating_add(1);
                        emit_members(sink, job.id, removed, 0);
                    }
                    Err(Fault::Failed(failure)) => {
                        first_error.get_or_insert(failure);
                    }
                    Err(Fault::Cancelled) => return Err(Fault::Cancelled),
                    Err(_) => {}
                }
            }
        }
    }
    match first_error {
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
        assert!(fake.log().contains("mv -T -- "));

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
}
