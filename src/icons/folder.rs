//! Folder identity and state role resolution.
//!
//! ## States
//!
//! [`FolderKind`] is the XDG identity of a folder. Only a recognized XDG place
//! produces one; a basename never does. [`EntryAccess`] is the observed write
//! access, where `Unknown` is the pre-stat phase.
//!
//! ## Order
//!
//! [`folder_role`] first honors the surface toggle, then matches a linked
//! directory, then a read-only folder, then the identity, then the plain
//! folder. A disabled surface therefore beats everything, a link beats a lock,
//! and a lock beats an identity.
//!
//! ## Invariants
//!
//! - Every directory resolves to a folder-shaped role, for every access and
//!   link combination.
//! - Directory resolution never reads the filename or extension.
//! - `Unknown` access resolves exactly like `Writable`.
//! - A disabled surface returns `folder` for every access and link state.
//! - A linked directory returns `folder-link` even when its target is locked.
//! - Identity comes from an exact path member of the hint set, never a name.
//! - Every returned role is in `REQUIRED_GLYPHS`.
//! - The role is style-independent. Style selects filled or outline later.
//! - A hint for a missing catalog role falls back to `folder`, never errors.

use crate::fs::listing::EntryAccess;

/// The recognized XDG identity of one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FolderKind {
    /// A folder with no recognized XDG identity.
    Plain,
    /// The Desktop place.
    Desktop,
    /// The Documents place.
    Documents,
    /// The Downloads place.
    Downloads,
    /// The Music place.
    Music,
    /// The Pictures place.
    Pictures,
    /// The Videos place.
    Videos,
    /// A home directory under `/home` or the process home.
    User,
}

/// The stable folder role for one identity.
#[must_use]
pub const fn role_for_kind(kind: FolderKind) -> &'static str {
    match kind {
        FolderKind::Plain => "folder",
        FolderKind::Desktop => "folder-desktop",
        FolderKind::Documents => "folder-documents",
        FolderKind::Downloads => "folder-downloads",
        FolderKind::Music => "folder-music",
        FolderKind::Pictures => "folder-pictures",
        FolderKind::Videos => "folder-videos",
        FolderKind::User => "folder-account",
    }
}

/// Resolve one folder's role from its identity, access, and link state.
///
/// First match wins: disabled, linked, read-only, identity, plain folder.
///
/// The link wins because the link is the actionable fact: `/bin` and `/lib`
/// are symlinks into an ordinary root-owned tree, and painting them locked
/// hides that. A plain locked folder still gets the lock.
#[must_use]
#[allow(clippy::fn_params_excessive_bools, reason = "the link and surface flags are independent")]
pub const fn folder_role(kind: FolderKind, access: EntryAccess, linked: bool, enabled: bool) -> &'static str {
    if !enabled {
        return "folder";
    }
    if linked {
        return "folder-link";
    }
    match access {
        EntryAccess::ReadOnly => "folder-lock",
        EntryAccess::Unknown | EntryAccess::Writable => role_for_kind(kind),
    }
}

#[cfg(test)]
mod tests {
    use super::{FolderKind, folder_role, role_for_kind};
    use crate::fs::listing::EntryAccess;
    use crate::icons::IconStyle;
    use crate::icons::catalog::{Catalog, REQUIRED_GLYPHS};

    const IDENTITIES: [FolderKind; 7] = [
        FolderKind::Desktop,
        FolderKind::Documents,
        FolderKind::Downloads,
        FolderKind::Music,
        FolderKind::Pictures,
        FolderKind::Videos,
        FolderKind::User,
    ];

    #[test]
    fn a_plain_writable_directory_is_a_folder() {
        assert_eq!(folder_role(FolderKind::Plain, EntryAccess::Writable, false, true), "folder");
        assert_eq!(folder_role(FolderKind::Plain, EntryAccess::Unknown, false, true), "folder");
    }

    #[test]
    fn every_identity_has_its_own_role() {
        let mut roles = std::collections::BTreeSet::new();
        for kind in IDENTITIES {
            roles.insert(role_for_kind(kind));
        }
        assert_eq!(roles.len(), IDENTITIES.len());
        for role in roles {
            assert!(role.starts_with("folder-"));
        }
    }

    #[test]
    fn a_link_wins_over_a_lock_and_identity() {
        assert_eq!(folder_role(FolderKind::Plain, EntryAccess::ReadOnly, true, true), "folder-link");
        assert_eq!(folder_role(FolderKind::Documents, EntryAccess::ReadOnly, true, true), "folder-link");
        assert_eq!(folder_role(FolderKind::Plain, EntryAccess::ReadOnly, false, true), "folder-lock");
    }

    #[test]
    fn read_only_wins_over_identity() {
        assert_eq!(folder_role(FolderKind::Documents, EntryAccess::ReadOnly, false, true), "folder-lock");
    }

    #[test]
    fn a_link_wins_over_identity() {
        assert_eq!(folder_role(FolderKind::Plain, EntryAccess::Writable, true, true), "folder-link");
        assert_eq!(folder_role(FolderKind::Downloads, EntryAccess::Writable, true, true), "folder-link");
    }

    #[test]
    fn unknown_access_resolves_like_writable() {
        for kind in [FolderKind::Plain, FolderKind::Videos] {
            for linked in [false, true] {
                assert_eq!(
                    folder_role(kind, EntryAccess::Unknown, linked, true),
                    folder_role(kind, EntryAccess::Writable, linked, true)
                );
            }
        }
    }

    #[test]
    fn a_disabled_surface_returns_the_plain_folder() {
        for kind in IDENTITIES {
            for access in [EntryAccess::Unknown, EntryAccess::Writable, EntryAccess::ReadOnly] {
                for linked in [false, true] {
                    assert_eq!(folder_role(kind, access, linked, false), "folder");
                }
            }
        }
    }

    #[test]
    fn the_user_home_has_its_own_role() {
        assert_eq!(folder_role(FolderKind::User, EntryAccess::Writable, false, true), "folder-account");
    }

    #[test]
    fn every_role_is_required_and_has_a_filled_glyph_and_outline() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let mut roles: Vec<&str> = std::iter::once(role_for_kind(FolderKind::Plain))
            .chain(IDENTITIES.into_iter().map(role_for_kind))
            .collect();
        roles.extend(["folder-link", "folder-lock"]);

        for role in roles {
            assert!(REQUIRED_GLYPHS.contains(&role), "{role} should be required");
            let icon = catalog.role(role).expect("the role should exist");
            let definition = catalog.glyph(icon).expect("the role should have a glyph");
            assert!(definition.outline().is_some(), "{role} should have an outline");
            assert_ne!(definition.codepoint(IconStyle::Filled), '\0');
        }
    }
}
