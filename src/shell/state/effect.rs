//! The effects a shell transition asks the runtime to apply.
//!
//! ## Invariants
//!
//! - An effect is a request, never a mutation: the runtime applies it, and the
//!   state has already moved by the time it runs.
//! - Every variant names exactly the surface or subsystem that must react, so a
//!   one-shot action and a value change stay distinguishable.
//!
//! ## Runtime split
//!
//! [`ShellEffect::SettingChanged`] and [`ShellEffect::ResetSettings`] carry
//! validated theme state and are applied by the runtime sink where a `Cx`
//! exists. The App-only effect router keeps exhaustive arms for them for direct
//! callers, but it must never be handed one: it can repaint widgets, not re-run
//! the live theme and layout pass those variants require. This module is the
//! only producer, and both variants leave through the `Cx`-aware sink.

use super::{FocusTarget, ShellNotice};
use crate::browser::SortMode;
use crate::config::OverlayCorner;
use crate::config::writer::ConfigChange;
use crate::fs::location::Location;
use crate::panes::layout::PaneSide;
use crate::theme::ThemeSettings;

/// An effect that the `OpenTUI` runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellEffect {
    /// Focus moved to a new target.
    Focus(FocusTarget),
    /// The keyboard moved to one side of a visible split.
    ActivatePane(PaneSide),
    /// Clear one pane's selection after a keyboard pane switch.
    ClearPaneSelection(PaneSide),
    /// The responsive layout changed.
    Layout,
    /// The terminal drawer became visible or hidden.
    TerminalVisibility(bool),
    /// The debug overlay visibility or corner changed.
    DebugOverlay {
        /// Whether the overlay should be visible.
        visible: bool,
        /// The corner it should sit in.
        corner: OverlayCorner,
    },
    /// The shell notice changed.
    Notice(Option<ShellNotice>),
    /// The floating menu content or selection changed.
    MenuChanged,
    /// Open one URL with the desktop opener.
    OpenUrl(String),
    /// The update row asked for a check, confirm, or install.
    UpdateRequest(crate::update::UpdateRequest),
    /// The default-manager prompt asked for a check, offer, or answer.
    DesktopRequest(super::DesktopPromptRequest),
    /// One live default-manager answer settled and reports its toast.
    DesktopAnswer(crate::desktop::default_manager::PromptAnswerResult),
    /// The top-bar toolbar mode or draft changed.
    ToolbarChanged,
    /// The sort popup chose a mode; the runtime applies the browser transition.
    SortChosen(SortMode),
    /// A validated path-editor commit; the runtime navigates through its helper.
    NavigatePath(Location),
    /// Apply and save one validated Settings change.
    SettingChanged {
        /// The next validated theme settings.
        settings: ThemeSettings,
        /// The exact config change to persist.
        change: ConfigChange,
    },
    /// Reset every setting to its default and save. The payload lists one
    /// change per restored setting so the runtime replays every live surface.
    ResetSettings(Vec<ConfigChange>),
    /// Persist one config change without theme settings attached.
    ConfigChanged(ConfigChange),
    /// Clear the thumbnail and icon caches on disk and in memory.
    ClearCache,
    /// Close the context menu.
    ContextMenuClosed,
    /// The context-menu rows or cursor changed.
    ContextMenuChanged,
    /// The Settings context page changed.
    ContextPageChanged,
    /// The dialog changed.
    DialogChanged,
    /// The dialog closed.
    DialogClosed,
    /// Open the command editor.
    OpenCommandEditor(Option<crate::config::CustomCommandId>),
    /// Open a dialog.
    OpenDialog(crate::shell::dialog::Dialog),
    /// The inline editor changed.
    InlineEditChanged,
    /// The inline editor closed.
    InlineEditClosed,
    /// The inline editor was cancelled and owns a placeholder to remove.
    InlineCancelled {
        /// The placeholder path.
        placeholder: std::path::PathBuf,
    },
    /// The inline editor submitted.
    InlineSubmitted {
        /// The edit that produced it.
        edit: crate::shell::inline_edit::InlineEdit,
        /// The target, or `None` for an unchanged rename.
        target: Option<std::path::PathBuf>,
    },
    /// Quit the application.
    Quit,
}
