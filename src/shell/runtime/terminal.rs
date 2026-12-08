//! The embedded terminal behind the drawer: its host seam and paste line.
//!
//! ## States
//!
//! The runtime holds exactly one [`TerminalHost`]. No PTY exists yet, so the
//! host is a [`PlaceholderTerminal`] whose openness mirrors the drawer
//! visibility and whose paste always declines.
//!
//! ## Invariants
//!
//! - Only an open host makes the drawer a drop target, so a closed drawer never
//!   swallows a drop.
//! - One paste line is one shell-quoted word per path, joined by spaces, so a
//!   name with a space, quote, or `$` survives the shell.
//! - A declining paste refuses the paths, and the caller cancels the drop.

use crate::ops::shell_quote;
use std::path::PathBuf;

/// The terminal a drop can paste into.
pub(crate) trait TerminalHost {
    /// Whether the drawer is open.
    fn is_open(&self) -> bool;
    /// Paste these paths into the terminal; `false` when nothing can take them.
    fn paste_paths(&self, paths: &[PathBuf]) -> bool;
}

/// The drawer placeholder: no PTY, so a paste is only ever announced.
pub(crate) struct PlaceholderTerminal {
    /// Whether the drawer is open.
    open: bool,
}

impl PlaceholderTerminal {
    /// A placeholder that follows one drawer visibility.
    pub(super) const fn new(open: bool) -> Self {
        Self { open }
    }
}

impl TerminalHost for PlaceholderTerminal {
    fn is_open(&self) -> bool {
        self.open
    }

    fn paste_paths(&self, _paths: &[PathBuf]) -> bool {
        false
    }
}

/// The paste line for one payload: every path shell-quoted and space joined.
pub(super) fn paste_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|path| shell_quote(path.as_os_str())).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::paste_text;
    use std::path::PathBuf;

    #[test]
    fn a_paste_line_quotes_every_path() {
        let paths = [PathBuf::from("/t/a b.txt"), PathBuf::from("/t/it's")];
        assert_eq!(paste_text(&paths), "'/t/a b.txt' '/t/it'\\''s'");
        assert_eq!(paste_text(&[]), "");
    }
}
