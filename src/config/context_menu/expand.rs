//! Command-line expansion for custom menu commands.
//!
//! A command line is split into words with shell-like quoting, then every
//! `{...}` placeholder is replaced from one [`ExpandTarget`]. Shell mode keeps
//! one quoted line; argv mode keeps the word list. This module never reads the
//! filesystem.

use super::{CommandFolder, CustomCommand};
use std::ffi::OsString;
use std::path::Path;

/// A known placeholder.
#[must_use]
pub fn is_placeholder(name: &str) -> bool {
    matches!(name, "path" | "name" | "stem" | "ext" | "parent" | "paths" | "cwd")
}

/// Every `{...}` body in a command.
#[must_use]
pub fn placeholders(command: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = command;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push(after);
            break;
        };
        out.push(&after[..end]);
        rest = &after[end + 1..];
    }
    out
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
/// Every path value is POSIX single-quoted.
///
/// # Errors
///
/// [`ExpandError::UnknownPlaceholder`] or [`ExpandError::UnclosedPlaceholder`].
pub fn expand_shell(command: &CustomCommand, target: &ExpandTarget) -> Result<ExpandedCommand, ExpandError> {
    let line = substitute(&command.run, target, |value| crate::ops::shell_quote(OsString::from(value).as_os_str()))?;
    Ok(ExpandedCommand {
        argv: vec![OsString::from("sh"), OsString::from("-c"), OsString::from(line.clone())],
        line: Some(OsString::from(line)),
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
            argv.push(OsString::from(substitute(&value, target, str::to_owned)?));
        }
    }
    Ok(ExpandedCommand { argv, line: None, directory: target.directory(command.folder) })
}

fn substitute(text: &str, target: &ExpandTarget, quote: impl Fn(&str) -> String) -> Result<String, ExpandError> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            return Err(ExpandError::UnclosedPlaceholder);
        };
        let name = &after[..end];
        if name == "paths" {
            // Every path is quoted on its own, so a shell command sees one word
            // per target instead of one space-joined word.
            let joined = target.paths.iter().map(|path| quote(&path.to_string_lossy())).collect::<Vec<_>>().join(" ");
            out.push_str(&joined);
            rest = &after[end + 1..];
            continue;
        }
        let raw = match name {
            "path" => target.path.to_string_lossy().into_owned(),
            "name" => target.name(),
            "stem" => target.stem(),
            "ext" => target.ext(),
            "parent" => target.parent(),
            "cwd" => target.cwd.to_string_lossy().into_owned(),
            other => return Err(ExpandError::UnknownPlaceholder(other.to_owned())),
        };
        out.push_str(&quote(&raw));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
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
            Some(_) => {
                word.push(character);
                started = true;
            }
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
            None => {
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
