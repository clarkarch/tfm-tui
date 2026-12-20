//! The keyboard owner published to handles outside the event loop.
//!
//! `ShellFocusAdapter` keeps the authoritative [`FocusTarget`]. A [`ShellHandle`]
//! cannot hold it because it crosses the event-loop boundary, so it reads one
//! atomic byte instead. This enum is the single owner of that wire format: the
//! writer encodes with [`KeyboardOwner::of`] and the reader decodes with
//! [`KeyboardOwner::from_code`], so the two can never drift apart.
//!
//! [`ShellHandle`]: crate::shell::ShellHandle

use super::{FocusTarget, WorkspaceRegion};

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
    pub(crate) const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Files),
            1 => Some(Self::Sidebar),
            2 => Some(Self::Preview),
            3 => Some(Self::Terminal),
            4 => Some(Self::Menu),
            5 => Some(Self::Toolbar),
            6 => Some(Self::ContextMenu),
            7 => Some(Self::Dialog),
            8 => Some(Self::InlineEdit),
            _ => None,
        }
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
