//! The custom-command editor state: its fields, focus order, preview, and
//! validation.
//!
//! Owned by [`crate::shell::dialog::DialogKind::Command`] and rendered by the
//! dialog view. It is a pure value: the runtime asks it for a preview, an
//! expansion, or a validated command, and it never touches the filesystem.

#![allow(unreachable_pub, reason = "the dialog and its view reach these through the shell tree")]

use crate::config::context_menu::MenuSurface;
use crate::config::{CommandFolder, CommandMode, CommandTargets, CustomCommand};

/// A command editor field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorField {
    /// The label.
    Label,
    /// The command line.
    Command,
    /// The shell toggle.
    Shell,
    /// The Files surface.
    Files,
    /// The Background surface.
    Background,
    /// The Trash surface.
    Trash,
    /// The Sidebar surface.
    Sidebar,
    /// The targets choice.
    Targets,
    /// The folder choice.
    Folder,
    /// The mode choice.
    Mode,
    /// The confirm toggle.
    Confirm,
    /// The refresh toggle.
    Refresh,
    /// The icon.
    Icon,
    /// The timeout.
    Timeout,
    /// The Test button.
    Test,
    /// The Save button.
    Save,
    /// The Delete button.
    Delete,
    /// The Cancel button.
    Cancel,
    /// The password dialog draft field.
    Password,
}

impl EditorField {
    /// Every field in reading order.
    pub const ALL: [Self; 18] = [
        Self::Label,
        Self::Command,
        Self::Shell,
        Self::Targets,
        Self::Folder,
        Self::Confirm,
        Self::Refresh,
        Self::Mode,
        Self::Timeout,
        Self::Files,
        Self::Background,
        Self::Trash,
        Self::Sidebar,
        Self::Icon,
        Self::Test,
        Self::Save,
        Self::Delete,
        Self::Cancel,
    ];

    /// The fields that exist for one editor, in reading order. Delete only
    /// exists for an existing command.
    #[must_use]
    pub fn fields(existing: bool) -> Vec<Self> {
        Self::ALL.iter().copied().filter(|field| existing || *field != Self::Delete).collect()
    }

    /// Whether the field is a text input.
    #[must_use]
    pub const fn is_text(self) -> bool {
        matches!(self, Self::Label | Self::Command | Self::Icon)
    }

    /// Whether the field is one of the action buttons.
    #[must_use]
    pub const fn is_action(self) -> bool {
        matches!(self, Self::Test | Self::Save | Self::Delete | Self::Cancel)
    }

    /// The flat action index of an action field.
    #[must_use]
    pub const fn action_index(self, existing: bool) -> Option<usize> {
        match self {
            Self::Test => Some(0),
            Self::Save => Some(1),
            Self::Delete if existing => Some(2),
            Self::Cancel => Some(if existing { 3 } else { 2 }),
            _ => None,
        }
    }

    /// The one-line help for the focused field.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::Label => "Label: the name shown in the menu.",
            Self::Command => "Command: what runs. Shell mode passes it to the shell.",
            Self::Shell => "Shell: run the command through a shell.",
            Self::Files => "Files: show it in the file area.",
            Self::Background => "Background: show it in the background menu.",
            Self::Trash => "Trash: show it in the Trash menu.",
            Self::Sidebar => "Sidebar: show it in the sidebar menu.",
            Self::Targets => "Targets: run once for each selected item.",
            Self::Folder => "Folder: the working folder.",
            Self::Mode => "Mode: run in the background, capture output, or detach.",
            Self::Confirm => "Confirm: ask before running.",
            Self::Refresh => "Refresh: redraw the listing afterwards.",
            Self::Icon => "Icon: the picture shown in the menu.",
            Self::Timeout => "Timeout: how long the test may run, in milliseconds.",
            Self::Test => "Test: run it against one sample path.",
            Self::Save => "Save: check it and store it.",
            Self::Delete => "Delete: remove it from every menu.",
            Self::Cancel => "Cancel: close without saving.",
            Self::Password => "Password: the sudo password.",
        }
    }
}

/// The live command editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEditor {
    /// The command being edited.
    pub command: CustomCommand,
    /// Whether the command already existed.
    pub existing: bool,
    /// The focused field.
    pub focus: EditorField,
    /// The field error.
    pub error: Option<String>,
    /// The Test output.
    pub test: Option<String>,
}

impl CommandEditor {
    /// Builds a new command.
    #[must_use]
    pub fn new() -> Self {
        Self {
            command: CustomCommand::new("new-command".to_owned(), String::new(), String::new()),
            existing: false,
            focus: EditorField::Label,
            error: None,
            test: None,
        }
    }

    /// Builds an editor over an existing command.
    #[must_use]
    pub fn edit(command: CustomCommand) -> Self {
        Self { command, existing: true, focus: EditorField::Label, error: None, test: None }
    }

    /// Moves field focus in reading order.
    pub fn move_focus(&mut self, down: bool) {
        let fields = EditorField::fields(self.existing);
        let index = fields.iter().position(|field| *field == self.focus).unwrap_or(0);
        let next = if down { (index + 1).min(fields.len().saturating_sub(1)) } else { index.saturating_sub(1) };
        if let Some(field) = fields.get(next) {
            self.focus = *field;
        }
    }

    /// The flat action index of the focused field.
    #[must_use]
    pub const fn action_index(&self) -> Option<usize> {
        self.focus.action_index(self.existing)
    }

    /// Moves between the action buttons while one is focused.
    pub fn move_action(&mut self, forward: bool) {
        let actions: Vec<EditorField> =
            EditorField::fields(self.existing).into_iter().filter(|field| field.is_action()).collect();
        let index = actions.iter().position(|field| *field == self.focus).unwrap_or(0);
        let next = if forward { (index + 1).min(actions.len().saturating_sub(1)) } else { index.saturating_sub(1) };
        if let Some(field) = actions.get(next) {
            self.focus = *field;
        }
    }

    /// Cycles a choice field.
    pub fn cycle(&mut self, down: bool) {
        match self.focus {
            EditorField::Targets => {
                self.command.targets = cycle(
                    &[CommandTargets::Each, CommandTargets::All, CommandTargets::Folder, CommandTargets::None],
                    self.command.targets,
                    down,
                );
            }
            EditorField::Folder => {
                self.command.folder =
                    cycle(&[CommandFolder::Cwd, CommandFolder::Parent, CommandFolder::Home], self.command.folder, down);
            }
            EditorField::Mode => {
                self.command.mode = cycle(
                    &[CommandMode::Background, CommandMode::Capture, CommandMode::Detached],
                    self.command.mode,
                    down,
                );
            }
            EditorField::Icon => {
                let mut roles = vec!["executable-file", "image-file", "archive-file", "document-file", "code-file"];
                for command in crate::config::context_menu::BuiltinCommand::ALL {
                    let role = command.icon();
                    if !role.is_empty() && !roles.contains(&role) {
                        roles.push(role);
                    }
                }
                let next = match (roles.iter().position(|role| *role == self.command.icon), down) {
                    (Some(current), true) => (current + 1) % roles.len(),
                    (Some(current), false) => (current + roles.len() - 1) % roles.len(),
                    (None, true) => 0,
                    (None, false) => roles.len().saturating_sub(1),
                };
                if let Some(role) = roles.get(next) {
                    (*role).clone_into(&mut self.command.icon);
                }
            }
            EditorField::Timeout => {
                let step = if down { 5000 } else { -5000 };
                let next = if step < 0 {
                    self.command.timeout_ms.saturating_sub(5000).max(1_000)
                } else {
                    self.command.timeout_ms.saturating_add(5000).min(600_000)
                };
                self.command.timeout_ms = next;
            }
            _ => {}
        }
    }

    /// Adjusts the focused field: a choice cycles, a switch toggles.
    pub fn adjust(&mut self, forward: bool) {
        match self.focus {
            EditorField::Targets
            | EditorField::Folder
            | EditorField::Mode
            | EditorField::Icon
            | EditorField::Timeout => self.cycle(forward),
            _ => self.toggle(),
        }
    }

    /// Toggles a boolean field or a surface.
    pub fn toggle(&mut self) {
        match self.focus {
            EditorField::Shell => self.command.shell = !self.command.shell,
            EditorField::Confirm => self.command.confirm = !self.command.confirm,
            EditorField::Refresh => self.command.refresh = !self.command.refresh,
            EditorField::Files => toggle_surface(&mut self.command.surfaces, MenuSurface::Files),
            EditorField::Background => toggle_surface(&mut self.command.surfaces, MenuSurface::Background),
            EditorField::Trash => toggle_surface(&mut self.command.surfaces, MenuSurface::Trash),
            EditorField::Sidebar => toggle_surface(&mut self.command.surfaces, MenuSurface::Sidebar),
            _ => {}
        }
    }

    /// Derives a unique slug from a label against existing ids.
    pub fn assign_unique_slug(&mut self, existing: &[&str]) {
        if self.existing {
            return;
        }
        let base: String = self
            .command
            .label
            .to_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        let base = base.trim_matches('-');
        let base = if base.is_empty() { "command" } else { base };
        let mut candidate = base.chars().take(48).collect::<String>();
        let mut index = 2;
        while existing.contains(&candidate.as_str()) {
            let suffix = format!("-{index}");
            candidate = format!("{}{suffix}", base.chars().take(48 - suffix.len()).collect::<String>());
            index += 1;
        }
        self.command.id = candidate;
    }

    /// Validates and returns the command.
    ///
    /// # Errors
    ///
    /// The named validation message.
    pub fn validate(&mut self) -> Result<CustomCommand, String> {
        self.validate_inner(&[])
    }

    /// Validates a new command and keeps its id unique against `existing`.
    ///
    /// # Errors
    ///
    /// The named validation message.
    pub fn validate_against(&mut self, existing: &[&str]) -> Result<CustomCommand, String> {
        if existing.is_empty() { self.validate() } else { self.validate_inner(existing) }
    }

    fn validate_inner(&mut self, existing: &[&str]) -> Result<CustomCommand, String> {
        let mut command = self.command.clone();
        if !self.existing {
            command.id = unique_id(&command.id, existing);
            if let Some(error) = command.validate() {
                self.error = Some(error.to_owned());
                return Err(error.to_owned());
            }
            if existing.contains(&command.id.as_str()) {
                // `unique_id` already avoids `existing`, so a collision here
                // means the id grammar itself is impossible to satisfy.
                let error = "The id needs 1 to 48 lowercase letters, digits, or dashes.";
                self.error = Some(error.to_owned());
                return Err(error.to_owned());
            }
        }
        if let Some(error) = command.validate() {
            self.error = Some(error.to_owned());
            Err(error.to_owned())
        } else {
            self.error = None;
            Ok(command)
        }
    }

    /// Applies one text edit to the focused field.
    pub fn edit_text(&mut self, character: char) {
        let target = match self.focus {
            EditorField::Label => &mut self.command.label,
            EditorField::Command => &mut self.command.run,
            EditorField::Icon => &mut self.command.icon,
            _ => return,
        };
        target.push(character);
    }

    /// Replaces one text field with a widget value.
    pub fn set_text(&mut self, field: EditorField, value: String) {
        match field {
            EditorField::Label => self.command.label = value,
            EditorField::Command => self.command.run = value,
            EditorField::Icon => self.command.icon = value,
            _ => {}
        }
    }

    /// Removes the last character of a text field.
    pub fn backspace(&mut self) {
        let target = match self.focus {
            EditorField::Label => &mut self.command.label,
            EditorField::Command => &mut self.command.run,
            EditorField::Icon => &mut self.command.icon,
            _ => return,
        };
        let _ = target.pop();
    }

    /// The expanded preview for the first target path.
    #[must_use]
    pub fn preview(&self) -> String {
        self.expand().map_or_else(
            |error| error.to_string(),
            |expanded| expanded.argv.iter().map(|word| word.to_string_lossy()).collect::<Vec<_>>().join(" "),
        )
    }

    /// The argv the Test button runs, expanded exactly the preview way.
    #[must_use]
    pub fn preview_argv(&self) -> Vec<std::ffi::OsString> {
        self.expand().map(|expanded| expanded.argv).unwrap_or_default()
    }

    fn expand(&self) -> Result<crate::config::context_menu::ExpandedCommand, crate::config::context_menu::ExpandError> {
        let target = crate::config::context_menu::ExpandTarget {
            path: std::path::PathBuf::from("/home/me/a.png"),
            cwd: std::path::PathBuf::from("/home/me"),
            home: std::path::PathBuf::from("/home/me"),
            paths: vec![std::path::PathBuf::from("/home/me/a.png")],
        };
        if self.command.shell {
            crate::config::context_menu::expand_shell(&self.command, &target)
        } else {
            crate::config::context_menu::expand_argv(&self.command, &target)
        }
    }
}

impl Default for CommandEditor {
    fn default() -> Self {
        Self::new()
    }
}

fn toggle_surface(surfaces: &mut Vec<MenuSurface>, surface: MenuSurface) {
    if let Some(index) = surfaces.iter().position(|candidate| *candidate == surface) {
        let _ = surfaces.remove(index);
    } else {
        surfaces.push(surface);
    }
}

fn cycle<T: Copy + PartialEq>(values: &[T], current: T, down: bool) -> T {
    let index = values.iter().position(|value| *value == current).unwrap_or(0);
    let next = if down { (index + 1) % values.len() } else { (index + values.len() - 1) % values.len() };
    values.get(next).copied().unwrap_or(current)
}

fn unique_id(base: &str, document: &[&str]) -> String {
    let base = if base.is_empty() { "command" } else { base };
    for index in 1.. {
        let candidate = if index == 1 {
            base.chars().take(48).collect::<String>()
        } else {
            let suffix = format!("-{index}");
            let keep = 48_usize.saturating_sub(suffix.len());
            format!("{}{suffix}", base.chars().take(keep).collect::<String>())
        };
        if !document.contains(&candidate.as_str()) {
            return candidate;
        }
    }
    base.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{CommandEditor, EditorField};

    #[test]
    fn fields_walk_in_visual_reading_order() {
        let fields = EditorField::fields(false);
        let at = |wanted: EditorField| fields.iter().position(|field| *field == wanted).expect("field");
        assert!(at(EditorField::Shell) < at(EditorField::Targets));
        assert!(at(EditorField::Targets) < at(EditorField::Folder));
        assert!(at(EditorField::Folder) < at(EditorField::Confirm));
        assert!(at(EditorField::Confirm) < at(EditorField::Refresh));
        assert!(at(EditorField::Refresh) < at(EditorField::Mode));
        assert!(at(EditorField::Mode) < at(EditorField::Timeout));
        assert!(at(EditorField::Timeout) < at(EditorField::Files));
        assert!(at(EditorField::Sidebar) < at(EditorField::Icon));
        assert!(at(EditorField::Icon) < at(EditorField::Test));
    }

    #[test]
    fn cycling_an_unknown_icon_starts_at_the_ends() {
        let mut editor = CommandEditor::new();
        editor.focus = EditorField::Icon;
        editor.command.icon = "not-an-icon".to_owned();
        editor.adjust(true);
        assert_eq!(editor.command.icon, "executable-file");
        editor.command.icon = "not-an-icon".to_owned();
        editor.adjust(false);
        assert_eq!(editor.command.icon, "help");
    }

    #[test]
    fn unique_ids_avoid_existing_slugs_and_stay_bounded() {
        let mut editor = CommandEditor::new();
        editor.command.label = "A".repeat(48);
        editor.command.run = "true".to_owned();
        editor.assign_unique_slug(&[]);
        let first = editor.command.id.clone();
        assert_eq!(first.chars().count(), 48);
        let mut second = CommandEditor::new();
        second.command.label = "A".repeat(48);
        second.command.run = "true".to_owned();
        second.assign_unique_slug(&[first.as_str()]);
        let validated = second.validate_against(&[first.as_str()]).expect("the second command validates");
        assert_ne!(validated.id, first);
        assert!(validated.id.chars().count() <= 48);
        assert!(validated.validate().is_none());
    }
}
