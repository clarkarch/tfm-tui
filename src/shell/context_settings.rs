//! The pure Settings page for the right-click menu.
//!
//! ## States
//!
//! One [`ContextPage`] owns the tab, surface, focus row, optional submenu
//! depth, the type-ahead filter, and both insert slots: the open Add panel and
//! the slot a saved command editor still owes. The config document owns the
//! layout; the page is a projection and never stores a second copy of an
//! entry. Dropping or replacing the page drops its slots.
//!
//! ## Events and invariants
//!
//! - A row click toggles membership: `Remove` on enabled rows, `Add` on
//!   available rows.
//! - The arrow buttons swap one entry with its neighbour and focus the entry.
//! - A projection index is always `0..=len`.
//! - Depth stops at one; a submenu page always has a live submenu.
//! - Reset replaces one surface or every layout with defaults.
//! - Insert focuses the inserted row so the viewport follows it.
//! - Insert refuses at the surface or submenu entry cap with a notice, the
//!   same caps the parser enforces.
//! - New command, Divider, and blank repeat, so they stay in Available below
//!   the item rows; only Submenu moves to the Add panel alone.
//! - Blank and header rows show a bracketed placeholder in the editor while
//!   the built menu keeps their labels empty.
//! - Every edit returns the exact config change the caller saves.
//! - [`ContextRow::ReorderTitle`] names the entry block and never takes focus.
//! - [`ContextRow::GapBeforeAvailable`], [`ContextRow::GapBeforeReset`], and
//!   [`ContextRow::GapBeforeResetAll`] only separate sections, so they never
//!   take focus.
//! - Reset is an action outside the editable list and always comes last.
//! - Extras puts the same gap and full-strength action before Reset all.
//! - Typed text filters Layout entries and Available rows; Extras stays whole.
//! - Focus lands on the first surviving row when the filter hides the old one.

// The page is crate-visible only, indexes its own projection, and shares row
// shapes across match arms.
#![allow(
    unreachable_pub,
    clippy::indexing_slicing,
    clippy::match_same_arms,
    reason = "the page is crate-visible, indexes its own projection, and shares row shapes"
)]

use crate::config::context_menu::{
    BuiltinCommand, ContextMenuSettings, CustomCommandId, MAX_SUBMENU_ENTRIES, MAX_SURFACE_ENTRIES, MenuCommand,
    MenuEntry, MenuSurface, SubmenuId,
};

/// The visible page tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextTab {
    /// Layout editing.
    Layout,
    /// Behavior toggles.
    Extras,
}

impl ContextTab {
    /// The tab label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Layout => "Layout",
            Self::Extras => "Extras",
        }
    }

    /// Every tab.
    pub const ALL: [Self; 2] = [Self::Layout, Self::Extras];
}

/// One choice in the Add panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertChoice {
    /// A divider.
    Divider,
    /// A blank row.
    Blank,
    /// A new submenu.
    Submenu,
    /// A new custom command.
    CustomCommand,
    /// One built-in command.
    Builtin(BuiltinCommand),
    /// One existing custom command.
    Custom(CustomCommandId),
    /// One existing submenu.
    SubmenuEntry(SubmenuId),
}

/// One row in the page projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextRow {
    /// An insertion gutter slot.
    Slot(usize),
    /// One enabled entry.
    Entry {
        /// The entry index.
        index: usize,
        /// The entry.
        entry: MenuEntry,
    },
    /// One available choice.
    Available(InsertChoice),
    /// The submenu label editor row.
    SubmenuLabel,
    /// The submenu back row.
    Back,
    /// A non-actionable separator above the Available rule.
    GapBeforeAvailable,
    /// A non-actionable separator above Reset.
    GapBeforeReset,
    /// A non-actionable separator above Reset all.
    GapBeforeResetAll,
    /// Reset this menu.
    Reset,
    /// The hovered insert choice.
    Insert(InsertChoice),
    /// The title above the reorderable entry block.
    ReorderTitle,
    /// One Extras row, by index.
    Extra(u8),
    /// Reset every menu.
    ResetAll,
}

impl ContextRow {
    /// Whether arrows may stop here.
    #[must_use]
    pub const fn actionable(self) -> bool {
        !matches!(
            self,
            Self::Slot(_)
                | Self::Insert(_)
                | Self::ReorderTitle
                | Self::GapBeforeAvailable
                | Self::GapBeforeReset
                | Self::GapBeforeResetAll
        )
    }
}

/// The page-mutation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageChange {
    /// The document after the change.
    pub document: ContextMenuSettings,
    /// A one-line outcome, when the user should see it.
    pub notice: Option<String>,
}

/// The owned page projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextPage {
    tab: ContextTab,
    surface: MenuSurface,
    submenu: Option<SubmenuId>,
    focus: Option<ContextRow>,
    insert: Option<usize>,
    pending_insert: Option<usize>,
    filter: String,
}

impl Default for ContextPage {
    fn default() -> Self {
        Self {
            tab: ContextTab::Layout,
            surface: MenuSurface::Files,
            submenu: None,
            focus: None,
            insert: None,
            pending_insert: None,
            filter: String::new(),
        }
    }
}

impl ContextPage {
    /// Builds a page on the Files surface.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The active tab.
    #[must_use]
    pub const fn tab(&self) -> ContextTab {
        self.tab
    }

    /// Sets the tab.
    pub fn set_tab(&mut self, tab: ContextTab) {
        self.tab = tab;
        self.focus = None;
        self.insert = None;
        self.submenu = None;
    }

    /// The surface.
    #[must_use]
    pub const fn surface(&self) -> MenuSurface {
        self.surface
    }

    /// Sets the surface and clears depth.
    pub fn set_surface(&mut self, surface: MenuSurface) {
        self.surface = surface;
        self.submenu = None;
        self.focus = None;
        self.insert = None;
    }

    /// The open submenu.
    #[must_use]
    pub const fn submenu(&self) -> Option<SubmenuId> {
        self.submenu
    }

    /// The focused row.
    #[must_use]
    pub const fn focus(&self) -> Option<ContextRow> {
        self.focus
    }

    /// Sets focus.
    pub fn set_focus(&mut self, row: Option<ContextRow>) {
        self.focus = row;
    }

    /// The open insert slot.
    #[must_use]
    pub const fn insert_slot(&self) -> Option<usize> {
        self.insert
    }

    /// Opens the Add panel at one slot.
    pub fn open_insert(&mut self, slot: usize, length: usize) {
        self.insert = Some(slot.min(length));
        self.pending_insert = None;
        self.focus = Some(ContextRow::Slot(slot.min(length)));
    }

    /// Closes the Add panel and drops any insert a command editor still owes.
    pub fn close_insert(&mut self) {
        self.insert = None;
        self.pending_insert = None;
    }

    /// Records the slot a saved command editor inserts into.
    pub fn set_pending_insert(&mut self, slot: usize) {
        self.pending_insert = Some(slot);
    }

    /// The slot a saved command editor will insert into, if one is open.
    #[cfg(test)]
    #[must_use]
    pub const fn pending_insert(&self) -> Option<usize> {
        self.pending_insert
    }

    /// Takes the pending insert slot for the save that consumes it.
    pub fn take_pending_insert(&mut self) -> Option<usize> {
        self.pending_insert.take()
    }

    /// Drops a pending insert slot when its editor is cancelled.
    pub fn clear_pending_insert(&mut self) {
        self.pending_insert = None;
    }

    /// The Add panel choices: applicable rows first, then the repeatable
    /// structure rows.
    #[must_use]
    pub fn insert_menu(&self, document: &ContextMenuSettings) -> Vec<InsertChoice> {
        let mut choices = self.available(document);
        if self.submenu.is_none() {
            choices.push(InsertChoice::Submenu);
        }
        choices
    }

    /// Moves focus between the insertion slot and the Add panel choices.
    pub fn focus_insert(&mut self, document: &ContextMenuSettings, down: bool) {
        let choices = self.insert_menu(document);
        if choices.is_empty() {
            return;
        }
        let current = match self.focus {
            Some(ContextRow::Insert(choice)) => {
                choices.iter().position(|value| *value == choice).map_or(0, |index| index + 1)
            }
            _ => 0,
        };
        let next = if down { (current + 1).min(choices.len()) } else { current.saturating_sub(1) };
        self.focus = if next == 0 {
            Some(ContextRow::Slot(self.insert.unwrap_or(0)))
        } else {
            choices.get(next - 1).copied().map(ContextRow::Insert)
        };
    }

    /// Sets the search filter.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
    }

    /// The current filter.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Appends one filter character.
    pub fn push_filter(&mut self, character: char) {
        self.filter.push(character);
    }

    /// Drops the last filter character.
    pub fn pop_filter(&mut self) {
        self.filter.pop();
    }

    /// How many entries the active surface or submenu holds.
    #[must_use]
    pub fn entry_count(&self, document: &ContextMenuSettings) -> usize {
        self.entries(document).len()
    }

    /// The title a slot row paints: `Available` for the section header, empty
    /// for the open Add panel's own slot.
    #[must_use]
    pub fn slot_title(&self, slot: usize, document: &ContextMenuSettings) -> &'static str {
        if slot == self.entries(document).len() { "Available" } else { "" }
    }

    /// The focus to restore after popping one filter character: the first
    /// actionable row when the current focus leaves the projection. Typed
    /// characters already repair focus this way; Backspace must match.
    #[must_use]
    pub fn focus_after_filter_pop(&self, document: &ContextMenuSettings) -> Option<ContextRow> {
        let mut popped = self.clone();
        popped.pop_filter();
        let rows = popped.rows(document);
        if popped.focus.is_some_and(|focus| rows.contains(&focus)) {
            return None;
        }
        rows.into_iter().find(|row| row.actionable())
    }

    /// Clears the filter.
    pub fn clear_filter(&mut self) {
        self.filter.clear();
    }

    /// The rows for the active tab.
    #[must_use]
    pub fn rows(&self, document: &ContextMenuSettings) -> Vec<ContextRow> {
        match self.tab {
            ContextTab::Layout => self.layout_rows(document),
            ContextTab::Extras => {
                let mut rows: Vec<ContextRow> = (0..9).map(ContextRow::Extra).collect();
                rows.push(ContextRow::GapBeforeResetAll);
                rows.push(ContextRow::ResetAll);
                rows
            }
        }
    }

    fn layout_rows(&self, document: &ContextMenuSettings) -> Vec<ContextRow> {
        let entries = self.entries(document);
        let mut rows = vec![ContextRow::ReorderTitle];
        let filter = self.filter.to_lowercase();
        for (index, entry) in entries.iter().copied().enumerate() {
            // The open Add panel projects its real slot row among the entries,
            // so the panel and its ghost anchor where the row will land.
            if self.insert == Some(index) {
                rows.push(ContextRow::Slot(index));
            }
            if !filter.is_empty() && !label_of(entry, document, "Divider").to_lowercase().contains(&filter) {
                continue;
            }
            rows.push(ContextRow::Entry { index, entry });
        }
        rows.push(ContextRow::GapBeforeAvailable);
        rows.push(ContextRow::Slot(entries.len()));
        if self.submenu.is_some() {
            rows.push(ContextRow::SubmenuLabel);
            rows.push(ContextRow::Back);
        }
        for choice in self.available(document) {
            if !filter.is_empty() && !label_of_choice(choice, document).to_lowercase().contains(&filter) {
                continue;
            }
            rows.push(ContextRow::Available(choice));
        }
        rows.push(ContextRow::GapBeforeReset);
        rows.push(ContextRow::Reset);
        rows
    }

    fn entries<'a>(&'a self, document: &'a ContextMenuSettings) -> &'a [MenuEntry] {
        match self.submenu {
            Some(id) => document.submenu(id).map_or(&[], |submenu| submenu.entries.as_slice()),
            None => document.layout().surface(self.surface),
        }
    }

    /// The edited entry list, or `None` when a submenu page outlived its
    /// submenu. A missing submenu is never silently redirected to the main
    /// surface, which would edit the wrong menu.
    fn entries_mut<'a>(&self, document: &'a mut ContextMenuSettings) -> Option<&'a mut Vec<MenuEntry>> {
        match self.submenu {
            Some(id) => document
                .submenus_mut()
                .iter_mut()
                .find(|submenu| submenu.session == id)
                .map(|submenu| &mut submenu.entries),
            None => Some(document.layout_mut().surface_mut(self.surface)),
        }
    }

    /// Moves focus to a row the projection still contains after a structural
    /// edit, so the next key never acts on a shifted index.
    pub fn repair_focus(&mut self, document: &ContextMenuSettings) {
        let rows = self.rows(document);
        if self.focus.is_some_and(|focus| rows.contains(&focus)) {
            return;
        }
        self.focus = rows.into_iter().find(|row| row.actionable());
    }

    /// The available choices not already present.
    #[must_use]
    pub fn available(&self, document: &ContextMenuSettings) -> Vec<InsertChoice> {
        let entries = self.entries(document);
        let present: Vec<MenuCommand> = entries.iter().filter_map(|entry| entry.command()).collect();
        let mut choices = Vec::new();
        for command in BuiltinCommand::ALL {
            if !command.available() || !command.applies_to(self.surface) {
                continue;
            }
            if present.contains(&MenuCommand::Builtin(command)) {
                continue;
            }
            choices.push(InsertChoice::Builtin(command));
        }
        for command in document.commands() {
            if command.surfaces.contains(&self.surface) && !present.contains(&MenuCommand::Custom(command.session)) {
                choices.push(InsertChoice::Custom(command.session));
            }
        }
        if self.submenu.is_none() {
            for submenu in document.submenus() {
                if submenu.surfaces.contains(&self.surface)
                    && !entries.iter().any(|entry| entry == &MenuEntry::Submenu(submenu.session))
                {
                    choices.push(InsertChoice::SubmenuEntry(submenu.session));
                }
            }
        }
        choices.sort_by_key(|choice| match choice {
            InsertChoice::Builtin(command) => command.label().to_lowercase(),
            InsertChoice::Custom(id) => {
                document.command(*id).map_or_else(String::new, |command| command.label.to_lowercase())
            }
            InsertChoice::SubmenuEntry(id) => {
                document.submenu(*id).map_or_else(String::new, |submenu| submenu.label.to_lowercase())
            }
            InsertChoice::Divider | InsertChoice::Blank | InsertChoice::Submenu | InsertChoice::CustomCommand => {
                String::new()
            }
        });
        // These rows repeat, so they never leave Available. They sit below the
        // item rows instead of taking the top slots.
        choices.push(InsertChoice::CustomCommand);
        choices.push(InsertChoice::Divider);
        choices.push(InsertChoice::Blank);
        choices
    }

    /// Toggles one entry's membership.
    pub fn toggle(&mut self, document: &mut ContextMenuSettings, index: usize) -> PageChange {
        let removed = {
            let Some(entries) = self.entries_mut(document) else {
                return unchanged(document);
            };
            if index < entries.len() { Some(entries.remove(index)) } else { None }
        };
        if removed.is_some() {
            self.repair_focus(document);
        }
        PageChange {
            document: document.clone(),
            notice: removed.map(|entry| format!("Removed {}.", label_of(entry, document, "Divider"))),
        }
    }

    /// Inserts one choice at a slot.
    ///
    /// The surface and submenu caps are the same ones the parser enforces, so
    /// an edit refused here can never be saved and then silently dropped on
    /// the next load.
    pub fn insert(&mut self, document: &mut ContextMenuSettings, slot: usize, choice: InsertChoice) -> PageChange {
        let cap = if self.submenu.is_some() { MAX_SUBMENU_ENTRIES } else { MAX_SURFACE_ENTRIES };
        let at_cap = match self.submenu {
            Some(id) => document.submenu(id).is_some_and(|submenu| submenu.entries.len() >= cap),
            None => document.layout().surface(self.surface).len() >= cap,
        };
        if at_cap {
            return PageChange {
                document: document.clone(),
                notice: Some(format!("This menu holds at most {cap} entries.")),
            };
        }
        let entry = match choice {
            InsertChoice::Divider => MenuEntry::divider(),
            InsertChoice::Blank => MenuEntry::blank(),
            InsertChoice::Builtin(command) => MenuEntry::builtin(command),
            InsertChoice::Custom(id) => MenuEntry::custom(id),
            InsertChoice::SubmenuEntry(id) => MenuEntry::Submenu(id),
            InsertChoice::Submenu | InsertChoice::CustomCommand => return unchanged(document),
        };
        let Some(entries) = self.entries_mut(document) else {
            return unchanged(document);
        };
        let slot = slot.min(entries.len());
        entries.insert(slot, entry);
        let inserted = entries[slot];
        self.insert = None;
        self.focus = Some(ContextRow::Entry { index: slot, entry: inserted });
        PageChange { document: document.clone(), notice: None }
    }

    /// Moves focus to the nearest actionable row.
    pub fn focus_move(&mut self, document: &ContextMenuSettings, down: bool) {
        let rows = self.rows(document);
        let actionable: Vec<ContextRow> = rows.into_iter().filter(|row| row.actionable()).collect();
        let current = self.focus.and_then(|focus| actionable.iter().position(|row| *row == focus));
        let next = match (current, down) {
            (Some(index), true) => actionable.get(index + 1).copied().or(Some(actionable[index])),
            (Some(index), false) => index.checked_sub(1).and_then(|index| actionable.get(index).copied()),
            (None, true) => actionable.first().copied(),
            (None, false) => actionable.last().copied(),
        };
        if let Some(next) = next {
            self.focus = Some(next);
        }
    }

    /// The focused enabled entry index.
    #[must_use]
    pub fn focused_entry(&self) -> Option<usize> {
        match self.focus {
            Some(ContextRow::Entry { index, .. }) => Some(index),
            _ => None,
        }
    }

    /// The focused available choice.
    #[must_use]
    pub fn focused_available(&self) -> Option<InsertChoice> {
        match self.focus {
            Some(ContextRow::Available(choice)) => Some(choice),
            _ => None,
        }
    }

    /// Moves focus to the first or last actionable row.
    pub fn focus_end(&mut self, document: &ContextMenuSettings, end: bool) {
        let rows = self.rows(document);
        let actionable: Vec<ContextRow> = rows.into_iter().filter(|row| row.actionable()).collect();
        let last = actionable.last().copied();
        self.focus = if end { last } else { actionable.first().copied() };
    }

    /// Moves one entry one slot up or down and focuses it.
    pub fn move_entry(&mut self, document: &mut ContextMenuSettings, index: usize, up: bool) -> PageChange {
        let Some(entries) = self.entries_mut(document) else {
            return unchanged(document);
        };
        if index >= entries.len() {
            return unchanged(document);
        }
        let target = if up { index.checked_sub(1) } else { (index + 1 < entries.len()).then_some(index + 1) };
        let Some(target) = target else {
            return unchanged(document);
        };
        entries.swap(index, target);
        self.focus = Some(ContextRow::Entry { index: target, entry: entries[target] });
        PageChange { document: document.clone(), notice: None }
    }

    /// Moves the focused entry one slot up or down.
    pub fn move_focused(&mut self, document: &mut ContextMenuSettings, up: bool) -> PageChange {
        let Some(ContextRow::Entry { index, .. }) = self.focus else {
            return unchanged(document);
        };
        self.move_entry(document, index, up)
    }

    /// Resets one surface.
    pub fn reset_surface(&mut self, document: &mut ContextMenuSettings) -> PageChange {
        if let Some(id) = self.submenu {
            if let Some(index) = document.submenus().iter().position(|submenu| submenu.session == id) {
                document.submenus_mut()[index].entries.clear();
                self.repair_focus(document);
                return PageChange { document: document.clone(), notice: Some("Submenu cleared.".to_owned()) };
            }
            self.repair_focus(document);
            return PageChange { document: document.clone(), notice: None };
        }
        document.reset_surface(self.surface);
        self.repair_focus(document);
        PageChange { document: document.clone(), notice: Some("Menu reset to defaults.".to_owned()) }
    }

    /// Resets every surface and removes commands.
    pub fn reset_all(&mut self, document: &mut ContextMenuSettings) -> PageChange {
        document.reset_all();
        self.repair_focus(document);
        PageChange { document: document.clone(), notice: Some("All menus reset to defaults.".to_owned()) }
    }

    /// Appends one label character to the open submenu.
    pub fn label_push(&self, document: &mut ContextMenuSettings, character: char) -> PageChange {
        if let Some(submenu) =
            self.submenu.and_then(|id| document.submenus_mut().iter_mut().find(|item| item.session == id))
            && submenu.label.chars().count() < 48
        {
            submenu.label.push(character);
        }
        PageChange { document: document.clone(), notice: None }
    }

    /// Removes the last label character from the open submenu.
    pub fn label_backspace(&self, document: &mut ContextMenuSettings) -> PageChange {
        if let Some(submenu) =
            self.submenu.and_then(|id| document.submenus_mut().iter_mut().find(|item| item.session == id))
        {
            let _ = submenu.label.pop();
        }
        PageChange { document: document.clone(), notice: None }
    }

    /// The open submenu's label.
    #[must_use]
    pub fn submenu_label<'a>(&self, document: &'a ContextMenuSettings) -> Option<&'a str> {
        Some(self.submenu.and_then(|id| document.submenu(id))?.label.as_str())
    }

    /// Enters one submenu page.
    pub fn enter_submenu(&mut self, id: SubmenuId) {
        self.submenu = Some(id);
        self.focus = None;
    }

    /// Leaves the submenu page.
    pub fn leave_submenu(&mut self) {
        self.submenu = None;
        self.focus = None;
    }
}

/// One footer description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextFooter {
    /// The row label.
    pub label: String,
    /// The help text.
    pub help: String,
}

impl ContextPage {
    /// The footer for the focused row, or the category help with no focus.
    #[must_use]
    pub fn footer(&self, document: &ContextMenuSettings) -> ContextFooter {
        let category = ContextFooter {
            label: "Right-click".to_owned(),
            help: "Pick a surface, then add, remove, or reorder rows.".to_owned(),
        };
        let Some(row) = self.focus else {
            return category;
        };
        let (label, help) = match row {
            ContextRow::Slot(_) => ("Insert Here".to_owned(), "Open the list of rows to add.".to_owned()),
            ContextRow::ReorderTitle => (
                if self.submenu.is_some() { "Submenu".to_owned() } else { "Right-click menu".to_owned() },
                "The active rows. Space removes a row; Shift+↑/↓ moves it.".to_owned(),
            ),
            ContextRow::Insert(choice) => (label_of_choice(choice, document), "Insert this row.".to_owned()),
            ContextRow::Available(InsertChoice::CustomCommand) => {
                ("New Command…".to_owned(), "Write a command to run, then add it here.".to_owned())
            }
            ContextRow::Available(InsertChoice::Custom(id)) => (
                label_of_choice(InsertChoice::Custom(id), document),
                "Enter adds it. Right or Edit opens it.".to_owned(),
            ),
            ContextRow::Available(choice) => (label_of_choice(choice, document), "Insert this row.".to_owned()),
            ContextRow::Entry { entry, .. } => {
                (label_of(entry, document, "Divider"), "Space removes this row; Shift+↑/↓ moves it.".to_owned())
            }
            ContextRow::SubmenuLabel => (
                self.submenu
                    .and_then(|id| document.submenu(id))
                    .map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone()),
                "Type a name. Enter moves to its rows.".to_owned(),
            ),
            ContextRow::Back => ("Back".to_owned(), "Return to the surface rows.".to_owned()),
            ContextRow::GapBeforeAvailable | ContextRow::GapBeforeReset | ContextRow::GapBeforeResetAll => {
                ("Gap".to_owned(), "A blank separator. It never takes focus.".to_owned())
            }
            ContextRow::Reset => {
                let help = if self.submenu.is_some() {
                    "Clear every row in this submenu."
                } else {
                    "Restore this surface's default rows."
                };
                ("Reset This Menu".to_owned(), help.to_owned())
            }
            ContextRow::ResetAll => {
                ("Reset All Menus…".to_owned(), "Restore every menu and remove every custom command.".to_owned())
            }
            ContextRow::Extra(0) => ("Enable right-click menus".to_owned(), "Turn the menu on or off.".to_owned()),
            ContextRow::Extra(1) => ("Show icons".to_owned(), "Show an icon on every row.".to_owned()),
            ContextRow::Extra(2) => {
                ("Show shortcut hints".to_owned(), "Show each row's shortcut on the right.".to_owned())
            }
            ContextRow::Extra(3) => {
                ("Count items in labels".to_owned(), "Add the item count to labels like Copy and Paste.".to_owned())
            }
            ContextRow::Extra(4) => {
                ("Show item header".to_owned(), "Show the clicked item's name above the rows.".to_owned())
            }
            ContextRow::Extra(5) => {
                ("Show Customize row".to_owned(), "Put the editor shortcut at the bottom.".to_owned())
            }
            ContextRow::Extra(6) => ("Filter as you type".to_owned(), "Narrow rows by the text you type.".to_owned()),
            ContextRow::Extra(7) => ("Animate menu changes".to_owned(), "Slide rows when they move.".to_owned()),
            ContextRow::Extra(_) => (
                format!("Animation length: {} ms", document.reorder_ms()),
                "Left and Right adjust it, from 0 to 400 ms.".to_owned(),
            ),
        };
        ContextFooter { label, help }
    }
}

fn builtin_label(command: BuiltinCommand) -> String {
    match command {
        BuiltinCommand::Header => "(header)".to_owned(),
        _ => command.label().to_owned(),
    }
}

/// The label of one menu entry. `divider` supplies a call site's divider text.
pub(super) fn label_of(entry: MenuEntry, document: &ContextMenuSettings, divider: &str) -> String {
    match entry {
        MenuEntry::Action(MenuCommand::Builtin(command)) => builtin_label(command),
        MenuEntry::Action(MenuCommand::Custom(id)) => {
            document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone())
        }
        MenuEntry::Submenu(id) => {
            document.submenu(id).map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone())
        }
        MenuEntry::Divider { .. } => divider.to_owned(),
        MenuEntry::Blank { .. } => "(blank)".to_owned(),
    }
}

pub(super) fn label_of_choice(choice: InsertChoice, document: &ContextMenuSettings) -> String {
    match choice {
        InsertChoice::Divider => "Divider".to_owned(),
        InsertChoice::Blank => "(blank)".to_owned(),
        InsertChoice::Submenu => "Submenu…".to_owned(),
        InsertChoice::CustomCommand => "New Command…".to_owned(),
        InsertChoice::Builtin(command) => builtin_label(command),
        InsertChoice::Custom(id) => {
            document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone())
        }
        InsertChoice::SubmenuEntry(id) => {
            document.submenu(id).map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone())
        }
    }
}

fn unchanged(document: &ContextMenuSettings) -> PageChange {
    PageChange { document: document.clone(), notice: None }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty, reason = "tests assert emptiness of projected rows directly")]
    use super::{ContextPage, ContextRow, ContextTab, InsertChoice};
    use crate::config::context_menu::{BuiltinCommand, ContextMenuSettings, MenuCommand, MenuEntry, MenuSurface};

    #[test]
    fn the_page_starts_on_layout_and_none_focused() {
        let page = ContextPage::new();
        assert_eq!(page.tab(), ContextTab::Layout);
        assert_eq!(page.surface(), MenuSurface::Files);
        assert_eq!(page.focus(), None);
    }

    #[test]
    fn the_insert_menu_puts_repeatable_structure_after_commands() {
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let choices = page.insert_menu(&document);
        assert_eq!(
            &choices[choices.len() - 4..],
            &[InsertChoice::CustomCommand, InsertChoice::Divider, InsertChoice::Blank, InsertChoice::Submenu]
        );
        assert!(choices.len() > 4);
    }

    #[test]
    fn the_available_list_keeps_repeatable_rows_below_items() {
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let choices = page.available(&document);
        assert_eq!(
            &choices[choices.len() - 3..],
            &[InsertChoice::CustomCommand, InsertChoice::Divider, InsertChoice::Blank]
        );
        assert!(!choices.contains(&InsertChoice::Submenu));
    }

    #[test]
    fn insert_focus_walks_the_choices_and_returns_to_the_slot() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        page.open_insert(0, 0);
        page.focus_insert(&document, true);
        assert!(matches!(page.focus(), Some(ContextRow::Insert(_))));
        page.focus_insert(&document, true);
        assert!(matches!(page.focus(), Some(ContextRow::Insert(_))));
        page.focus_insert(&document, false);
        assert!(matches!(page.focus(), Some(ContextRow::Insert(_))));
        page.focus_insert(&document, false);
        assert_eq!(page.focus(), Some(ContextRow::Slot(0)));
        page.focus_insert(&document, false);
        assert_eq!(page.focus(), Some(ContextRow::Slot(0)));
    }

    #[test]
    fn available_excludes_present_commands() {
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let choices = page.available(&document);
        assert!(!choices.contains(&InsertChoice::Builtin(BuiltinCommand::Copy)));
        // The Open row hides Default in its flyout, so a standalone row stays available.
        assert!(choices.contains(&InsertChoice::Builtin(BuiltinCommand::OpenWithDefault)));
    }

    #[test]
    fn blank_and_header_rows_get_editor_placeholders() {
        let document = ContextMenuSettings::default();
        assert_eq!(super::label_of(MenuEntry::blank(), &document, "Divider"), "(blank)");
        assert_eq!(super::label_of(MenuEntry::builtin(BuiltinCommand::Header), &document, "Divider"), "(header)");
        assert_eq!(super::label_of_choice(InsertChoice::Blank, &document), "(blank)");
    }

    #[test]
    fn repeatable_rows_stay_available_after_insertion() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        page.insert(&mut document, 0, InsertChoice::Blank);
        let choices = page.available(&document);
        assert!(choices.contains(&InsertChoice::Blank));
        assert!(choices.contains(&InsertChoice::Divider));
        assert!(choices.contains(&InsertChoice::CustomCommand));
    }

    #[test]
    fn toggling_removes_an_entry() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let before = document.layout().surface(MenuSurface::Files).len();
        let change = page.toggle(&mut document, 0);
        assert_eq!(change.document.layout().surface(MenuSurface::Files).len(), before - 1);
    }

    #[test]
    fn paste_can_be_removed_and_re_added_on_the_files_surface() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let paste = MenuCommand::Builtin(BuiltinCommand::Paste);
        let index = document
            .layout()
            .surface(MenuSurface::Files)
            .iter()
            .position(|entry| entry.command() == Some(paste))
            .expect("the default files layout offers paste");

        page.toggle(&mut document, index);
        assert!(
            !document.layout().surface(MenuSurface::Files).iter().any(|entry| entry.command() == Some(paste)),
            "paste is removed"
        );
        assert!(
            page.available(&document).contains(&InsertChoice::Builtin(BuiltinCommand::Paste)),
            "a removed command stays available to re-add on this surface"
        );

        page.insert(&mut document, index, InsertChoice::Builtin(BuiltinCommand::Paste));
        assert_eq!(
            document.layout().surface(MenuSurface::Files)[index].command(),
            Some(paste),
            "paste is back at its slot"
        );
    }

    #[test]
    fn insert_lands_at_the_slot() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        page.insert(&mut document, 1, InsertChoice::Divider);
        assert!(matches!(document.layout().surface(MenuSurface::Files)[1], MenuEntry::Divider { .. }));
        assert_eq!(
            page.focus(),
            Some(ContextRow::Entry { index: 1, entry: document.layout().surface(MenuSurface::Files)[1] }),
            "the inserted row takes focus so the viewport follows it"
        );
        assert_eq!(page.insert_slot(), None);
    }

    #[test]
    fn move_entry_swaps_neighbours_and_focuses_the_moved_row() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let entries = document.layout().surface(MenuSurface::Files).to_vec();
        let change = page.move_entry(&mut document, 2, true);
        assert_eq!(change.document.layout().surface(MenuSurface::Files)[1], entries[2]);
        assert_eq!(change.document.layout().surface(MenuSurface::Files)[2], entries[1]);
        assert_eq!(page.focus(), Some(ContextRow::Entry { index: 1, entry: entries[2] }));
    }

    #[test]
    fn move_entry_stops_at_the_edges() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let before = document.layout().surface(MenuSurface::Files).to_vec();
        let change = page.move_entry(&mut document, 0, true);
        assert_eq!(change.document.layout().surface(MenuSurface::Files), before);
        let last = before.len() - 1;
        let change = page.move_entry(&mut document, last, false);
        assert_eq!(change.document.layout().surface(MenuSurface::Files), before);
    }

    #[test]
    fn move_focused_swaps_neighbours() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let entries = document.layout().surface(MenuSurface::Files).to_vec();
        page.set_focus(Some(ContextRow::Entry { index: 2, entry: entries[2] }));
        let change = page.move_focused(&mut document, true);
        assert_eq!(change.document.layout().surface(MenuSurface::Files)[1], entries[2]);
    }

    #[test]
    fn gaps_separate_the_sections_and_reset_comes_last() {
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let rows = page.rows(&document);
        let reset = rows.iter().position(|row| *row == ContextRow::Reset).expect("a reset row");
        assert_eq!(reset, rows.len() - 1, "reset is the very last row");
        assert_eq!(rows.get(reset - 1), Some(&ContextRow::GapBeforeReset), "a gap precedes reset");
        let slot = rows.iter().position(|row| matches!(row, ContextRow::Slot(_))).expect("the available title");
        assert_eq!(rows.get(slot - 1), Some(&ContextRow::GapBeforeAvailable), "a gap precedes the available rule");
        assert!(rows.contains(&ContextRow::ReorderTitle), "the entry block has a title");
        assert!(!ContextRow::ReorderTitle.actionable(), "the title never takes focus");
        assert!(!ContextRow::GapBeforeAvailable.actionable(), "gap rows never take focus");
        assert!(!ContextRow::GapBeforeReset.actionable(), "gap rows never take focus");
        assert_ne!(
            format!("{:?}", ContextRow::GapBeforeAvailable),
            format!("{:?}", ContextRow::GapBeforeReset),
            "distinct projection keys keep the reorder animation apart"
        );
    }

    #[test]
    fn focus_movement_skips_every_gap() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let entries = document.layout().surface(MenuSurface::Files).to_vec();
        let last = entries.len() - 1;
        page.set_focus(Some(ContextRow::Entry { index: last, entry: entries[last] }));
        page.focus_move(&document, true);
        assert!(
            matches!(page.focus(), Some(ContextRow::Available(_))),
            "the gap and the non-focusable rule are skipped"
        );
        page.focus_end(&document, true);
        assert_eq!(page.focus(), Some(ContextRow::Reset), "reset is the last focusable row");
        page.focus_move(&document, false);
        assert!(matches!(page.focus(), Some(ContextRow::Available(_))), "the gap before reset is skipped");
    }

    #[test]
    fn a_stale_submenu_page_never_edits_the_main_surface() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("stale".to_owned(), "Stale".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        let mut page = ContextPage::new();
        page.enter_submenu(id);
        let index = document.submenus().iter().position(|submenu| submenu.session == id).expect("the submenu");
        document.submenus_mut()[index].session = crate::config::context_menu::SubmenuId::stray();
        let before = document.layout().surface(MenuSurface::Files).to_vec();
        let change = page.toggle(&mut document, 0);
        assert_eq!(change.document.layout().surface(MenuSurface::Files), before, "the main surface is untouched");
        assert_eq!(change.notice, None, "nothing was removed");
    }

    #[test]
    fn removing_a_row_repairs_stale_focus() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let entries = document.layout().surface(MenuSurface::Files).to_vec();
        let last = entries.len() - 1;
        page.set_focus(Some(ContextRow::Entry { index: last, entry: entries[last] }));
        page.toggle(&mut document, last);
        let rows = page.rows(&document);
        let focus = page.focus().expect("focus survives the removal");
        assert!(rows.contains(&focus), "focus names a live row: {focus:?}");
        let index = page.focused_entry().expect("an entry takes the repaired focus");
        assert!(index < document.layout().surface(MenuSurface::Files).len());
    }

    #[test]
    fn reset_repairs_stale_focus() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let entry = document.layout().surface(MenuSurface::Files)[0];
        page.set_focus(Some(ContextRow::Entry { index: 999, entry }));
        page.reset_surface(&mut document);
        let rows = page.rows(&document);
        let focus = page.focus().expect("focus survives the reset");
        assert!(rows.contains(&focus), "focus names a live row after reset: {focus:?}");
    }

    #[test]
    fn backspace_repairs_focus_like_typing() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let entry = document.layout().surface(MenuSurface::Files)[0];
        page.push_filter('z');
        page.push_filter('z');
        page.set_focus(Some(ContextRow::Entry { index: 0, entry }));
        let repaired = page.focus_after_filter_pop(&document).expect("a repair target");
        let mut popped = page.clone();
        popped.pop_filter();
        assert!(popped.rows(&document).contains(&repaired), "the repair target is projected");
        assert_eq!(page.focus_after_filter_pop(&document), Some(repaired));
    }

    #[test]
    fn backspace_keeps_a_still_projected_focus() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        page.push_filter('z');
        page.set_focus(Some(ContextRow::Reset));
        assert_eq!(page.focus_after_filter_pop(&document), None, "no repair when the row survives");
    }

    #[test]
    fn the_open_insert_slot_sits_among_the_entries() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let length = document.layout().surface(MenuSurface::Files).len();
        page.open_insert(2, length);
        let rows = page.rows(&document);
        let slots: Vec<usize> = rows
            .iter()
            .filter_map(|row| match row {
                ContextRow::Slot(slot) => Some(*slot),
                _ => None,
            })
            .collect();
        assert_eq!(slots, vec![2, length], "the real slot row and the Available title");
        assert_eq!(
            rows.iter().position(|row| *row == ContextRow::Slot(2)),
            Some(3),
            "the title and two entries come first"
        );
    }

    #[test]
    fn reset_surface_restores_its_default() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        document.layout_mut().files.clear();
        page.reset_surface(&mut document);
        assert!(!document.layout().surface(MenuSurface::Files).is_empty());
    }

    #[test]
    fn submenu_depth_is_one() {
        let mut page = ContextPage::new();
        let mut submenu = crate::config::context_menu::Submenu::new("x".to_owned(), "X".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        let mut document = ContextMenuSettings::default();
        document.add_submenu(submenu);
        page.enter_submenu(id);
        assert!(page.rows(&document).contains(&ContextRow::Back));
    }

    #[test]
    fn extras_lists_nine_rows_and_a_reset_behind_a_gap() {
        let page = ContextPage { tab: ContextTab::Extras, ..ContextPage::new() };
        let rows = page.rows(&ContextMenuSettings::default());
        let reset = rows.iter().position(|row| *row == ContextRow::ResetAll).expect("a reset row");
        assert_eq!(reset, rows.len() - 1, "reset all stays last");
        assert_eq!(rows.get(reset - 1), Some(&ContextRow::GapBeforeResetAll), "a gap precedes reset all");
        assert!(!ContextRow::GapBeforeResetAll.actionable(), "the gap never takes focus");
        assert_ne!(
            format!("{:?}", ContextRow::GapBeforeReset),
            format!("{:?}", ContextRow::GapBeforeResetAll),
            "distinct projection keys keep the reorder animation apart"
        );
        assert_eq!(rows.iter().filter(|row| matches!(row, ContextRow::Extra(_))).count(), 9);
    }

    #[test]
    fn insert_at_the_surface_entry_cap_is_refused() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let entries = document.layout_mut().surface_mut(MenuSurface::Files);
        entries.clear();
        entries.extend((0..crate::config::context_menu::MAX_SURFACE_ENTRIES).map(|_| MenuEntry::divider()));
        let before = document.clone();

        let change = page.insert(&mut document, 0, InsertChoice::Divider);

        assert_eq!(change.document, before, "the document is unchanged");
        assert!(change.notice.is_some(), "the refusal is visible");
        assert_eq!(
            document.layout().surface(MenuSurface::Files).len(),
            crate::config::context_menu::MAX_SURFACE_ENTRIES,
            "the cap holds"
        );
    }

    #[test]
    fn insert_at_the_submenu_entry_cap_is_refused() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("x".to_owned(), "X".to_owned());
        submenu.entries = (0..crate::config::context_menu::MAX_SUBMENU_ENTRIES).map(|_| MenuEntry::divider()).collect();
        let id = submenu.session;
        document.add_submenu(submenu);
        page.enter_submenu(id);
        let before = document.clone();

        let change = page.insert(&mut document, 0, InsertChoice::Divider);

        assert_eq!(change.document, before, "the submenu is unchanged");
        assert!(change.notice.is_some(), "the refusal is visible");
        assert_eq!(
            document.submenu(id).expect("the submenu stays").entries.len(),
            crate::config::context_menu::MAX_SUBMENU_ENTRIES,
            "the submenu cap holds"
        );
    }
}

#[cfg(test)]
mod footer_tests {
    #![allow(clippy::assert_is_empty, reason = "tests assert emptiness of footer strings directly")]
    use super::{ContextPage, ContextRow, ContextTab};
    use crate::config::context_menu::ContextMenuSettings;

    #[test]
    fn the_footer_names_the_category_with_no_focus() {
        let page = ContextPage::new();
        let footer = page.footer(&ContextMenuSettings::default());
        assert_eq!(footer.label, "Right-click");
        assert!(footer.help.contains("surface"));
    }

    #[test]
    fn the_footer_follows_every_row_family() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        for row in [
            ContextRow::Slot(0),
            ContextRow::ReorderTitle,
            ContextRow::Back,
            ContextRow::Reset,
            ContextRow::ResetAll,
            ContextRow::Extra(0),
            ContextRow::Extra(8),
        ] {
            page.set_focus(Some(row));
            let footer = page.footer(&document);
            assert!(!footer.label.is_empty());
            assert!(!footer.help.is_empty());
        }
        let mut page = ContextPage { tab: ContextTab::Extras, ..ContextPage::new() };
        page.set_focus(Some(ContextRow::Extra(8)));
        let footer = page.footer(&document);
        assert!(footer.label.contains("120 ms"));
        assert!(footer.help.contains("400"));
    }

    #[test]
    fn the_in_place_filter_appends_pops_and_clears() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let all = page.rows(&document).len();
        for character in "copy".chars() {
            page.push_filter(character);
        }
        assert_eq!(page.filter(), "copy");
        assert!(page.rows(&document).len() < all);
        page.pop_filter();
        page.pop_filter();
        assert_eq!(page.filter(), "co");
        page.clear_filter();
        assert!(page.filter().is_empty());
        assert_eq!(page.rows(&document).len(), all);
    }

    #[test]
    fn search_filters_enabled_and_available_rows() {
        let mut page = ContextPage::new();
        page.set_filter("copy".to_owned());
        let document = ContextMenuSettings::default();
        let rows = page.rows(&document);
        assert!(rows.iter().any(|row| matches!(row, ContextRow::Entry { .. })));
        assert!(!rows.iter().any(|row| matches!(
            row,
            ContextRow::Available(super::InsertChoice::Builtin(crate::config::BuiltinCommand::NewFile))
        )));
    }
    #[test]
    fn a_submenu_page_offers_commands_and_repeatable_rows() {
        let page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("x".to_owned(), "X".to_owned());
        submenu.entries = vec![crate::config::MenuEntry::builtin(crate::config::context_menu::BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        let mut page = page;
        page.enter_submenu(id);
        let choices = page.available(&document);
        assert!(!choices.contains(&super::InsertChoice::Builtin(crate::config::context_menu::BuiltinCommand::Open)));
        assert!(choices.contains(&super::InsertChoice::Builtin(crate::config::context_menu::BuiltinCommand::Copy)));
        assert!(choices.contains(&super::InsertChoice::CustomCommand));
        assert!(choices.contains(&super::InsertChoice::Divider));
        assert!(choices.contains(&super::InsertChoice::Blank));
        let menu = page.insert_menu(&document);
        assert!(!menu.contains(&super::InsertChoice::Submenu));
    }

    #[test]
    fn a_stale_submenu_page_never_shows_or_resets_the_main_surface() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("stale".to_owned(), "Stale".to_owned());
        submenu.entries = vec![crate::config::MenuEntry::builtin(crate::config::context_menu::BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        let mut page = ContextPage::new();
        page.enter_submenu(id);
        let index = document.submenus().iter().position(|submenu| submenu.session == id).expect("submenu");
        document.submenus_mut()[index].session = crate::config::context_menu::SubmenuId::stray();
        let rows = page.rows(&document);
        assert!(rows.iter().all(|row| !matches!(row, ContextRow::Entry { .. })), "no main-surface entries project");
        let before = document.layout().surface(crate::config::MenuSurface::Files).to_vec();
        page.reset_surface(&mut document);
        assert_eq!(
            document.layout().surface(crate::config::MenuSurface::Files),
            before,
            "the main layout is untouched"
        );
    }

    #[test]
    fn the_entry_footer_names_the_reorder_keys() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let entry = document.layout().surface(crate::config::MenuSurface::Files)[0];
        page.set_focus(Some(ContextRow::Entry { index: 0, entry }));
        assert!(page.footer(&document).help.contains("Shift+↑/↓"));
    }
}
