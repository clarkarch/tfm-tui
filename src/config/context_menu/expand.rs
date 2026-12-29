//! Command-line expansion for custom menu commands.
//!
//! A command line is split into words with shell-like quoting, then every
//! `{...}` placeholder is replaced from one [`ExpandTarget`]. `{{` and `}}` are
//! literal braces, so a shell snippet such as `awk '{{print $1}}'` survives.
//! Shell mode keeps one quoted line; argv mode keeps the word list. This module
//! never reads the filesystem.

use super::{CommandFolder, CustomCommand};
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// A known placeholder.
#[must_use]
pub fn is_placeholder(name: &str) -> bool {
    matches!(name, "path" | "name" | "stem" | "ext" | "parent" | "paths" | "cwd")
}

/// One piece of a command: literal text or a placeholder body.
enum Segment<'a> {
    /// Text copied through, with `{{` and `}}` already unescaped.
    Literal(&'a str),
    /// The body of one single-brace placeholder.
    Placeholder(&'a str),
    /// The body of a `{` that no `}` closes.
    Unclosed(&'a str),
}

/// Split a command into literal text and placeholders.
///
/// `{{` and `}}` are literal braces and never open or close a placeholder. A
/// lone `}` is literal too. A `{` with no closing `}` yields
/// [`Segment::Unclosed`] so callers can reject or report it.
fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("{{") {
            out.push(Segment::Literal("{"));
            rest = after;
        } else if let Some(after) = rest.strip_prefix("}}") {
            out.push(Segment::Literal("}"));
            rest = after;
        } else if let Some(after) = rest.strip_prefix('{') {
            let Some((name, remainder)) = after.split_once('}') else {
                out.push(Segment::Unclosed(after));
                break;
            };
            out.push(Segment::Placeholder(name));
            rest = remainder;
        } else if let Some(after) = rest.strip_prefix('}') {
            out.push(Segment::Literal("}"));
            rest = after;
        } else {
            let end = rest.find(['{', '}']).unwrap_or(rest.len());
            out.push(Segment::Literal(&rest[..end]));
            rest = &rest[end..];
        }
    }
    out
}

/// Every single-brace placeholder body in a command.
///
/// An unclosed `{` reports its remainder, so validation still rejects it. The
/// escaped `{{` and `}}` pairs are not placeholders.
#[must_use]
pub fn placeholders(command: &str) -> Vec<&str> {
    segments(command)
        .into_iter()
        .filter_map(|segment| match segment {
            Segment::Placeholder(name) | Segment::Unclosed(name) => Some(name),
            Segment::Literal(_) => None,
        })
        .collect()
}

/// Whether a command has a `{` that no `}` closes.
#[must_use]
pub(super) fn has_unclosed(command: &str) -> bool {
    segments(command).into_iter().any(|segment| matches!(segment, Segment::Unclosed(_)))
}

/// One rendered command line for a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedCommand {
    /// The argv words, substituted without re-tokenizing.
    pub argv: Vec<OsString>,
    /// The shell line, in shell mode.
    pub line: Option<OsString>,
    /// The working directory.
    pub directory: std::path::PathBuf,
}

/// The values one target expands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandTarget {
    /// The clicked path.
    pub path: std::path::PathBuf,
    /// Every selected path.
    pub paths: Vec<std::path::PathBuf>,
    /// The current directory.
    pub cwd: std::path::PathBuf,
    /// The home directory.
    pub home: std::path::PathBuf,
}

impl ExpandTarget {
    /// The file name.
    #[must_use]
    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }

    /// The stem, without the final extension.
    #[must_use]
    pub fn stem(&self) -> String {
        self.path.file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
    }

    /// The final extension, without the dot.
    #[must_use]
    pub fn ext(&self) -> String {
        self.path.extension().map_or_else(String::new, |ext| ext.to_string_lossy().into_owned())
    }

    /// The parent directory.
    #[must_use]
    pub fn parent(&self) -> String {
        self.path.parent().map_or_else(String::new, |parent| parent.to_string_lossy().into_owned())
    }

    /// The working directory for the command's folder choice.
    #[must_use]
    pub fn directory(&self, folder: CommandFolder) -> std::path::PathBuf {
        match folder {
            CommandFolder::Cwd => self.cwd.clone(),
            CommandFolder::Parent => self.path.parent().map_or_else(|| self.cwd.clone(), Path::to_path_buf),
            CommandFolder::Home => self.home.clone(),
        }
    }
}

/// Why an expansion failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpandError {
    /// A placeholder is unknown.
    UnknownPlaceholder(String),
    /// A `{` placeholder is never closed by `}`.
    UnclosedPlaceholder,
    /// The argv mode found an unclosed quote.
    UnclosedQuote,
}

impl std::fmt::Display for ExpandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPlaceholder(name) => write!(formatter, "unknown field {{{name}}}"),
            Self::UnclosedPlaceholder => formatter.write_str("the command has an unclosed placeholder"),
            Self::UnclosedQuote => formatter.write_str("the command has an unclosed quote"),
        }
    }
}

/// Expands one shell-mode command line for `target`.
///
/// Every path value is POSIX single-quoted. The line stays an [`OsString`], so
/// a non-UTF-8 path reaches `sh -c` byte for byte instead of through a lossy
/// replacement character.
///
/// # Errors
///
/// [`ExpandError::UnknownPlaceholder`] or [`ExpandError::UnclosedPlaceholder`].
pub fn expand_shell(command: &CustomCommand, target: &ExpandTarget) -> Result<ExpandedCommand, ExpandError> {
    let line = OsString::from(substitute_shell(&command.run, target)?);
    Ok(ExpandedCommand {
        argv: vec![OsString::from("sh"), OsString::from("-c"), line.clone()],
        line: Some(line),
        directory: target.directory(command.folder),
    })
}

/// Expands and tokenizes one argv-mode command line.
///
/// # Errors
///
/// An unknown placeholder, an unclosed placeholder brace, or an unclosed quote.
pub fn expand_argv(command: &CustomCommand, target: &ExpandTarget) -> Result<ExpandedCommand, ExpandError> {
    let values = tokenize(&command.run)?;
    let mut argv: Vec<OsString> = Vec::new();
    for value in values {
        if value == "{paths}" {
            argv.extend(target.paths.iter().map(|path| path.clone().into_os_string()));
        } else {
            argv.push(substitute_os(&value, target)?);
        }
    }
    Ok(ExpandedCommand { argv, line: None, directory: target.directory(command.folder) })
}

/// One named placeholder as an [`OsStr`], without a lossy conversion.
fn placeholder_os<'a>(name: &str, target: &'a ExpandTarget) -> Result<&'a OsStr, ExpandError> {
    match name {
        "path" => Ok(target.path.as_os_str()),
        "name" => Ok(target.path.file_name().unwrap_or(OsStr::new(""))),
        "stem" => Ok(target.path.file_stem().unwrap_or(OsStr::new(""))),
        "ext" => Ok(target.path.extension().unwrap_or(OsStr::new(""))),
        "parent" => Ok(target.path.parent().map_or(OsStr::new(""), |parent| parent.as_os_str())),
        "cwd" => Ok(target.cwd.as_os_str()),
        other => Err(ExpandError::UnknownPlaceholder(other.to_owned())),
    }
}

/// The argv-mode substitution: path values stay [`OsStr`], so a non-UTF-8 name
/// survives.
fn substitute_os(text: &str, target: &ExpandTarget) -> Result<OsString, ExpandError> {
    let mut out = OsString::new();
    for segment in segments(text) {
        match segment {
            Segment::Literal(literal) => out.push(literal),
            Segment::Unclosed(_) => return Err(ExpandError::UnclosedPlaceholder),
            Segment::Placeholder("paths") => {
                for (index, path) in target.paths.iter().enumerate() {
                    if index > 0 {
                        out.push(" ");
                    }
                    out.push(path.as_os_str());
                }
            }
            Segment::Placeholder(name) => out.push(placeholder_os(name, target)?),
        }
    }
    Ok(out)
}

/// The shell-mode substitution, quoting each placeholder as it lands.
///
/// The shared quote keeps control bytes and non-UTF-8 bytes exact, so the
/// shell line never goes through `to_string_lossy`.
fn substitute_shell(text: &str, target: &ExpandTarget) -> Result<String, ExpandError> {
    let mut out = String::new();
    for segment in segments(text) {
        match segment {
            Segment::Literal(literal) => out.push_str(literal),
            Segment::Unclosed(_) => return Err(ExpandError::UnclosedPlaceholder),
            Segment::Placeholder("paths") => {
                // Every path is quoted on its own, so a shell command sees one
                // word per target instead of one space-joined word.
                for (index, path) in target.paths.iter().enumerate() {
                    if index > 0 {
                        out.push(' ');
                    }
                    out.push_str(&crate::ops::shell_quote(path.as_os_str()));
                }
            }
            Segment::Placeholder(name) => {
                out.push_str(&crate::ops::shell_quote(placeholder_os(name, target)?));
            }
        }
    }
    Ok(out)
}

/// Splits a command line into words, honoring single and double quotes and
/// backslash escapes outside single quotes.
///
/// # Errors
///
/// [`ExpandError::UnclosedQuote`].
pub fn tokenize(text: &str) -> Result<Vec<String>, ExpandError> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut started = false;
    for character in text.chars() {
        if escaped {
            word.push(character);
            escaped = false;
            started = true;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            escaped = true;
            started = true;
            continue;
        }
        match quote {
            Some(active) if character == active => quote = None,
            None if character == '\'' || character == '"' => {
                quote = Some(character);
                started = true;
            }
            None if character.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            Some(_) | None => {
                word.push(character);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(ExpandError::UnclosedQuote);
    }
    if escaped {
        word.push('\\');
    }
    if started {
        words.push(word);
    }
    Ok(words)
}
