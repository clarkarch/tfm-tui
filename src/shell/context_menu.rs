//! The built context-menu model.
//!
//! ## States
//!
//! A menu is one [`ContextMenu`]. `selected` is `None` or an actionable row,
//! never a separator. `submenu` names one live submenu row. Movement skips
//! non-actionable rows. Opening another parent closes the previous submenu and
//! closing closes the submenu first.
//!
//! ## Events and owners
//!
//! The runtime builds the menu from the frozen [`MenuTargets`] and the config
//! document. The menu owns only cursor, filter, and submenu state. Activation
//! returns the command and targets; the caller closes before running.
//!
//! ## Invariants
//!
//! - `clicked` exists only for item menus.
//! - A filtered list keeps the order of the unfiltered builder output.
//! - `selected` stays on an actionable visible row or becomes `None`.
//! - The submenu parent is a live, visible submenu row.
//! - `submenu` depth is one.

// The menu model is crate-visible only, and its builder table is one cohesive
// match with repeated row shapes.
#![allow(
    unreachable_pub,
    clippy::struct_excessive_bools,
    clippy::match_same_arms,
    clippy::collapsible_if,
    reason = "the menu model is crate-visible and its row table is one cohesive match"
)]

mod build;
mod rows;

pub use build::Build;
// The builder's return type is reached by inference at its call sites; the
// re-export keeps it nameable for tests and future callers.
#[allow(unused_imports, reason = "the built menu type is part of the builder API")]
pub use build::BuiltMenu;
pub use rows::{Activation, MenuArea, MenuRow, Move};
use rows::{action_for, move_cursor, normalize_dividers, refilter_list, touches_the_target};

use crate::config::context_menu::{
    BuiltinCommand, CommandTargets, ContextMenuSettings, CustomCommandId, MenuCommand, MenuEntry, MenuSurface,
    SubmenuId,
};
use crate::fs::location::Location;
use std::path::PathBuf;

/// The universal menu width, matching the old 36-cell panel.
pub(crate) const MENU_WIDTH: u16 = 36;

/// What a menu action applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuTargets {
    /// The frozen item selection.
    Items(Vec<PathBuf>),
    /// The empty background of a directory, or a virtual background.
    EmptyArea {
        /// The real directory, when there is one.
        directory: Option<PathBuf>,
    },
    /// One sidebar place.
    Place {
        /// The place to open, when it opens something.
        open: Option<Location>,
        /// A writable destination, when the place accepts a paste.
        destination: Option<PathBuf>,
        /// Whether the place is the Trash.
        trash: bool,
        /// The device path of an unmounted partition.
        device: Option<String>,
    },
}

impl MenuTargets {
    /// The frozen item paths.
    #[must_use]
    pub fn items(&self) -> &[PathBuf] {
        match self {
            Self::Items(paths) => paths,
            Self::EmptyArea { .. } | Self::Place { .. } => &[],
        }
    }

    /// The target item count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items().len()
    }

    /// Whether there are no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items().is_empty()
    }
}

/// The built menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenu {
    document: ContextMenuSettings,
    bindings: crate::keys::config::KeyConfig,
    surface: MenuSurface,
    targets: MenuTargets,
    clicked: Option<PathBuf>,
    clicked_dir: bool,
    title: String,
    anchor: (u16, u16),
    viewport: (u16, u16),
    clipboard_len: usize,
    read_only: bool,
    rows: Vec<MenuRow>,
    all_rows: Option<Vec<MenuRow>>,
    selected: Option<usize>,
    submenu: Option<MenuSubmenu>,
    filter: String,
}

/// One open submenu panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSubmenu {
    id: SubmenuId,
    parent: usize,
    rows: Vec<MenuRow>,
    all_rows: Vec<MenuRow>,
    filter: String,
    selected: Option<usize>,
}

impl MenuSubmenu {
    /// The parent row.
    #[must_use]
    pub const fn parent(&self) -> usize {
        self.parent
    }

    /// The rows.
    #[must_use]
    pub fn rows(&self) -> &[MenuRow] {
        &self.rows
    }

    /// The selected row.
    #[must_use]
    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }
}

impl ContextMenu {
    /// The frozen targets.
    #[must_use]
    pub const fn targets(&self) -> &MenuTargets {
        &self.targets
    }

    /// The title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The anchor cell.
    #[must_use]
    pub const fn anchor(&self) -> (u16, u16) {
        self.anchor
    }

    /// The current rows after filtering.
    #[must_use]
    pub fn rows(&self) -> &[MenuRow] {
        &self.rows
    }

    /// The selected row.
    #[must_use]
    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// The open submenu.
    #[must_use]
    pub const fn submenu(&self) -> Option<&MenuSubmenu> {
        self.submenu.as_ref()
    }

    /// The filter text.
    #[cfg(test)]
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The open submenu's filter text.
    #[cfg(test)]
    #[must_use]
    pub fn submenu_filter(&self) -> &str {
        self.submenu.as_ref().map_or("", |submenu| submenu.filter.as_str())
    }

    /// Moves the anchor to the pointer and records the live viewport, clamped
    /// inside it.
    pub fn set_anchor(&mut self, column: u16, row: u16, viewport: (u16, u16)) {
        self.viewport = viewport;
        self.anchor = super::context_menu_view::clamp_anchor(column, row, Self::width(), 1, viewport);
    }

    /// The panel width in cells, the same for every surface and row.
    #[must_use]
    pub const fn width() -> u16 {
        MENU_WIDTH
    }

    /// The submenu panel width, the same as the panel.
    #[must_use]
    pub const fn submenu_width() -> u16 {
        MENU_WIDTH
    }

    /// Moves the cursor over actionable rows.
    pub fn move_selection(&mut self, direction: Move) {
        let indices: Vec<usize> = match &mut self.submenu {
            Some(submenu) => {
                let indices = actionable(&submenu.rows);
                move_cursor(&indices, &mut submenu.selected, direction);
                return;
            }
            None => actionable(&self.rows),
        };
        move_cursor(&indices, &mut self.selected, direction);
    }

    /// Sets the selected row by click.
    #[cfg(test)]
    pub fn select(&mut self, index: usize) {
        match &mut self.submenu {
            Some(submenu) => {
                if submenu.rows.get(index).is_some_and(MenuRow::actionable) {
                    submenu.selected = Some(index);
                }
            }
            None => {
                if self.rows.get(index).is_some_and(MenuRow::actionable) {
                    self.selected = Some(index);
                }
            }
        }
    }

    /// Hovers a row from one panel.
    ///
    /// Hover is the pointer's cursor, not a second highlight: it moves the same
    /// `selected` row the arrow keys move, so exactly one row is ever lit. An
    /// open flyout keeps its own cursor, moved the same way.
    pub fn hover(&mut self, area: MenuArea, index: Option<usize>) {
        if area == MenuArea::Submenu {
            if let Some(submenu) = &mut self.submenu {
                submenu.selected = index.filter(|index| submenu.rows.get(*index).is_some_and(MenuRow::actionable));
            }
            return;
        }
        let Some(index) = index else {
            // Leaving a main row into the gap keeps the cursor and the submenu
            // alive; the pointer is on its way to the flyout.
            return;
        };
        if self.submenu.is_some() {
            if self.submenu.as_ref().is_some_and(|submenu| submenu.parent == index) {
                return;
            }
            match self.rows.get(index) {
                Some(MenuRow::Submenu { id, enabled: true, .. }) => {
                    let id = *id;
                    self.selected = Some(index);
                    self.open_submenu(id);
                    return;
                }
                _ => self.submenu = None,
            }
        }
        if self.rows.get(index).is_some_and(MenuRow::actionable) {
            self.selected = Some(index);
        }
        match self.rows.get(index) {
            Some(MenuRow::Submenu { id, enabled: true, .. }) => {
                let id = *id;
                self.open_submenu(id);
            }
            _ => self.submenu = None,
        }
    }

    /// Opens one submenu as a sibling panel.
    pub fn open_submenu(&mut self, id: SubmenuId) {
        if let Some(existing) = &self.submenu
            && existing.id == id
        {
            return;
        }
        let Some(parent) =
            self.rows.iter().position(|row| matches!(row, MenuRow::Submenu { id: found, .. } if *found == id))
        else {
            return;
        };
        let Some(rows) = self.build_submenu_rows(id) else {
            return;
        };
        self.selected = Some(parent);
        self.submenu =
            Some(MenuSubmenu { id, parent, all_rows: rows.clone(), rows, filter: String::new(), selected: None });
    }

    /// Closes the submenu and keeps its parent selected.
    pub fn close_submenu(&mut self) -> bool {
        self.submenu.take().is_some()
    }

    /// Adds one typed character and filters the active list.
    pub fn type_char(&mut self, character: char) {
        if !self.document.type_ahead() {
            return;
        }
        if let Some(submenu) = &mut self.submenu {
            submenu.filter.push(character);
            refilter_list(&mut submenu.rows, &submenu.all_rows, &submenu.filter);
            submenu.selected = actionable(&submenu.rows).first().copied();
            return;
        }
        self.filter.push(character);
        self.filter_rows();
        self.selected = actionable(&self.rows).first().copied();
    }

    /// Removes the last filter character from the active list.
    pub fn backspace(&mut self) {
        if !self.document.type_ahead() {
            return;
        }
        if let Some(submenu) = &mut self.submenu {
            let _ = submenu.filter.pop();
            refilter_list(&mut submenu.rows, &submenu.all_rows, &submenu.filter);
            submenu.selected = actionable(&submenu.rows).first().copied();
            return;
        }
        let _ = self.filter.pop();
        self.filter_rows();
        self.selected = actionable(&self.rows).first().copied();
    }

    /// Clears the active filter and returns to its unfiltered list.
    ///
    /// Returns whether there was a filter to clear. A submenu's own query is
    /// cleared first; the main query follows once that one is empty.
    pub fn clear_filter(&mut self) -> bool {
        if let Some(submenu) = &mut self.submenu {
            if !submenu.filter.is_empty() {
                submenu.filter.clear();
                refilter_list(&mut submenu.rows, &submenu.all_rows, "");
                submenu.selected = None;
                return true;
            }
        }
        if self.filter.is_empty() {
            return false;
        }
        self.filter.clear();
        self.filter_rows();
        self.selected = None;
        true
    }

    /// Activates the selected row, or one clicked row from one panel.
    ///
    /// A Main activation with an open flyout and a selected flyout row runs
    /// that row. Otherwise a submenu row with a primary action runs the action;
    /// a submenu without one opens its flyout.
    pub fn activate(&mut self, area: MenuArea, index: Option<usize>) -> Option<Activation> {
        if area == MenuArea::Submenu {
            return self.activate_flyout(index);
        }
        if index.is_none()
            && let Some(submenu) = &self.submenu
            && let Some(selected) = submenu.selected
        {
            let command = match submenu.rows.get(selected)? {
                MenuRow::Command { command, .. } => Some(*command),
                _ => None,
            };
            if let Some(command) = command {
                return Some(self.command_activation(command));
            }
        }
        let index = index.or(self.selected)?;
        let row = self.rows.get(index)?.clone();
        match row {
            MenuRow::Submenu { action: Some(command), enabled: true, .. } => Some(self.command_activation(command)),
            MenuRow::Submenu { id, enabled: true, .. } => {
                self.open_submenu(id);
                Some(Activation::Submenu(id))
            }
            MenuRow::Command { command, enabled: true, .. } => Some(self.command_activation(command)),
            MenuRow::Submenu { .. } | MenuRow::Command { .. } | MenuRow::Divider | MenuRow::Blank => None,
        }
    }

    fn activate_flyout(&mut self, index: Option<usize>) -> Option<Activation> {
        let submenu = self.submenu.as_ref()?;
        let index = index.or(submenu.selected)?;
        let command = match submenu.rows.get(index)? {
            MenuRow::Command { command, .. } => *command,
            _ => return None,
        };
        Some(self.command_activation(command))
    }

    fn command_activation(&self, command: MenuCommand) -> Activation {
        match command {
            MenuCommand::Builtin(BuiltinCommand::Customize) => Activation::Customize(self.surface),
            MenuCommand::Builtin(command) => Activation::Builtin(command, self.targets.clone()),
            MenuCommand::Custom(id) => Activation::Custom(id, self.targets.clone()),
        }
    }

    fn shortcut_for(&self, command: BuiltinCommand) -> Option<String> {
        let action = action_for(command)?;
        let table = self.bindings.binding_table();
        let shortcut = table.get(action).first()?;
        crate::keys::presets::canonical_shortcut(shortcut)
    }

    fn rows_for(&self, entries: &[MenuEntry]) -> Vec<MenuRow> {
        self.entry_rows(entries)
    }

    /// Builds rows from entries, normalizing dividers after target filtering.
    fn entry_rows(&self, entries: &[MenuEntry]) -> Vec<MenuRow> {
        let mut rows: Vec<MenuRow> = entries.iter().filter_map(|entry| self.entry_row(*entry)).collect();
        normalize_dividers(&mut rows);
        rows
    }

    /// Builds one entry, applying relevance and the submenu degrade rule.
    fn entry_row(&self, entry: MenuEntry) -> Option<MenuRow> {
        match entry {
            MenuEntry::Divider { .. } => Some(MenuRow::Divider),
            MenuEntry::Blank { .. } => Some(MenuRow::Blank),
            MenuEntry::Submenu(id) => self.submenu_or_degraded(id),
            MenuEntry::Action(MenuCommand::Builtin(command)) => {
                self.relevant(command).then(|| self.command_row(command))
            }
            MenuEntry::Action(MenuCommand::Custom(id)) => Some(self.custom_row(id)),
        }
    }

    /// Builds a submenu row, or degrades it to its primary command row when no
    /// child is relevant. A row whose primary action is irrelevant is skipped.
    fn submenu_or_degraded(&self, id: SubmenuId) -> Option<MenuRow> {
        let action = self.document.submenu(id).and_then(|submenu| submenu.action);
        if let Some(action) = action
            && !self.relevant(action)
        {
            return None;
        }
        if self.relevant_children(id) {
            return Some(self.submenu_row(id));
        }
        action.map(|action| self.command_row(action))
    }

    /// Whether any child of a submenu is relevant on this surface.
    fn relevant_children(&self, id: SubmenuId) -> bool {
        let Some(submenu) = self.document.submenu(id) else {
            return false;
        };
        submenu.entries.iter().any(|entry| match entry {
            MenuEntry::Action(MenuCommand::Builtin(command)) => self.relevant(*command),
            MenuEntry::Action(MenuCommand::Custom(_)) => true,
            MenuEntry::Submenu(child) => self.relevant_children(*child),
            MenuEntry::Divider { .. } | MenuEntry::Blank { .. } => false,
        })
    }

    fn command_row(&self, command: BuiltinCommand) -> MenuRow {
        let (enabled, reason) = self.row_state(command);
        MenuRow::Command {
            command: MenuCommand::Builtin(command),
            label: self.label(command),
            icon: self.icon_for(command).to_owned(),
            shortcut: self.shortcut_for(command),
            danger: command.danger(),
            enabled,
            reason: reason.map(str::to_owned),
        }
    }

    /// The resolved icon: `Open` follows the target kind.
    fn icon_for(&self, command: BuiltinCommand) -> &'static str {
        if command == BuiltinCommand::Open && self.clicked_dir { "folder" } else { command.icon() }
    }

    /// The enabled flag and reason of one command row.
    fn row_state(&self, command: BuiltinCommand) -> (bool, Option<&'static str>) {
        (self.enabled(command), self.reason(command))
    }

    fn custom_row(&self, id: CustomCommandId) -> MenuRow {
        let Some(command) = self.document.command(id) else {
            return MenuRow::Command {
                command: MenuCommand::Custom(id),
                label: "Missing command".to_owned(),
                icon: "executable-file".to_owned(),
                shortcut: None,
                danger: false,
                enabled: false,
                reason: None,
            };
        };
        MenuRow::Command {
            command: MenuCommand::Custom(id),
            label: command.label.clone(),
            icon: command.icon.clone(),
            shortcut: None,
            danger: false,
            enabled: self.surface_applies(&command.surfaces) && self.target_applies(command.targets),
            reason: (!self.target_applies(command.targets)).then(|| "Select an item first".to_owned()),
        }
    }

    fn submenu_row(&self, id: SubmenuId) -> MenuRow {
        match self.document.submenu(id) {
            Some(submenu) => {
                let (enabled, reason) = match submenu.action {
                    Some(action) => self.row_state(action),
                    None => (self.surface_applies(&submenu.surfaces), None),
                };
                MenuRow::Submenu {
                    id,
                    label: submenu.label.clone(),
                    icon: submenu
                        .action
                        .map_or_else(|| submenu.icon.clone(), |action| self.icon_for(action).to_owned()),
                    action: submenu.action.map(MenuCommand::Builtin),
                    enabled,
                    reason: reason.map(str::to_owned),
                }
            }
            None => MenuRow::Submenu {
                id,
                label: "Missing submenu".to_owned(),
                icon: "folder".to_owned(),
                action: None,
                enabled: false,
                reason: None,
            },
        }
    }

    fn build_submenu_rows(&self, id: SubmenuId) -> Option<Vec<MenuRow>> {
        let submenu = self.document.submenu(id)?;
        let mut rows = self.rows_for(&submenu.entries);
        if !submenu.label.is_empty() {
            rows.insert(0, MenuRow::Blank);
        }
        normalize_dividers(&mut rows);
        Some(rows)
    }

    fn surface_applies(&self, surfaces: &[MenuSurface]) -> bool {
        surfaces.contains(&self.surface)
    }

    fn target_applies(&self, targets: CommandTargets) -> bool {
        match targets {
            CommandTargets::None => true,
            CommandTargets::Folder => self.clicked.is_some(),
            CommandTargets::Each | CommandTargets::All => !self.targets.is_empty(),
        }
    }

    fn relevant(&self, command: BuiltinCommand) -> bool {
        // The surface predicate is shared with the layout editor, so the two
        // can never disagree about where a command may appear.
        if !command.available() || !command.applies_to(self.surface) {
            return false;
        }
        // An archive member path is synthetic and read-only: mutating rows are
        // omitted, and so are the rows that would hand that URI to the desktop
        // handler or the preview.
        if self.read_only && touches_the_target(command) {
            return false;
        }
        match command {
            BuiltinCommand::Open => self.clicked.is_some() || self.place_open(),
            BuiltinCommand::Copy | BuiltinCommand::Cut | BuiltinCommand::Duplicate | BuiltinCommand::Trash => {
                self.clicked.is_some()
            }
            BuiltinCommand::Rename => self.clicked.is_some(),
            BuiltinCommand::Restore | BuiltinCommand::DeleteForever => !self.targets.is_empty(),
            BuiltinCommand::Paste => self.writable_background() || self.writable_place() || self.clicked_dir,
            BuiltinCommand::NewFile | BuiltinCommand::NewFolder => self.writable_background(),
            BuiltinCommand::SelectAll => true,
            BuiltinCommand::EmptyTrash => match &self.targets {
                MenuTargets::Place { trash, .. } => *trash,
                _ => self.clicked.is_none(),
            },
            BuiltinCommand::Mount => matches!(&self.targets, MenuTargets::Place { device: Some(_), .. }),
            BuiltinCommand::Customize => self.document.show_customize_row(),
            BuiltinCommand::Properties => self.clicked.is_some() || self.background_directory(),
            BuiltinCommand::OpenWithDefault
            | BuiltinCommand::OpenWithOther
            | BuiltinCommand::Preview
            | BuiltinCommand::OpenInTerminal
            | BuiltinCommand::Run
            | BuiltinCommand::RunInTerminal => self.clicked.is_some() && !self.clicked_dir,
            BuiltinCommand::Bookmark => self.bookmark_target().is_some(),
            BuiltinCommand::OpenTerminalHere => self.terminal_directory().is_some(),
            BuiltinCommand::OpenInNewTab | BuiltinCommand::OpenInNewPane => self.clicked_dir,
            BuiltinCommand::Extract => {
                self.clicked.as_ref().is_some_and(|path| crate::fs::archive::is_archive_path(path))
            }
            BuiltinCommand::Compress => self.clicked.is_some() && !self.read_only,
            BuiltinCommand::Header | BuiltinCommand::NoActions | BuiltinCommand::Refresh | BuiltinCommand::Help => true,
            _ => false,
        }
    }

    fn enabled(&self, command: BuiltinCommand) -> bool {
        match command {
            BuiltinCommand::Copy
            | BuiltinCommand::Cut
            | BuiltinCommand::Duplicate
            | BuiltinCommand::Trash
            | BuiltinCommand::Restore
            | BuiltinCommand::DeleteForever => !self.targets.is_empty(),
            BuiltinCommand::Rename => !self.targets.is_empty(),
            BuiltinCommand::Open => self.clicked.is_some() || self.place_open(),
            BuiltinCommand::OpenWithDefault => self.clicked.is_some() && !self.clicked_dir,
            BuiltinCommand::OpenWithOther | BuiltinCommand::Preview | BuiltinCommand::Run => {
                self.clicked.is_some() && !self.clicked_dir
            }
            BuiltinCommand::Bookmark => self.bookmark_target().is_some(),
            BuiltinCommand::OpenInTerminal | BuiltinCommand::RunInTerminal => {
                self.surface == MenuSurface::Files && self.clicked.is_some() && !self.clicked_dir
            }
            BuiltinCommand::OpenTerminalHere => self.terminal_directory().is_some(),
            BuiltinCommand::OpenInNewTab | BuiltinCommand::OpenInNewPane => self.clicked_dir,
            BuiltinCommand::Properties => self.clicked.is_some() || self.background_directory(),
            BuiltinCommand::Paste => self.paste_target(),
            BuiltinCommand::NewFile | BuiltinCommand::NewFolder => self.writable_background(),
            BuiltinCommand::EmptyTrash
            | BuiltinCommand::Mount
            | BuiltinCommand::SelectAll
            | BuiltinCommand::Refresh
            | BuiltinCommand::Help => true,
            BuiltinCommand::Extract => {
                self.clicked.as_ref().is_some_and(|path| crate::fs::archive::is_archive_path(path))
            }
            BuiltinCommand::Compress => self.clicked.is_some() && !self.read_only,
            BuiltinCommand::Customize => true,
            _ => false,
        }
    }

    fn reason(&self, command: BuiltinCommand) -> Option<&'static str> {
        if self.enabled(command) {
            return None;
        }
        match command {
            BuiltinCommand::Copy | BuiltinCommand::Cut | BuiltinCommand::Duplicate | BuiltinCommand::Trash => {
                Some("Select an item first")
            }
            BuiltinCommand::Open => Some("Select one item"),
            _ => None,
        }
    }

    fn writable_background(&self) -> bool {
        matches!(&self.targets, MenuTargets::EmptyArea { directory: Some(path) } if crate::sys::stat::writable(path).unwrap_or(false))
    }

    fn writable_place(&self) -> bool {
        matches!(&self.targets, MenuTargets::Place { destination: Some(_), .. })
    }

    fn paste_target(&self) -> bool {
        self.writable_background() || self.writable_place() || (self.surface == MenuSurface::Files && self.clicked_dir)
    }

    fn background_directory(&self) -> bool {
        matches!(&self.targets, MenuTargets::EmptyArea { directory: Some(_) })
    }

    /// The folder a Bookmark row toggles, when the target names one.
    fn bookmark_target(&self) -> Option<&std::path::Path> {
        match &self.targets {
            MenuTargets::Items(_) => self.clicked.as_deref().filter(|_| self.clicked_dir),
            MenuTargets::Place { open: Some(Location::Directory(path)), .. }
            | MenuTargets::Place { destination: Some(path), .. } => Some(path),
            MenuTargets::EmptyArea { directory } => directory.as_deref(),
            MenuTargets::Place { open: None, destination: None, .. }
            | MenuTargets::Place { open: Some(_), destination: None, .. } => None,
        }
    }

    /// The directory an Open in Terminal row would open, when the target names one.
    ///
    /// The clicked item must be a directory in the file area or Trash, while a
    /// background or place target already carries its directory.
    fn terminal_directory(&self) -> Option<&std::path::Path> {
        match &self.targets {
            MenuTargets::Items(_) => self.clicked.as_deref().filter(|_| self.clicked_dir),
            MenuTargets::EmptyArea { directory } => directory.as_deref(),
            MenuTargets::Place { destination, .. } => destination.as_deref(),
        }
    }

    fn place_open(&self) -> bool {
        matches!(&self.targets, MenuTargets::Place { open: Some(_), .. })
    }

    fn label(&self, command: BuiltinCommand) -> String {
        if !self.document.label_counts() {
            return command.label().to_owned();
        }
        let count = self.targets.len();
        match command {
            BuiltinCommand::Copy | BuiltinCommand::Cut if count > 1 => format!("{} {count} Items", command.label()),
            BuiltinCommand::Duplicate if count > 1 => format!("Duplicate {count} Items"),
            BuiltinCommand::Rename if count > 1 => format!("Rename {count} Items…"),
            BuiltinCommand::Trash if count > 1 => format!("Move {count} Items to Trash"),
            BuiltinCommand::Restore if count > 1 => format!("Restore {count} Items"),
            BuiltinCommand::DeleteForever if count > 1 => format!("Delete {count} Items Permanently"),
            BuiltinCommand::Paste if self.clipboard_len > 1 => format!("Paste {} Items", self.clipboard_len),
            _ => command.label().to_owned(),
        }
    }

    fn filter_rows(&mut self) {
        let filter = self.filter.to_lowercase();
        let Some(all) = &self.all_rows else {
            return;
        };
        self.rows.clear();
        refilter_list(&mut self.rows, all, &filter);
    }
}

fn actionable(rows: &[MenuRow]) -> Vec<usize> {
    rows.iter().enumerate().filter(|(_, row)| row.actionable()).map(|(index, _)| index).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty, reason = "tests assert emptiness of built rows directly")]
    use super::{Activation, Build, ContextMenu, MENU_WIDTH, MenuArea, MenuTargets, Move};
    use crate::config::context_menu::{
        BuiltinCommand, CommandTargets, ContextMenuSettings, CustomCommand, MenuCommand, MenuEntry, MenuSurface,
    };
    use crate::keys::config::KeyConfig;
    use std::path::PathBuf;

    fn build(
        document: &ContextMenuSettings,
        surface: MenuSurface,
        clicked: Option<&str>,
        items: &[&str],
    ) -> ContextMenu {
        let paths: Vec<PathBuf> = items.iter().map(PathBuf::from).collect();
        build_with(document, surface, MenuTargets::Items(paths), clicked, false)
    }

    fn build_with(
        document: &ContextMenuSettings,
        surface: MenuSurface,
        targets: MenuTargets,
        clicked: Option<&str>,
        clicked_dir: bool,
    ) -> ContextMenu {
        ContextMenu::build(Build {
            document,
            bindings: &KeyConfig::default(),
            surface,
            targets,
            clicked: clicked.map(PathBuf::from),
            clicked_dir,
            title: "target".to_owned(),
            anchor: (4, 4),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu
    }

    /// Every built-in row in the main panel and its open submenu.
    fn builtin_rows(menu: &ContextMenu) -> Vec<BuiltinCommand> {
        let mut commands = Vec::new();
        let mut collect = |rows: &[super::MenuRow]| {
            for row in rows {
                if let super::MenuRow::Command { command: MenuCommand::Builtin(command), .. } = row {
                    commands.push(*command);
                }
            }
        };
        collect(menu.rows());
        if let Some(submenu) = menu.submenu() {
            collect(submenu.rows());
        }
        commands
    }

    fn open_default_submenu(document: &ContextMenuSettings, menu: &mut ContextMenu) {
        let id = document.submenus().first().expect("the built-in submenu").session;
        menu.open_submenu(id);
    }

    #[test]
    fn the_cursor_starts_empty() {
        let document = ContextMenuSettings::default();
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a", "b"]);
        assert_eq!(menu.selected(), None);
    }

    #[test]
    fn movement_skips_dividers_and_disabled_rows() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.move_selection(Move::First);
        let first = menu.selected().expect("an actionable row should select");
        assert!(menu.rows()[first].actionable());
        menu.move_selection(Move::Down);
        let second = menu.selected().expect("the cursor should move");
        assert!(second > first);
        assert!(menu.rows()[second].actionable());
    }

    #[test]
    fn the_first_move_starts_at_the_near_edge() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.move_selection(Move::Down);
        let first = menu.rows().iter().position(super::MenuRow::actionable).expect("an actionable row");
        assert_eq!(menu.selected(), Some(first), "the first Down selects the first row");

        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.move_selection(Move::Up);
        let last = menu.rows().iter().rposition(super::MenuRow::actionable).expect("an actionable row");
        assert_eq!(menu.selected(), Some(last), "the first Up selects the last row");
    }

    #[test]
    fn the_first_flyout_move_starts_at_the_near_edge() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        open_default_submenu(&document, &mut menu);
        assert_eq!(menu.submenu().and_then(super::MenuSubmenu::selected), None);
        menu.move_selection(Move::Down);
        let first = menu
            .submenu()
            .expect("the submenu stays open")
            .rows()
            .iter()
            .position(super::MenuRow::actionable)
            .expect("an actionable row");
        assert_eq!(menu.submenu().and_then(super::MenuSubmenu::selected), Some(first));

        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        open_default_submenu(&document, &mut menu);
        menu.move_selection(Move::Up);
        let last = menu
            .submenu()
            .expect("the submenu stays open")
            .rows()
            .iter()
            .rposition(super::MenuRow::actionable)
            .expect("an actionable row");
        assert_eq!(menu.submenu().and_then(super::MenuSubmenu::selected), Some(last));
    }

    #[test]
    fn a_disabled_submenu_row_does_not_open() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("elsewhere".to_owned(), "Elsewhere".to_owned());
        // The surface list decides the row's enabled state, while a relevant
        // child keeps it a submenu row instead of degrading it.
        submenu.surfaces = vec![MenuSurface::Sidebar];
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.push(MenuEntry::Submenu(id));
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let index = menu
            .rows()
            .iter()
            .position(|row| matches!(row, super::MenuRow::Submenu { id: row_id, enabled: false, .. } if *row_id == id))
            .expect("the submenu row is disabled");
        assert_eq!(menu.activate(MenuArea::Main, Some(index)), None);
        assert!(menu.submenu().is_none(), "a disabled submenu never opens");
    }

    #[test]
    fn the_live_menu_never_offers_a_command_the_editor_rejects() {
        let document = ContextMenuSettings::default();
        let shapes = [
            (MenuTargets::Items(vec![PathBuf::from("/t/a")]), Some("/t/a"), false),
            (MenuTargets::Items(vec![PathBuf::from("/t/dir")]), Some("/t/dir"), true),
            (MenuTargets::EmptyArea { directory: Some(PathBuf::from("/t")) }, None, false),
            (
                MenuTargets::Place { open: None, destination: Some(PathBuf::from("/t")), trash: true, device: None },
                Some("/t"),
                false,
            ),
            (
                MenuTargets::Place { open: None, destination: None, trash: false, device: Some("dev".to_owned()) },
                None,
                false,
            ),
        ];
        for surface in MenuSurface::ALL {
            for (targets, clicked, clicked_dir) in &shapes {
                let menu = build_with(&document, surface, targets.clone(), *clicked, *clicked_dir);
                for command in BuiltinCommand::ALL {
                    if menu.relevant(command) {
                        assert!(
                            command.applies_to(surface),
                            "{command:?} is relevant on {surface:?} but the editor rejects it"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_file_item_menu_only_offers_item_rows() {
        let document = ContextMenuSettings::default();
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Open"));
        assert!(labels.contains(&"Copy"));
        assert!(labels.contains(&"Cut"));
        assert!(!labels.contains(&"New File"));
    }

    #[test]
    fn a_clicked_file_offers_open_in_and_run_in_terminal() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        open_default_submenu(&document, &mut menu);
        let commands = builtin_rows(&menu);
        for command in [BuiltinCommand::RunInTerminal, BuiltinCommand::OpenInTerminal] {
            assert!(menu.relevant(command), "{command:?} should be offered for a file");
            assert!(menu.enabled(command), "{command:?} should be enabled for a file");
            assert!(commands.contains(&command), "{command:?} should be in the default layout");
        }
        assert!(!menu.relevant(BuiltinCommand::OpenTerminalHere), "a file is not a directory");
    }

    #[test]
    fn the_default_open_flyout_offers_the_system_handler() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        open_default_submenu(&document, &mut menu);
        let commands = builtin_rows(&menu);
        assert!(commands.contains(&BuiltinCommand::OpenWithDefault), "the flyout carries the default handler");
        assert!(menu.relevant(BuiltinCommand::OpenWithDefault));
        assert!(menu.enabled(BuiltinCommand::OpenWithDefault));

        let directory = build_with(
            &document,
            MenuSurface::Files,
            MenuTargets::Items(vec![PathBuf::from("/t/dir")]),
            Some("/t/dir"),
            true,
        );
        assert!(!directory.relevant(BuiltinCommand::OpenWithDefault), "a folder is not opened with an app");
    }

    #[test]
    fn a_clicked_directory_offers_terminal_here_only() {
        let document = ContextMenuSettings::default();
        let mut menu = build_with(
            &document,
            MenuSurface::Files,
            MenuTargets::Items(vec![PathBuf::from("/t/dir")]),
            Some("/t/dir"),
            true,
        );
        open_default_submenu(&document, &mut menu);
        let commands = builtin_rows(&menu);
        assert!(menu.relevant(BuiltinCommand::OpenTerminalHere));
        assert!(menu.enabled(BuiltinCommand::OpenTerminalHere));
        assert!(commands.contains(&BuiltinCommand::OpenTerminalHere), "the default flyout carries it");
        assert!(!menu.relevant(BuiltinCommand::OpenInTerminal), "a directory opens here, not in its parent");
        assert!(!menu.relevant(BuiltinCommand::RunInTerminal), "a directory is not run");
    }

    #[test]
    fn a_real_background_directory_offers_terminal_here() {
        let document = ContextMenuSettings::default();
        let menu = build_with(
            &document,
            MenuSurface::Background,
            MenuTargets::EmptyArea { directory: Some(PathBuf::from("/t")) },
            None,
            false,
        );
        assert!(menu.relevant(BuiltinCommand::OpenTerminalHere));
        assert!(menu.enabled(BuiltinCommand::OpenTerminalHere));
        assert!(builtin_rows(&menu).contains(&BuiltinCommand::OpenTerminalHere), "the background layout carries it");

        let virtual_surface =
            build_with(&document, MenuSurface::Background, MenuTargets::EmptyArea { directory: None }, None, false);
        assert!(!virtual_surface.relevant(BuiltinCommand::OpenTerminalHere));
        assert!(!virtual_surface.enabled(BuiltinCommand::OpenTerminalHere));
        assert!(!builtin_rows(&virtual_surface).contains(&BuiltinCommand::OpenTerminalHere));
    }

    #[test]
    fn a_sidebar_place_with_a_directory_offers_terminal_here() {
        let document = ContextMenuSettings::default();
        let menu = build_with(
            &document,
            MenuSurface::Sidebar,
            MenuTargets::Place {
                open: Some(crate::fs::location::Location::Directory(PathBuf::from("/t"))),
                destination: Some(PathBuf::from("/t")),
                trash: false,
                device: None,
            },
            None,
            false,
        );
        assert!(menu.relevant(BuiltinCommand::OpenTerminalHere));
        assert!(menu.enabled(BuiltinCommand::OpenTerminalHere));
        assert!(builtin_rows(&menu).contains(&BuiltinCommand::OpenTerminalHere), "the sidebar layout carries it");

        let unmounted = build_with(
            &document,
            MenuSurface::Sidebar,
            MenuTargets::Place { open: None, destination: None, trash: false, device: Some("/dev/sdb1".to_owned()) },
            None,
            false,
        );
        assert!(!unmounted.relevant(BuiltinCommand::OpenTerminalHere));
        assert!(!unmounted.enabled(BuiltinCommand::OpenTerminalHere));
        assert!(!builtin_rows(&unmounted).contains(&BuiltinCommand::OpenTerminalHere));
    }

    #[test]
    fn a_trash_directory_offers_terminal_here_but_a_trashed_file_does_not() {
        let document = ContextMenuSettings::default();
        let directory = build_with(
            &document,
            MenuSurface::Trash,
            MenuTargets::Items(vec![PathBuf::from("/t/trash/dir")]),
            Some("/t/trash/dir"),
            true,
        );
        assert!(directory.relevant(BuiltinCommand::OpenTerminalHere));
        assert!(directory.enabled(BuiltinCommand::OpenTerminalHere));
        assert!(builtin_rows(&directory).contains(&BuiltinCommand::OpenTerminalHere));

        let file = build_with(
            &document,
            MenuSurface::Trash,
            MenuTargets::Items(vec![PathBuf::from("/t/trash/a")]),
            Some("/t/trash/a"),
            false,
        );
        for command in [BuiltinCommand::OpenTerminalHere, BuiltinCommand::OpenInTerminal, BuiltinCommand::RunInTerminal]
        {
            assert!(!file.relevant(command), "{command:?} has no directory target in the Trash");
            assert!(!builtin_rows(&file).contains(&command), "{command:?} paints no row");
        }
    }

    #[test]
    fn a_read_only_target_omits_the_mutating_rows() {
        let document = ContextMenuSettings::default();
        let menu = |read_only| {
            ContextMenu::build(Build {
                document: &document,
                bindings: &KeyConfig::default(),
                surface: MenuSurface::Files,
                targets: MenuTargets::Items(vec![PathBuf::from("archive:///tmp/a.zip!/a.txt")]),
                clicked: Some(PathBuf::from("archive:///tmp/a.zip!/a.txt")),
                clicked_dir: false,
                title: "a.txt".to_owned(),
                anchor: (4, 4),
                viewport: (80, 24),
                clipboard_len: 1,
                read_only,
            })
            .menu
        };
        let normal = builtin_rows(&menu(false));
        let archive = builtin_rows(&menu(true));
        assert!(normal.contains(&BuiltinCommand::Copy), "the real target offers Copy");
        for command in [
            BuiltinCommand::Copy,
            BuiltinCommand::Cut,
            BuiltinCommand::Paste,
            BuiltinCommand::Duplicate,
            BuiltinCommand::Rename,
            BuiltinCommand::Trash,
            BuiltinCommand::NewFile,
            BuiltinCommand::NewFolder,
            BuiltinCommand::OpenWithDefault,
            BuiltinCommand::OpenWithOther,
            BuiltinCommand::Preview,
        ] {
            assert!(!archive.contains(&command), "{command:?} is omitted for a member");
        }
        assert!(archive.contains(&BuiltinCommand::Open), "Open stays for a member");
    }

    #[test]
    fn extract_appears_for_an_archive_and_compress_for_a_real_file() {
        let document = ContextMenuSettings::default();
        let archive = build_with(
            &document,
            MenuSurface::Files,
            MenuTargets::Items(vec![PathBuf::from("/t/a.zip")]),
            Some("/t/a.zip"),
            false,
        );
        assert!(builtin_rows(&archive).contains(&BuiltinCommand::Extract));
        assert!(
            builtin_rows(&archive).contains(&BuiltinCommand::Compress),
            "an archive is still a real selection to compress"
        );

        let file = build_with(
            &document,
            MenuSurface::Files,
            MenuTargets::Items(vec![PathBuf::from("/t/a.txt")]),
            Some("/t/a.txt"),
            false,
        );
        assert!(builtin_rows(&file).contains(&BuiltinCommand::Compress));
        assert!(!builtin_rows(&file).contains(&BuiltinCommand::Extract));
    }

    #[test]
    fn a_multi_selection_labels_the_target_count() {
        let document = ContextMenuSettings::default();
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a", "b"]);
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Copy 2 Items"));
        assert!(labels.contains(&"Move 2 Items to Trash"));
        assert!(labels.iter().any(|label| label.starts_with("Rename 2 Items…")));
    }

    #[test]
    fn the_count_flag_off_keeps_plain_labels() {
        let mut document = ContextMenuSettings::default();
        document.set_label_counts(false);
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a", "b"]);
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Copy"), "{labels:?}");
        assert!(labels.contains(&"Move to Trash"), "{labels:?}");
        assert!(labels.contains(&"Rename"), "{labels:?}");
    }

    #[test]
    fn a_single_item_never_carries_a_count() {
        let document = ContextMenuSettings::default();
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Copy"), "{labels:?}");
        assert!(!labels.iter().any(|label| label.contains("Items")), "{labels:?}");
    }

    #[test]
    fn a_trash_item_offers_restore_open_and_delete_forever() {
        let document = ContextMenuSettings::default();
        let menu = build(&document, MenuSurface::Trash, Some("a"), &["a"]);
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Restore"));
        assert!(labels.contains(&"Open"));
        assert!(labels.contains(&"Delete Permanently"));
        assert!(!labels.contains(&"Empty Trash"));
    }

    #[test]
    fn an_unmounted_place_offers_mount_not_paste() {
        let document = ContextMenuSettings::default();
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Sidebar,
            targets: MenuTargets::Place {
                open: None,
                destination: None,
                trash: false,
                device: Some("/dev/sdb1".to_owned()),
            },
            clicked: None,
            clicked_dir: false,
            title: "Stick".to_owned(),
            anchor: (0, 0),
            viewport: (80, 24),
            clipboard_len: 2,
            read_only: false,
        })
        .menu;
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Mount"));
        assert!(!labels.contains(&"Paste"));
    }

    #[test]
    fn a_trash_background_offers_empty_and_select_all() {
        let document = ContextMenuSettings::default();
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Trash,
            targets: MenuTargets::EmptyArea { directory: Some(PathBuf::from("/t")) },
            clicked: None,
            clicked_dir: false,
            title: "Trash".to_owned(),
            anchor: (0, 0),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Empty Trash"));
        assert!(labels.contains(&"Select All"));
    }

    #[test]
    fn an_all_off_surface_shows_no_actions_and_customize() {
        let mut document = ContextMenuSettings::default();
        document.reset_all();
        document.layout_mut().background = vec![MenuEntry::builtin(BuiltinCommand::Rename)];
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Background,
            targets: MenuTargets::EmptyArea { directory: Some(PathBuf::from("/x")) },
            clicked: None,
            clicked_dir: false,
            title: String::new(),
            anchor: (0, 0),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"No Actions"));
        assert!(!labels.contains(&"Customize This Menu…"));
        document.set_show_customize_row(true);
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Background,
            targets: MenuTargets::EmptyArea { directory: Some(PathBuf::from("/x")) },
            clicked: None,
            clicked_dir: false,
            title: String::new(),
            anchor: (0, 0),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Customize This Menu…"));
    }

    #[test]
    fn a_custom_command_hidden_without_a_target() {
        let mut document = ContextMenuSettings::default();
        let mut command = CustomCommand::new("x".to_owned(), "X".to_owned(), "true".to_owned());
        command.targets = CommandTargets::Each;
        let session = command.session;
        document.upsert_command(command);
        document.layout_mut().files.push(MenuEntry::custom(session));
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::EmptyArea { directory: None },
            clicked: None,
            clicked_dir: false,
            title: String::new(),
            anchor: (0, 0),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let row = menu.rows().iter().find(|row| row.label() == "X").expect("the row is present");
        assert!(!row.actionable());
    }

    #[test]
    fn escape_clears_one_filter_before_closing() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.type_char('c');
        assert!(menu.clear_filter());
        assert!(!menu.clear_filter());
        assert!(menu.filter().is_empty());
    }

    #[test]
    fn filtering_keeps_only_matching_labels() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.type_char('c');
        menu.type_char('o');
        menu.type_char('p');
        assert!(menu.rows().iter().any(|row| row.label() == "Copy"));
        assert!(!menu.rows().iter().any(|row| row.label() == "Trash"));
    }

    #[test]
    fn a_typo_is_undone_by_backspace() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.type_char('c');
        menu.type_char('x');
        assert!(!menu.rows().iter().any(|row| row.label() == "Copy"));
        menu.backspace();
        assert!(menu.rows().iter().any(|row| row.label() == "Copy"));
    }

    #[test]
    fn clearing_a_filter_clears_the_cursor_too() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.type_char('c');
        menu.hover(MenuArea::Main, Some(0));
        assert!(menu.clear_filter());
        assert!(menu.filter().is_empty());
        assert_eq!(menu.selected(), None);
        assert!(menu.rows().iter().any(|row| row.label() == "Copy"));
    }

    fn menu_with_submenu(document: &mut ContextMenuSettings) -> (ContextMenu, crate::config::context_menu::SubmenuId) {
        let mut submenu = crate::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Copy), MenuEntry::builtin(BuiltinCommand::Trash)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.push(MenuEntry::Submenu(id));
        (build(document, MenuSurface::Files, Some("a"), &["a"]), id)
    }

    #[test]
    fn a_submenu_opens_with_an_empty_filter_and_all_rows() {
        let mut document = ContextMenuSettings::default();
        let (mut menu, id) = menu_with_submenu(&mut document);
        menu.type_char('p');
        menu.open_submenu(id);
        assert!(menu.submenu().is_some());
        assert!(menu.submenu_filter().is_empty());
        let labels: Vec<&str> =
            menu.submenu().map(|open| open.rows().iter().map(super::MenuRow::label).collect()).unwrap_or_default();
        assert!(labels.contains(&"Copy"), "{labels:?}");
        assert!(labels.contains(&"Move to Trash"), "{labels:?}");
        assert_eq!(menu.filter(), "p");
    }

    #[test]
    fn a_submenu_typo_is_undone_by_backspace() {
        let mut document = ContextMenuSettings::default();
        let (mut menu, id) = menu_with_submenu(&mut document);
        menu.open_submenu(id);
        menu.type_char('x');
        assert!(menu.submenu().is_some_and(|open| {
            open.rows().iter().all(|row| matches!(row, super::MenuRow::Divider | super::MenuRow::Blank))
        }));
        menu.backspace();
        let labels: Vec<&str> =
            menu.submenu().map(|open| open.rows().iter().map(super::MenuRow::label).collect()).unwrap_or_default();
        assert!(labels.contains(&"Copy"), "{labels:?}");
        assert!(labels.contains(&"Move to Trash"), "{labels:?}");
    }

    #[test]
    fn a_submenu_filter_clears_before_the_main_filter() {
        let mut document = ContextMenuSettings::default();
        let (mut menu, id) = menu_with_submenu(&mut document);
        menu.type_char('p');
        menu.open_submenu(id);
        menu.type_char('x');
        assert_eq!(menu.submenu_filter(), "x");

        assert!(menu.clear_filter(), "the submenu query clears first");
        assert!(menu.submenu_filter().is_empty());
        assert!(menu.submenu().is_some(), "the submenu stays open");
        let labels: Vec<&str> =
            menu.submenu().map(|open| open.rows().iter().map(super::MenuRow::label).collect()).unwrap_or_default();
        assert!(labels.contains(&"Copy"), "{labels:?}");

        assert!(menu.clear_filter(), "the main query clears second");
        assert_eq!(menu.filter(), "");
        assert!(!menu.clear_filter(), "nothing is left to clear");
    }

    #[test]
    fn a_submenu_opens_as_a_sibling_and_closes_first() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.push(MenuEntry::Submenu(id));
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let parent = menu
            .rows()
            .iter()
            .position(|row| matches!(row, super::MenuRow::Submenu { id: row, .. } if *row == id))
            .expect("the inserted submenu row");
        menu.select(parent);
        assert!(menu.activate(MenuArea::Main, Some(parent)).is_some());
        assert!(menu.submenu().is_some());
        assert!(menu.close_submenu());
        assert!(menu.submenu().is_none());
    }

    #[test]
    fn activation_returns_the_targets_and_a_customize_choice_opens_settings() {
        let mut document = ContextMenuSettings::default();
        document.set_show_customize_row(true);
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.move_selection(Move::Last);
        let activation = menu.activate(MenuArea::Main, None).expect("the customize row activates");
        assert!(matches!(activation, Activation::Customize(MenuSurface::Files)));
    }

    #[test]
    fn a_main_click_while_a_submenu_is_open_uses_the_main_row() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.push(MenuEntry::Submenu(id));
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let parent = menu
            .rows()
            .iter()
            .position(|row| matches!(row, super::MenuRow::Submenu { id: row, .. } if *row == id))
            .expect("the inserted submenu row");
        menu.select(parent);
        menu.activate(MenuArea::Main, Some(parent));
        assert!(menu.submenu().is_some());
        let copy = menu.rows().iter().position(|row| row.label() == "Copy").expect("the main Copy row");
        let activation = menu.activate(MenuArea::Main, Some(copy)).expect("the main row activates");
        assert!(matches!(activation, Activation::Builtin(BuiltinCommand::Copy, _)));
    }

    #[test]
    fn hovering_another_main_row_closes_the_submenu() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.push(MenuEntry::Submenu(id));
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let parent = menu
            .rows()
            .iter()
            .position(|row| matches!(row, super::MenuRow::Submenu { id: row, .. } if *row == id))
            .expect("the inserted submenu row");
        let copy = menu.rows().iter().position(|row| row.label() == "Copy").expect("the main Copy row");
        menu.hover(MenuArea::Main, Some(parent));
        assert!(menu.submenu().is_some());
        menu.hover(MenuArea::Main, None);
        assert!(menu.submenu().is_some(), "the gap keeps the submenu open");
        menu.hover(MenuArea::Submenu, Some(0));
        assert!(menu.submenu().is_some(), "entering the submenu keeps it open");
        menu.hover(MenuArea::Main, Some(copy));
        assert!(menu.submenu().is_none());
    }

    #[test]
    fn hovering_or_activating_a_disabled_row_does_nothing() {
        let mut document = ContextMenuSettings::default();
        let mut command = CustomCommand::new("x".to_owned(), "X".to_owned(), "true".to_owned());
        command.targets = CommandTargets::Each;
        let id = command.session;
        document.upsert_command(command);
        document.layout_mut().sidebar = vec![MenuEntry::custom(id)];
        let mut menu = build_with(
            &document,
            MenuSurface::Sidebar,
            MenuTargets::Place { open: None, destination: Some(PathBuf::from("/t")), trash: false, device: None },
            None,
            false,
        );
        let index = menu
            .rows()
            .iter()
            .position(|row| matches!(row, super::MenuRow::Command { label, enabled: false, .. } if label == "X"))
            .expect("a disabled X row");
        menu.hover(MenuArea::Main, Some(index));
        assert_eq!(menu.selected(), None, "a disabled row is not selectable by hover");
        assert_eq!(menu.activate(MenuArea::Main, Some(index)), None, "a disabled row does not activate");
    }

    #[test]
    fn every_surface_label_and_submenu_shares_one_width() {
        let document = ContextMenuSettings::default();
        let files = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let background = build(&document, MenuSurface::Background, None, &[]);
        let trash = build(&document, MenuSurface::Trash, Some("a"), &["a"]);
        let sidebar = build(&document, MenuSurface::Sidebar, None, &[]);
        for _ in [&files, &background, &trash, &sidebar] {
            assert_eq!(ContextMenu::width(), MENU_WIDTH);
        }

        // A long custom label does not widen the panel beyond the constant.
        let mut document = ContextMenuSettings::default();
        let long = "L".repeat(48);
        let command = CustomCommand::new("custom".to_owned(), long.clone(), "true".to_owned());
        let id = command.session;
        document.upsert_command(command);
        document.layout_mut().files.push(MenuEntry::custom(id));
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        assert!(menu.rows().iter().any(|row| row.label() == long));
        assert_eq!(ContextMenu::width(), MENU_WIDTH);

        // A submenu uses the same width as its parent.
        let mut document = ContextMenuSettings::default();
        let mut submenu = crate::config::context_menu::Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let submenu_id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.push(MenuEntry::Submenu(submenu_id));
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.open_submenu(submenu_id);
        assert!(menu.submenu().is_some());
        assert_eq!(ContextMenu::submenu_width(), ContextMenu::width());

        // Chrome around a label: two padding, two icon, a gap, twelve shortcut,
        // a gap.
        let chrome = 2 + 2 + 1 + usize::from(super::super::context_menu_view::SHORTCUT_WIDTH) + 1;
        // The full shortcut chrome must still leave room for `Delete
        // Permanently`, which fills the width exactly.
        let delete = BuiltinCommand::DeleteForever.label();
        assert_eq!(delete.chars().count() + chrome, usize::from(MENU_WIDTH), "`{delete}` must fill the width");
        assert_eq!(ContextMenu::width(), 36);

        // Every built-in label fits with only the chrome it actually renders.
        // `Customize This Menu…` is the longest, but it has no shortcut.
        for command in BuiltinCommand::ALL {
            let shortcut = if super::action_for(command).is_some() {
                usize::from(super::super::context_menu_view::SHORTCUT_WIDTH) + 1
            } else {
                0
            };
            let fitted = command.label().chars().count() + 2 + 2 + 1 + shortcut;
            assert!(usize::from(MENU_WIDTH) >= fitted, "{command:?} needs {fitted} cells");
        }

        // Paste is enabled for a writable target even when the internal
        // clipboard count is zero, and still carries its shortcut hint.
        let document = ContextMenuSettings::default();
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Background,
            targets: MenuTargets::EmptyArea { directory: Some(std::env::temp_dir()) },
            clicked: None,
            clicked_dir: false,
            title: "Background".to_owned(),
            anchor: (4, 4),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let paste = menu
            .rows()
            .iter()
            .find_map(|row| match row {
                super::MenuRow::Command { command: MenuCommand::Builtin(BuiltinCommand::Paste), shortcut, .. } => {
                    Some((row, shortcut))
                }
                _ => None,
            })
            .expect("the Paste row");
        assert!(paste.0.actionable());
        assert_eq!(paste.0.label(), "Paste");
        let shortcut = paste.1.as_deref().expect("the Paste row shows its shortcut");
        assert_eq!(shortcut, "ctrl+v");
        let fitted = paste.0.label().chars().count() + chrome;
        assert!(usize::from(MENU_WIDTH) >= fitted, "the label plus hint needs {fitted} cells");
    }

    #[test]
    fn paste_is_enabled_for_an_external_selection_and_omits_the_count() {
        let document = ContextMenuSettings::default();
        let menu = build_with(
            &document,
            MenuSurface::Background,
            MenuTargets::EmptyArea { directory: Some(std::env::temp_dir()) },
            None,
            false,
        );
        let paste = menu
            .rows()
            .iter()
            .find(|row| {
                matches!(row, super::MenuRow::Command { command: MenuCommand::Builtin(BuiltinCommand::Paste), .. })
            })
            .expect("the Paste row");
        assert!(paste.actionable(), "an external clipboard keeps Paste enabled");
        assert_eq!(paste.label(), "Paste", "no internal count is shown");
    }

    #[test]
    fn a_narrow_viewport_clamps_the_width() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let (_, _, width, _) =
            super::super::context_menu_view::panel_bounds(&menu, &document, crate::config::UiStyle::Solid, (30, 20));
        assert_eq!(width, 30);
        assert!(width < MENU_WIDTH);
        menu.set_anchor(200, 10, (30, 24));
        assert_eq!(menu.anchor().0, 0);
    }

    #[test]
    fn the_anchor_clamps_inside_the_viewport() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.set_anchor(200, 10, (80, 24));
        assert!(menu.anchor().0 < 200);
        menu.set_anchor(10, 200, (80, 24));
        assert_eq!(menu.anchor().1, 23, "the row clamps to the menu's viewport height");
    }

    #[test]
    fn a_multi_selection_keeps_open_and_rename_enabled() {
        let document = ContextMenuSettings::default();
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a", "b"]);
        for label in ["Open", "Rename 2 Items…"] {
            let row = menu.rows().iter().find(|row| row.label() == label).expect(label);
            assert!(row.actionable(), "{label} stays enabled");
            assert!(!matches!(row, super::MenuRow::Command { reason: Some(_), .. }), "{label} needs no reason");
        }
    }

    fn row_shape(rows: &[super::MenuRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                super::MenuRow::Divider => "|".to_owned(),
                super::MenuRow::Blank => "_".to_owned(),
                super::MenuRow::Command { label, .. } | super::MenuRow::Submenu { label, .. } => label.clone(),
            })
            .collect()
    }

    fn assert_canonical_dividers(rows: &[super::MenuRow]) {
        let shape = row_shape(rows);
        assert!(shape.first().map(String::as_str) != Some("|"), "leading divider: {shape:?}");
        assert!(shape.last().map(String::as_str) != Some("|"), "trailing divider: {shape:?}");
        assert!(shape.windows(2).all(|pair| !(pair[0] == "|" && pair[1] == "|")), "adjacent dividers: {shape:?}");
    }

    #[test]
    fn default_menus_omit_run_bookmark_refresh_and_help() {
        let document = ContextMenuSettings::default();
        let background = build_with(
            &document,
            MenuSurface::Background,
            MenuTargets::EmptyArea { directory: Some(std::env::temp_dir()) },
            None,
            false,
        );
        let labels: Vec<&str> = background.rows().iter().map(super::MenuRow::label).collect();
        assert!(!labels.contains(&"Refresh"), "{labels:?}");
        assert!(!labels.contains(&"Help"), "{labels:?}");
        assert_eq!(super::action_for(BuiltinCommand::Refresh), Some(crate::keys::action::Action::RefreshListing));
        assert_eq!(super::action_for(BuiltinCommand::Help), Some(crate::keys::action::Action::Help));

        let files = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let labels: Vec<&str> = files.rows().iter().map(super::MenuRow::label).collect();
        assert!(!labels.contains(&"Run"), "{labels:?}");
        assert!(!labels.contains(&"Bookmark"), "{labels:?}");
    }

    #[test]
    fn defaults_separate_groups_on_background_trash_and_sidebar() {
        let document = ContextMenuSettings::default();
        let background = build_with(
            &document,
            MenuSurface::Background,
            MenuTargets::EmptyArea { directory: Some(std::env::temp_dir()) },
            None,
            false,
        );
        assert_canonical_dividers(background.rows());
        assert_eq!(
            row_shape(background.rows()),
            ["New File", "New Folder", "|", "Select All", "Paste", "|", "Open Terminal Here", "|", "Properties…",]
        );

        let trash_item = build_with(
            &document,
            MenuSurface::Trash,
            MenuTargets::Items(vec![PathBuf::from("/t/a")]),
            Some("/t/a"),
            false,
        );
        assert_canonical_dividers(trash_item.rows());
        assert_eq!(row_shape(trash_item.rows()), ["Restore", "Open", "|", "Delete Permanently", "|", "Select All"]);

        let trash_background = build_with(
            &document,
            MenuSurface::Trash,
            MenuTargets::EmptyArea { directory: Some(PathBuf::from("/t")) },
            None,
            false,
        );
        assert_canonical_dividers(trash_background.rows());
        assert_eq!(row_shape(trash_background.rows()), ["Open Terminal Here", "|", "Empty Trash", "|", "Select All"]);

        let place = build_with(
            &document,
            MenuSurface::Sidebar,
            MenuTargets::Place {
                open: Some(crate::fs::location::Location::Directory(PathBuf::from("/t"))),
                destination: Some(PathBuf::from("/t")),
                trash: false,
                device: Some("/dev/sdb1".to_owned()),
            },
            None,
            false,
        );
        assert_canonical_dividers(place.rows());
        assert_eq!(row_shape(place.rows()), ["Open", "Open Terminal Here", "|", "Paste", "|", "Mount"]);
    }

    #[test]
    fn filtering_to_one_action_removes_every_divider_and_clearing_restores_groups() {
        let document = ContextMenuSettings::default();
        let mut menu = build_with(
            &document,
            MenuSurface::Background,
            MenuTargets::EmptyArea { directory: Some(PathBuf::from("/t")) },
            None,
            false,
        );
        let grouped = row_shape(menu.rows());
        menu.type_char('p');
        menu.type_char('r');
        menu.type_char('o');
        let shape = row_shape(menu.rows());
        assert_eq!(shape, ["Properties…"], "{shape:?}");
        assert_canonical_dividers(menu.rows());
        assert!(menu.clear_filter());
        assert_eq!(row_shape(menu.rows()), grouped);
    }

    #[test]
    fn a_hidden_target_group_leaves_no_edge_divider() {
        let document = ContextMenuSettings::default();
        let virtual_background =
            build_with(&document, MenuSurface::Background, MenuTargets::EmptyArea { directory: None }, None, false);
        assert_canonical_dividers(virtual_background.rows());
        let labels = row_shape(virtual_background.rows());
        assert_eq!(labels, ["Select All"]);
    }

    #[test]
    fn divider_normalization_keeps_blank_and_header_rows() {
        let mut document = ContextMenuSettings::default();
        document.layout_mut().files = vec![
            MenuEntry::divider(),
            MenuEntry::blank(),
            MenuEntry::builtin(BuiltinCommand::Header),
            MenuEntry::builtin(BuiltinCommand::Copy),
            MenuEntry::divider(),
            MenuEntry::divider(),
            MenuEntry::builtin(BuiltinCommand::Cut),
            MenuEntry::divider(),
            MenuEntry::blank(),
            MenuEntry::divider(),
        ];
        let menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        let rows = row_shape(menu.rows());
        assert_eq!(rows, ["_", "", "Copy", "|", "Cut", "_"], "{rows:?}");
    }

    #[test]
    fn a_folder_offers_paste_without_surface_wording() {
        let document = ContextMenuSettings::default();
        let paths = vec![PathBuf::from("a")];
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(paths),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: true,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport: (80, 24),
            clipboard_len: 1,
            read_only: false,
        })
        .menu;
        let labels: Vec<&str> = menu.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Paste"), "{labels:?}");
    }

    #[test]
    fn paste_names_the_clipboard_count() {
        let document = ContextMenuSettings::default();
        let menu = |clipboard_len| {
            ContextMenu::build(Build {
                document: &document,
                bindings: &KeyConfig::default(),
                surface: MenuSurface::Files,
                targets: MenuTargets::Items(vec![PathBuf::from("a")]),
                clicked: Some(PathBuf::from("a")),
                clicked_dir: true,
                title: "a".to_owned(),
                anchor: (4, 4),
                viewport: (80, 24),
                clipboard_len,
                read_only: false,
            })
            .menu
        };
        let one = menu(1);
        let labels: Vec<&str> = one.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Paste"), "{labels:?}");
        let many = menu(3);
        let labels: Vec<&str> = many.rows().iter().map(super::MenuRow::label).collect();
        assert!(labels.contains(&"Paste 3 Items"), "{labels:?}");
    }
    #[test]
    fn a_resize_reclamps_the_anchor_against_height() {
        let document = ContextMenuSettings::default();
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.set_anchor(10, 30, (80, 24));
        assert_eq!(menu.anchor().1, 23);
        menu.set_anchor(10, 30, (80, 10));
        assert_eq!(menu.anchor().1, 9, "height shrinking clamps the anchor");
    }

    #[test]
    fn type_ahead_off_ignores_typed_filter_characters() {
        let mut document = ContextMenuSettings::default();
        document.set_type_ahead(false);
        let mut menu = build(&document, MenuSurface::Files, Some("a"), &["a"]);
        menu.type_char('z');
        assert_eq!(menu.filter(), "");
        assert!(menu.rows().iter().any(|row| row.label() == "Copy"));
        menu.backspace();
        assert_eq!(menu.filter(), "");
    }

    #[test]
    fn run_and_bookmark_rows_resolve_their_targets() {
        let document = ContextMenuSettings::default();
        let file = build(&document, MenuSurface::Files, Some("/t/a.txt"), &["/t/a.txt"]);
        assert!(file.relevant(BuiltinCommand::Run));
        assert!(file.enabled(BuiltinCommand::Run));
        assert!(!file.relevant(BuiltinCommand::Bookmark));
        let mut menu = build(&document, MenuSurface::Files, Some("/t/folder"), &["/t/folder"]);
        menu.clicked_dir = true;
        assert!(menu.relevant(BuiltinCommand::Bookmark));
        assert!(menu.enabled(BuiltinCommand::Bookmark));
        assert!(!menu.relevant(BuiltinCommand::Run));
    }
}
