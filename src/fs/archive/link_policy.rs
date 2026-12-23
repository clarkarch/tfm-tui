//! The link policy of a staged extraction: whether a link target resolves
//! inside the stage.
//!
//! The stage refuses a symlink whose target leaves it. The check is lexical
//! over the stage's own entries, because a dangling link to a later member is
//! still inside, but it tracks the links already staged: a `..` after one of
//! them counts from where that link really points, not from its name.
//!
//! ## Invariants
//!
//! - A target is resolved component by component against the stage.
//! - A component that names an already staged link expands to that link's
//!   target, bounded by [`MAX_LINK_HOPS`] so a cycle cannot spin.
//! - A `..` that would climb above the stage root rejects the target.
//! - An absolute target must name a path under the canonical stage, and its
//!   `..` components count the same way.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// The most staged links one target may pass through before it is rejected.
const MAX_LINK_HOPS: usize = 32;

/// The steps one path contributes to a resolution.
///
/// A path that is not `Normal`/`..`/`.` is refused, and an absolute path is
/// first reduced against the canonical stage, because a lexical prefix is not
/// enough: `/stage/../etc` starts with the stage but resolves outside it.
fn path_steps(path: &Path, canonical_stage: &Path) -> Option<Vec<OsString>> {
    let rest = if path.is_absolute() { path.strip_prefix(canonical_stage).ok()? } else { path };
    let mut steps = Vec::new();
    for component in rest.components() {
        match component {
            Component::Normal(step) => steps.push(step.to_os_string()),
            Component::ParentDir => steps.push(OsString::from("..")),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(steps)
}

/// Whether one link target resolves inside the stage.
///
/// `links` maps each staged symlink's path to the target it stores.
pub(super) fn resolves_inside(
    link_parent: &Path,
    target: &Path,
    canonical_stage: &Path,
    links: &BTreeMap<PathBuf, PathBuf>,
) -> bool {
    let Some(target_steps) = path_steps(target, canonical_stage) else {
        return false;
    };
    let mut steps: Vec<OsString> = Vec::new();
    // An absolute target starts at the stage root, not at the link's parent.
    if !target.is_absolute() {
        for component in link_parent.components() {
            match component {
                Component::Normal(step) => steps.push(step.to_os_string()),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
            }
        }
    }
    steps.extend(target_steps);
    let mut pending: VecDeque<OsString> = steps.into();
    let mut resolved: Vec<OsString> = Vec::new();
    let mut hops = 0_usize;
    while let Some(step) = pending.pop_front() {
        if step == ".." {
            if resolved.pop().is_none() {
                return false;
            }
            continue;
        }
        resolved.push(step);
        let prefix: PathBuf = resolved.iter().collect();
        let Some(staged) = links.get(&prefix) else {
            continue;
        };
        hops = hops.saturating_add(1);
        if hops > MAX_LINK_HOPS {
            return false;
        }
        // Continue from the link's parent, then apply what it points at.
        resolved.pop();
        let Some(expanded) = path_steps(staged, canonical_stage) else {
            return false;
        };
        for step in expanded.into_iter().rev() {
            pending.push_front(step);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::resolves_inside;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_link_target_is_judged_by_its_component_stack() {
        let stage = Path::new("/tmp/tree/.stage");
        let links = BTreeMap::new();
        assert!(resolves_inside(Path::new("a/b"), Path::new("../c"), stage, &links));
        assert!(!resolves_inside(Path::new("a"), Path::new("../../c"), stage, &links));
        assert!(resolves_inside(Path::new("a"), Path::new("/tmp/tree/.stage/x"), stage, &links));
        assert!(resolves_inside(Path::new("a"), Path::new("/tmp/tree/.stage/x/../y"), stage, &links));
        assert!(!resolves_inside(Path::new("a"), Path::new("/tmp/tree/.stage/../etc/passwd"), stage, &links));
        assert!(!resolves_inside(Path::new("a"), Path::new("/tmp/tree/.stage2/x"), stage, &links));
        assert!(!resolves_inside(Path::new("a"), Path::new("/etc/passwd"), stage, &links));
    }

    #[test]
    fn a_dotdot_after_a_staged_link_is_judged_from_where_it_points() {
        let stage = Path::new("/tmp/tree/.stage");
        let links = BTreeMap::from([(PathBuf::from("d/x"), PathBuf::from("../y"))]);

        assert!(
            !resolves_inside(Path::new(""), Path::new("d/x/../../w"), stage, &links),
            "d/x is y at the root, so two .. climb out"
        );
        assert!(
            resolves_inside(Path::new(""), Path::new("d/x/../../w"), stage, &BTreeMap::new()),
            "without the staged link the same target is lexically inside"
        );
        assert!(resolves_inside(Path::new(""), Path::new("d/x/file"), stage, &links), "a plain descent stays in");
        assert!(
            resolves_inside(Path::new(""), Path::new("d/x/.."), stage, &links),
            "one .. lands on the stage root, which is inside"
        );
    }
}
