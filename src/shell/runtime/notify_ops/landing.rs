//! Landing and staging cleanup, unique names, and undo-plan refresh.

use super::batch::{Batch, LandingPolicy, StageSource};
use crate::ops::{OpId, UndoStep};
use crate::sys;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// End one sentence with exactly one trailing period.
pub(in crate::shell::runtime) fn ended(text: &str) -> String {
    let text = text.trim_end();
    format!("{}.", text.strip_suffix('.').unwrap_or(text))
}

/// Whether a finished batch preserves its staged extraction inputs.
///
/// A cancelled or partly failed landing keeps whatever the stage still holds:
/// removing it would delete the only complete copy of members that never
/// landed. A clean finish removes it.
pub(in crate::shell::runtime) fn keeps_extracted_stages(
    policy: LandingPolicy,
    cancelled: bool,
    failures: usize,
) -> bool {
    policy == LandingPolicy::Extracted && (cancelled || failures > 0)
}

/// Remove or keep a batch's staged inputs, returning the kept stage paths.
pub(in crate::shell::runtime) fn clean_stages(stages: Vec<StageSource>, keep: bool) -> Vec<PathBuf> {
    let mut kept = Vec::new();
    for source in stages {
        match source {
            StageSource::Stage(path) => {
                if keep && !crate::fs::archive::extract::stage_is_empty(&path) {
                    kept.push(crate::fs::archive::extract::keep_stage(&path));
                } else {
                    remove_staging(&path);
                }
            }
            StageSource::Temp(path) => remove_path(&path),
        }
    }
    kept
}

pub(in crate::shell::runtime) fn remove_path(path: &Path) {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let Ok(directory) = sys::dir::open_dir(parent) else {
        return;
    };
    let _ = sys::dir::remove_file_at(&directory, Path::new(name));
}

pub(in crate::shell::runtime) fn remove_staging(staging: &Path) {
    let (Some(parent), Some(name)) = (staging.parent(), staging.file_name()) else {
        return;
    };
    let Ok(directory) = sys::dir::open_dir(parent) else {
        return;
    };
    let _ = crate::ops::remove_tree_at(&directory, Path::new(name));
}

pub(in crate::shell::runtime) fn refresh_undo_plan(
    planned: UndoStep,
    path: PathBuf,
    identity: crate::fs::identity::FileId,
) -> UndoStep {
    match planned {
        UndoStep::CopyLanded { from, source_identity, .. } => {
            UndoStep::CopyLanded { from, path, identity, source_identity }
        }
        UndoStep::Created { kind, .. } => UndoStep::Created { path, identity, kind },
        UndoStep::MoveLanded { to, .. } => UndoStep::MoveLanded { from: path, to, identity },
        UndoStep::Renamed { to, .. } => UndoStep::Renamed { from: path, to, identity },
        UndoStep::Trashed { original, .. } => UndoStep::Trashed { original, trash_name: path, identity },
        UndoStep::Restored { original, .. } => UndoStep::Restored { original, trash_name: path, identity },
        UndoStep::VictimStashed { original, .. } => UndoStep::VictimStashed { trash_name: path, original, identity },
        UndoStep::Extracted { .. } => UndoStep::Extracted { path, identity },
    }
}

/// Rebuilds a planned undo step with the path and identity it actually
/// landed while redoing: the landing is the new destination.
pub(in crate::shell::runtime) fn refresh_step(
    planned: UndoStep,
    path: PathBuf,
    identity: crate::fs::identity::FileId,
) -> UndoStep {
    match planned {
        UndoStep::CopyLanded { from, source_identity, .. } => {
            UndoStep::CopyLanded { from, path, identity, source_identity }
        }
        UndoStep::Created { kind, .. } => UndoStep::Created { path, identity, kind },
        UndoStep::MoveLanded { from, .. } => UndoStep::MoveLanded { from, to: path, identity },
        UndoStep::Renamed { from, .. } => UndoStep::Renamed { from, to: path, identity },
        UndoStep::Trashed { original, .. } => UndoStep::Trashed { original, trash_name: path, identity },
        UndoStep::Restored { original, trash_name, .. } => UndoStep::Restored { original, trash_name, identity },
        UndoStep::VictimStashed { original, .. } => UndoStep::VictimStashed { trash_name: path, original, identity },
        UndoStep::Extracted { .. } => UndoStep::Extracted { path, identity },
    }
}

pub(in crate::shell::runtime) fn id_batch(batches: &HashMap<u64, Batch>, id: OpId) -> Result<u64, ()> {
    batches
        .iter()
        .find(|(_, batch)| batch.handles.contains_key(&id) || batch.paths.contains_key(&id))
        .map(|(batch, _)| *batch)
        .ok_or(())
}

pub(in crate::shell::runtime) fn unique_path_claimed(path: &Path, claimed: &[PathBuf]) -> PathBuf {
    if sys::stat::lstat(path).is_err() && !claimed.iter().any(|candidate| candidate == path) {
        return path.to_owned();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().unwrap_or_else(|| OsStr::new(""));
    for index in 1.. {
        let candidate = parent.join(crate::fs::name::copy_name(name, index));
        if sys::stat::lstat(&candidate).is_err() && !claimed.iter().any(|claimed| claimed == &candidate) {
            return candidate;
        }
    }
    path.to_owned()
}

pub(in crate::shell::runtime) fn unique_path(path: &Path, _kind: &str) -> PathBuf {
    unique_path_claimed(path, &[])
}

#[cfg(test)]
mod tests {
    use super::{LandingPolicy, StageSource, clean_stages, keeps_extracted_stages};

    #[test]
    fn a_cancelled_or_failed_extraction_keeps_its_stage() {
        assert!(keeps_extracted_stages(LandingPolicy::Extracted, true, 0), "a cancel keeps the stage");
        assert!(keeps_extracted_stages(LandingPolicy::Extracted, false, 1), "a failure keeps the stage");
        assert!(!keeps_extracted_stages(LandingPolicy::Extracted, false, 0), "a clean finish removes it");
        assert!(!keeps_extracted_stages(LandingPolicy::Transfer, true, 1), "only extraction stages are kept");
    }

    #[test]
    fn keeping_a_stage_renames_it_and_keeps_its_members() {
        let root = std::env::temp_dir().join(format!("tfm-keep-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let stage = root.join("a.tar.tfm-extract-1-abcdef12");
        std::fs::create_dir_all(&stage).expect("the stage");
        std::fs::write(stage.join("member.txt"), b"kept").expect("the member");

        let kept = clean_stages(vec![StageSource::Stage(stage.clone())], true);

        assert_eq!(kept.len(), 1);
        assert!(!stage.exists(), "the sweepable name is gone");
        assert_eq!(std::fs::read(kept[0].join("member.txt")).expect("the member survives"), b"kept");
        let _ = std::fs::remove_dir_all(&root);
    }
}
