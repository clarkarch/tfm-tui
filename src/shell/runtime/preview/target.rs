//! Target resolution, cache revalidation, and denied-preview classification.

use crate::fs::listing::Entry;
use crate::fs::location::Location;
use crate::preview::{ContentKey, PreviewContent, PreviewTarget};
use std::path::Path;

/// Whether the mounted preview is a denied message for a real file.
pub(super) fn preview_denied(target: &PreviewTarget, content: Option<&PreviewContent>) -> bool {
    matches!(target, PreviewTarget::File(_))
        && matches!(content, Some(PreviewContent::Unreadable { reason }) if reason.contains("Permission denied"))
}

/// The target one preview resolves from the browser facts.
pub(super) fn resolve_target(
    open: bool,
    focused: Option<(&Path, bool)>,
    selection_len: usize,
    location: &Location,
) -> PreviewTarget {
    if !open || selection_len > 1 {
        return PreviewTarget::None;
    }
    if let Some((path, is_dir)) = focused {
        return if is_dir { PreviewTarget::Folder(path.to_owned()) } else { PreviewTarget::File(path.to_owned()) };
    }
    match location {
        Location::Directory(path) => PreviewTarget::Folder(path.clone()),
        Location::Recent | Location::Starred | Location::Archive { .. } => PreviewTarget::None,
    }
}

/// Whether a cached key still names the entry's current bytes.
///
/// A names-only listing carries no size or mtime, so nothing can prove the
/// cache is current: the caller schedules a read instead of mounting stale
/// content.
pub(super) fn cached_key_is_current(entry: Option<&Entry>, key: &ContentKey) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    if entry.size.is_none() && entry.modified.is_none() {
        return false;
    }
    if entry.size.is_some_and(|size| size != key.size()) {
        return false;
    }
    if let Some(modified) = entry.modified {
        let stamp = modified.duration_since(std::time::UNIX_EPOCH).ok();
        if stamp != key.modified() {
            return false;
        }
    }
    true
}
