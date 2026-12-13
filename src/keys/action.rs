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
                        | Self::DebugOverlay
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
    (Restart, "Restart tfm.", "app.restart", "Restart", "Restart the application.", &["ctrl+alt+r"]),
    (Menu, "Open the global menu.", "app.menu", "Menu", "Open the global menu.", &[]),
    (Help, "Open help.", "app.help", "Help", "Open the on-demand help.", &["f1"]),
    (Palette, "Open the command palette.", "app.palette", "Command palette", "Search commands.", &["ctrl+p"]),
    (DebugOverlay, "Show native frame statistics.", "app.debug-overlay", "Debug overlay", "Show native frame statistics.", &["f9"]),
    (Copy, "Copy the selection.", "file.copy", "Copy", "Copy selected files.", &["ctrl+c"]),
    (Cut, "Cut the selection.", "file.cut", "Cut", "Cut selected files.", &["ctrl+x"]),
    (Paste, "Paste the clipboard.", "file.paste", "Paste", "Paste pending files.", &["ctrl+v"]),
    (Duplicate, "Duplicate the selection.", "file.duplicate", "Duplicate", "Copy files beside their originals.", &["ctrl+d"]),
    (Trash, "Trash the selection.", "file.trash", "Trash", "Move files to Trash.", &["delete"]),
    (DeleteForever, "Delete permanently.", "file.delete-forever", "Delete forever", "Remove items permanently.", &["shift+delete"]),
    (Rename, "Rename the focused item.", "file.rename", "Rename", "Rename one item inline.", &["f2"]),
    (Undo, "Undo the latest operation.", "file.undo", "Undo", "Undo the last file operation.", &["ctrl+z"]),
    (Redo, "Redo the undone operation.", "file.redo", "Redo", "Reapply an undone operation.", &["ctrl+y"]),
    (NewFile, "Create a new file.", "file.new-file", "New file", "Create a file inline.", &["ctrl+alt+n"]),
    (NewFolder, "Create a new folder.", "file.new-folder", "New folder", "Create a folder inline.", &["ctrl+shift+n"]),
    (Parent, "Open the parent directory.", "nav.parent", "Parent", "Move to the parent directory.", &["backspace", "alt+up"]),
    (HistoryBack, "Go back in history.", "nav.back", "Back", "Move to the previous location.", &["alt+left"]),
    (HistoryForward, "Go forward in history.", "nav.forward", "Forward", "Move to the next location.", &["alt+right"]),
    (Home, "Open the home directory.", "nav.home", "Home", "Jump to the home directory.", &["alt+home"]),
    (PathEditor, "Edit the current path.", "nav.path-editor", "Edit path", "Edit the path directly.", &["ctrl+l"]),
    (MoveUp, "Focus one grid row up.", "move.up", "Up", "Move focus up one grid row, or one entry in list.", &["up"]),
    (MoveDown, "Focus one grid row down.", "move.down", "Down", "Move focus down one grid row, or one entry in list.", &["down"]),
    (MoveLeft, "Focus the previous entry.", "move.left", "Left", "Move focus left one entry.", &["left"]),
    (MoveRight, "Focus the next entry.", "move.right", "Right", "Move focus right.", &["right"]),
    (MoveFirst, "Focus the first entry.", "move.first", "First", "Move focus to the first entry.", &["home"]),
    (MoveLast, "Focus the last entry.", "move.last", "Last", "Move focus to the last entry.", &["end"]),
    (PageUp, "Focus one page up.", "move.page-up", "Page up", "Move focus up one page.", &["pageup"]),
    (PageDown, "Focus one page down.", "move.page-down", "Page down", "Move focus down one page.", &["pagedown"]),
    (RangeUp, "Extend the selection one grid row up.", "select.range-up", "Range up", "Extend the selection upward.", &["shift+up"]),
    (RangeDown, "Extend the selection one grid row down.", "select.range-down", "Range down", "Extend the selection downward.", &["shift+down"]),
    (RangeLeft, "Extend the selection one entry left.", "select.range-left", "Range left", "Extend the selection leftward.", &["shift+left"]),
    (RangeRight, "Extend the selection one entry right.", "select.range-right", "Range right", "Extend the selection rightward.", &["shift+right"]),
    (RangeFirst, "Extend the selection to the first entry.", "select.range-first", "Range to first", "Extend the selection to the first entry.", &["shift+home"]),
    (RangeLast, "Extend the selection to the last entry.", "select.range-last", "Range to last", "Extend the selection to the last entry.", &["shift+end"]),
    (Open, "Open the focused entry.", "move.open", "Open", "Open or run the focused entry.", &["enter"]),
    (ToggleSelection, "Toggle the focused entry.", "select.toggle", "Toggle selection", "Toggle one entry.", &["space"]),
    (SelectAll, "Select every entry.", "select.all", "Select all", "Select all visible entries.", &["ctrl+a"]),
    (ToggleHidden, "Show or hide dotfiles.", "view.hidden", "Hidden files", "Toggle dotfiles.", &["ctrl+h"]),
    (ReloadPlaces, "Reload sidebar places.", "view.reload-places", "Reload places", "Reload the places sidebar.", &["ctrl+r"]),
    (TogglePreview, "Show or hide the preview.", "view.preview", "Preview", "Toggle the preview pane.", &["f3"]),
    (SwitchView, "Switch grid and list view.", "view.switch", "Switch view", "Toggle the file view.", &["ctrl+g"]),
    (ZoomIn, "Zoom the grid in.", "view.zoom-in", "Zoom in", "Scale tiles up.", &["ctrl+="]),
    (ZoomOut, "Zoom the grid out.", "view.zoom-out", "Zoom out", "Scale tiles down.", &["ctrl+-"]),
    (NewTab, "Open a new tab.", "tab.new", "New tab", "Open a browser tab.", &["ctrl+t"]),
    (CloseTab, "Close the current tab.", "tab.close", "Close tab", "Close the active tab.", &["ctrl+w"]),
    (NextTab, "Go to the next tab.", "tab.next", "Next tab", "Cycle tabs forward.", &["ctrl+tab"]),
    (PreviousTab, "Go to the previous tab.", "tab.previous", "Previous tab", "Cycle tabs backward.", &["ctrl+shift+tab"]),
    (ToggleDualPane, "Toggle the dual pane.", "pane.toggle", "Dual pane", "Show or hide the second pane.", &["ctrl+shift+d"]),
    (SwitchPane, "Switch the focused pane.", "pane.switch", "Switch pane", "Move focus to the other pane.", &["tab"]),
    (CopyToOtherPane, "Copy to the other pane.", "pane.copy", "Copy to pane", "Copy the selection across panes.", &["f5"]),
    (MoveToOtherPane, "Move to the other pane.", "pane.move", "Move to pane", "Move the selection across panes.", &["f6"]),
    (ToggleTerminal, "Toggle the terminal drawer.", "terminal.toggle", "Terminal", "Open or close the shell.", &["f4", "ctrl+`"]),
    (ExtractHere, "Extract an archive here.", "archive.extract", "Extract here", "Extract into this folder.", &["f7"]),
    (CompressTo, "Compress a selection.", "archive.compress", "Compress", "Create an archive.", &["f8"]),
    (OpenWith, "Open with another app.", "file.open-with", "Open with", "Choose an application.", &["f10"]),
    (Properties, "Show item properties.", "file.properties", "Properties", "Show details and permissions.", &["alt+enter"]),
    (Run, "Run an executable.", "file.run", "Run", "Run the selected executable.", &["f11"]),
    (RunInTerminal, "Run in the terminal.", "file.run-terminal", "Run in terminal", "Run an executable in the shell.", &["f12"]),
    (Sort, "Choose a sort mode.", "listing.sort", "Sort", "Change the sort mode.", &[]),
    (Search, "Search the listing.", "listing.search", "Search", "Filter or search the listing.", &["/"]),
    (ReverseSort, "Reverse the sort order.", "listing.reverse-sort", "Reverse sort", "Flip the sort direction.", &[]),
    (RefreshListing, "Refresh this listing.", "listing.refresh", "Refresh listing", "Reload the current folder.", &[]),
    (InvertSelection, "Invert the selection.", "select.invert", "Invert selection", "Flip every selected entry.", &[]),
    (EmptyTrash, "Empty Trash.", "trash.empty", "Empty trash", "Permanently empty Trash.", &[]),
    (Restore, "Restore trashed items.", "trash.restore", "Restore", "Restore items to their original paths.", &[]),
    (Eject, "Eject a device.", "device.eject", "Eject", "Unmount a device safely.", &[]),
    (Mount, "Mount a network location.", "device.mount", "Mount", "Connect a network share.", &[]),
    (Disconnect, "Disconnect a network location.", "device.disconnect", "Disconnect", "Disconnect a network share.", &[]),
}

#[cfg(test)]
mod tests {
    use super::Action;

    #[test]
    fn every_action_has_a_stable_unique_name() {
        let names: Vec<_> = Action::all().map(Action::command_name).collect();
        assert_eq!(names.len(), 70);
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
        assert_eq!(action.help(), "Show native frame statistics.");
        assert_eq!(action.default_bindings(), ["f9"]);
        assert!(action.is_app_level());
        for preset in [crate::keys::presets::KeymapPreset::Tfm, crate::keys::presets::KeymapPreset::Yazi] {
            assert_eq!(preset.bindings().get(action), ["f9"], "{preset:?} keeps the default");
        }
    }

    #[test]
    fn labels_and_help_are_not_empty() {
        for action in Action::all() {
            assert_ne!(action.label(), "");
            assert_ne!(action.help(), "");
        }
    }
}
