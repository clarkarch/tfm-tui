//! Confirm, conflict, bulk-rename, and command-editor dialogs.
//!
//! ## States
//!
//! One [`Dialog`] owns a kind, its cursor, and an optional field error. A
//! destructive confirm starts on Cancel; a conflict starts on Keep Both and
//! Escape answers Skip. The bulk dialog stays open while its preview is invalid.
//!
//! ## Invariants
//!
//! - An invalid command keeps the editor open and names the field.
//! - Rename is unavailable while a bulk preview is invalid.
//! - Escape on a conflict answers Skip, not Cancel.

#![allow(
    unreachable_pub,
    clippy::single_match_else,
    clippy::assert_is_empty,
    reason = "the runtime opens these dialogs from file actions"
)]

use crate::config::context_menu::{
    CommandFolder, CommandMode, CommandTargets, ContextMenuSettings, CustomCommand, MenuSurface,
};
use crate::fs::bulk_rename::{BulkError, BulkPlan, NumberStyle, plan};
use crate::shell::picker::{Picker, PickerOutcome};
use crate::shell::properties::{Properties, PropsOutcome};

/// The dialog kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogKind {
    /// A destructive confirmation.
    Confirm {
        /// The title.
        title: String,
        /// The body.
        body: String,
    },
    /// A destination conflict.
    Conflict {
        /// The colliding name.
        name: String,
        /// Whether more collisions remain in the batch.
        more: bool,
    },
    /// A bulk rename preview.
    BulkRename {
        /// The shared stem.
        stem: String,
        /// The numbering style.
        style: NumberStyle,
        /// The selected paths.
        paths: Vec<std::path::PathBuf>,
    },
    /// The custom command editor.
    Command(CommandEditor),
    /// The Open With application picker.
    Picker(Picker),
    /// The properties dialog.
    Properties(Properties),
}

/// What Escape did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeOutcome {
    /// A popup above the dialog closed.
    PopupClosed,
    /// The dialog closed.
    Closed,
}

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
    /// The Cancel button.
    Cancel,
}

impl EditorField {
    /// Every field in tab order.
    pub const ALL: [Self; 17] = [
        Self::Label,
        Self::Command,
        Self::Shell,
        Self::Files,
        Self::Background,
        Self::Trash,
        Self::Sidebar,
        Self::Targets,
        Self::Folder,
        Self::Mode,
        Self::Confirm,
        Self::Refresh,
        Self::Icon,
        Self::Timeout,
        Self::Test,
        Self::Save,
        Self::Cancel,
    ];

    /// Whether the field is a text input.
    #[must_use]
    pub const fn is_text(self) -> bool {
        matches!(self, Self::Label | Self::Command | Self::Icon)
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

    /// Moves field focus.
    pub fn move_focus(&mut self, down: bool) {
        let index = EditorField::ALL.iter().position(|field| *field == self.focus).unwrap_or(0);
        let next = if down { (index + 1).min(EditorField::ALL.len() - 1) } else { index.saturating_sub(1) };
        if let Some(field) = EditorField::ALL.get(next) {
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
                let roles = ["executable-file", "image-file", "archive-file", "document-file", "code-file"];
                let current = roles.iter().position(|role| *role == self.command.icon).unwrap_or(0);
                let next = if down { (current + 1) % roles.len() } else { (current + roles.len() - 1) % roles.len() };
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
        let mut command = self.command.clone();
        if !self.existing {
            command.id = unique_id(&command.id, &[]);
        }
        match command.validate() {
            Some(error) => {
                self.error = Some(error.to_owned());
                Err(error.to_owned())
            }
            None => {
                self.error = None;
                Ok(command)
            }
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
        let candidate = if index == 1 { base.to_owned() } else { format!("{base}-{index}") };
        if !document.contains(&candidate.as_str()) {
            return candidate;
        }
    }
    base.to_owned()
}

/// The conflict answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    /// Replace the victim.
    Replace,
    /// Keep both.
    KeepBoth,
    /// Skip.
    Skip,
    /// Replace every remaining conflict.
    ReplaceAll,
    /// Keep both for every remaining conflict.
    KeepBothAll,
    /// Skip every remaining conflict.
    SkipAll,
}

/// One dialog and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    kind: DialogKind,
    selected: usize,
    preview: Option<Result<BulkPlan, BulkError>>,
    bulk_attempted: bool,
}

impl Dialog {
    /// A destructive confirmation.
    #[must_use]
    pub fn confirm(title: &str, body: &str) -> Self {
        Self {
            kind: DialogKind::Confirm { title: title.to_owned(), body: body.to_owned() },
            selected: 0,
            preview: None,
            bulk_attempted: false,
        }
    }

    /// A conflict.
    #[must_use]
    pub fn conflict(name: &str, more: bool) -> Self {
        Self {
            kind: DialogKind::Conflict { name: name.to_owned(), more },
            selected: 1,
            preview: None,
            bulk_attempted: false,
        }
    }

    /// A bulk rename.
    #[must_use]
    pub fn bulk(paths: Vec<std::path::PathBuf>) -> Self {
        let mut dialog = Self {
            kind: DialogKind::BulkRename { stem: String::new(), style: NumberStyle::Plain, paths },
            selected: 1,
            preview: None,
            bulk_attempted: false,
        };
        dialog.refresh_preview();
        dialog
    }

    /// A command editor.
    #[must_use]
    pub fn command(editor: CommandEditor) -> Self {
        // Save is the Enter default; Test stays first in the action row.
        Self { kind: DialogKind::Command(editor), selected: 0, preview: None, bulk_attempted: false }
    }

    /// The Open With picker.
    #[must_use]
    pub fn with_picker(picker: Picker) -> Self {
        Self { kind: DialogKind::Picker(picker), selected: 0, preview: None, bulk_attempted: false }
    }

    /// A properties dialog.
    #[must_use]
    pub fn with_properties(properties: Properties) -> Self {
        Self { kind: DialogKind::Properties(properties), selected: 0, preview: None, bulk_attempted: false }
    }

    /// The kind.
    #[must_use]
    pub const fn kind(&self) -> &DialogKind {
        &self.kind
    }

    /// The header title.
    #[must_use]
    pub fn title(&self) -> String {
        match &self.kind {
            DialogKind::Confirm { title, .. } => title.clone(),
            DialogKind::Conflict { .. } => "Replace the existing item?".to_owned(),
            DialogKind::BulkRename { paths, .. } => format!("Rename {} items", paths.len()),
            DialogKind::Command(editor) => if editor.existing { "Edit command" } else { "New command" }.to_owned(),
            DialogKind::Picker(_) => "Open with…".to_owned(),
            DialogKind::Properties(properties) => match properties.target() {
                crate::shell::properties::PropsTarget::Single(_) => "Properties".to_owned(),
                crate::shell::properties::PropsTarget::Multi(paths) => format!("{} items selected", paths.len()),
            },
        }
    }

    /// The selected action.
    #[must_use]
    pub const fn selected(&self) -> usize {
        match &self.kind {
            DialogKind::Properties(properties) => properties.selected(),
            _ => self.selected,
        }
    }

    /// Moves the action cursor, or the picker and properties cursor.
    pub fn move_selection(&mut self, down: bool) {
        if let DialogKind::Picker(picker) = &mut self.kind {
            picker.move_cursor(down);
            return;
        }
        if let DialogKind::Properties(properties) = &mut self.kind {
            properties.move_selection(down);
            return;
        }
        let len = self.actions().len();
        if len == 0 {
            return;
        }
        self.selected = if down { (self.selected + 1).min(len - 1) } else { self.selected.saturating_sub(1) };
    }

    /// Escape order: a class popup first, then close.
    pub fn escape(&mut self) -> EscapeOutcome {
        if let DialogKind::Properties(properties) = &mut self.kind
            && properties.close_popup()
        {
            return EscapeOutcome::PopupClosed;
        }
        EscapeOutcome::Closed
    }

    /// The actions.
    #[must_use]
    pub fn actions(&self) -> Vec<&'static str> {
        match &self.kind {
            DialogKind::Confirm { .. } => vec!["Cancel", "Confirm"],
            DialogKind::Conflict { more, .. } => {
                let mut actions = vec!["Replace", "Keep both", "Skip"];
                if *more {
                    actions.push("Replace all");
                    actions.push("Keep both all");
                    actions.push("Skip all");
                }
                actions
            }
            DialogKind::BulkRename { .. } => vec!["Cancel", "Rename"],
            DialogKind::Command(editor) => {
                if editor.existing {
                    vec!["Test", "Save", "Delete", "Cancel"]
                } else {
                    vec!["Test", "Save", "Cancel"]
                }
            }
            // Both pickers paint their own rows and skip the button row. The
            // action list still supplies the cursor bound.
            DialogKind::Picker(picker) => vec!["Pick"; picker.choices().len()],
            DialogKind::Properties(properties) => vec!["Toggle"; properties.actions().len()],
        }
    }

    /// The bulk preview.
    #[must_use]
    pub fn preview(&self) -> Option<&Result<BulkPlan, BulkError>> {
        self.preview.as_ref()
    }

    fn refresh_preview(&mut self) {
        if let DialogKind::BulkRename { stem, style, paths } = &self.kind {
            self.preview = Some(plan(stem.trim(), *style, paths));
        }
    }

    /// Whether this is a bulk rename.
    #[must_use]
    pub fn is_bulk(&self) -> bool {
        matches!(self.kind, DialogKind::BulkRename { .. })
    }

    /// The bulk stem field.
    #[must_use]
    pub fn bulk_stem(&self) -> Option<&str> {
        match &self.kind {
            DialogKind::BulkRename { stem, .. } => Some(stem),
            _ => None,
        }
    }

    /// The bulk numbering style.
    #[must_use]
    pub fn bulk_style(&self) -> Option<NumberStyle> {
        match &self.kind {
            DialogKind::BulkRename { style, .. } => Some(*style),
            _ => None,
        }
    }

    /// The bulk selection size.
    #[must_use]
    pub fn bulk_len(&self) -> Option<usize> {
        match &self.kind {
            DialogKind::BulkRename { paths, .. } => Some(paths.len()),
            _ => None,
        }
    }

    /// The bulk selection paths.
    #[must_use]
    pub fn bulk_paths(&self) -> Option<&[std::path::PathBuf]> {
        match &self.kind {
            DialogKind::BulkRename { paths, .. } => Some(paths),
            _ => None,
        }
    }

    /// Whether the invalid bulk stem was submitted.
    #[must_use]
    pub fn bulk_attempted(&self) -> bool {
        self.bulk_attempted
    }

    /// Marks that the user tried to apply the bulk plan.
    pub fn mark_bulk_attempted(&mut self) {
        self.bulk_attempted = true;
    }

    /// Replaces the bulk stem from its input.
    pub fn set_bulk_stem(&mut self, stem: String) {
        if let DialogKind::BulkRename { stem: current, .. } = &mut self.kind {
            *current = stem;
        }
        self.refresh_preview();
    }

    /// Selects a numbering style.
    pub fn set_bulk_style(&mut self, style: NumberStyle) {
        if let DialogKind::BulkRename { style: current, .. } = &mut self.kind {
            *current = style;
        }
        self.refresh_preview();
    }

    /// Cycles the numbering style.
    pub fn cycle_bulk_style(&mut self, backwards: bool) {
        if let DialogKind::BulkRename { style, .. } = &mut self.kind {
            *style = style.next(backwards);
        }
        self.refresh_preview();
    }

    /// Edits the bulk stem.
    pub fn bulk_type(&mut self, character: char) {
        if let DialogKind::BulkRename { stem, .. } = &mut self.kind {
            stem.push(character);
        }
        self.refresh_preview();
    }

    /// Removes one bulk stem character.
    pub fn bulk_backspace(&mut self) {
        if let DialogKind::BulkRename { stem, .. } = &mut self.kind {
            let _ = stem.pop();
        }
        self.refresh_preview();
    }

    /// The bulk plan, when valid.
    #[must_use]
    pub fn bulk_plan(&self) -> Option<&BulkPlan> {
        match &self.preview {
            Some(Ok(plan)) => Some(plan),
            _ => None,
        }
    }

    /// Whether the confirming action is allowed.
    #[must_use]
    pub fn apply_enabled(&self) -> bool {
        match &self.kind {
            DialogKind::BulkRename { .. } => self.bulk_plan().is_some(),
            DialogKind::Picker(picker) => picker.has_selection(),
            DialogKind::Properties(properties) => {
                properties.actions().is_empty()
                    || properties.phase() != &crate::shell::properties::PropsPhase::Gone(String::new())
            }
            _ => true,
        }
    }

    /// The picker, when this is the picker.
    #[must_use]
    pub fn picker(&self) -> Option<&Picker> {
        match &self.kind {
            DialogKind::Picker(picker) => Some(picker),
            _ => None,
        }
    }

    /// The picker for mutation.
    pub fn picker_mut(&mut self) -> Option<&mut Picker> {
        match &mut self.kind {
            DialogKind::Picker(picker) => Some(picker),
            _ => None,
        }
    }

    /// The selected picker choice.
    #[must_use]
    pub fn picker_choice(&self) -> Option<crate::desktop::apps::AppChoice> {
        self.picker().and_then(Picker::selected).cloned()
    }

    /// Replaces the picker filter.
    pub fn picker_filter(&mut self, value: String) {
        if let Some(picker) = self.picker_mut() {
            picker.set_filter(value);
        }
    }

    /// Moves the picker cursor to one visible row.
    pub fn picker_hover(&mut self, index: usize) {
        if let Some(picker) = self.picker_mut()
            && picker.selected_visible() != Some(index)
        {
            picker.select(index);
        }
    }

    /// Settles one picker generation. Returns whether it applied.
    pub fn settle_picker(&mut self, generation: u64, outcome: PickerOutcome) -> bool {
        self.picker_mut().is_some_and(|picker| picker.settle(generation, outcome))
    }

    /// The properties dialog, when this is it.
    #[must_use]
    pub fn properties(&self) -> Option<&Properties> {
        match &self.kind {
            DialogKind::Properties(properties) => Some(properties),
            _ => None,
        }
    }

    /// The properties dialog for mutation.
    pub fn properties_mut(&mut self) -> Option<&mut Properties> {
        match &mut self.kind {
            DialogKind::Properties(properties) => Some(properties),
            _ => None,
        }
    }

    /// Settles one properties generation. Returns whether it applied.
    pub fn settle_properties(&mut self, generation: u64, outcome: PropsOutcome) -> bool {
        self.properties_mut().is_some_and(|properties| properties.settle(generation, outcome))
    }

    /// The command editor, when this is the editor.
    #[must_use]
    pub fn editor(&self) -> Option<&CommandEditor> {
        match &self.kind {
            DialogKind::Command(editor) => Some(editor),
            _ => None,
        }
    }

    /// The command editor for mutation.
    pub fn editor_mut(&mut self) -> Option<&mut CommandEditor> {
        match &mut self.kind {
            DialogKind::Command(editor) => Some(editor),
            _ => None,
        }
    }

    /// The conflict answer for one selected action.
    #[must_use]
    pub fn conflict_choice(&self) -> Option<ConflictChoice> {
        let DialogKind::Conflict { more, .. } = &self.kind else {
            return None;
        };
        Some(match (self.selected, *more) {
            (0, _) => ConflictChoice::Replace,
            (1, _) => ConflictChoice::KeepBoth,
            (2, _) => ConflictChoice::Skip,
            (3, true) => ConflictChoice::ReplaceAll,
            (4, true) => ConflictChoice::KeepBothAll,
            _ => ConflictChoice::SkipAll,
        })
    }

    /// The Escape answer for a conflict.
    #[must_use]
    pub fn escape_conflict(&self) -> Option<ConflictChoice> {
        matches!(self.kind, DialogKind::Conflict { .. }).then_some(ConflictChoice::Skip)
    }
}

/// Adds a command to the document, replacing one with the same slug.
pub fn save_command(document: &mut ContextMenuSettings, command: CustomCommand) {
    document.upsert_command(command);
}

#[cfg(test)]
mod tests {
    use super::{CommandEditor, ConflictChoice, Dialog, EditorField, NumberStyle};

    #[test]
    fn a_destructive_confirm_starts_on_cancel() {
        let dialog = Dialog::confirm("Delete", "Permanent?");
        assert_eq!(dialog.selected(), 0);
        assert_eq!(dialog.actions()[dialog.selected()], "Cancel");
    }

    #[test]
    fn a_conflict_starts_on_keep_both_and_escape_skips() {
        let dialog = Dialog::conflict("a.txt", true);
        assert_eq!(dialog.actions()[1], "Keep both");
        assert_eq!(dialog.selected(), 1);
        assert_eq!(dialog.escape_conflict(), Some(ConflictChoice::Skip));
    }

    #[test]
    fn apply_to_rest_is_offered_only_when_more_remain() {
        assert_eq!(Dialog::conflict("a", false).actions().len(), 3);
        assert_eq!(Dialog::conflict("a", true).actions().len(), 6);
    }

    #[test]
    fn a_bulk_dialog_starts_on_rename_with_the_selection_title() {
        let dialog = Dialog::bulk(vec![std::path::PathBuf::from("/a.txt"), std::path::PathBuf::from("/b.txt")]);
        assert_eq!(dialog.title(), "Rename 2 items");
        assert_eq!(dialog.selected(), 1);
        assert_eq!(dialog.actions(), vec!["Cancel", "Rename"]);
        assert_eq!(dialog.bulk_style(), Some(NumberStyle::Plain));
    }

    #[test]
    fn a_bulk_dialog_is_invalid_with_an_empty_stem() {
        let dialog = Dialog::bulk(vec![std::path::PathBuf::from("/a.txt")]);
        assert!(!dialog.apply_enabled());
        assert!(dialog.preview().is_some());
    }

    #[test]
    fn a_valid_bulk_stem_enables_apply() {
        let mut dialog = Dialog::bulk(vec![std::path::PathBuf::from("/a.txt")]);
        dialog.bulk_type('t');
        assert!(dialog.apply_enabled());
    }

    #[test]
    fn the_editor_keeps_open_on_an_invalid_command() {
        let mut editor = CommandEditor::new();
        assert!(editor.validate().is_err());
        assert!(editor.error.is_some());
    }

    #[test]
    fn two_new_commands_get_different_slugs() {
        let mut first = CommandEditor::new();
        first.command.label = "Convert WebP".to_owned();
        first.assign_unique_slug(&[]);
        let mut second = CommandEditor::new();
        second.command.label = "Convert WebP".to_owned();
        second.assign_unique_slug(&[first.command.id.as_str()]);
        assert_eq!(first.command.id, "convert-webp");
        assert_eq!(second.command.id, "convert-webp-2");
    }

    #[test]
    fn the_test_argv_keeps_argv_mode_arguments_apart() {
        let mut editor = CommandEditor::new();
        editor.command.run = "printf %s {name}".to_owned();
        editor.command.shell = false;
        assert_eq!(
            editor.preview_argv(),
            vec![std::ffi::OsString::from("printf"), std::ffi::OsString::from("%s"), std::ffi::OsString::from("a.png")]
        );
    }

    #[test]
    fn the_test_argv_shell_mode_runs_one_line() {
        let mut editor = CommandEditor::new();
        editor.command.run = "printf %s {name}".to_owned();
        editor.command.shell = true;
        assert_eq!(
            editor.preview_argv(),
            vec![
                std::ffi::OsString::from("sh"),
                std::ffi::OsString::from("-c"),
                std::ffi::OsString::from("printf %s 'a.png'"),
            ]
        );
    }

    #[test]
    fn a_picker_starts_without_a_cursor_and_escape_closes() {
        let mut dialog =
            Dialog::with_picker(crate::shell::picker::Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 3));
        assert!(!dialog.apply_enabled());
        assert_eq!(dialog.escape(), super::EscapeOutcome::Closed);
        assert!(dialog.picker().is_some());
    }

    #[test]
    fn the_picker_cursor_bound_is_its_visible_count() {
        let mut picker = crate::shell::picker::Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 3);
        picker.settle(
            3,
            crate::shell::picker::PickerOutcome::Apps(vec![
                crate::desktop::apps::AppChoice {
                    id: crate::desktop::apps::AppId::new("a.App.desktop"),
                    name: "A".to_owned(),
                    file: std::path::PathBuf::from("/apps/a.App.desktop"),
                    default: true,
                },
                crate::desktop::apps::AppChoice {
                    id: crate::desktop::apps::AppId::new("b.App.desktop"),
                    name: "B".to_owned(),
                    file: std::path::PathBuf::from("/apps/b.App.desktop"),
                    default: false,
                },
            ]),
        );
        let mut dialog = Dialog::with_picker(picker);
        assert_eq!(dialog.actions().len(), 2);
        assert!(dialog.apply_enabled(), "the first choice is selected on open");
        assert_eq!(dialog.picker_choice().map(|choice| choice.name), Some("A".to_owned()));
        dialog.move_selection(true);
        assert_eq!(dialog.picker_choice().map(|choice| choice.name), Some("B".to_owned()));
        dialog.picker_hover(0);
        assert_eq!(dialog.picker_choice().map(|choice| choice.name), Some("A".to_owned()));
    }

    #[test]
    fn adjusting_a_choice_cycles_both_ways() {
        let mut editor = CommandEditor::new();
        editor.focus = EditorField::Targets;
        editor.adjust(true);
        assert_eq!(editor.command.targets, crate::config::context_menu::CommandTargets::All);
        editor.adjust(false);
        assert_eq!(editor.command.targets, crate::config::context_menu::CommandTargets::Each);
    }

    #[test]
    fn adjusting_a_switch_toggles_it() {
        let mut editor = CommandEditor::new();
        editor.focus = EditorField::Shell;
        editor.adjust(true);
        assert!(editor.command.shell);
        editor.adjust(false);
        assert!(!editor.command.shell);
    }

    #[test]
    fn editor_surfaces_keep_at_least_one() {
        let mut editor = CommandEditor::new();
        editor.focus = EditorField::Files;
        editor.toggle();
        assert!(editor.command.surfaces.is_empty());
        editor.toggle();
        assert_eq!(editor.command.surfaces.len(), 1);
    }
}
