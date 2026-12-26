//! Shell mode values and the focus target restored when an overlay closes.
//!
//! Invariants: exactly one mode owns focus, and every suspended menu carries
//! the exact focus target and view it must restore.

use super::{HeaderButtonState, MenuView, OverlayPhase, ToolbarMode};
use crate::config::schema::SettingsCategory;
use crate::config::settings::SettingsModel;

/// The focus target to restore after the floating menu closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RestoreFocus {
    /// Restore a workspace region and the terminal drawer state behind it.
    Workspace {
        /// The workspace region to restore.
        region: WorkspaceRegion,
        /// The terminal drawer state to restore.
        terminal: TerminalDrawer,
    },
    /// Restore the terminal and its workspace return target.
    Terminal {
        /// The workspace region to restore after the terminal closes.
        return_to: WorkspaceRegion,
    },
    /// Restore a suspended menu and everything it was showing.
    Menu(Box<SuspendedMenu>),
}

/// A menu hidden behind a dialog or inline editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuspendedMenu {
    /// The focus target to restore when the menu closes.
    pub(super) return_to: Box<RestoreFocus>,
    /// The visible menu content.
    pub(super) view: MenuView,
    /// The Settings values in flight.
    pub(super) settings: SettingsModel,
    /// The close-button hover state.
    pub(super) close_button: HeaderButtonState,
    /// The header search-button hover state.
    pub(super) search_button: HeaderButtonState,
    /// The hovered Settings category, if any.
    pub(super) category_hover: Option<SettingsCategory>,
    /// The active key capture, if any.
    pub(super) capture: crate::keys::capture::CaptureState,
}

/// A region in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceRegion {
    /// The Places sidebar.
    Sidebar,
    /// The file browser.
    Files,
    /// The file preview.
    Preview,
}

/// Whether the terminal drawer is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalDrawer {
    /// The drawer is hidden.
    Closed,
    /// The drawer is visible and remembers the workspace focus to restore when it closes.
    Open {
        /// The workspace region that had focus when the drawer opened.
        return_to: WorkspaceRegion,
    },
}

/// The mutually exclusive focus and terminal states.
#[derive(Debug, Clone, PartialEq, Eq)]
// The menu payload owns the widget handles and Settings model; boxing it
// would churn every transition for a stack-size win the shell does not need.
#[allow(clippy::large_enum_variant, reason = "menu payload owns widget handles; one shell mode at a time")]
pub(crate) enum ShellMode {
    /// A workspace region has focus. The terminal drawer may still be visible.
    Workspace {
        /// The focused workspace region.
        focus: WorkspaceRegion,
        /// The terminal drawer state.
        terminal: TerminalDrawer,
    },
    /// The open terminal drawer has focus.
    Terminal {
        /// The workspace region to restore when the terminal closes.
        return_to: WorkspaceRegion,
    },
    /// The floating menu owns focus.
    Menu {
        /// The focus target to restore when the menu closes.
        return_to: RestoreFocus,
        /// The visible menu content.
        view: MenuView,
        /// The current Settings values.
        settings: SettingsModel,
        /// The close-button hover state.
        close_button: HeaderButtonState,
        /// The header search-button hover state.
        search_button: HeaderButtonState,
        /// The hovered Settings category, if any.
        category_hover: Option<SettingsCategory>,
        /// The active key capture, if any. Closing the menu drops it.
        capture: crate::keys::capture::CaptureState,
        /// Whether the menu is open or finishing its exit.
        phase: OverlayPhase,
    },
    /// A top-bar toolbar control owns focus.
    Toolbar {
        /// The active toolbar control.
        mode: ToolbarMode,
        /// The focus target to restore when the toolbar closes.
        return_to: RestoreFocus,
    },
    /// An anchored right-click menu owns focus.
    ContextMenu {
        /// The focus target to restore when the menu closes.
        return_to: RestoreFocus,
        /// The built menu.
        menu: crate::shell::context_menu::ContextMenu,
        /// Whether the menu is open or finishing its exit.
        phase: OverlayPhase,
    },
    /// A modal dialog owns focus.
    Dialog {
        /// The focus target to restore when it closes.
        return_to: RestoreFocus,
        /// The dialog.
        dialog: crate::shell::dialog::Dialog,
        /// Whether the dialog is open or finishing its exit.
        phase: OverlayPhase,
    },
    /// An inline name editor owns focus.
    InlineEdit {
        /// The focus target to restore when it closes.
        return_to: RestoreFocus,
        /// The editor.
        edit: crate::shell::inline_edit::InlineEdit,
        /// The row or tile to reveal while editing.
        path: std::path::PathBuf,
    },
}
