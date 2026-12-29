//! The built-in command catalog.
//!
//! One variant per row the document can name. The parent module owns the
//! document, the layout, the submenus, and parsing; this module owns only the
//! stable token, label, icon, danger flag, and surface relevance of each
//! built-in.
//!
//! ## Invariants
//!
//! - [`BuiltinCommand::ALL`] holds every variant exactly once.
//! - A token round-trips through [`BuiltinCommand::name`] and
//!   [`BuiltinCommand::parse`].
//! - Every shipped row has a working runtime action; a row whose target does
//!   not fit is disabled by the live menu, never dropped from the catalog.

use super::MenuSurface;

/// A built-in command with a stable config name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinCommand {
    /// Open the target.
    Open,
    /// Copy the targets.
    Copy,
    /// Cut the targets.
    Cut,
    /// Paste into the clicked folder or background.
    Paste,
    /// Duplicate beside the source.
    Duplicate,
    /// Rename inline.
    Rename,
    /// Move to Trash.
    Trash,
    /// Restore from Trash.
    Restore,
    /// Delete permanently.
    DeleteForever,
    /// Empty every trash root.
    EmptyTrash,
    /// Create a new file.
    NewFile,
    /// Create a new folder.
    NewFolder,
    /// Select every entry.
    SelectAll,
    /// Open in a new tab.
    OpenInNewTab,
    /// Open in a new pane.
    OpenInNewPane,
    /// Open a terminal at the path.
    OpenTerminalHere,
    /// Mount a partition.
    Mount,
    /// Open with the default application.
    OpenWithDefault,
    /// Choose another application.
    OpenWithOther,
    /// Run an executable.
    Run,
    /// Run in the embedded terminal.
    RunInTerminal,
    /// Show properties.
    Properties,
    /// Toggle a bookmark.
    Bookmark,
    /// Compress.
    Compress,
    /// Extract.
    Extract,
    /// Eject a device.
    Eject,
    /// Disconnect a share.
    Disconnect,
    /// Copy the path text.
    CopyPath,
    /// Show the item in the preview pane.
    Preview,
    /// Open the parent in the embedded terminal.
    OpenInTerminal,
    /// The header text row.
    Header,
    /// The fallback `No Actions` row.
    NoActions,
    /// Open the menu editor.
    Customize,
    /// Refresh the current listing.
    Refresh,
    /// Open the help panel.
    Help,
}

impl BuiltinCommand {
    /// Every built-in command.
    pub const ALL: [Self; 35] = [
        Self::Open,
        Self::Copy,
        Self::Cut,
        Self::Paste,
        Self::Duplicate,
        Self::Rename,
        Self::Trash,
        Self::Restore,
        Self::DeleteForever,
        Self::EmptyTrash,
        Self::NewFile,
        Self::NewFolder,
        Self::SelectAll,
        Self::OpenInNewTab,
        Self::OpenInNewPane,
        Self::OpenTerminalHere,
        Self::Mount,
        Self::OpenWithDefault,
        Self::OpenWithOther,
        Self::Run,
        Self::RunInTerminal,
        Self::Properties,
        Self::Bookmark,
        Self::Compress,
        Self::Extract,
        Self::Eject,
        Self::Disconnect,
        Self::CopyPath,
        Self::Preview,
        Self::OpenInTerminal,
        Self::Header,
        Self::NoActions,
        Self::Customize,
        Self::Refresh,
        Self::Help,
    ];

    /// The stable token.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Copy => "copy",
            Self::Cut => "cut",
            Self::Paste => "paste",
            Self::Duplicate => "duplicate",
            Self::Rename => "rename",
            Self::Trash => "trash",
            Self::Restore => "restore",
            Self::DeleteForever => "delete-forever",
            Self::EmptyTrash => "empty-trash",
            Self::NewFile => "new-file",
            Self::NewFolder => "new-folder",
            Self::SelectAll => "select-all",
            Self::OpenInNewTab => "open-in-new-tab",
            Self::OpenInNewPane => "open-in-new-pane",
            Self::OpenTerminalHere => "open-terminal-here",
            Self::Mount => "mount",
            Self::OpenWithDefault => "open-with-default",
            Self::OpenWithOther => "open-with-other",
            Self::Run => "run",
            Self::RunInTerminal => "run-in-terminal",
            Self::Properties => "properties",
            Self::Bookmark => "bookmark",
            Self::Compress => "compress",
            Self::Extract => "extract",
            Self::Eject => "eject",
            Self::Disconnect => "disconnect",
            Self::CopyPath => "copy-path",
            Self::Preview => "preview",
            Self::OpenInTerminal => "open-in-terminal",
            Self::Header => "header",
            Self::NoActions => "no-actions",
            Self::Customize => "customize",
            Self::Refresh => "refresh",
            Self::Help => "help",
        }
    }

    /// Parses a stable token.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|command| command.name() == text)
    }

    /// The base label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Copy => "Copy",
            Self::Cut => "Cut",
            Self::Paste => "Paste",
            Self::Duplicate => "Duplicate",
            Self::Rename => "Rename",
            Self::Trash => "Move to Trash",
            Self::Restore => "Restore",
            Self::DeleteForever => "Delete Permanently",
            Self::EmptyTrash => "Empty Trash",
            Self::NewFile => "New File",
            Self::NewFolder => "New Folder",
            Self::SelectAll => "Select All",
            Self::OpenInNewTab => "Open in New Tab",
            Self::OpenInNewPane => "Open in New Pane",
            Self::OpenTerminalHere => "Open Terminal Here",
            Self::Mount => "Mount",
            Self::OpenWithDefault => "Open With Default App",
            Self::OpenWithOther => "Open With…",
            Self::Run => "Run",
            Self::RunInTerminal => "Run in Terminal",
            Self::Properties => "Properties…",
            Self::Bookmark => "Bookmark",
            Self::Compress => "Compress To…",
            Self::Extract => "Extract Here",
            Self::Eject => "Eject",
            Self::Disconnect => "Disconnect",
            Self::CopyPath => "Copy Path",
            Self::Preview => "Preview",
            Self::OpenInTerminal => "Open in Terminal",
            Self::Header => "",
            Self::NoActions => "No Actions",
            Self::Customize => "Customize This Menu…",
            Self::Refresh => "Refresh",
            Self::Help => "Help",
        }
    }

    /// The semantic icon role.
    ///
    /// `Open` names the file artwork; the builder swaps in the folder icon on a
    /// directory target.
    #[must_use]
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Open | Self::OpenWithDefault => "generic-file",
            Self::OpenInNewTab => "plus",
            Self::OpenInNewPane => "folder",
            Self::Copy | Self::CopyPath => "content-copy",
            Self::Cut => "content-cut",
            Self::Paste => "content-paste",
            Self::Duplicate => "content-duplicate",
            Self::Rename => "pencil",
            Self::Trash | Self::DeleteForever | Self::EmptyTrash => "trash",
            Self::Restore | Self::Refresh => "rotate-left",
            Self::NewFile => "file",
            Self::NewFolder => "folder-plus",
            Self::SelectAll => "select-all",
            Self::OpenTerminalHere | Self::RunInTerminal | Self::OpenInTerminal => "terminal",
            Self::Mount => "drive",
            Self::OpenWithOther | Self::Customize => "cog",
            Self::Run => "play",
            Self::Properties => "information",
            Self::Bookmark => "star",
            Self::Compress | Self::Extract => "archive",
            Self::Eject => "eject",
            Self::Disconnect => "network",
            Self::Preview => "eye",
            Self::Help => "help",
            Self::Header | Self::NoActions => "",
        }
    }

    /// Whether the command is destructive.
    #[must_use]
    pub const fn danger(self) -> bool {
        matches!(self, Self::Trash | Self::DeleteForever | Self::EmptyTrash)
    }

    /// Whether the row ships.
    ///
    /// Availability means the row exists in the catalog and the default or inserted
    /// layout may hold it. The live menu decides per target whether it is enabled.
    #[must_use]
    pub const fn available(self) -> bool {
        matches!(
            self,
            Self::Open
                | Self::Copy
                | Self::Cut
                | Self::Paste
                | Self::Duplicate
                | Self::Rename
                | Self::Trash
                | Self::Restore
                | Self::DeleteForever
                | Self::EmptyTrash
                | Self::NewFile
                | Self::NewFolder
                | Self::SelectAll
                | Self::OpenInNewTab
                | Self::OpenInNewPane
                | Self::OpenTerminalHere
                | Self::Mount
                | Self::OpenWithDefault
                | Self::OpenWithOther
                | Self::Preview
                | Self::OpenInTerminal
                | Self::RunInTerminal
                | Self::Run
                | Self::Properties
                | Self::Bookmark
                | Self::Compress
                | Self::Extract
                | Self::Header
                | Self::NoActions
                | Self::Customize
                | Self::Refresh
                | Self::Help
        )
    }

    /// Whether a menu on this surface may offer this command.
    ///
    /// The layout editor and the live menu both read this one predicate; the
    /// live menu adds target-dependent checks on top. A command whose target
    /// check fails is hidden, but a command this predicate rejects can never
    /// appear however suitable the target is.
    #[must_use]
    pub const fn applies_to(self, surface: MenuSurface) -> bool {
        match self {
            Self::Copy
            | Self::Cut
            | Self::Duplicate
            | Self::Trash
            | Self::Rename
            | Self::OpenWithDefault
            | Self::OpenWithOther
            | Self::Preview
            | Self::OpenInTerminal
            | Self::RunInTerminal
            | Self::OpenInNewTab
            | Self::OpenInNewPane => matches!(surface, MenuSurface::Files),
            Self::Restore | Self::DeleteForever => matches!(surface, MenuSurface::Trash),
            Self::Paste => matches!(surface, MenuSurface::Files | MenuSurface::Background | MenuSurface::Sidebar),
            Self::NewFile | Self::NewFolder => matches!(surface, MenuSurface::Background),
            Self::SelectAll => matches!(surface, MenuSurface::Files | MenuSurface::Background | MenuSurface::Trash),
            Self::EmptyTrash => matches!(surface, MenuSurface::Trash | MenuSurface::Sidebar),
            Self::Properties => matches!(surface, MenuSurface::Files | MenuSurface::Background),
            Self::Run
            | Self::Bookmark
            | Self::Compress
            | Self::Extract
            | Self::Eject
            | Self::Disconnect
            | Self::CopyPath => matches!(surface, MenuSurface::Files | MenuSurface::Sidebar),
            Self::Open
            | Self::OpenTerminalHere
            | Self::Mount
            | Self::Customize
            | Self::Header
            | Self::NoActions
            | Self::Refresh
            | Self::Help => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BuiltinCommand;
    use std::collections::BTreeSet;

    #[test]
    fn every_listed_builtin_has_one_unique_round_tripping_token() {
        let mut tokens = BTreeSet::new();
        for command in BuiltinCommand::ALL {
            assert!(tokens.insert(command.name()), "{} is listed twice", command.name());
            assert_eq!(BuiltinCommand::parse(command.name()), Some(command), "{} round-trips", command.name());
        }
        assert_eq!(tokens.len(), BuiltinCommand::ALL.len());
    }
}
