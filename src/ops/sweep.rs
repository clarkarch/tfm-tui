//! Crash-orphan temp sweep.
//!
//! Only the exact `.tfm-part-<pid>-<8 lower hex>` shape is removed, so a real
//! user file that merely contains the marker stays. One level is scanned per
//! requested directory; a nested staging tree is removed with its root.

use super::{Fault, OpControls, OpEvent, ProgressUnit, SweepTempsJob, remove_temp};
use crate::fs::name::{is_extract_stage_name, is_temp_name};
use crate::sys::{dir, proc};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(super) fn run(sink: &super::EventSink, controls: &OpControls, job: &SweepTempsJob) -> Result<(), Fault> {
    let mut removed = 0_u64;
    for directory in &job.directories {
        controls.checkpoint()?;
        let Ok(dirfd) = dir::open_dir(directory) else {
            continue;
        };
        let mut buffer = Vec::new();
        let mut names = Vec::new();
        if dir::read_names(&dirfd, &mut buffer, &mut names).is_err() {
            continue;
        }
        for entry in &names {
            controls.checkpoint()?;
            let name = Path::new(OsStr::from_bytes(entry.name().to_bytes()));
            let name = name.as_os_str();
            if !is_temp_name(name) && !is_extract_stage_name(name) {
                continue;
            }
            // A name from a live process is a running operation's temp, not a
            // crash orphan. Removing it would delete work in flight.
            if suffix_pid(name).is_some_and(pid_alive) {
                continue;
            }
            remove_temp(&dirfd, Path::new(name));
            removed = removed.saturating_add(1);
            (sink)(OpEvent::Progress { id: job.id, copied: removed, total: 0, unit: ProgressUnit::Members });
        }
    }
    Ok(())
}

/// The pid in a validated temp or stage suffix `<pid>-<8 lower hex>`.
fn suffix_pid(name: &OsStr) -> Option<u32> {
    let bytes = name.as_bytes();
    let dash = bytes.iter().rposition(|byte| *byte == b'-')?;
    let (head, hex) = bytes.split_at(dash);
    let hex = hex.get(1..)?;
    if hex.len() != 8 || !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let dash = head.iter().rposition(|byte| *byte == b'-')?;
    let pid = head.get(dash.checked_add(1)?..)?;
    std::str::from_utf8(pid).ok()?.parse().ok()
}

/// Whether `pid` still has a process, conservatively true when unprovable.
fn pid_alive(pid: u32) -> bool {
    if pid == proc::pid() {
        return true;
    }
    let Ok(raw) = i32::try_from(pid) else {
        return true;
    };
    let Some(pid) = rustix::process::Pid::from_raw(raw) else {
        return true;
    };
    match rustix::process::test_kill_process(pid) {
        Ok(()) => true,
        // No such process: the temp is a crash orphan.
        Err(rustix::io::Errno::SRCH) => false,
        // Exists but belongs to another user, or the probe failed: keep it.
        Err(_) => true,
    }
}
