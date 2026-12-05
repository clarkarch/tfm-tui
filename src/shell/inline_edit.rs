//! Inline rename and create.
//!
//! The editor sits in the row or tile itself: its name label hides and a
//! focused input takes the label's place. The model owns the draft and the
//! input mirrors it, so a scroll or rebuild cannot lose the edit.
//!
//! ## States
//!
//! [`InlineEdit`] is `Rename { path, draft }` or `Create { parent, kind, draft,
//! placeholder }`. Creating claims a unique placeholder first and edits it; a
//! cancel removes the placeholder.
//!
//! ## Invariants
//!
//! - An empty or unchanged rename closes without a job.
//! - An invalid name keeps the editor open with the message.
//! - Cancel removes a create placeholder.
//! - The editor survives window rebuilds because the model is shell state.

#![allow(unreachable_pub, reason = "the shell keeps this module crate-private")]

use crate::fs::name::validate;
use std::borrow::Cow;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The next editor session id.
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

/// What inline creation makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateKind {
    /// A file.
    File,
    /// A folder.
    Folder,
}

/// The open inline editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineEdit {
    kind: EditKind,
    draft: String,
    error: Option<String>,
    session: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EditKind {
    Rename { path: PathBuf },
    Create { parent: PathBuf, kind: CreateKind, placeholder: PathBuf, claimed: bool },
}

impl InlineEdit {
    /// Starts a rename.
    #[must_use]
    pub fn rename(path: PathBuf) -> Self {
        let draft = path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        Self { kind: EditKind::Rename { path }, draft, error: None, session: new_session() }
    }

    /// Starts a create with a claimed placeholder.
    #[must_use]
    pub fn create(parent: PathBuf, kind: CreateKind, placeholder: PathBuf, draft: String) -> Self {
        Self {
            kind: EditKind::Create { parent, kind, placeholder, claimed: true },
            draft,
            error: None,
            session: new_session(),
        }
    }

    /// The editor session id.
    #[must_use]
    pub const fn session(&self) -> u64 {
        self.session
    }

    /// The draft.
    #[cfg(test)]
    #[must_use]
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// The draft as the single-line input shows it.
    ///
    /// An input drops line breaks, so an untouched newline in a file name must
    /// not make the widget and the model look different on every sync.
    #[must_use]
    pub fn display_draft(&self) -> Cow<'_, str> {
        if self.draft.contains(['\n', '\r']) {
            Cow::Owned(self.draft.chars().filter(|character| !matches!(character, '\n' | '\r')).collect())
        } else {
            Cow::Borrowed(&self.draft)
        }
    }

    /// The field error.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The edited path: the rename source or the create placeholder.
    #[must_use]
    pub fn editing_path(&self) -> &Path {
        match &self.kind {
            EditKind::Rename { path } => path,
            EditKind::Create { placeholder, .. } => placeholder,
        }
    }

    /// The edited path for a rename.
    #[must_use]
    pub fn rename_path(&self) -> Option<&PathBuf> {
        match &self.kind {
            EditKind::Rename { path } => Some(path),
            EditKind::Create { .. } => None,
        }
    }

    /// The created placeholder path.
    #[must_use]
    pub fn placeholder(&self) -> Option<&PathBuf> {
        match &self.kind {
            EditKind::Create { placeholder, .. } => Some(placeholder),
            EditKind::Rename { .. } => None,
        }
    }

    /// Replaces the draft.
    pub fn set(&mut self, draft: String) {
        self.draft = draft;
        self.error = None;
    }

    /// Appends one character.
    pub fn push(&mut self, character: char) {
        self.draft.push(character);
        self.error = None;
    }

    /// Appends pasted text, dropping line breaks a single-line input drops.
    pub fn push_str(&mut self, text: &str) {
        self.draft.extend(text.chars().filter(|character| !matches!(character, '\n' | '\r')));
        self.error = None;
    }

    /// Removes one character.
    pub fn backspace(&mut self) {
        let _ = self.draft.pop();
        self.error = None;
    }

    /// The submitted destination, or `None` when the editor should just close.
    ///
    /// A rename keeps the parent; a create joins the parent.
    ///
    /// # Errors
    ///
    /// The validation message; the editor stays open.
    pub fn submit(&mut self) -> Result<Option<PathBuf>, String> {
        if self.draft.is_empty() {
            let error = "the name is empty".to_owned();
            self.error = Some(error.clone());
            return Err(error);
        }
        if let Err(error) = validate(std::ffi::OsStr::new(&self.draft)) {
            let error = error.to_string();
            self.error = Some(error.clone());
            return Err(error);
        }
        match &self.kind {
            EditKind::Rename { path } => {
                if path.file_name().is_some_and(|current| current.as_bytes() == self.draft.as_bytes()) {
                    return Ok(None);
                }
                let target = path.parent().unwrap_or_else(|| Path::new(".")).join(&self.draft);
                Ok(Some(target))
            }
            EditKind::Create { parent, .. } => Ok(Some(parent.join(&self.draft))),
        }
    }

    /// Marks the placeholder removed after a cancel.
    pub fn cancel(&mut self) -> Option<PathBuf> {
        match &mut self.kind {
            EditKind::Create { placeholder, claimed, .. } => {
                if *claimed {
                    *claimed = false;
                    Some(placeholder.clone())
                } else {
                    None
                }
            }
            EditKind::Rename { .. } => None,
        }
    }
}

fn new_session() -> u64 {
    NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::{CreateKind, InlineEdit};
    use std::path::PathBuf;

    #[test]
    fn a_rename_starts_with_the_current_name() {
        let edit = InlineEdit::rename(PathBuf::from("/a/notes.txt"));
        assert_eq!(edit.draft(), "notes.txt");
        assert_eq!(edit.rename_path(), Some(&PathBuf::from("/a/notes.txt")));
    }

    #[test]
    fn an_empty_name_keeps_the_editor_open() {
        let mut edit = InlineEdit::rename(PathBuf::from("/a/notes.txt"));
        edit.set(String::new());
        assert!(edit.submit().is_err());
        assert!(edit.error().is_some());
    }

    #[test]
    fn an_unchanged_name_closes_without_a_job() {
        let mut edit = InlineEdit::rename(PathBuf::from("/a/notes.txt"));
        assert_eq!(edit.submit(), Ok(None));
    }

    #[test]
    fn a_rename_keeps_its_parent() {
        let mut edit = InlineEdit::rename(PathBuf::from("/a/notes.txt"));
        edit.set("done.txt".to_owned());
        assert_eq!(edit.submit(), Ok(Some(PathBuf::from("/a/done.txt"))));
    }

    #[test]
    fn a_slash_is_rejected() {
        let mut edit = InlineEdit::rename(PathBuf::from("/a/notes.txt"));
        edit.set("b/c".to_owned());
        assert!(edit.submit().is_err());
    }

    #[test]
    fn a_newline_stays_out_of_the_displayed_draft() {
        let mut edit = InlineEdit::rename(PathBuf::from("/a/a\nb"));
        assert_eq!(edit.display_draft(), "ab");
        assert_eq!(edit.submit(), Ok(None));
        edit.set("c\r\nd".to_owned());
        assert_eq!(edit.display_draft(), "cd");
    }

    #[test]
    fn a_create_cancel_returns_the_placeholder_once() {
        let mut edit = InlineEdit::create(
            PathBuf::from("/a"),
            CreateKind::File,
            PathBuf::from("/a/Untitled.txt"),
            "Untitled.txt".to_owned(),
        );
        let placeholder = edit.cancel();
        assert_eq!(placeholder, Some(PathBuf::from("/a/Untitled.txt")));
        assert_eq!(edit.cancel(), None);
    }

    #[test]
    fn a_create_joins_the_parent() {
        let mut edit = InlineEdit::create(
            PathBuf::from("/a"),
            CreateKind::Folder,
            PathBuf::from("/a/Untitled folder"),
            "Untitled folder".to_owned(),
        );
        edit.set("Trip".to_owned());
        assert_eq!(edit.submit(), Ok(Some(PathBuf::from("/a/Trip"))));
    }
}
