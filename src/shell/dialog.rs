//! Confirm, conflict, bulk-rename, command-editor, and password dialogs.
//!
//! ## States
//!
//! One [`Dialog`] owns a kind, its cursor, and an optional field error. A
//! confirm starts on Cancel; a conflict starts on Keep Both and Escape answers
//! Skip. The bulk dialog stays open while its preview is invalid. A password
//! prompt starts on Authenticate and carries its draft, attempts, and one error
//! line.
//!
//! ## Events
//!
//! Dialog text events edit the focused password draft or command field; Escape
//! closes or answers conflict Skip; activation runs the selected action.
//!
//! ## Invariants
//!
//! - An invalid command keeps the editor open and names the field.
//! - Rename is unavailable while a bulk preview is invalid.
//! - Escape on a conflict answers Skip, not Cancel.
//! - A password prompt's masked text never shows its draft characters, and a
//!   failed attempt clears the draft while keeping one stable error line.

#![allow(
    unreachable_pub,
    clippy::single_match_else,
    clippy::assert_is_empty,
    reason = "the runtime opens these dialogs from file actions"
)]

use crate::config::context_menu::{ContextMenuSettings, CustomCommand};
use crate::fs::bulk_rename::{BulkError, BulkPlan, NumberStyle, plan};
pub use crate::shell::command_editor::{CommandEditor, EditorField};
use crate::shell::palette::Palette;
use crate::shell::picker::{FormatPicker, Picker, PickerOutcome};
use crate::shell::properties::{Properties, PropsOutcome};
mod password;
pub use password::PasswordPrompt;

/// The dialog kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogKind {
    /// A confirmation.
    Confirm {
        /// The title.
        title: String,
        /// The body.
        body: String,
        /// The action verb.
        verb: &'static str,
        /// The dialog this confirm was stacked over, restored when it is
        /// cancelled. A confirmed action drops it first.
        under: Option<Box<Dialog>>,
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
        /// The last preview, valid or not.
        preview: Option<Result<BulkPlan, BulkError>>,
        /// Whether an invalid stem was submitted.
        attempted: bool,
    },
    /// The custom command editor.
    Command(CommandEditor),
    /// The Open With application picker.
    Picker(Picker),
    /// The properties dialog.
    Properties(Properties),
    /// The archive format picker.
    ArchiveFormat(FormatPicker),
    /// The command palette.
    Palette(Palette),
    /// The sudo password prompt.
    Password(PasswordPrompt),
}

/// What Escape did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeOutcome {
    /// A popup above the dialog closed.
    PopupClosed,
    /// The dialog closed.
    Closed,
}

/// A dialog cursor move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Up.
    Up,
    /// Down.
    Down,
    /// Left.
    Left,
    /// Right.
    Right,
    /// One window up.
    PageUp,
    /// One window down.
    PageDown,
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

/// The identity of one action. Display text is never the identity, because the
/// two conflict rows show the same verbs for different answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionId {
    /// Close without acting.
    Cancel,
    /// Run the confirm's action.
    Confirm,
    /// Replace this item.
    Replace,
    /// Keep both for this item.
    KeepBoth,
    /// Skip this item.
    Skip,
    /// Replace every remaining item.
    ReplaceAll,
    /// Keep both for every remaining item.
    KeepBothAll,
    /// Skip every remaining item.
    SkipAll,
    /// Run the command test.
    Test,
    /// Save the command.
    Save,
    /// Delete the command.
    Delete,
    /// Apply the bulk rename.
    Rename,
    /// Authenticate the password prompt.
    Authenticate,
}

/// One action in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionItem {
    /// The painted label.
    pub label: &'static str,
    /// The stable identity.
    pub identity: ActionId,
}

impl ActionItem {
    /// One action.
    #[must_use]
    pub const fn new(label: &'static str, identity: ActionId) -> Self {
        Self { label, identity }
    }
}

/// One logical action row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRow {
    /// The muted leading label, when the row is labeled.
    pub label: Option<&'static str>,
    /// The actions in the row.
    pub items: Vec<ActionItem>,
}

impl ActionRow {
    /// An unlabeled row.
    #[must_use]
    pub fn plain(items: Vec<ActionItem>) -> Self {
        Self { label: None, items }
    }
}

/// One dialog and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    kind: DialogKind,
    selected: usize,
}

impl Dialog {
    /// A confirmation.
    #[must_use]
    pub fn confirm(title: &str, body: &str, verb: &'static str) -> Self {
        Self {
            kind: DialogKind::Confirm { title: title.to_owned(), body: body.to_owned(), verb, under: None },
            selected: 0,
        }
    }

    /// A confirmation stacked over another dialog.
    ///
    /// Cancelling it returns to `under` with its draft intact; confirming it
    /// drops `under` so the action cannot return to a stale editor.
    #[must_use]
    pub fn confirm_over(under: Dialog, title: &str, body: &str, verb: &'static str) -> Self {
        let mut dialog = Self::confirm(title, body, verb);
        if let DialogKind::Confirm { under: slot, .. } = &mut dialog.kind {
            *slot = Some(Box::new(under));
        }
        dialog
    }

    /// Take the stacked dialog, so cancelling can restore it.
    pub fn take_under(&mut self) -> Option<Dialog> {
        match &mut self.kind {
            DialogKind::Confirm { under, .. } => under.take().map(|dialog| *dialog),
            _ => None,
        }
    }

    /// Drop the stacked dialog, so a confirmed action cannot return to it.
    pub fn discard_under(&mut self) {
        if let DialogKind::Confirm { under, .. } = &mut self.kind {
            *under = None;
        }
    }

    /// A conflict.
    #[must_use]
    pub fn conflict(name: &str, more: bool) -> Self {
        Self { kind: DialogKind::Conflict { name: name.to_owned(), more }, selected: 1 }
    }

    /// A bulk rename.
    #[must_use]
    pub fn bulk(paths: Vec<std::path::PathBuf>) -> Self {
        let mut dialog = Self {
            kind: DialogKind::BulkRename {
                stem: String::new(),
                style: NumberStyle::Plain,
                paths,
                preview: None,
                attempted: false,
            },
            selected: 1,
        };
        dialog.refresh_preview();
        dialog
    }

    /// A command editor.
    #[must_use]
    pub fn command(editor: CommandEditor) -> Self {
        // Save is the Enter default; Test stays first in the action row.
        Self { kind: DialogKind::Command(editor), selected: 0 }
    }

    /// The Open With picker.
    #[must_use]
    pub fn with_picker(picker: Picker) -> Self {
        Self { kind: DialogKind::Picker(picker), selected: 0 }
    }

    /// A properties dialog.
    #[must_use]
    pub fn with_properties(properties: Properties) -> Self {
        Self { kind: DialogKind::Properties(properties), selected: 0 }
    }

    /// The archive format picker.
    #[must_use]
    pub fn archive_format(
        sources: Vec<std::path::PathBuf>,
        default: crate::fs::archive::write::CompressChoice,
    ) -> Self {
        Self { kind: DialogKind::ArchiveFormat(FormatPicker::new(sources, default)), selected: 0 }
    }

    /// The command palette.
    #[must_use]
    pub fn with_palette(palette: Palette) -> Self {
        Self { kind: DialogKind::Palette(palette), selected: 0 }
    }

    /// The password prompt.
    #[must_use]
    pub fn password(prompt: PasswordPrompt) -> Self {
        Self { kind: DialogKind::Password(prompt), selected: 1 }
    }

    /// The palette, when this is it.
    #[must_use]
    pub fn palette(&self) -> Option<&Palette> {
        match &self.kind {
            DialogKind::Palette(palette) => Some(palette),
            _ => None,
        }
    }

    /// The palette for mutation.
    pub fn palette_mut(&mut self) -> Option<&mut Palette> {
        match &mut self.kind {
            DialogKind::Palette(palette) => Some(palette),
            _ => None,
        }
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
            DialogKind::Conflict { .. } => "Replace this item?".to_owned(),
            DialogKind::BulkRename { paths, .. } => {
                format!("Rename {}", crate::text::plural(paths.len(), "item"))
            }
            DialogKind::Command(editor) => if editor.existing { "Edit command" } else { "New command" }.to_owned(),
            DialogKind::Picker(_) => "Open With".to_owned(),
            DialogKind::ArchiveFormat(_) => "Compress".to_owned(),
            DialogKind::Palette(_) => "Command palette".to_owned(),
            DialogKind::Password(prompt) => prompt.title().to_owned(),
            DialogKind::Properties(properties) => match properties.target() {
                crate::shell::properties::PropsTarget::Single(_) => "Properties".to_owned(),
                crate::shell::properties::PropsTarget::Multi(paths) => {
                    format!("{} selected", crate::text::plural(paths.len(), "item"))
                }
            },
        }
    }

    /// The selected action.
    #[must_use]
    pub const fn selected(&self) -> usize {
        match &self.kind {
            DialogKind::Properties(properties) => properties.selected(),
            DialogKind::Command(editor) => match editor.action_index() {
                Some(index) => index,
                None => usize::MAX,
            },
            _ => self.selected,
        }
    }

    /// Moves the cursor according to the focused body.
    ///
    /// A choice list ignores left and right. A one-row action bar treats up and
    /// down as aliases of left and right. A wrapped action bar keeps the
    /// nearest column across rows. The command editor moves field focus with
    /// up and down and adjusts the focused field with left and right.
    pub fn move_selection(&mut self, direction: Move) {
        match &mut self.kind {
            DialogKind::Picker(picker) => {
                match direction {
                    Move::Down => picker.move_cursor(true),
                    Move::Up => picker.move_cursor(false),
                    Move::PageDown => picker.move_page(true),
                    Move::PageUp => picker.move_page(false),
                    Move::Left | Move::Right => {}
                }
                return;
            }
            DialogKind::Properties(properties) => {
                match direction {
                    Move::Down | Move::PageDown => properties.move_selection(true),
                    Move::Up | Move::PageUp => properties.move_selection(false),
                    Move::Left | Move::Right => {}
                }
                return;
            }
            DialogKind::ArchiveFormat(picker) => {
                match direction {
                    Move::Down => picker.move_cursor(true),
                    Move::Up => picker.move_cursor(false),
                    Move::PageDown => picker.move_page(true),
                    Move::PageUp => picker.move_page(false),
                    Move::Left | Move::Right => {}
                }
                return;
            }
            DialogKind::Palette(palette) => {
                match direction {
                    Move::Down => palette.move_cursor(true),
                    Move::Up => palette.move_cursor(false),
                    Move::PageDown => palette.move_page(true),
                    Move::PageUp => palette.move_page(false),
                    Move::Left | Move::Right => {}
                }
                return;
            }
            DialogKind::Command(editor) => {
                match direction {
                    Move::Up | Move::PageUp => editor.move_focus(false),
                    Move::Down | Move::PageDown => editor.move_focus(true),
                    Move::Left | Move::Right => {
                        if editor.focus.is_action() {
                            editor.move_action(direction == Move::Right);
                        } else {
                            editor.adjust(direction == Move::Right);
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        self.move_action(direction);
    }

    /// Moves the cursor over the logical action rows.
    fn move_action(&mut self, direction: Move) {
        let lengths: Vec<usize> = self.action_rows().iter().map(|row| row.items.len()).collect();
        let total = self.actions().len();
        if total == 0 {
            return;
        }
        let selected = self.selected.min(total - 1);
        let mut base = 0;
        let mut row = 0;
        let mut column = 0;
        for (index, len) in lengths.iter().enumerate() {
            if selected < base + len {
                row = index;
                column = selected - base;
                break;
            }
            base += len;
        }
        let last = lengths.get(row).copied().unwrap_or(1).saturating_sub(1);
        let (row, column) = match direction {
            Move::Left => (row, column.saturating_sub(1)),
            Move::Right => (row, (column + 1).min(last)),
            Move::Up | Move::PageUp if lengths.len() == 1 => (row, column.saturating_sub(1)),
            Move::Down | Move::PageDown if lengths.len() == 1 => (row, (column + 1).min(last)),
            Move::Up | Move::PageUp => {
                let target = row.saturating_sub(1);
                (target, column.min(lengths.get(target).copied().unwrap_or(1).saturating_sub(1)))
            }
            Move::Down | Move::PageDown => {
                let target = (row + 1).min(lengths.len().saturating_sub(1));
                (target, column.min(lengths.get(target).copied().unwrap_or(1).saturating_sub(1)))
            }
        };
        self.selected = lengths.iter().take(row).sum::<usize>() + column;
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

    /// The action rows the bar paints.
    ///
    /// A labeled row leads with a muted label. The conflict dialog has two
    /// labeled rows when more collisions remain; every other dialog has one
    /// unlabeled row. The picker, palette, properties, and archive bodies paint
    /// their own rows and return none.
    #[must_use]
    pub fn action_rows(&self) -> Vec<ActionRow> {
        match &self.kind {
            DialogKind::Confirm { verb, .. } => {
                vec![ActionRow::plain(vec![
                    ActionItem::new("Cancel", ActionId::Cancel),
                    ActionItem::new(verb, ActionId::Confirm),
                ])]
            }
            DialogKind::Conflict { more, .. } => {
                let mut rows = vec![ActionRow {
                    label: more.then_some("This item"),
                    items: vec![
                        ActionItem::new("Replace", ActionId::Replace),
                        ActionItem::new("Keep Both", ActionId::KeepBoth),
                        ActionItem::new("Skip", ActionId::Skip),
                    ],
                }];
                if *more {
                    rows.push(ActionRow {
                        label: Some("All remaining"),
                        items: vec![
                            ActionItem::new("Replace", ActionId::ReplaceAll),
                            ActionItem::new("Keep Both", ActionId::KeepBothAll),
                            ActionItem::new("Skip", ActionId::SkipAll),
                        ],
                    });
                }
                rows
            }
            DialogKind::BulkRename { .. } => {
                vec![ActionRow::plain(vec![
                    ActionItem::new("Cancel", ActionId::Cancel),
                    ActionItem::new("Rename", ActionId::Rename),
                ])]
            }
            DialogKind::Command(editor) => {
                let mut items = vec![ActionItem::new("Test", ActionId::Test), ActionItem::new("Save", ActionId::Save)];
                if editor.existing {
                    items.push(ActionItem::new("Delete", ActionId::Delete));
                }
                items.push(ActionItem::new("Cancel", ActionId::Cancel));
                vec![ActionRow::plain(items)]
            }
            DialogKind::Password(_) => {
                vec![ActionRow::plain(vec![
                    ActionItem::new("Cancel", ActionId::Cancel),
                    ActionItem::new("Authenticate", ActionId::Authenticate),
                ])]
            }
            DialogKind::Picker(_)
            | DialogKind::Palette(_)
            | DialogKind::Properties(_)
            | DialogKind::ArchiveFormat(_) => Vec::new(),
        }
    }

    /// The flat action labels, in activation order.
    #[must_use]
    pub fn actions(&self) -> Vec<&'static str> {
        self.action_rows().iter().flat_map(|row| row.items.iter().map(|item| item.label)).collect()
    }

    /// The bulk preview.
    #[must_use]
    pub fn preview(&self) -> Option<&Result<BulkPlan, BulkError>> {
        match &self.kind {
            DialogKind::BulkRename { preview, .. } => preview.as_ref(),
            _ => None,
        }
    }

    fn refresh_preview(&mut self) {
        if let DialogKind::BulkRename { stem, style, paths, preview, .. } = &mut self.kind {
            *preview = Some(plan(stem.trim(), *style, paths));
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
        match &self.kind {
            DialogKind::BulkRename { attempted, .. } => *attempted,
            _ => false,
        }
    }

    /// Marks that the user tried to apply the bulk plan.
    pub fn mark_bulk_attempted(&mut self) {
        if let DialogKind::BulkRename { attempted, .. } = &mut self.kind {
            *attempted = true;
        }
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
        match &self.kind {
            DialogKind::BulkRename { preview: Some(Ok(plan)), .. } => Some(plan),
            _ => None,
        }
    }

    /// Whether the confirming action is allowed.
    #[must_use]
    pub fn apply_enabled(&self) -> bool {
        match &self.kind {
            DialogKind::BulkRename { .. } => self.bulk_plan().is_some(),
            DialogKind::Picker(picker) => picker.has_selection(),
            DialogKind::Palette(palette) => palette.has_selection(),
            // A properties body paints its own rows: its only apply is closing
            // on Enter, which every phase allows, even a gone target. Every
            // other remaining kind allows apply too.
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

    /// Replaces the open chooser's filter.
    pub fn choice_filter(&mut self, value: String) {
        if let Some(palette) = self.palette_mut() {
            palette.set_filter(value);
            return;
        }
        match &mut self.kind {
            DialogKind::Picker(picker) => picker.set_filter(value),
            DialogKind::ArchiveFormat(picker) => picker.set_filter(value),
            _ => {}
        }
    }

    /// Moves the open chooser's cursor to one visible row.
    pub fn choice_hover(&mut self, index: usize) {
        if let Some(palette) = self.palette_mut() {
            if palette.selected_visible() != Some(index) {
                palette.select(index);
            }
            return;
        }
        match &mut self.kind {
            DialogKind::Picker(picker) if picker.selected_visible() != Some(index) => {
                picker.select(index);
            }
            DialogKind::ArchiveFormat(picker) if picker.selected_visible() != Some(index) => {
                picker.select(index);
            }
            _ => {}
        }
    }

    /// Moves the action cursor to one flat action index under the pointer.
    ///
    /// The index is clamped to the action count, so a stale hover can never
    /// point past the rows. A disabled action may take the cursor; activation
    /// stays blocked by [`Self::apply_enabled`] at the call site.
    pub fn action_hover(&mut self, index: usize) {
        let total = self.actions().len();
        if total == 0 {
            return;
        }
        let index = index.min(total - 1);
        if let DialogKind::Command(editor) = &mut self.kind {
            let actions: Vec<EditorField> =
                EditorField::fields(editor.existing).into_iter().filter(|field| field.is_action()).collect();
            if let Some(field) = actions.get(index) {
                editor.focus = *field;
            }
            return;
        }
        self.selected = index;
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

    /// The password prompt, when this is it.
    #[must_use]
    pub fn password_prompt(&self) -> Option<&PasswordPrompt> {
        match &self.kind {
            DialogKind::Password(prompt) => Some(prompt),
            _ => None,
        }
    }

    /// The password prompt for mutation.
    pub fn password_prompt_mut(&mut self) -> Option<&mut PasswordPrompt> {
        match &mut self.kind {
            DialogKind::Password(prompt) => Some(prompt),
            _ => None,
        }
    }

    /// Whether this is the password prompt.
    #[must_use]
    pub fn is_password(&self) -> bool {
        matches!(self.kind, DialogKind::Password(_))
    }

    /// Updates the prompt's attempt count and error line.
    pub fn update_password(&mut self, attempts: u32, error: Option<String>) {
        if let DialogKind::Password(prompt) = &mut self.kind {
            prompt.update(attempts, error);
        }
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
        self.conflict_choice_at(self.selected)
    }

    /// The conflict answer for one flat action index.
    #[must_use]
    pub fn conflict_choice_at(&self, index: usize) -> Option<ConflictChoice> {
        let rows = self.action_rows();
        let item = rows.iter().flat_map(|row| row.items.iter()).nth(index)?;
        Some(match item.identity {
            ActionId::Replace => ConflictChoice::Replace,
            ActionId::KeepBoth => ConflictChoice::KeepBoth,
            ActionId::Skip => ConflictChoice::Skip,
            ActionId::ReplaceAll => ConflictChoice::ReplaceAll,
            ActionId::KeepBothAll => ConflictChoice::KeepBothAll,
            ActionId::SkipAll => ConflictChoice::SkipAll,
            ActionId::Cancel
            | ActionId::Confirm
            | ActionId::Test
            | ActionId::Save
            | ActionId::Delete
            | ActionId::Rename
            | ActionId::Authenticate => return None,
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
    fn a_confirm_starts_on_cancel() {
        let dialog = Dialog::confirm("Delete", "Permanent?", "Delete");
        assert_eq!(dialog.selected(), 0);
        assert_eq!(dialog.actions()[dialog.selected()], "Cancel");
    }

    #[test]
    fn a_conflict_starts_on_keep_both_and_escape_skips() {
        let dialog = Dialog::conflict("a.txt", true);
        assert_eq!(dialog.actions()[1], "Keep Both");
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
    fn a_password_dialog_masks_the_draft_and_offers_cancel_and_authenticate() {
        let mut prompt = crate::shell::dialog::PasswordPrompt::challenge("Copy 2 items", 1, None);
        prompt.push('s');
        prompt.push('e');
        prompt.push('c');
        let mut dialog = Dialog::password(prompt);
        assert_eq!(dialog.title(), "Password");
        assert_eq!(dialog.actions(), vec!["Cancel", "Authenticate"]);
        assert_eq!(dialog.selected(), 1, "Enter authenticates");
        assert_eq!(dialog.password_prompt().map(super::PasswordPrompt::masked), Some("•••".to_owned()));
        dialog.update_password(2, Some("Authentication failed".to_owned()));
        let prompt = dialog.password_prompt().expect("the prompt stays");
        assert_eq!(prompt.attempts(), 2);
        assert_eq!(prompt.error(), Some("Authentication failed"));
        assert!(prompt.draft().is_empty(), "a failed attempt clears the draft");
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
        assert!(dialog.actions().is_empty(), "the picker paints its own rows");
        assert!(dialog.apply_enabled(), "the first choice is selected on open");
        assert_eq!(dialog.picker_choice().map(|choice| choice.name), Some("A".to_owned()));
        dialog.move_selection(crate::shell::dialog::Move::Down);
        assert_eq!(dialog.picker_choice().map(|choice| choice.name), Some("B".to_owned()));
        dialog.choice_hover(0);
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

    #[test]
    fn a_clicked_conflict_action_uses_its_own_index() {
        use crate::shell::dialog::ConflictChoice;
        let dialog = Dialog::conflict("a.txt", true);
        assert_eq!(dialog.selected(), 1);
        assert_eq!(dialog.conflict_choice(), Some(ConflictChoice::KeepBoth));
        assert_eq!(dialog.conflict_choice_at(5), Some(ConflictChoice::SkipAll));
        assert_eq!(dialog.conflict_choice_at(3), Some(ConflictChoice::ReplaceAll));
        assert_eq!(dialog.conflict_choice_at(9), None, "an index past the rows answers nothing");
    }

    #[test]
    fn a_one_row_action_bar_aliases_up_and_down_to_left_and_right() {
        let mut dialog = Dialog::confirm("Delete", "Permanent?", "Delete");
        assert_eq!(dialog.selected(), 0);
        dialog.move_selection(crate::shell::dialog::Move::Up);
        assert_eq!(dialog.selected(), 0, "up at the first action stays");
        dialog.move_selection(crate::shell::dialog::Move::Right);
        assert_eq!(dialog.selected(), 1);
        dialog.move_selection(crate::shell::dialog::Move::Down);
        assert_eq!(dialog.selected(), 1, "down at the last action stays");
        dialog.move_selection(crate::shell::dialog::Move::Left);
        assert_eq!(dialog.selected(), 0);
    }

    #[test]
    fn a_two_row_action_bar_keeps_left_right_in_the_row_and_up_down_in_column() {
        use crate::shell::dialog::Move;
        let mut dialog = Dialog::conflict("a.txt", true);
        assert_eq!(dialog.selected(), 1, "the conflict starts on Keep both");
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.selected(), 2, "right stays in the first row");
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.selected(), 2, "right clamps at the row end");
        dialog.move_selection(Move::Down);
        assert_eq!(dialog.selected(), 5, "down keeps the nearest column in the all row");
        dialog.move_selection(Move::Left);
        assert_eq!(dialog.selected(), 4);
        dialog.move_selection(Move::Up);
        assert_eq!(dialog.selected(), 1, "up returns to the same column");
    }

    #[test]
    fn hovering_an_action_moves_the_cursor_and_clamps() {
        let mut dialog = Dialog::conflict("a.txt", true);
        assert_eq!(dialog.selected(), 1, "the conflict starts on Keep both");
        dialog.action_hover(4);
        assert_eq!(dialog.selected(), 4, "hover sets the same cursor the arrows move");
        dialog.action_hover(99);
        assert_eq!(dialog.selected(), 5, "a stale index clamps to the last action");
    }

    #[test]
    fn hovering_an_action_focuses_it_in_the_command_editor() {
        let mut dialog = Dialog::command(CommandEditor::new());
        dialog.action_hover(2);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Cancel));
    }

    #[test]
    fn a_disabled_action_can_take_the_cursor_but_stays_unactivatable() {
        let mut dialog = Dialog::bulk(vec![std::path::PathBuf::from("/a.txt")]);
        assert!(!dialog.apply_enabled(), "an empty stem keeps Rename disabled");
        dialog.action_hover(1);
        assert_eq!(dialog.selected(), 1, "the disabled action still takes the cursor");
        assert!(!dialog.apply_enabled(), "activation stays blocked by the enabled check");
    }

    #[test]
    fn a_vertical_choice_list_ignores_left_and_right() {
        use crate::shell::dialog::Move;
        let mut dialog =
            Dialog::archive_format(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        let before = match dialog.kind() {
            super::DialogKind::ArchiveFormat(picker) => picker.selected_choice(),
            _ => None,
        };
        dialog.move_selection(Move::Right);
        dialog.move_selection(Move::Left);
        let after = match dialog.kind() {
            super::DialogKind::ArchiveFormat(picker) => picker.selected_choice(),
            _ => None,
        };
        assert_eq!(before, after);
        dialog.move_selection(Move::Down);
        let moved = match dialog.kind() {
            super::DialogKind::ArchiveFormat(picker) => picker.selected_choice(),
            _ => None,
        };
        assert_ne!(before, moved, "down moves the list cursor");
    }

    #[test]
    fn the_command_editor_walks_fields_in_reading_order() {
        use crate::shell::dialog::Move;
        let mut dialog = Dialog::command(CommandEditor::new());
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Label));
        dialog.move_selection(Move::Down);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Command));
        dialog.move_selection(Move::Up);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Label));
    }

    #[test]
    fn left_and_right_adjust_the_focused_command_field() {
        use crate::shell::dialog::Move;
        let mut dialog = Dialog::command(CommandEditor::new());
        dialog.editor_mut().expect("editor").focus = EditorField::Shell;
        dialog.move_selection(Move::Right);
        assert!(dialog.editor().expect("editor").command.shell);
        dialog.move_selection(Move::Left);
        assert!(!dialog.editor().expect("editor").command.shell);

        dialog.editor_mut().expect("editor").focus = EditorField::Timeout;
        let before = dialog.editor().expect("editor").command.timeout_ms;
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.editor().expect("editor").command.timeout_ms, before + 5000);
        dialog.move_selection(Move::Left);
        assert_eq!(dialog.editor().expect("editor").command.timeout_ms, before);

        dialog.editor_mut().expect("editor").focus = EditorField::Files;
        let surfaces = dialog.editor().expect("editor").command.surfaces.len();
        dialog.move_selection(Move::Right);
        assert_ne!(dialog.editor().expect("editor").command.surfaces.len(), surfaces);
    }

    #[test]
    fn left_and_right_move_between_the_action_buttons() {
        use crate::shell::dialog::Move;
        let mut dialog = Dialog::command(CommandEditor::new());
        dialog.editor_mut().expect("editor").focus = EditorField::Test;
        assert_eq!(dialog.selected(), 0);
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Save));
        assert_eq!(dialog.selected(), 1);
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Cancel));
        assert_eq!(dialog.selected(), 2);
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Cancel), "clamps");
    }

    #[test]
    fn an_existing_command_has_a_delete_action_between_save_and_cancel() {
        use crate::shell::dialog::Move;
        let mut command = crate::config::CustomCommand::new("x".to_owned(), "X".to_owned(), "true".to_owned());
        command.label = "X".to_owned();
        let mut dialog = Dialog::command(CommandEditor::edit(command));
        dialog.editor_mut().expect("editor").focus = EditorField::Save;
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Delete));
        assert_eq!(dialog.selected(), 2);
        dialog.move_selection(Move::Right);
        assert_eq!(dialog.editor().map(|editor| editor.focus), Some(EditorField::Cancel));
        assert_eq!(dialog.selected(), 3);
    }

    #[test]
    fn the_editor_help_follows_the_focused_field() {
        let mut dialog = Dialog::command(CommandEditor::new());
        let label_help = dialog.editor().expect("editor").focus.description();
        dialog.editor_mut().expect("editor").focus = EditorField::Timeout;
        let timeout_help = dialog.editor().expect("editor").focus.description();
        assert_ne!(label_help, timeout_help);
        assert!(timeout_help.starts_with("Timeout"));
    }

    #[test]
    fn a_palette_dialog_titles_routes_and_paints_no_action_rows() {
        use crate::keys::action::Action;
        use crate::keys::presets::BindingTable;
        use crate::shell::choice::CHOICE_ROWS;
        use crate::shell::palette::Palette;

        let mut dialog = Dialog::with_palette(Palette::new(&BindingTable::defaults()));
        assert_eq!(dialog.title(), "Command palette");
        assert!(dialog.action_rows().is_empty(), "the palette paints its own rows");
        assert!(dialog.apply_enabled(), "the highlighted first row can run");
        assert_eq!(
            dialog.palette().and_then(Palette::selected_action),
            Some(Action::Quit),
            "the first action starts highlighted"
        );

        dialog.move_selection(super::Move::Down);
        assert_eq!(
            dialog.palette().and_then(Palette::selected_action),
            Some(Action::Restart),
            "down moves off the first row"
        );
        dialog.move_selection(super::Move::PageDown);
        assert_eq!(dialog.palette().and_then(Palette::selected_visible), Some(CHOICE_ROWS + 1));
        dialog.move_selection(super::Move::PageUp);
        assert_eq!(dialog.palette().and_then(Palette::selected_visible), Some(1));
        dialog.move_selection(super::Move::Right);
        dialog.move_selection(super::Move::Left);
        assert_eq!(dialog.palette().and_then(Palette::selected_visible), Some(1), "left and right are ignored");

        dialog.choice_filter("copy".to_owned());
        assert_eq!(
            dialog.palette().and_then(Palette::selected_visible),
            Some(0),
            "the first ranked match takes the cursor"
        );
        dialog.choice_hover(1);
        assert_eq!(dialog.palette().and_then(Palette::selected_visible), Some(1), "hover moves the cursor");
    }
}
