//! The Open With picker and the archive format picker.
//!
//! Both are a [`ChoiceList`] plus their own domain: the picker adds the target,
//! the discovery generation, the phase, and retry; the format picker adds the
//! source paths.
//!
//! Owned by the dialog layer through [`crate::shell::dialog::DialogKind`] and
//! settled by the runtime's one picker worker.
//!
//! ## States
//!
//! [`PickerPhase`] is `Searching`, `Ready`, `Empty`, or `Failed(reason)`. A
//! settle carries the dialog generation; a stale generation changes nothing.
//!
//! ## Invariants
//!
//! - `Ready` implies a non-empty choice list.
//! - The shared list keeps its own invariants: the cursor is a visible index,
//!   and a filter change drops it.
//! - `Empty` and `Failed` carry no choices and no cursor.

#![allow(unreachable_pub, reason = "the dialog and runtime reach these through the shell tree")]

use crate::desktop::apps::AppChoice;
use crate::shell::choice::{ChoiceItem, ChoiceList};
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

impl ChoiceItem for AppChoice {
    fn matches(&self, needle: &str) -> bool {
        self.id.as_str().to_lowercase().contains(needle) || self.name.to_lowercase().contains(needle)
    }
}

/// One picker for one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picker {
    target: PathBuf,
    generation: u64,
    phase: PickerPhase,
    list: ChoiceList<AppChoice>,
}

impl Picker {
    /// Opens a picker in the searching phase.
    #[must_use]
    pub fn new(target: PathBuf, generation: u64) -> Self {
        Self { target, generation, phase: PickerPhase::Searching, list: ChoiceList::new(Vec::new()) }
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
        self.list.filter()
    }

    /// The visible choices.
    #[must_use]
    pub fn choices(&self) -> Vec<&AppChoice> {
        self.list.visible().collect()
    }

    /// The selected choice.
    #[must_use]
    pub fn selected(&self) -> Option<&AppChoice> {
        self.list.selected()
    }

    /// The selected visible index.
    #[must_use]
    pub const fn selected_visible(&self) -> Option<usize> {
        self.list.selected_visible()
    }

    /// Whether a row is selected.
    #[must_use]
    pub const fn has_selection(&self) -> bool {
        self.list.has_selection()
    }

    /// Settles one generation. Returns whether it applied.
    pub fn settle(&mut self, generation: u64, outcome: PickerOutcome) -> bool {
        if generation != self.generation {
            return false;
        }
        match outcome {
            PickerOutcome::Apps(choices) if choices.is_empty() => {
                self.phase = PickerPhase::Empty;
                self.list.clear();
            }
            PickerOutcome::Apps(choices) => {
                self.phase = PickerPhase::Ready;
                // The first handler takes the cursor so Enter and the
                // highlight work immediately.
                self.list.replace(choices);
            }
            PickerOutcome::Failed(reason) => {
                self.phase = PickerPhase::Failed(reason);
                self.list.clear();
            }
        }
        true
    }

    /// Moves back to `Searching` under a generation from the runtime's one
    /// counter, so a retry can never reuse the generation of the next open.
    pub fn retry(&mut self, generation: u64) {
        self.generation = generation;
        self.phase = PickerPhase::Searching;
        self.list.clear();
    }

    /// Replaces the filter and highlights the first match.
    pub fn set_filter(&mut self, filter: String) {
        self.list.set_filter(filter);
    }

    /// Moves the cursor over the visible rows.
    pub fn move_cursor(&mut self, down: bool) {
        self.list.move_cursor(down);
    }

    /// Moves the cursor one window at a time.
    pub fn move_page(&mut self, down: bool) {
        self.list.move_page(down);
    }

    /// Selects one visible row by click.
    pub fn select(&mut self, visible: usize) {
        self.list.select(visible);
    }
}

impl ChoiceItem for crate::fs::archive::write::CompressChoice {
    fn matches(&self, needle: &str) -> bool {
        self.label().to_lowercase().contains(needle) || self.extension().to_lowercase().contains(needle)
    }
}

/// The archive format picker: the compiled writers, a cursor, and the paths
/// waiting to be compressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatPicker {
    list: ChoiceList<crate::fs::archive::write::CompressChoice>,
    sources: Vec<PathBuf>,
}

impl FormatPicker {
    /// Every format available now, with `default` selected when present.
    #[must_use]
    pub fn new(sources: Vec<PathBuf>, default: crate::fs::archive::write::CompressChoice) -> Self {
        let choices = crate::fs::archive::write::picker_choices();
        let mut list = ChoiceList::new(choices);
        if let Some(index) = list.items().iter().position(|choice| *choice == default) {
            list.select_item(index);
        }
        Self { list, sources }
    }

    /// The filter text.
    #[must_use]
    pub fn filter(&self) -> &str {
        self.list.filter()
    }

    /// The visible formats.
    pub fn choices(&self) -> impl Iterator<Item = &crate::fs::archive::write::CompressChoice> {
        self.list.visible()
    }

    /// The highlighted format.
    #[must_use]
    pub fn selected_choice(&self) -> Option<crate::fs::archive::write::CompressChoice> {
        self.list.selected().copied()
    }

    /// The highlighted visible index.
    #[must_use]
    pub const fn selected_visible(&self) -> Option<usize> {
        self.list.selected_visible()
    }

    /// Whether a row is selected.
    #[must_use]
    pub const fn has_selection(&self) -> bool {
        self.list.has_selection()
    }

    /// The paths waiting to be compressed.
    #[must_use]
    pub fn sources(&self) -> &[PathBuf] {
        &self.sources
    }

    /// Replaces the filter and highlights the first match.
    pub fn set_filter(&mut self, filter: String) {
        self.list.set_filter(filter);
    }

    /// Move the format cursor, clamped to the list.
    pub fn move_cursor(&mut self, down: bool) {
        self.list.move_cursor(down);
    }

    /// Move the format cursor one window at a time.
    pub fn move_page(&mut self, down: bool) {
        self.list.move_page(down);
    }

    /// Selects one visible row by click.
    pub fn select(&mut self, visible: usize) {
        self.list.select(visible);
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
    fn a_filter_change_highlights_the_first_match_and_filters() {
        let mut picker = picker();
        picker.settle(7, PickerOutcome::Apps(vec![choice("a.App.desktop"), choice("b.App.desktop")]));
        picker.move_cursor(true);
        assert!(picker.has_selection());
        picker.set_filter("b".to_owned());
        assert_eq!(picker.choices().len(), 1);
        assert_eq!(
            picker.selected().map(|choice| choice.id.as_str()),
            Some("b.App.desktop"),
            "the first match takes the cursor"
        );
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
        assert!(picker.choices().any(|choice| *choice == CompressChoice::InProcess(ArchiveFormat::TarGz)));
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
    fn the_format_filter_matches_label_and_extension() {
        let mut picker = FormatPicker::new(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        picker.set_filter("zip".to_owned());
        let labels: Vec<&str> = picker.choices().map(|choice| choice.label()).collect();
        assert!(labels.iter().any(|label| label.eq_ignore_ascii_case("Zip")), "{labels:?}");
        picker.set_filter("tar.gz".to_owned());
        let extensions: Vec<&str> = picker.choices().map(|choice| choice.extension()).collect();
        assert!(extensions.contains(&"tar.gz"), "{extensions:?}");
    }

    #[test]
    fn a_retry_returns_to_searching_without_rows() {
        let mut picker = picker();
        picker.settle(7, PickerOutcome::Failed("nope".to_owned()));
        picker.retry(8);
        assert_eq!(picker.phase(), &PickerPhase::Searching);
        assert!(!picker.settle(7, PickerOutcome::Apps(Vec::new())), "the old generation is stale");
        assert!(picker.settle(8, PickerOutcome::Apps(Vec::new())), "the retry generation settles");
        assert_eq!(picker.choices().len(), 0);
    }
    #[test]
    fn a_ready_picker_with_a_filter_that_hides_every_row_has_no_selection() {
        let mut picker = picker();
        picker.settle(7, PickerOutcome::Apps(vec![choice("a.App.desktop")]));
        picker.set_filter("zzz".to_owned());
        assert_eq!(picker.phase(), &PickerPhase::Ready);
        assert_eq!(picker.choices().len(), 0);
        assert!(!picker.has_selection());
        assert_eq!(picker.selected_visible(), None);
    }

    #[test]
    fn the_format_picker_reports_whether_a_visible_row_is_selected() {
        let mut picker = FormatPicker::new(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        assert!(picker.has_selection());
        picker.set_filter("no-such-format".to_owned());
        assert!(!picker.has_selection());
    }
}
