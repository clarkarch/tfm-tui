//! The link policy of a staged extraction: whether a link target resolves
//! inside the stage.
//!
//! The stage refuses a symlink whose target leaves it. Resolution is lexical
//! over the stage's own entries, because a dangling link to a later member is
//! still inside, and follows every staged link so a `..` after one counts from
//! where that link really points. The policy is evaluated over the complete
//! link table at the end of a stage, so archive order cannot change which
//! links survive.
//!
//! ## Invariants
//!
//! - A target is resolved component by component against the stage.
//! - An absolute target starts at the filesystem root and must end under the
//!   canonical stage; its `..` components count from the root, not from the
//!   link's parent.
//! - A component that names an already staged link expands to that link's
//!   target, bounded by [`MAX_LINK_HOPS`] so a cycle cannot spin.
//! - A relative target starts at the link's parent; a `..` can climb out of the
//!   stage and the final stack decides whether it returned inside.
//! - The result depends only on the set of staged links, never their order.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// The most staged links one target may pass through before it is rejected.
const MAX_LINK_HOPS: usize = 32;

/// One resolution step, from a path component.
#[derive(Debug, Clone)]
enum Step {
    /// A normal component name.
    Normal(OsString),
    /// `..`.
    Parent,
    /// The filesystem root, which resets an absolute path.
    Root,
    /// `.`, which does nothing.
    Cur,
}

impl Step {
    fn from_path(path: &Path) -> Vec<Self> {
        path.components().map(Self::from_component).collect()
    }

    fn from_component(component: Component<'_>) -> Self {
        match component {
            Component::Normal(name) => Self::Normal(name.to_os_string()),
            Component::ParentDir => Self::Parent,
            Component::RootDir | Component::Prefix(_) => Self::Root,
            Component::CurDir => Self::Cur,
        }
    }
}

/// The staged link path under which a resolved absolute stack sits.
fn staged_relative(stack: &[OsString], stage: &[OsString]) -> Option<PathBuf> {
    if stack.len() <= stage.len() || stack.get(..stage.len())? != stage {
        return None;
    }
    let mut path = PathBuf::new();
    for step in stack.get(stage.len()..)? {
        path.push(step);
    }
    Some(path)
}

/// Resolve `target` and answer whether it finishes under the canonical stage.
///
/// `links` maps each staged symlink's path (relative to the stage root) to the
/// target it stores. The link table may be any order; sorting is unnecessary
/// because resolution is a function of the set.
pub(super) fn resolves_inside(
    link_parent: &Path,
    target: &Path,
    canonical_stage: &Path,
    links: &BTreeMap<PathBuf, PathBuf>,
) -> bool {
    let stage: Vec<OsString> = canonical_stage
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_os_string()),
            _ => None,
        })
        .collect();
    let mut stack: Vec<OsString> = Vec::new();
    let mut pending: VecDeque<Step> = VecDeque::new();
    if target.is_absolute() {
        pending.extend(Step::from_path(target));
    } else {
        stack.extend(stage.iter().cloned());
        for component in link_parent.components() {
            match component {
                Component::Normal(name) => stack.push(name.to_os_string()),
                Component::ParentDir => {
                    let _ = stack.pop();
                }
                Component::CurDir => {}
                Component::RootDir | Component::Prefix(_) => return false,
            }
        }
        pending.extend(Step::from_path(target));
    }
    let mut hops = 0_usize;
    while let Some(step) = pending.pop_front() {
        match step {
            Step::Root => stack.clear(),
            Step::Cur => {}
            Step::Parent => {
                let _ = stack.pop();
            }
            Step::Normal(name) => {
                stack.push(name);
                let Some(relative) = staged_relative(&stack, &stage) else {
                    continue;
                };
                let Some(staged) = links.get(&relative) else {
                    continue;
                };
                hops = hops.saturating_add(1);
                if hops > MAX_LINK_HOPS {
                    return false;
                }
                // Continue from the link's parent, then apply what it points at.
                stack.pop();
                for step in Step::from_path(staged).into_iter().rev() {
                    pending.push_front(step);
                }
            }
        }
    }
    stack.get(..stage.len()) == Some(stage.as_slice())
}

/// Rebase a relative symlink target when a member prefix is stripped.
///
/// The stage root mirrors the stripped subtree. A target that stays inside
/// that subtree keeps its relative spelling; one that leaves it is rebased
/// from the archive root so it still names a lexically inside path. Absolute
/// targets are filesystem rooted and are left untouched.
#[must_use]
pub(super) fn rebase_after_strip(strip: &Path, original_parent: &Path, new_parent: &Path, target: &Path) -> PathBuf {
    if strip.as_os_str().is_empty() || target.is_absolute() {
        return target.to_path_buf();
    }
    let mut resolved: Vec<OsString> = Vec::new();
    for component in original_parent.join(target).components() {
        match component {
            Component::Normal(name) => resolved.push(name.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if resolved.pop().is_none() {
                    return target.to_path_buf();
                }
            }
            Component::RootDir | Component::Prefix(_) => return target.to_path_buf(),
        }
    }
    let strip_steps: Vec<OsString> = strip
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_os_string()),
            _ => None,
        })
        .collect();
    let mapped: Vec<OsString> = if resolved.starts_with(&strip_steps) {
        resolved.iter().skip(strip_steps.len()).cloned().collect()
    } else {
        resolved
    };
    let new_parent_steps: Vec<OsString> = new_parent
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_os_string()),
            _ => None,
        })
        .collect();
    let common = new_parent_steps.iter().zip(mapped.iter()).take_while(|(left, right)| left == right).count();
    let mut out = PathBuf::new();
    for _ in common..new_parent_steps.len() {
        out.push("..");
    }
    for step in mapped.iter().skip(common) {
        out.push(step);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{rebase_after_strip, resolves_inside};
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
    fn an_absolute_target_starts_at_the_filesystem_root() {
        let stage = Path::new("/tmp/tree/.stage");
        let links = BTreeMap::from([
            (PathBuf::from("d/e"), PathBuf::from("/tmp/tree/.stage/x")),
            (PathBuf::from("x"), PathBuf::from("../.stage/y")),
        ]);
        assert!(
            resolves_inside(Path::new(""), Path::new("d/e"), stage, &links),
            "an absolute target never takes the link parent as its base"
        );
        assert!(resolves_inside(Path::new("a"), Path::new("/tmp/tree/.stage/../.stage/x"), stage, &links));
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
        assert!(resolves_inside(Path::new(""), Path::new("d/x/.."), stage, &links), "one .. lands on the stage root");
    }

    #[test]
    fn a_rebased_symlink_target_stays_inside_when_a_prefix_is_stripped() {
        assert_eq!(
            rebase_after_strip(Path::new("dir"), Path::new("dir/sub"), Path::new("sub"), Path::new("../file")),
            PathBuf::from("../file")
        );
        assert_eq!(
            rebase_after_strip(Path::new("dir"), Path::new("dir"), Path::new(""), Path::new("../other")),
            PathBuf::from("other")
        );
        assert_eq!(
            rebase_after_strip(Path::new("dir"), Path::new("dir"), Path::new(""), Path::new("/abs/x")),
            PathBuf::from("/abs/x")
        );
    }
}
