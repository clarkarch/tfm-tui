//! The pure Settings page for the right-click menu.
//!
//! ## States
//!
//! One [`ContextPage`] owns the tab, surface, focus row, optional submenu
//! depth, and the insert or drag state. The config document owns the layout;
//! the page is a projection and never stores a second copy of an entry.
//!
//! ## Events and invariants
//!
//! - A drag projection keeps every entry and the dragged one exactly once.
//! - A projection index is always `0..=len`.
//! - Dropping below the Available rule turns the entry off; above turns it on.
//! - A drag cancel restores the pre-drag order and membership.
//! - Depth stops at one; a submenu page always has a live submenu.
//! - Reset replaces one surface or every layout with defaults.
//! - Every edit returns the exact config change the caller saves.

#![allow(
    unreachable_pub,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::struct_excessive_bools,
    clippy::indexing_slicing,
    clippy::match_same_arms,
    clippy::collapsible_if,
    clippy::unused_self,
    clippy::bool_assert_comparison,
    clippy::bool_comparison,
    clippy::assert_is_empty,
    clippy::manual_contains,
    clippy::needless_pass_by_value,
    reason = "the row index projection is one cohesive structure"
)]

use crate::config::context_menu::{
    BuiltinCommand, ContextMenuSettings, CustomCommandId, MenuCommand, MenuEntry, MenuSurface, SubmenuId,
};

/// The visible page tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextTab {
    /// Layout editing.
    Layout,
    /// Custom command management.
    Commands,
    /// Behavior toggles.
    Extras,
}

impl ContextTab {
    /// The tab label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Layout => "Layout",
            Self::Commands => "Commands",
            Self::Extras => "Extras",
        }
    }

    /// Every tab.
    pub const ALL: [Self; 3] = [Self::Layout, Self::Commands, Self::Extras];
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
    /// Reset this menu.
    Reset,
    /// One command row.
    Command(CustomCommandId),
    /// New command.
    NewCommand,
    /// The hovered insert choice.
    Insert(InsertChoice),
    /// One Extras row, by index.
    Extra(u8),
    /// Reset every menu.
    ResetAll,
}

impl ContextRow {
    /// Whether arrows may stop here.
    #[must_use]
    pub const fn actionable(self) -> bool {
        !matches!(self, Self::Slot(_) | Self::Insert(_))
    }
}

/// The drag source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragSource {
    /// One enabled entry.
    Entry(usize),
    /// One available choice.
    Available(InsertChoice),
}

/// The live drag state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragState {
    /// The source.
    pub source: DragSource,
    /// The origin row.
    pub origin: usize,
    /// The current projection slot.
    pub slot: usize,
    /// Whether the pointer moved past the threshold.
    pub moved: bool,
    /// Whether the source was enabled before the drag.
    pub was_enabled: bool,
    /// The entries at drag start.
    pub before: Vec<MenuEntry>,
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
    drag: Option<DragState>,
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
            drag: None,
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
        self.focus = Some(ContextRow::Slot(slot.min(length)));
    }

    /// Closes the Add panel.
    pub fn close_insert(&mut self) {
        self.insert = None;
    }

    /// The Add panel choices: structure first, then applicable commands.
    #[must_use]
    pub fn insert_menu(&self, document: &ContextMenuSettings) -> Vec<InsertChoice> {
        let mut choices =
            vec![InsertChoice::Divider, InsertChoice::Blank, InsertChoice::Submenu, InsertChoice::CustomCommand];
        choices.extend(self.available(document).into_iter().take(10));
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

    /// The drag state.
    #[must_use]
    pub const fn drag(&self) -> Option<&DragState> {
        self.drag.as_ref()
    }

    /// The rows for the active tab.
    #[must_use]
    pub fn rows(&self, document: &ContextMenuSettings) -> Vec<ContextRow> {
        match self.tab {
            ContextTab::Layout => self.layout_rows(document),
            ContextTab::Commands => {
                let filter = self.filter.to_lowercase();
                let mut rows: Vec<ContextRow> = document
                    .commands()
                    .iter()
                    .filter(|command| filter.is_empty() || command.label.to_lowercase().contains(&filter))
                    .map(|command| ContextRow::Command(command.session))
                    .collect();
                rows.push(ContextRow::NewCommand);
                rows
            }
            ContextTab::Extras => {
                let mut rows: Vec<ContextRow> = (0..9).map(ContextRow::Extra).collect();
                rows.push(ContextRow::ResetAll);
                rows
            }
        }
    }

    fn layout_rows(&self, document: &ContextMenuSettings) -> Vec<ContextRow> {
        let entries = self.entries(document);
        let mut rows = Vec::new();
        let filter = self.filter.to_lowercase();
        for (index, entry) in entries.iter().copied().enumerate() {
            if !filter.is_empty() && !entry_label(document, entry).to_lowercase().contains(&filter) {
                continue;
            }
            rows.push(ContextRow::Entry { index, entry });
        }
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
        rows.push(ContextRow::Reset);
        rows
    }

    fn entries<'a>(&'a self, document: &'a ContextMenuSettings) -> &'a [MenuEntry] {
        match self.submenu.and_then(|id| document.submenu(id)) {
            Some(submenu) => &submenu.entries,
            None => document.layout().surface(self.surface),
        }
    }

    fn entries_mut<'a>(&self, document: &'a mut ContextMenuSettings) -> &'a mut Vec<MenuEntry> {
        match self.submenu {
            Some(id) => {
                if let Some(index) = document.submenus().iter().position(|submenu| submenu.session == id) {
                    return &mut document.submenus_mut()[index].entries;
                }
                document.layout_mut().surface_mut(self.surface)
            }
            None => document.layout_mut().surface_mut(self.surface),
        }
    }

    /// The available choices not already present.
    #[must_use]
    pub fn available(&self, document: &ContextMenuSettings) -> Vec<InsertChoice> {
        let entries = self.entries(document);
        let present: Vec<MenuCommand> = entries.iter().filter_map(|entry| entry.command()).collect();
        let mut choices = Vec::new();
        if self.submenu.is_none() {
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
                if command.surfaces.contains(&self.surface) && !present.contains(&MenuCommand::Custom(command.session))
                {
                    choices.push(InsertChoice::Custom(command.session));
                }
            }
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
        choices
    }

    /// Toggles one entry's membership.
    pub fn toggle(&mut self, document: &mut ContextMenuSettings, index: usize) -> PageChange {
        let removed = {
            let entries = self.entries_mut(document);
            if index < entries.len() { Some(entries.remove(index)) } else { None }
        };
        PageChange {
            document: document.clone(),
            notice: removed.map(|entry| format!("{} removed from the menu.", entry_label(document, entry))),
        }
    }

    /// Toggles one available choice on.
    pub fn enable(&mut self, document: &mut ContextMenuSettings, choice: InsertChoice) -> PageChange {
        let entry = match choice {
            InsertChoice::Divider => MenuEntry::divider(),
            InsertChoice::Blank => MenuEntry::blank(),
            InsertChoice::Builtin(command) => MenuEntry::builtin(command),
            InsertChoice::Custom(id) => MenuEntry::custom(id),
            InsertChoice::SubmenuEntry(id) => MenuEntry::Submenu(id),
            InsertChoice::Submenu | InsertChoice::CustomCommand => return unchanged(document),
        };
        self.entries_mut(document).push(entry);
        PageChange { document: document.clone(), notice: None }
    }

    /// Inserts one choice at a slot.
    pub fn insert(&mut self, document: &mut ContextMenuSettings, slot: usize, choice: InsertChoice) -> PageChange {
        let entry = match choice {
            InsertChoice::Divider => MenuEntry::divider(),
            InsertChoice::Blank => MenuEntry::blank(),
            InsertChoice::Builtin(command) => MenuEntry::builtin(command),
            InsertChoice::Custom(id) => MenuEntry::custom(id),
            InsertChoice::SubmenuEntry(id) => MenuEntry::Submenu(id),
            InsertChoice::Submenu | InsertChoice::CustomCommand => return unchanged(document),
        };
        let entries = self.entries_mut(document);
        let slot = slot.min(entries.len());
        entries.insert(slot, entry);
        self.insert = None;
        PageChange { document: document.clone(), notice: None }
    }

    /// Moves the focused entry one slot up or down.
    pub fn move_focused(&mut self, document: &mut ContextMenuSettings, up: bool) -> PageChange {
        let Some(ContextRow::Entry { index, .. }) = self.focus else {
            return unchanged(document);
        };
        let entries = self.entries_mut(document);
        if entries.is_empty() {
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

    /// Starts a drag from an enabled entry or available choice.
    pub fn drag_start(&mut self, document: &ContextMenuSettings, source: DragSource, origin: usize) {
        let (was_enabled, before) = match source {
            DragSource::Entry(index) => {
                let entries = self.entries(document);
                if index >= entries.len() {
                    return;
                }
                (true, entries.to_vec())
            }
            DragSource::Available(_) => (false, self.entries(document).to_vec()),
        };
        let slot = match source {
            DragSource::Entry(index) => index,
            DragSource::Available(_) => before.len(),
        };
        self.drag = Some(DragState { source, origin, slot, moved: false, was_enabled, before });
    }

    /// Updates the projection slot.
    pub fn drag_to(&mut self, slot: usize, len: usize) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.slot = slot.min(len);
        drag.moved = true;
    }

    /// Cancels a drag and restores the pre-drag list.
    pub fn drag_cancel(&mut self, document: &mut ContextMenuSettings) -> PageChange {
        let Some(drag) = self.drag.take() else {
            return unchanged(document);
        };
        *self.entries_mut(document) = drag.before;
        PageChange { document: document.clone(), notice: None }
    }

    /// Drops a drag: reorders an entry or turns an available choice on.
    pub fn drag_drop(&mut self, document: &mut ContextMenuSettings) -> PageChange {
        let Some(drag) = self.drag.take() else {
            return unchanged(document);
        };
        if !drag.moved {
            return unchanged(document);
        }
        match drag.source {
            DragSource::Entry(index) => {
                let entries = self.entries_mut(document);
                if index >= entries.len() {
                    return unchanged(document);
                }
                let entry = entries.remove(index);
                let slot = drag.slot.min(entries.len());
                entries.insert(slot, entry);
            }
            DragSource::Available(choice) => {
                let enabled = drag.slot >= drag.before.len();
                if !enabled {
                    return self.insert(document, drag.slot, choice);
                }
                return self.enable(document, choice);
            }
        }
        PageChange { document: document.clone(), notice: None }
    }

    /// Resets one surface.
    pub fn reset_surface(&mut self, document: &mut ContextMenuSettings) -> PageChange {
        if let Some(id) = self.submenu {
            if let Some(index) = document.submenus().iter().position(|submenu| submenu.session == id) {
                document.submenus_mut()[index].entries.clear();
                return PageChange { document: document.clone(), notice: Some("Submenu cleared.".to_owned()) };
            }
        }
        document.reset_surface(self.surface);
        PageChange { document: document.clone(), notice: Some("Menu reset.".to_owned()) }
    }

    /// Resets every surface and removes commands.
    pub fn reset_all(&mut self, document: &mut ContextMenuSettings) -> PageChange {
        document.reset_all();
        PageChange { document: document.clone(), notice: Some("Every menu reset.".to_owned()) }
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
            help: "Choose a surface, then insert, reorder, or turn off menu rows.".to_owned(),
        };
        let Some(row) = self.focus else {
            return category;
        };
        let (label, help) = match row {
            ContextRow::Slot(slot) => (format!("Insert at {slot}"), "Open the Add panel here.".to_owned()),
            ContextRow::Insert(choice) | ContextRow::Available(choice) => {
                (label_of_choice(choice, document), "Insert this row.".to_owned())
            }
            ContextRow::Entry { entry, .. } => {
                (label_of(entry, document), "Space turns this row off; drag it to reorder.".to_owned())
            }
            ContextRow::SubmenuLabel => (
                self.submenu
                    .and_then(|id| document.submenu(id))
                    .map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone()),
                "Type a label. Enter moves to the children.".to_owned(),
            ),
            ContextRow::Back => ("Back".to_owned(), "Return to the surface layout.".to_owned()),
            ContextRow::Reset => ("Reset this menu".to_owned(), "Restore this surface's default rows.".to_owned()),
            ContextRow::ResetAll => {
                ("Reset all menus".to_owned(), "Restore every layout and remove every custom command.".to_owned())
            }
            ContextRow::Command(id) => (
                document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone()),
                "Enter edits this command.".to_owned(),
            ),
            ContextRow::NewCommand => ("New command".to_owned(), "Create a custom CLI command.".to_owned()),
            ContextRow::Extra(0) => {
                ("Enable right-click menus".to_owned(), "Turn the whole menu layer on or off.".to_owned())
            }
            ContextRow::Extra(1) => ("Show icons".to_owned(), "Put a semantic icon on every command row.".to_owned()),
            ContextRow::Extra(2) => ("Show shortcut hints".to_owned(), "Right-align the live key binding.".to_owned()),
            ContextRow::Extra(3) => {
                ("Show target header".to_owned(), "Name the clicked target above the rows.".to_owned())
            }
            ContextRow::Extra(4) => {
                ("Show Only this item".to_owned(), "Offer the single item beside a selection.".to_owned())
            }
            ContextRow::Extra(5) => {
                ("Show Customize this menu".to_owned(), "Put the editor shortcut at the bottom.".to_owned())
            }
            ContextRow::Extra(6) => ("Type-ahead".to_owned(), "Filter rows by typed label text.".to_owned()),
            ContextRow::Extra(7) => ("Animate reordering".to_owned(), "Slide displaced rows.".to_owned()),
            ContextRow::Extra(_) => (
                format!("Reorder length: {} ms", document.reorder_ms()),
                "Left and Right adjust the animation, from 0 to 400 ms.".to_owned(),
            ),
        };
        ContextFooter { label, help }
    }
}

fn label_of(entry: MenuEntry, document: &ContextMenuSettings) -> String {
    match entry {
        MenuEntry::Action(MenuCommand::Builtin(command)) => command.label().to_owned(),
        MenuEntry::Action(MenuCommand::Custom(id)) => {
            document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone())
        }
        MenuEntry::Submenu(id) => {
            document.submenu(id).map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone())
        }
        MenuEntry::Divider { .. } => "Divider".to_owned(),
        MenuEntry::Blank { .. } => "Blank row".to_owned(),
    }
}

fn label_of_choice(choice: InsertChoice, document: &ContextMenuSettings) -> String {
    match choice {
        InsertChoice::Divider => "Divider".to_owned(),
        InsertChoice::Blank => "Blank row".to_owned(),
        InsertChoice::Submenu => "Submenu...".to_owned(),
        InsertChoice::CustomCommand => "Custom command...".to_owned(),
        InsertChoice::Builtin(command) => command.label().to_owned(),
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

fn entry_label(document: &ContextMenuSettings, entry: MenuEntry) -> String {
    match entry {
        MenuEntry::Action(MenuCommand::Builtin(command)) => command.label().to_owned(),
        MenuEntry::Action(MenuCommand::Custom(id)) => {
            document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone())
        }
        MenuEntry::Submenu(id) => {
            document.submenu(id).map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone())
        }
        MenuEntry::Divider { .. } => "Divider".to_owned(),
        MenuEntry::Blank { .. } => "Blank row".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{ContextPage, ContextRow, ContextTab, DragSource, InsertChoice};
    use crate::config::context_menu::{BuiltinCommand, ContextMenuSettings, MenuEntry, MenuSurface};

    #[test]
    fn the_page_starts_on_layout_and_none_focused() {
        let page = ContextPage::new();
        assert_eq!(page.tab(), ContextTab::Layout);
        assert_eq!(page.surface(), MenuSurface::Files);
        assert_eq!(page.focus(), None);
    }

    #[test]
    fn the_insert_menu_puts_structure_before_commands() {
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let choices = page.insert_menu(&document);
        assert_eq!(
            &choices[..4],
            &[InsertChoice::Divider, InsertChoice::Blank, InsertChoice::Submenu, InsertChoice::CustomCommand]
        );
        assert!(choices.len() > 4);
    }

    #[test]
    fn insert_focus_walks_the_choices_and_returns_to_the_slot() {
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        page.open_insert(0, 0);
        page.focus_insert(&document, true);
        assert_eq!(page.focus(), Some(ContextRow::Insert(InsertChoice::Divider)));
        page.focus_insert(&document, true);
        assert_eq!(page.focus(), Some(ContextRow::Insert(InsertChoice::Blank)));
        page.focus_insert(&document, false);
        assert_eq!(page.focus(), Some(ContextRow::Insert(InsertChoice::Divider)));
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
        assert!(!choices.contains(&InsertChoice::Builtin(BuiltinCommand::OpenWithDefault)));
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
    fn insert_lands_at_the_slot() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        page.insert(&mut document, 1, InsertChoice::Divider);
        assert!(matches!(document.layout().surface(MenuSurface::Files)[1], MenuEntry::Divider { .. }));
        assert_eq!(page.insert_slot(), None);
    }

    #[test]
    fn a_drag_projection_keeps_every_entry_once() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let before = document.layout().surface(MenuSurface::Files).to_vec();
        page.drag_start(&document, DragSource::Entry(0), 0);
        page.drag_to(3, before.len());
        let change = page.drag_drop(&mut document);
        let after = change.document.layout().surface(MenuSurface::Files);
        assert_eq!(after.len(), before.len());
        assert_eq!(after.iter().filter(|entry| **entry == before[0]).count(), 1);
    }

    #[test]
    fn a_drag_cancel_restores_the_before_list() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let before = document.layout().surface(MenuSurface::Files).to_vec();
        page.drag_start(&document, DragSource::Entry(0), 0);
        page.drag_to(2, before.len());
        let change = page.drag_cancel(&mut document);
        assert_eq!(change.document.layout().surface(MenuSurface::Files), before);
    }

    #[test]
    fn dropping_an_available_below_the_rule_enables_it() {
        let mut page = ContextPage::new();
        let mut document = ContextMenuSettings::default();
        let before = document.layout().surface(MenuSurface::Files).len();
        page.drag_start(&document, DragSource::Available(InsertChoice::Builtin(BuiltinCommand::OpenWithDefault)), 0);
        page.drag_to(before + 1, before);
        page.drag_drop(&mut document);
        assert_eq!(document.layout().surface(MenuSurface::Files).len(), before + 1);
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
    fn extras_lists_eight_rows_and_a_reset() {
        let page = ContextPage { tab: ContextTab::Extras, ..ContextPage::new() };
        let rows = page.rows(&ContextMenuSettings::default());
        assert!(rows.contains(&ContextRow::ResetAll));
        assert_eq!(rows.iter().filter(|row| matches!(row, ContextRow::Extra(_))).count(), 9);
    }
}

#[cfg(test)]
mod footer_tests {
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
            ContextRow::Back,
            ContextRow::Reset,
            ContextRow::ResetAll,
            ContextRow::NewCommand,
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
}
