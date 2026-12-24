//! The sudo password prompt state.
//!
//! ## States
//!
//! A prompt always holds its title, operation label, attempt count, optional
//! one-line error, and the live draft. A failed attempt clears the draft and
//! keeps one stable error line.
//!
//! ## Events
//!
//! `push`, `backspace`, and `set_draft` edit the draft; `update` records a
//! failed attempt; `masked` renders one bullet per character.
//!
//! ## Invariants
//!
//! - `masked` never contains a draft character.
//! - The draft is cleared on a failed attempt.

/// The password prompt shown while sudo asks for a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordPrompt {
    title: String,
    operation: String,
    attempts: u32,
    error: Option<String>,
    draft: String,
}

impl PasswordPrompt {
    /// Builds a password prompt.
    #[must_use]
    pub fn new(title: impl Into<String>, operation: impl Into<String>, attempts: u32, error: Option<String>) -> Self {
        Self { title: title.into(), operation: operation.into(), attempts, error, draft: String::new() }
    }

    /// Builds a prompt with the standard title.
    #[must_use]
    pub fn challenge(operation: impl Into<String>, attempts: u32, error: Option<String>) -> Self {
        Self::new("Password", operation, attempts, error)
    }

    /// The dialog title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The operation label.
    #[must_use]
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// Failed attempts so far.
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }

    /// The stable error line, when one is showing.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The live password draft.
    #[must_use]
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// The masked display, one bullet per character.
    #[must_use]
    pub fn masked(&self) -> String {
        "•".repeat(self.draft.chars().count())
    }

    /// Appends one typed character.
    pub fn push(&mut self, character: char) {
        self.draft.push(character);
    }

    /// Removes one character.
    pub fn backspace(&mut self) {
        let _ = self.draft.pop();
    }

    /// Replaces the draft from an Input value.
    pub fn set_draft(&mut self, draft: String) {
        self.draft = draft;
    }

    /// Updates attempts and error, clearing the draft for the next attempt.
    pub fn update(&mut self, attempts: u32, error: Option<String>) {
        self.attempts = attempts;
        self.error = error;
        self.draft.clear();
    }
}
