//! Crash-orphan temp sweep.
//!
//! Only the exact `.tfm-part-<pid>-<8 lower hex>` shape is removed, so a real
//! user file that merely contains the marker stays. One level is scanned per
//! requested directory; a nested staging tree is removed with its root.

use super::{Fault, OpControls, OpEvent, ProgressUnit, SweepTempsJob, remove_temp};
use crate::fs::name::{is_extract_stage_name, is_temp_name};
use crate::sys::dir;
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
            remove_temp(&dirfd, Path::new(name));
            removed = removed.saturating_add(1);
            (sink)(OpEvent::Progress { id: job.id, copied: removed, total: 0, unit: ProgressUnit::Members });
        }
    }
    Ok(())
}
