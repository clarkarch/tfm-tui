//! The toolbar text fields: native focus and projection of their owner state.
//!
//! ## Invariants
//!
//! - A focused `Input` owns its text and undo history. The shell draft or the
//!   browser query is its lagging projection, so a sync never writes into a
//!   focused field, and an opening field is seeded before it takes focus.
//! - Tile, menu-row, and crumb selection keep the theme's `selection_bg` and
//!   `selection_fg`; editable text uses the readable accent pair instead.

use super::{ToolbarPhase, TopBarView};
use crate::shell::state::ToolbarMode;
use opentui::prelude::{SelectionColors, Theme as OpenTheme, Widget};

impl TopBarView {
    /// Give native focus to the active toolbar control.
    pub(crate) fn focus_toolbar(&self, mode: Option<&ToolbarMode>) {
        self.input_adapter.set(
            self.side.get(),
            match mode {
                Some(ToolbarMode::PathEditor { .. }) => ToolbarPhase::PathEditor,
                Some(ToolbarMode::Search) => ToolbarPhase::Search,
                Some(ToolbarMode::SortMenu { .. }) => ToolbarPhase::SortMenu,
                None => ToolbarPhase::Off,
            },
        );
        match mode {
            Some(ToolbarMode::PathEditor { draft }) => {
                // Seed the field before it takes focus. While it is focused the
                // widget owns its text, so a later sync must not overwrite it.
                if !self.path_input.is_focused() && self.path_input.value() != *draft {
                    self.path_input.set_value(draft);
                }
                self.path_input.focus();
                // Select the prefilled path when the editor opens so the first
                // keystroke replaces it, as a browser's location bar does.
                self.path_input.perform(opentui::prelude::EditorAction::SelectAll);
            }
            Some(ToolbarMode::Search) => self.search_input.focus(),
            Some(ToolbarMode::SortMenu { .. }) => self.popup.focus(),
            None => {}
        }
    }

    /// Paint the path editor's colors and project the live draft.
    ///
    /// The path editor replaces the crumbs between the navigation buttons and
    /// the tools, and grows into the whole crumb area while it is open.
    pub(super) fn sync_path_input(
        &mut self,
        toolbar: Option<&ToolbarMode>,
        editing: bool,
        theme: &OpenTheme,
        text_selection: SelectionColors,
    ) {
        self.path_input.visible(editing);
        self.path_input
            .colors(theme.foreground, theme.input_bg)
            .focused_colors(theme.foreground, theme.input_focused_bg)
            .placeholder_color(theme.muted)
            .selection_colors(text_selection)
            .cursor_color(theme.cursor);
        if let Some(ToolbarMode::PathEditor { draft }) = toolbar {
            // A focused Input owns its text and undo history. The draft trails
            // it by one runtime event, so writing the draft back would clear
            // undo after every burst of fast typing.
            if !self.path_input.is_focused() && self.path_input.value() != *draft {
                self.path_input.set_value(draft);
            }
        }
    }

    /// Present the search box: a fixed-width field at the far right, after the
    /// tools, shown only while the search owns input.
    ///
    /// The crumbs stay mounted and visible; only the fixed width comes out of
    /// their budget, exactly as the old bar's trailing search wrap did.
    pub(super) fn sync_search_input(
        &mut self,
        searching: bool,
        search: Option<&str>,
        width: u16,
        theme: &OpenTheme,
        text_selection: SelectionColors,
    ) {
        self.search_input.visible(searching);
        self.search_input
            .width(width.max(1))
            .colors(theme.foreground, theme.input_bg)
            .focused_colors(theme.foreground, theme.input_focused_bg)
            .placeholder_color(theme.muted)
            .selection_colors(text_selection)
            .cursor_color(theme.cursor);
        if !searching {
            return;
        }
        self.search_input.placeholder("Search");
        let query = search.unwrap_or_default();
        // Same ownership rule as the path editor: while focused, the widget is
        // authoritative and the query is its lagging projection.
        if !self.search_input.is_focused() && self.search_input.value() != query {
            self.search_input.set_value(query);
        }
    }
}
