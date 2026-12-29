//! The remappable core actions and their stable metadata.

macro_rules! define_actions {
    ($(($variant:ident, $doc:literal, $name:literal, $label:literal, $help:literal, $default:expr)),* $(,)?) => {
        /// One remappable core action.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Action {
            $(
                #[doc = $doc]
                $variant,
            )*
        }

        impl Action {
            /// Every action in stable presentation order.
            #[must_use]
            pub fn all() -> std::vec::IntoIter<Self> {
                vec![$(Self::$variant),*].into_iter()
            }

            /// Whether the action runs regardless of which region owns focus.
            ///
            /// App-level keys stay live while the floating menu owns input.
            #[must_use]
            pub const fn is_app_level(self) -> bool {
                matches!(
                    self,
                    Self::Quit
                        | Self::Restart
                        | Self::Menu
                        | Self::Help
                        | Self::Palette
                        | Self::ToggleTerminal
                        | Self::TogglePreview
                        | Self::ToggleSidebar
                        | Self::DebugOverlay
                        | Self::Console
                )
            }

            /// The stable command name used in TOML and the keymap engine.
            #[must_use]
            pub fn command_name(self) -> &'static str {
                match self { $(Self::$variant => $name,)* }
            }

            /// The label shown in the palette and help panel.
            #[must_use]
            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label,)* }
            }

            /// The short description shown in the palette.
            #[must_use]
            pub fn help(self) -> &'static str {
                match self { $(Self::$variant => $help,)* }
            }

            /// The default shortcut list for the `TfM` preset.
            #[must_use]
            pub fn default_bindings(self) -> &'static [&'static str] {
                match self { $(Self::$variant => $default,)* }
            }

            /// Find an action by its command name.
            #[must_use]
            pub fn from_name(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$variant),)* _ => None }
            }
        }
    };
}

define_actions! {
    (Quit, "Quit tfm.", "app.quit", "Quit", "Leave tfm.", &["ctrl+q"]),
    (Restart, "Restart tfm.", "app.restart", "Restart", "Restart tfm.", &["ctrl+alt+r"]),
    (Menu, "Open the global menu.", "app.menu", "Menu", "Open the main menu.", &["escape"]),
    (Help, "Open help.", "app.help", "Help", "Open the help panel.", &["f1"]),
    (Palette, "Open the command palette.", "app.palette", "Command palette", "Search commands.", &["ctrl+p", "ctrl+shift+p"]),
    (DebugOverlay, "Show native frame statistics.", "app.debug-overlay", "Debug overlay", "Show frame statistics.", &["ctrl+alt+d"]),
    (Console, "Show the log console.", "app.console", "Console", "Show the log console.", &["ctrl+shift+l"]),
    (Copy, "Copy the selection.", "file.copy", "Copy", "Copy the selected items.", &["ctrl+c"]),
    (Cut, "Cut the selection.", "file.cut", "Cut", "Cut the selected items.", &["ctrl+x"]),
    (Paste, "Paste the clipboard.", "file.paste", "Paste", "Paste copied items.", &["ctrl+v"]),
    (Duplicate, "Duplicate the selection.", "file.duplicate", "Duplicate", "Copy items next to the originals.", &["ctrl+d"]),
    (Trash, "Trash the selection.", "file.trash", "Trash", "Move items to Trash.", &["delete"]),
    (DeleteForever, "Delete permanently.", "file.delete-forever", "Delete forever", "Delete items for good.", &["shift+delete"]),
    (Rename, "Rename the focused item.", "file.rename", "Rename", "Rename one item in place.", &["f2"]),
    (Undo, "Undo the latest operation.", "file.undo", "Undo", "Undo the last file change.", &["ctrl+z"]),
    (Redo, "Redo the undone operation.", "file.redo", "Redo", "Redo the undone change.", &["ctrl+shift+z"]),
    (NewFile, "Create a new file.", "file.new-file", "New file", "Create a file in place.", &["ctrl+n"]),
    (NewFolder, "Create a new folder.", "file.new-folder", "New folder", "Create a folder in place.", &["ctrl+shift+n"]),
    (Parent, "Open the parent directory.", "nav.parent", "Parent", "Go up one folder.", &["backspace"]),
    (HistoryBack, "Go back in history.", "nav.back", "Back", "Go to the previous place.", &["alt+left"]),
    (HistoryForward, "Go forward in history.", "nav.forward", "Forward", "Go to the next place.", &["alt+right"]),
    (Home, "Open the home directory.", "nav.home", "Home", "Go to your home folder.", &["alt+home"]),
    (PathEditor, "Edit the current path.", "nav.path-editor", "Edit path", "Edit the path.", &["ctrl+l"]),
    (MoveUp, "Focus one grid row up.", "move.up", "Up", "Move up one row, or one item in the list.", &["up"]),
    (MoveDown, "Focus one grid row down.", "move.down", "Down", "Move down one row, or one item in the list.", &["down"]),
    (MoveLeft, "Focus the previous entry.", "move.left", "Left", "Move left one item.", &["left"]),
    (MoveRight, "Focus the next entry.", "move.right", "Right", "Move right.", &["right"]),
    (MoveFirst, "Focus the first entry.", "move.first", "First", "Move to the first item.", &["home"]),
    (MoveLast, "Focus the last entry.", "move.last", "Last", "Move to the last item.", &["end"]),
    (PageUp, "Focus one page up.", "move.page-up", "Page up", "Move up one page.", &["pageup"]),
    (PageDown, "Focus one page down.", "move.page-down", "Page down", "Move down one page.", &["pagedown"]),
    (RangeUp, "Extend the selection one grid row up.", "select.range-up", "Range up", "Extend the selection up.", &["shift+up"]),
    (RangeDown, "Extend the selection one grid row down.", "select.range-down", "Range down", "Extend the selection down.", &["shift+down"]),
    (RangeLeft, "Extend the selection one entry left.", "select.range-left", "Range left", "Extend the selection left.", &["shift+left"]),
    (RangeRight, "Extend the selection one entry right.", "select.range-right", "Range right", "Extend the selection right.", &["shift+right"]),
    (RangeFirst, "Extend the selection to the first entry.", "select.range-first", "Range to first", "Extend the selection to the first item.", &["shift+home"]),
    (RangeLast, "Extend the selection to the last entry.", "select.range-last", "Range to last", "Extend the selection to the last item.", &["shift+end"]),
    (Open, "Open the focused entry.", "move.open", "Open", "Open or run the focused item.", &["enter"]),
    (ToggleSelection, "Toggle the focused entry.", "select.toggle", "Toggle selection", "Select or deselect one item.", &["space"]),
    (SelectAll, "Select every entry.", "select.all", "Select all", "Select every visible item.", &["ctrl+a"]),
    (ToggleHidden, "Show or hide dotfiles.", "view.hidden", "Hidden files", "Show or hide dotfiles.", &["ctrl+h"]),
    (ReloadPlaces, "Reload sidebar places.", "view.reload-places", "Refresh places", "Refresh the places sidebar.", &["ctrl+shift+r"]),
    (TogglePreview, "Show or hide the preview.", "view.preview", "Preview", "Show or hide the preview.", &["alt+p"]),
    (ToggleSidebar, "Show or hide the sidebar.", "view.sidebar", "Sidebar", "Show or hide the sidebar.", &["ctrl+b"]),
    (SwitchView, "Switch grid and list view.", "view.switch", "Switch view", "Switch between grid and list.", &["ctrl+g"]),
    (ZoomIn, "Zoom the grid in.", "view.zoom-in", "Zoom in", "Make tiles bigger.", &["ctrl+="]),
    (ZoomOut, "Zoom the grid out.", "view.zoom-out", "Zoom out", "Make tiles smaller.", &["ctrl+-"]),
    (NewTab, "Open a new tab.", "tab.new", "New tab", "Open a new tab.", &["ctrl+t"]),
    (CloseTab, "Close the current tab.", "tab.close", "Close tab", "Close the current tab.", &["ctrl+w"]),
    (NextTab, "Go to the next tab.", "tab.next", "Next tab", "Go to the next tab.", &["ctrl+tab"]),
    (PreviousTab, "Go to the previous tab.", "tab.previous", "Previous tab", "Go to the previous tab.", &["ctrl+shift+tab"]),
    (ToggleDualPane, "Toggle the dual pane.", "pane.toggle", "Dual pane", "Show or hide the second pane.", &["ctrl+shift+d"]),
    (SwitchPane, "Switch the focused pane.", "pane.switch", "Switch pane", "Move focus to the other pane.", &["ctrl+alt+tab"]),
    (CopyToOtherPane, "Copy to the other pane.", "pane.copy", "Copy to pane", "Copy the selection to the other pane.", &["ctrl+alt+c"]),
    (MoveToOtherPane, "Move to the other pane.", "pane.move", "Move to pane", "Move the selection to the other pane.", &["ctrl+alt+m"]),
    (OpenInOtherPane, "Open in the other pane.", "pane.open", "Open in other pane", "Open the focused item in the other pane.", &["ctrl+alt+enter"]),
    (ToggleTerminal, "Toggle the terminal drawer.", "terminal.toggle", "Terminal", "Open or close the shell.", &["ctrl+`"]),
    (ExtractHere, "Extract an archive here.", "archive.extract", "Extract here", "Extract into this folder.", &["ctrl+shift+e"]),
    (CompressTo, "Compress a selection.", "archive.compress", "Compress", "Create an archive.", &["ctrl+shift+a"]),
    (OpenWith, "Open with another app.", "file.open-with", "Open with", "Choose an application.", &["ctrl+shift+o"]),
    (Properties, "Show item properties.", "file.properties", "Properties", "Show details and permissions.", &["alt+enter"]),
    (Run, "Run an executable.", "file.run", "Run", "Run the selected program.", &["ctrl+enter"]),
    (RunInTerminal, "Run in the terminal.", "file.run-terminal", "Run in terminal", "Run the selected program in the shell.", &["ctrl+shift+enter"]),
    (Bookmark, "Toggle the folder bookmark.", "file.bookmark", "Bookmark", "Add or remove the focused folder bookmark.", &[]),
    (Sort, "Choose a sort mode.", "listing.sort", "Sort", "Change the sort order.", &["ctrl+shift+s"]),
    (Search, "Search the listing.", "listing.search", "Search", "Search the listing.", &["ctrl+f"]),
    (ReverseSort, "Reverse the sort order.", "listing.reverse-sort", "Reverse sort", "Reverse the sort direction.", &["ctrl+alt+s"]),
    (RefreshListing, "Refresh this listing.", "listing.refresh", "Refresh listing", "Refresh the current folder.", &["f5", "ctrl+r"]),
    (InvertSelection, "Invert the selection.", "select.invert", "Invert selection", "Select the items that aren't.", &["ctrl+shift+i"]),
    (EmptyTrash, "Empty Trash.", "trash.empty", "Empty Trash", "Permanently empty Trash.", &[]),
    (Restore, "Restore trashed items.", "trash.restore", "Restore", "Restore items to where they were.", &[]),
    (Eject, "Eject a device.", "device.eject", "Eject", "Safely remove a device.", &[]),
    (Mount, "Mount a network location.", "device.mount", "Mount", "Connect a network share.", &[]),
    (Disconnect, "Disconnect a network location.", "device.disconnect", "Disconnect", "Disconnect a network share.", &[]),
}

#[cfg(test)]
mod tests {
    use super::Action;

    #[test]
    fn every_action_has_a_stable_unique_name() {
        let names: Vec<_> = Action::all().map(Action::command_name).collect();
        assert_eq!(names.len(), 74);
        for name in &names {
            assert_eq!(names.iter().filter(|candidate| **candidate == *name).count(), 1);
            assert_eq!(Action::from_name(name).map(Action::command_name), Some(*name));
        }
    }

    #[test]
    fn the_debug_overlay_action_is_remappable_and_app_level() {
        let action = Action::DebugOverlay;
        assert_eq!(action.command_name(), "app.debug-overlay");
        assert_eq!(action.label(), "Debug overlay");
        assert_eq!(action.help(), "Show frame statistics.");
        assert_eq!(action.default_bindings(), ["ctrl+alt+d"]);
        assert!(action.is_app_level());
        for preset in [crate::keys::presets::KeymapPreset::Tfm, crate::keys::presets::KeymapPreset::Yazi] {
            assert_eq!(preset.bindings().get(action), ["ctrl+alt+d"], "{preset:?} keeps the default");
        }
    }

    #[test]
    fn the_sidebar_action_takes_ctrl_b_and_is_app_level() {
        use crate::keys::presets::KeymapPreset;

        let action = Action::ToggleSidebar;
        assert_eq!(action.command_name(), "view.sidebar");
        assert_eq!(action.label(), "Sidebar");
        assert_eq!(action.help(), "Show or hide the sidebar.");
        assert_eq!(action.default_bindings(), ["ctrl+b"]);
        assert!(action.is_app_level());
        assert_eq!(KeymapPreset::Tfm.bindings().get(action), ["ctrl+b"], "TfM binds the sidebar");
        assert_eq!(KeymapPreset::Yazi.bindings().get(action), ["ctrl+shift+b"], "Yazi keeps ctrl+b for paging");
    }

    #[test]
    fn the_console_action_takes_ctrl_shift_l_and_is_app_level() {
        let action = Action::Console;
        assert_eq!(action.command_name(), "app.console");
        assert_eq!(action.label(), "Console");
        assert_eq!(action.help(), "Show the log console.");
        assert_eq!(action.default_bindings(), ["ctrl+shift+l"]);
        assert!(action.is_app_level());
        for preset in [crate::keys::presets::KeymapPreset::Tfm, crate::keys::presets::KeymapPreset::Yazi] {
            assert_eq!(preset.bindings().get(action), ["ctrl+shift+l"], "{preset:?} binds the console");
        }
        assert_eq!(
            Action::RunInTerminal.default_bindings(),
            ["ctrl+shift+enter"],
            "the console does not steal an existing binding"
        );
    }

    #[test]
    fn labels_and_help_are_not_empty() {
        for action in Action::all() {
            assert_ne!(action.label(), "");
            assert_ne!(action.help(), "");
        }
    }
}
