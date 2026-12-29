//! The built rows and their cursor helpers.

use super::{BuiltinCommand, CustomCommandId, MenuCommand, MenuSurface, MenuTargets, SubmenuId};
use crate::keys::action::Action;

/// One built row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuRow {
    /// A runnable command.
    Command {
        /// The command.
        command: MenuCommand,
        /// The visible label.
        label: String,
        /// The icon role.
        icon: String,
        /// The shortcut hint, from the live binding table.
        shortcut: Option<String>,
        /// Whether the command is destructive.
        danger: bool,
        /// Whether it applies now.
        enabled: bool,
        /// Why it cannot run right now.
        reason: Option<String>,
    },
    /// A submenu, with its optional primary action.
    Submenu {
        /// The submenu.
        id: SubmenuId,
        /// The visible label.
        label: String,
        /// The icon role.
        icon: String,
        /// The primary action a left click or Enter runs.
        action: Option<MenuCommand>,
        /// Whether it applies now.
        enabled: bool,
        /// Why it cannot run right now.
        reason: Option<String>,
    },
    /// A divider.
    Divider,
    /// A blank row.
    Blank,
}

impl MenuRow {
    /// Whether an arrow may stop here or activation may run it.
    #[must_use]
    pub(crate) const fn actionable(&self) -> bool {
        matches!(self, Self::Command { enabled: true, .. } | Self::Submenu { enabled: true, .. })
    }

    /// The visible label.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Command { label, .. } | Self::Submenu { label, .. } => label,
            Self::Divider => "Divider",
            Self::Blank => "",
        }
    }
}

/// What activation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activation {
    /// Run one built-in command.
    Builtin(BuiltinCommand, MenuTargets),
    /// Run one custom command.
    Custom(CustomCommandId, MenuTargets),
    /// Open a submenu.
    Submenu(SubmenuId),
    /// Open the Settings editor at this surface.
    Customize(MenuSurface),
}

/// Which panel a hover or click came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuArea {
    /// The root panel.
    Main,
    /// The open submenu panel.
    Submenu,
}

/// One direction over the row list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Up one actionable row.
    Up,
    /// Down one actionable row.
    Down,
    /// The first actionable row.
    First,
    /// The last actionable row.
    Last,
}

pub(super) fn move_cursor(indices: &[usize], selected: &mut Option<usize>, direction: Move) {
    let Some(first) = indices.first().copied() else {
        *selected = None;
        return;
    };
    let Some(last) = indices.last().copied() else {
        *selected = None;
        return;
    };
    *selected = match direction {
        Move::First => Some(first),
        Move::Last => Some(last),
        // The first move in a direction starts at its edge, so a fresh menu
        // never swallows the first Up or Down.
        Move::Up => match *selected {
            None => Some(last),
            Some(current) => indices.iter().rev().find(|index| **index < current).copied().or(Some(current)),
        },
        Move::Down => match *selected {
            None => Some(first),
            Some(current) => indices.iter().find(|index| **index > current).copied().or(Some(current)),
        },
    };
}

/// Removes edge and adjacent dividers while keeping blank and header rows.
///
/// Blank rows include the submenu label gap, and a header row is the empty
/// built-in header command. Neither counts as content for divider edges.
pub(super) fn normalize_dividers(rows: &mut Vec<MenuRow>) {
    let mut last = false;
    rows.retain(|row| {
        let divider = matches!(row, MenuRow::Divider);
        let keep = !divider || !last;
        last = divider;
        keep
    });
    let content = |row: &MenuRow| !matches!(row, MenuRow::Divider | MenuRow::Blank) && !is_header(row);
    let first = rows.iter().position(content);
    let last = rows.iter().rposition(content);
    let keep = |index: usize, row: &MenuRow| {
        if !matches!(row, MenuRow::Divider) {
            return true;
        }
        match (first, last) {
            (Some(first), Some(last)) => index >= first && index <= last,
            _ => false,
        }
    };
    let mut index = 0;
    rows.retain(|row| {
        let keep_row = keep(index, row);
        index += 1;
        keep_row
    });
}

fn is_header(row: &MenuRow) -> bool {
    matches!(row, MenuRow::Command { command: MenuCommand::Builtin(BuiltinCommand::Header), .. })
}

pub(super) fn refilter_list(rows: &mut Vec<MenuRow>, all_rows: &[MenuRow], filter: &str) {
    let filter = filter.to_lowercase();
    if filter.is_empty() {
        rows.clear();
        rows.extend_from_slice(all_rows);
        normalize_dividers(rows);
        return;
    }
    rows.clear();
    rows.extend(
        all_rows
            .iter()
            .filter(|row| {
                matches!(row, MenuRow::Divider | MenuRow::Blank) || row.label().to_lowercase().contains(&filter)
            })
            .cloned(),
    );
    normalize_dividers(rows);
}

/// Whether one command mutates or dereferences the clicked target.
///
/// An archive member path is a synthetic URI, so both the mutating rows and
/// the rows that would open it as a real path are omitted.
pub(super) fn touches_the_target(command: BuiltinCommand) -> bool {
    matches!(
        command,
        BuiltinCommand::Copy
            | BuiltinCommand::Cut
            | BuiltinCommand::Paste
            | BuiltinCommand::Duplicate
            | BuiltinCommand::Rename
            | BuiltinCommand::Trash
            | BuiltinCommand::Restore
            | BuiltinCommand::DeleteForever
            | BuiltinCommand::NewFile
            | BuiltinCommand::NewFolder
            | BuiltinCommand::EmptyTrash
            | BuiltinCommand::OpenWithDefault
            | BuiltinCommand::OpenWithOther
            | BuiltinCommand::Preview
            | BuiltinCommand::OpenInTerminal
            | BuiltinCommand::Run
            | BuiltinCommand::RunInTerminal
            | BuiltinCommand::Bookmark
    )
}

pub(super) fn action_for(command: BuiltinCommand) -> Option<Action> {
    match command {
        BuiltinCommand::Open => Some(Action::Open),
        BuiltinCommand::Preview => Some(Action::TogglePreview),
        BuiltinCommand::OpenWithOther => Some(Action::OpenWith),
        BuiltinCommand::Properties => Some(Action::Properties),
        BuiltinCommand::Copy => Some(Action::Copy),
        BuiltinCommand::Cut => Some(Action::Cut),
        BuiltinCommand::Paste => Some(Action::Paste),
        BuiltinCommand::Duplicate => Some(Action::Duplicate),
        BuiltinCommand::Rename => Some(Action::Rename),
        BuiltinCommand::Trash => Some(Action::Trash),
        BuiltinCommand::Restore => Some(Action::Restore),
        BuiltinCommand::EmptyTrash => Some(Action::EmptyTrash),
        BuiltinCommand::NewFile => Some(Action::NewFile),
        BuiltinCommand::NewFolder => Some(Action::NewFolder),
        BuiltinCommand::SelectAll => Some(Action::SelectAll),
        BuiltinCommand::Run => Some(Action::Run),
        BuiltinCommand::RunInTerminal => Some(Action::RunInTerminal),
        BuiltinCommand::Bookmark => Some(Action::Bookmark),
        BuiltinCommand::Extract => Some(Action::ExtractHere),
        BuiltinCommand::Compress => Some(Action::CompressTo),
        BuiltinCommand::Refresh => Some(Action::RefreshListing),
        BuiltinCommand::Help => Some(Action::Help),
        _ => None,
    }
}
