//! The shell-quoted paste line for a terminal drop.

use crate::ops::shell_quote;
use std::path::{Path, PathBuf};

/// The paste line for one payload: every path shell-quoted and space joined.
///
/// An empty payload is the empty line, and the caller adds the trailing space
/// that keeps the command editable.
pub(crate) fn paste_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|path| shell_quote(path.as_os_str())).collect::<Vec<_>>().join(" ")
}

/// The line a terminal command writes for one path.
///
/// A paste keeps the command editable with a trailing space; a run submits it
/// with a newline.
pub(crate) fn command_text(path: &Path, submit: bool) -> String {
    let quoted = shell_quote(path.as_os_str());
    if submit { format!("{quoted}\n") } else { format!("{quoted} ") }
}

#[cfg(test)]
mod tests {
    use super::{command_text, paste_text};
    use std::path::{Path, PathBuf};

    #[test]
    fn a_paste_line_quotes_every_path() {
        let paths = [PathBuf::from("/t/a b.txt"), PathBuf::from("/t/it's")];
        assert_eq!(paste_text(&paths), "'/t/a b.txt' '/t/it'\\''s'");
        assert_eq!(paste_text(&[]), "");
    }

    #[test]
    fn an_embedded_dollar_stays_literal() {
        assert_eq!(paste_text(&[PathBuf::from("/t/$HOME")]), "'/t/$HOME'");
    }

    #[test]
    fn a_paste_stays_editable_and_a_run_submits() {
        let path = Path::new("/t/a b");
        assert_eq!(command_text(path, false), "'/t/a b' ");
        assert_eq!(command_text(path, true), "'/t/a b'\n");
    }
}
