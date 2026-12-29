//! Chooser operations for dialogs: picker, archive format, and palette.
//!
//! The dialog owns the chooser kind and cursor. These methods read and mutate
//! that state without changing the active dialog phase.
//!
//! ## Invariants
//!
//! - Apply stays enabled while the active chooser has a visible selection.
//! - Palette filtering and hover never leave the cursor on a hidden row.
//! - Picker settlement matches the request generation exactly.

use super::{Dialog, DialogKind};
use crate::shell::palette::Palette;
use crate::shell::picker::{Picker, PickerOutcome};

impl Dialog {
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

    /// Whether the confirming action is allowed.
    #[must_use]
    pub fn apply_enabled(&self) -> bool {
        match &self.kind {
            DialogKind::BulkRename { .. } => self.bulk_plan().is_some(),
            DialogKind::Picker(picker) => picker.has_selection(),
            DialogKind::ArchiveFormat(picker) => picker.has_selection(),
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

    /// Settles one picker generation. Returns whether it applied.
    pub fn settle_picker(&mut self, generation: u64, outcome: PickerOutcome) -> bool {
        self.picker_mut().is_some_and(|picker| picker.settle(generation, outcome))
    }
}
