//! The shell-quoted paste line for a terminal drop.

use crate::ops::shell_quote;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The paste line for one payload: every path shell-quoted and space joined.
///
/// An empty payload is the empty line, and the caller adds the trailing space
/// that keeps the command editable.
pub(crate) fn paste_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|path| quote_path(path.as_os_str())).collect::<Vec<_>>().join(" ")
}

/// One shell-quoted path whose control bytes survive the terminal's paste
/// encoder.
///
/// The encoder replaces ESC (and line endings outside bracketed paste) before
/// the shell sees them, so a path with control bytes is emitted through a
/// printable `printf` command substitution. The prefix up to the first control
/// byte keeps the shared shell quoting. The substitution spans the rest of the
/// path so an interior newline is not stripped as a trailing newline.
fn quote_path(value: &OsStr) -> String {
    let bytes = value.as_bytes();
    let Some(first) = bytes.iter().position(u8::is_ascii_control) else {
        return shell_quote(value);
    };
    let mut out = String::new();
    if let Some(prefix) = bytes.get(..first)
        && !prefix.is_empty()
    {
        out.push_str(&shell_quote(OsStr::from_bytes(prefix)));
    }
    out.push_str("\"$(printf '");
    for byte in bytes.get(first..).unwrap_or(&[]) {
        let _ = write!(out, "\\{byte:03o}");
    }
    out.push_str("')\"");
    out
}

/// The line a terminal command writes for one path.
///
/// A paste keeps the command editable with a trailing space; a run submits it
/// with a newline.
pub(crate) fn command_text(path: &Path, submit: bool) -> String {
    let quoted = quote_path(path.as_os_str());
    if submit { format!("{quoted}\n") } else { format!("{quoted} ") }
}

#[cfg(test)]
mod tests {
    use super::{command_text, paste_text};
    use std::os::unix::ffi::OsStringExt;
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
    #[test]
    fn control_bytes_are_escaped_for_the_terminal_encoder() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let escaped = super::quote_path(OsStr::from_bytes(b"/t/a\nb"));
        assert_eq!(escaped, "'/t/a'\"$(printf '\\012\\142')\"");
        let line = format!("printf '%s' {escaped}");
        let output = std::process::Command::new("sh").arg("-c").arg(line).output().expect("the shell runs");
        assert_eq!(output.stdout, b"/t/a\nb");
    }

    #[test]
    fn a_bracketed_paste_terminator_in_a_path_stays_printable() {
        let path = PathBuf::from("/t/a\x1b[201~b");
        let quoted = paste_text(&[path]);
        assert!(!quoted.contains('\x1b'), "no ESC reaches the terminal encoder: {quoted:?}");
        let line = format!("printf '%s' {quoted}");
        let output = std::process::Command::new("sh").arg("-c").arg(line).output().expect("the shell runs");
        assert_eq!(output.stdout, b"/t/a\x1b[201~b");
    }

    #[test]
    fn a_non_utf8_path_pastes_through_the_shared_quote() {
        let path = PathBuf::from(std::ffi::OsString::from_vec(b"/t/\xff".to_vec()));
        let quoted = paste_text(&[path]);
        let line = format!("printf '%s' {quoted}");
        let output = std::process::Command::new("sh").arg("-c").arg(line).output().expect("the shell runs");
        assert_eq!(output.stdout, b"/t/\xff");
    }
}
