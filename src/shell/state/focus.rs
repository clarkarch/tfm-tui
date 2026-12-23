//! The keyboard owner published to handles outside the event loop.
//!
//! `ShellFocusAdapter` keeps the authoritative [`FocusTarget`]. A [`ShellHandle`]
//! cannot hold it because it crosses the event-loop boundary, so it reads one
//! atomic byte instead. This enum is the single owner of that wire format: the
//! writer encodes with [`KeyboardOwner::of`] and the reader decodes with
//! [`KeyboardOwner::from_code`], so the two can never drift apart.
//!
//! [`ShellHandle`]: crate::shell::ShellHandle

use super::WorkspaceRegion;

/// The current focus target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    /// A workspace region has focus.
    Workspace(WorkspaceRegion),
    /// The terminal drawer has focus.
    Terminal,
    /// The floating menu has focus.
    Menu,
    /// A top-bar toolbar control has focus.
    Toolbar,
    /// An anchored context menu has focus.
    ContextMenu,
    /// A modal dialog has focus.
    Dialog,
    /// An inline editor has focus.
    InlineEdit,
}

impl FocusTarget {
    /// Whether a bare printable key may start a search from here.
    ///
    /// Every workspace region qualifies: a place click leaves the keyboard on
    /// the sidebar and the preview is read-only, so neither may swallow the
    /// key that the file area would use to search.
    pub(crate) const fn accepts_type_search(self) -> bool {
        matches!(self, Self::Workspace(_))
    }
}

/// One keyboard owner in its stable wire representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum KeyboardOwner {
    /// The file area.
    Files = 0,
    /// The Places sidebar.
    Sidebar = 1,
    /// The preview pane.
    Preview = 2,
    /// The terminal drawer.
    Terminal = 3,
    /// The floating menu.
    Menu = 4,
    /// A top-bar toolbar control.
    Toolbar = 5,
    /// The anchored context menu.
    ContextMenu = 6,
    /// A modal dialog.
    Dialog = 7,
    /// The inline editor.
    InlineEdit = 8,
}

impl KeyboardOwner {
    /// Every owner exactly once. `from_code` reads this table, so a code is
    /// never decoded into a variant the table does not name.
    const ALL: [Self; 9] = [
        Self::Files,
        Self::Sidebar,
        Self::Preview,
        Self::Terminal,
        Self::Menu,
        Self::Toolbar,
        Self::ContextMenu,
        Self::Dialog,
        Self::InlineEdit,
    ];

    /// The owner for one focus target.
    pub(crate) const fn of(target: FocusTarget) -> Self {
        match target {
            FocusTarget::Workspace(WorkspaceRegion::Files) => Self::Files,
            FocusTarget::Workspace(WorkspaceRegion::Sidebar) => Self::Sidebar,
            FocusTarget::Workspace(WorkspaceRegion::Preview) => Self::Preview,
            FocusTarget::Terminal => Self::Terminal,
            FocusTarget::Menu => Self::Menu,
            FocusTarget::Toolbar => Self::Toolbar,
            FocusTarget::ContextMenu => Self::ContextMenu,
            FocusTarget::Dialog => Self::Dialog,
            FocusTarget::InlineEdit => Self::InlineEdit,
        }
    }

    /// The wire code the handle stores.
    // A `repr(u8)` discriminant is exactly one byte; this is the one place
    // that reads it.
    #[allow(clippy::as_conversions, reason = "a repr(u8) enum to its discriminant is exact")]
    pub(crate) const fn code(self) -> u8 {
        self as u8
    }

    /// Decode a wire code. `None` means the handle never saw a published owner.
    // A `repr(u8)` discriminant is exactly one byte; this is the one place
    // that compares it.
    #[allow(clippy::as_conversions, reason = "a repr(u8) enum to its discriminant is exact")]
    #[allow(clippy::indexing_slicing, reason = "the index is bounded by ALL.len()")]
    pub(crate) const fn from_code(code: u8) -> Option<Self> {
        let mut index = 0;
        while index < Self::ALL.len() {
            let owner = Self::ALL[index];
            if owner as u8 == code {
                return Some(owner);
            }
            index += 1;
        }
        None
    }

    /// The layer name reported by [`ShellHandle::focus_label`].
    ///
    /// [`ShellHandle::focus_label`]: crate::shell::ShellHandle::focus_label
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Sidebar => "sidebar",
            Self::Preview => "preview",
            Self::Terminal => "terminal",
            Self::Menu => "menu",
            Self::Toolbar => "toolbar",
            Self::ContextMenu => "context-menu",
            Self::Dialog => "dialog",
            Self::InlineEdit => "inline",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::KeyboardOwner;

    #[test]
    fn every_owner_round_trips_through_its_wire_code() {
        for owner in KeyboardOwner::ALL {
            assert_eq!(KeyboardOwner::from_code(owner.code()), Some(owner), "{owner:?} did not round trip");
        }
        let mut codes: Vec<u8> = KeyboardOwner::ALL.iter().map(|owner| owner.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), KeyboardOwner::ALL.len(), "every owner has a distinct code");
        assert_eq!(KeyboardOwner::from_code(9), None, "an unwritten byte is explicit");
    }
}
