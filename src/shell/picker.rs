//! The Open With picker state.
//!
//! Owned by the dialog layer through [`crate::shell::dialog::DialogKind::Picker`]
//! and settled by the runtime's one picker worker.
//!
//! ## States
//!
//! [`PickerPhase`] is `Searching`, `Ready`, `Empty`, or `Failed(reason)`. A
//! settle carries the dialog generation; a stale generation changes nothing.
//!
//! ## Invariants
//!
//! - `Ready` implies a non-empty choice list.
//! - `visible` only names choice indices.
//! - `selected` is an index into `visible`, or `None`.
//! - A filter change drops the cursor.
//! - `Empty` and `Failed` carry no choices and no cursor.

#![allow(unreachable_pub, reason = "the dialog and runtime reach these through the shell tree")]

use crate::desktop::apps::AppChoice;
use std::path::PathBuf;

/// What a generation's discovery produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerOutcome {
    /// The handlers, default first.
    Apps(Vec<AppChoice>),
    /// Discovery failed with a reason.
    Failed(String),
}

/// The discovery phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerPhase {
    /// Discovery is running.
    Searching,
    /// A non-empty handler list is ready.
    Ready,
    /// No handler is registered.
    Empty,
    /// Discovery failed; a Retry row stays.
    Failed(String),
}

/// One picker for one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picker {
    target: PathBuf,
    generation: u64,
    phase: PickerPhase,
    choices: Vec<AppChoice>,
    filter: String,
    visible: Vec<usize>,
    selected: Option<usize>,
}

impl Picker {
    /// Opens a picker in the searching phase.
    #[must_use]
    pub fn new(target: PathBuf, generation: u64) -> Self {
        Self {
            target,
            generation,
            phase: PickerPhase::Searching,
            choices: Vec::new(),
            filter: String::new(),
            visible: Vec::new(),
            selected: None,
        }
    }

    /// The target path.
    #[must_use]
    pub fn target(&self) -> &PathBuf {
        &self.target
    }

    /// The phase.
    #[must_use]
    pub const fn phase(&self) -> &PickerPhase {
        &self.phase
    }

    /// The filter text.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The visible choices.
    #[must_use]
    pub fn choices(&self) -> Vec<&AppChoice> {
        self.visible.iter().filter_map(|index| self.choices.get(*index)).collect()
    }

    /// The selected choice.
    #[must_use]
    pub fn selected(&self) -> Option<&AppChoice> {
        self.choice(self.selected?)
    }

    /// The selected visible index.
    #[must_use]
    pub const fn selected_visible(&self) -> Option<usize> {
        self.selected
    }

    /// Whether a row is selected.
    #[must_use]
    pub const fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    fn choice(&self, visible: usize) -> Option<&AppChoice> {
        self.choices.get(*self.visible.get(visible)?)
    }

    /// Settles one generation. Returns whether it applied.
    pub fn settle(&mut self, generation: u64, outcome: PickerOutcome) -> bool {
        if generation != self.generation {
            return false;
        }
        match outcome {
            PickerOutcome::Apps(choices) if choices.is_empty() => {
                self.phase = PickerPhase::Empty;
                self.choices.clear();
                self.visible.clear();
            }
            PickerOutcome::Apps(choices) => {
                self.phase = PickerPhase::Ready;
                self.choices = choices;
                self.refill();
            }
            PickerOutcome::Failed(reason) => {
                self.phase = PickerPhase::Failed(reason);
                self.choices.clear();
                self.visible.clear();
            }
        }
        // The first match takes the cursor so Enter and the highlight work
        // immediately; an empty list keeps no cursor.
        self.selected = (!self.visible.is_empty()).then_some(0);
        true
    }

    /// Stamps a new generation and moves back to `Searching` for a retry.
    /// Returns the new generation to stamp the job with.
    pub fn retry(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.phase = PickerPhase::Searching;
        self.choices.clear();
        self.visible.clear();
        self.selected = None;
        self.generation
    }

    /// Replaces the filter and drops the cursor.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.refill();
        self.selected = None;
    }

    fn refill(&mut self) {
        let needle = self.filter.to_lowercase();
        self.visible = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                needle.is_empty()
                    || choice.id.as_str().to_lowercase().contains(&needle)
                    || choice.name.to_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
    }

    /// Moves the cursor over the visible rows.
    pub fn move_cursor(&mut self, down: bool) {
        let len = self.visible.len();
        if len == 0 {
            self.selected = None;
            return;
        }
        self.selected = match self.selected {
            None => Some(if down { 0 } else { len - 1 }),
            Some(current) if down => Some((current + 1).min(len - 1)),
            Some(current) => Some(current.saturating_sub(1)),
        };
    }

    /// Selects one visible row by click.
    pub fn select(&mut self, visible: usize) {
        if visible < self.visible.len() {
            self.selected = Some(visible);
        }
    }
}

/// The archive format picker: the compiled writers, a cursor, and the paths
/// waiting to be compressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatPicker {
    choices: Vec<crate::fs::archive::write::CompressChoice>,
    selected: usize,
    sources: Vec<PathBuf>,
}

impl FormatPicker {
    /// Every format available now, with `default` selected when present.
    #[must_use]
    pub fn new(sources: Vec<PathBuf>, default: crate::fs::archive::write::CompressChoice) -> Self {
        let choices = crate::fs::archive::write::picker_choices();
        let selected = choices.iter().position(|choice| *choice == default).unwrap_or(0);
        Self { choices, selected, sources }
    }

    /// The formats on offer.
    #[must_use]
    pub fn choices(&self) -> &[crate::fs::archive::write::CompressChoice] {
        &self.choices
    }

    /// The highlighted format.
    #[must_use]
    pub fn selected_choice(&self) -> Option<crate::fs::archive::write::CompressChoice> {
        self.choices.get(self.selected).copied()
    }

    /// The paths waiting to be compressed.
    #[must_use]
    pub fn sources(&self) -> &[PathBuf] {
        &self.sources
    }

    /// Move the format cursor, clamped to the list.
    pub fn move_cursor(&mut self, down: bool) {
        if self.choices.is_empty() {
            return;
        }
        self.selected =
            if down { (self.selected + 1).min(self.choices.len() - 1) } else { self.selected.saturating_sub(1) };
    }
}

#[cfg(test)]
mod tests {
    use super::{FormatPicker, Picker, PickerOutcome, PickerPhase};
    use crate::desktop::apps::{AppChoice, AppId};
    use std::path::PathBuf;

    fn choice(id: &str) -> AppChoice {
        AppChoice {
            id: AppId::new(id),
            name: id.trim_end_matches(".desktop").to_owned(),
            file: PathBuf::from(format!("/apps/{id}")),
            default: false,
        }
    }

    fn picker() -> Picker {
        Picker::new(PathBuf::from("/tmp/a.txt"), 7)
    }

    #[test]
    fn a_settle_moves_each_phase() {
        let mut ready = picker();
        assert_eq!(ready.phase(), &PickerPhase::Searching);
        assert!(ready.settle(7, PickerOutcome::Apps(vec![choice("a.App.desktop")])));
        assert_eq!(ready.phase(), &PickerPhase::Ready);
        assert_eq!(ready.choices().len(), 1);
        assert_eq!(
            ready.selected().map(|choice| choice.id.as_str()),
            Some("a.App.desktop"),
            "the first handler takes the cursor on open"
        );

        let mut empty = picker();
        assert!(empty.settle(7, PickerOutcome::Apps(Vec::new())));
        assert_eq!(empty.phase(), &PickerPhase::Empty);

        let mut failed = picker();
        assert!(failed.settle(7, PickerOutcome::Failed("boom".to_owned())));
        assert_eq!(failed.phase(), &PickerPhase::Failed("boom".to_owned()));
        assert!(!failed.has_selection());
    }

    #[test]
    fn a_stale_generation_changes_nothing() {
        let mut picker = picker();
        assert!(picker.settle(7, PickerOutcome::Apps(vec![choice("a.App.desktop")])));
        assert!(!picker.settle(6, PickerOutcome::Apps(vec![choice("b.App.desktop")])));
        assert_eq!(picker.choices().len(), 1);
        assert_eq!(picker.choices().first().map(|choice| choice.id.as_str()), Some("a.App.desktop"));
    }

    #[test]
    fn a_filter_change_drops_the_cursor_and_filters() {
        let mut picker = picker();
        picker.settle(7, PickerOutcome::Apps(vec![choice("a.App.desktop"), choice("b.App.desktop")]));
        picker.move_cursor(true);
        assert!(picker.has_selection());
        picker.set_filter("b".to_owned());
        assert!(!picker.has_selection());
        assert_eq!(picker.choices().len(), 1);
    }

    #[test]
    fn movement_starts_from_the_first_row_and_clamps() {
        let mut picker = picker();
        picker.settle(7, PickerOutcome::Apps(vec![choice("a.App.desktop"), choice("b.App.desktop")]));
        assert_eq!(picker.selected().map(|choice| choice.id.as_str()), Some("a.App.desktop"));
        picker.move_cursor(true);
        assert_eq!(picker.selected().map(|choice| choice.id.as_str()), Some("b.App.desktop"));
        picker.move_cursor(true);
        assert_eq!(picker.selected().map(|choice| choice.id.as_str()), Some("b.App.desktop"));
        picker.move_cursor(false);
        assert_eq!(picker.selected().map(|choice| choice.id.as_str()), Some("a.App.desktop"));
    }

    #[test]
    fn the_format_picker_lists_exactly_the_compiled_writers() {
        use crate::fs::archive::ArchiveFormat;
        use crate::fs::archive::write::CompressChoice;
        let picker = FormatPicker::new(Vec::new(), CompressChoice::default_choice());
        assert!(picker.choices().contains(&CompressChoice::InProcess(ArchiveFormat::TarGz)));
        assert_eq!(picker.selected_choice(), Some(CompressChoice::InProcess(ArchiveFormat::TarGz)));
        let picker = FormatPicker::new(Vec::new(), CompressChoice::InProcess(ArchiveFormat::Zip));
        assert_eq!(picker.selected_choice(), Some(CompressChoice::InProcess(ArchiveFormat::Zip)));
        let mut picker = FormatPicker::new(Vec::new(), CompressChoice::default_choice());
        picker.move_cursor(false);
        assert_eq!(picker.selected_choice(), Some(CompressChoice::default_choice()), "the cursor clamps");
        picker.move_cursor(true);
        assert_eq!(picker.selected_choice(), Some(CompressChoice::InProcess(ArchiveFormat::Tar)));
    }

    #[test]
    fn a_retry_returns_to_searching_without_rows() {
        let mut picker = picker();
        picker.settle(7, PickerOutcome::Failed("nope".to_owned()));
        assert_eq!(picker.retry(), 8, "a retry stamps a new generation");
        assert_eq!(picker.phase(), &PickerPhase::Searching);
        assert!(!picker.settle(7, PickerOutcome::Apps(Vec::new())), "the old generation is stale");
        assert_eq!(picker.choices().len(), 0);
    }
}
