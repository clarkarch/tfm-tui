//! Pure target extraction for context-menu commands.
//!
//! The frozen [`MenuTargets`](crate::shell::context_menu::MenuTargets) is the
//! only input. Each helper returns what a command should operate on without
//! touching runtime state.
//!
//! ## Invariants
//!
//! - A click target is the first selected item, or none for background and
//!   sidebar surfaces.
//! - A bookmark target is a directory, a destination folder, or a background
//!   directory.
//! - A terminal target picks the clicked directory or the clicked item's
//!   parent, and chooses open, paste, or run from the command.

use crate::config::context_menu::BuiltinCommand;
use crate::fs::location::Location;
use crate::shell::context_menu::MenuTargets;

/// The clicked item for item actions, or none for other surfaces.
#[must_use]
pub(super) fn click_target(targets: &MenuTargets) -> Option<std::path::PathBuf> {
    let MenuTargets::Items(paths) = targets else {
        return None;
    };
    paths.first().cloned()
}

/// The directory a bookmark action toggles.
#[must_use]
pub(super) fn bookmark_target(targets: &MenuTargets) -> Option<std::path::PathBuf> {
    match targets {
        MenuTargets::Items(paths) => paths
            .first()
            .filter(|path| crate::sys::stat::stat(path).is_ok_and(|stat| crate::sys::stat::is_dir(&stat)))
            .cloned(),
        MenuTargets::Place { open: Some(Location::Directory(path)), .. }
        | MenuTargets::Place { destination: Some(path), .. } => Some(path.clone()),
        MenuTargets::EmptyArea { directory } => directory.clone(),
        MenuTargets::Place { open: None, destination: None, .. }
        | MenuTargets::Place { open: Some(_), destination: None, .. } => None,
    }
}

/// What a terminal command does once the drawer is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TerminalRequest {
    /// Open or focus the shell only.
    Open,
    /// Paste the path without submitting it.
    Paste(std::path::PathBuf),
    /// Type the path and press Enter.
    Run(std::path::PathBuf),
}

/// The directory a terminal command opens in, and what it does with the path.
#[must_use]
pub(super) fn terminal_target(
    command: BuiltinCommand,
    targets: &MenuTargets,
) -> Option<(std::path::PathBuf, TerminalRequest)> {
    match targets {
        MenuTargets::Items(paths) => {
            let path = paths.first()?;
            let clicked_dir = crate::sys::stat::stat(path).is_ok_and(|stat| crate::sys::stat::is_dir(&stat));
            let directory = if clicked_dir {
                path.clone()
            } else {
                path.parent().map_or_else(|| path.clone(), std::path::Path::to_path_buf)
            };
            let request = match command {
                BuiltinCommand::RunInTerminal => TerminalRequest::Run(path.clone()),
                BuiltinCommand::OpenInTerminal => TerminalRequest::Paste(path.clone()),
                _ => TerminalRequest::Open,
            };
            Some((directory, request))
        }
        MenuTargets::EmptyArea { directory: Some(directory) }
        | MenuTargets::Place { destination: Some(directory), .. } => Some((directory.clone(), TerminalRequest::Open)),
        MenuTargets::EmptyArea { directory: None } | MenuTargets::Place { destination: None, .. } => None,
    }
}

/// The menu header for the frozen items.
#[must_use]
pub(super) fn title_for(paths: &[std::path::PathBuf]) -> String {
    match paths {
        [] => String::new(),
        [one] => one.file_name().map_or_else(|| one.display().to_string(), |name| name.to_string_lossy().into_owned()),
        many => format!("{} items", many.len()),
    }
}
