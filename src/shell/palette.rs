//! The command palette: every core action as a ranked, filterable choice.
//!
//! ## States
//!
//! One [`Palette`] owns a [`ChoiceList`]: either no cursor, or a cursor on one
//! visible row. Its entries are fixed at open time, one per [`Action`] except
//! [`Action::Palette`] itself.
//!
//! ## Invariants
//!
//! - The cursor is always a visible index, or `None`.
//! - A filter change refills the visible rows and puts the cursor on the first
//!   match, or drops it when nothing matches.
//! - The list never contains [`Action::Palette`], so the palette cannot invoke
//!   itself.
//! - Shortcut hints are a snapshot of the binding table taken when the
//!   palette opens; the palette is modal, so no remap can happen under it.

#![allow(unreachable_pub, reason = "the dialog and runtime reach these through the shell tree")]

use crate::keys::action::Action;
use crate::keys::presets::BindingTable;
use crate::shell::choice::{ChoiceItem, ChoiceList};

/// Characters that begin a word for the ranking bonus.
const WORD_STARTS: [char; 6] = [' ', '-', '_', '.', ':', '/'];
/// Points for one matched character.
const MATCH: i64 = 10;
/// Extra points when a match continues the previous run.
const RUN: i64 = 15;
/// Extra points when a match starts a word.
const WORD_START: i64 = 20;
/// The field weights, best field wins.
const LABEL_WEIGHT: i64 = 40;
const COMMAND_WEIGHT: i64 = 30;
const HINT_WEIGHT: i64 = 20;
const HELP_WEIGHT: i64 = 10;

/// One action in the palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    action: Action,
    label: &'static str,
    command: &'static str,
    help: &'static str,
    hint: String,
}

impl PaletteItem {
    /// The action this row runs.
    #[must_use]
    pub const fn action(&self) -> Action {
        self.action
    }

    /// The painted label.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        self.label
    }

    /// The stable command name.
    #[must_use]
    pub const fn command(&self) -> &'static str {
        self.command
    }

    /// The short description.
    #[must_use]
    pub const fn help(&self) -> &'static str {
        self.help
    }

    /// The bound shortcuts, joined for the right column.
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

/// The palette and its one choice list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    list: ChoiceList<PaletteItem>,
}

impl Palette {
    /// Every core action except the palette itself, in presentation order.
    ///
    /// The first row takes the cursor, so Enter works as soon as it opens.
    #[must_use]
    pub fn new(table: &BindingTable) -> Self {
        let items = Action::all()
            .filter(|action| *action != Action::Palette)
            .map(|action| PaletteItem {
                action,
                label: action.label(),
                command: action.command_name(),
                help: action.help(),
                hint: table.get(action).join(" "),
            })
            .collect();
        let mut list = ChoiceList::new(items);
        if list.visible_len() > 0 {
            list.select(0);
        }
        Self { list }
    }

    /// The filter text.
    #[must_use]
    pub fn filter(&self) -> &str {
        self.list.filter()
    }

    /// The visible rows, best match first.
    pub fn visible(&self) -> impl Iterator<Item = &PaletteItem> {
        self.list.visible()
    }

    /// The visible count.
    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.list.visible_len()
    }

    /// The action under the cursor.
    #[must_use]
    pub fn selected_action(&self) -> Option<Action> {
        self.list.selected().map(PaletteItem::action)
    }

    /// The cursor as an index into the visible rows.
    #[must_use]
    pub const fn selected_visible(&self) -> Option<usize> {
        self.list.selected_visible()
    }

    /// Whether a row is selected.
    #[must_use]
    pub const fn has_selection(&self) -> bool {
        self.list.has_selection()
    }

    /// Replaces the filter with a ranked refill and highlights the first match.
    ///
    /// A filter with no match drops the cursor, so Enter runs nothing.
    pub fn set_filter(&mut self, filter: String) {
        self.list.set_filter_ranked(filter, rank);
        if self.list.visible_len() > 0 {
            self.list.select(0);
        }
    }

    /// Moves the cursor over the visible rows.
    pub fn move_cursor(&mut self, down: bool) {
        self.list.move_cursor(down);
    }

    /// Moves the cursor one window at a time, clamped.
    pub fn move_page(&mut self, down: bool) {
        self.list.move_page(down);
    }

    /// Selects one visible row by click.
    pub fn select(&mut self, visible: usize) {
        self.list.select(visible);
    }
}

impl ChoiceItem for PaletteItem {
    fn matches(&self, needle: &str) -> bool {
        rank(self, needle).is_some()
    }
}

/// Scores one item against one needle, or filters it out.
///
/// The needle matches as a subsequence of a single field. Consecutive runs and
/// word starts score higher, gaps score lower, and the best field plus its
/// weight is the item's score. An empty needle matches everything at zero.
fn rank(item: &PaletteItem, needle: &str) -> Option<i64> {
    let needle = needle.to_lowercase();
    if needle.is_empty() {
        return Some(0);
    }
    [
        (item.label, LABEL_WEIGHT),
        (item.command, COMMAND_WEIGHT),
        (item.hint.as_str(), HINT_WEIGHT),
        (item.help, HELP_WEIGHT),
    ]
    .into_iter()
    .filter_map(|(text, weight)| field_score(text, &needle).map(|score| score.saturating_add(weight)))
    .max()
}

/// The subsequence score of one field, or `None` when it does not match.
fn field_score(text: &str, needle: &str) -> Option<i64> {
    let hay: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0_i64;
    let mut from = 0_usize;
    let mut previous: Option<usize> = None;
    for wanted in needle.chars() {
        let offset = hay.get(from..)?.iter().position(|candidate| *candidate == wanted)?;
        let found = from.saturating_add(offset);
        score = score.saturating_add(MATCH);
        if previous.is_some_and(|index| index.saturating_add(1) == found) {
            score = score.saturating_add(RUN);
        }
        let word_start =
            found.checked_sub(1).and_then(|index| hay.get(index)).is_none_or(|previous| WORD_STARTS.contains(previous));
        if word_start {
            score = score.saturating_add(WORD_START);
        }
        if let Some(index) = previous {
            let gap = found.saturating_sub(index.saturating_add(1));
            score = score.saturating_sub(i64::try_from(gap).unwrap_or(i64::MAX));
        }
        previous = Some(found);
        from = found.saturating_add(1);
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::{Palette, PaletteItem, rank};
    use crate::keys::action::Action;
    use crate::keys::presets::BindingTable;
    use crate::shell::choice::ChoiceItem;

    fn palette_with_defaults() -> Palette {
        Palette::new(&BindingTable::defaults())
    }

    fn item(label: &'static str, command: &'static str, help: &'static str, hint: &str) -> PaletteItem {
        PaletteItem { action: Action::Copy, label, command, help, hint: hint.to_owned() }
    }

    #[test]
    fn every_action_except_the_palette_is_listed_in_order() {
        let palette = palette_with_defaults();
        let expected: Vec<Action> = Action::all().filter(|action| *action != Action::Palette).collect();
        let listed: Vec<Action> = palette.visible().map(PaletteItem::action).collect();
        assert_eq!(listed, expected);
        assert_eq!(palette.visible_len(), expected.len());
    }

    #[test]
    fn a_new_palette_highlights_the_first_row_and_movement_clamps() {
        let mut palette = palette_with_defaults();
        assert_eq!(palette.selected_visible(), Some(0), "the first row starts highlighted");
        palette.move_cursor(false);
        assert_eq!(palette.selected_visible(), Some(0), "up at the first row stays");
        palette.move_cursor(true);
        assert_eq!(palette.selected_visible(), Some(1));
    }

    #[test]
    fn a_filter_change_highlights_the_first_match_or_drops_the_cursor() {
        let mut palette = palette_with_defaults();
        palette.move_cursor(true);
        assert_eq!(palette.selected_visible(), Some(1));
        palette.set_filter("copy".to_owned());
        assert_eq!(palette.selected_visible(), Some(0), "the first match takes the cursor");
        palette.set_filter("zzzz-no-such-command".to_owned());
        assert!(!palette.has_selection(), "no match drops the cursor");
    }

    #[test]
    fn matching_is_case_insensitive_and_spans_every_field() {
        let row = item("Copy", "file.copy", "Copy the selected items.", "ctrl+c");
        assert!(row.matches("copy"), "label");
        assert!(row.matches("file.copy"), "command");
        assert!(row.matches("selected"), "help");
        assert!(row.matches("ctrl+c"), "hint");
        assert!(row.matches("COPY"), "the needle lowercases");
        assert!(!row.matches("xyz"), "a non-subsequence does not match");
        assert!(!row.matches("cypo"), "the order matters");
    }

    #[test]
    fn a_prefix_label_match_beats_a_scattered_one() {
        let prefix = item("copy", "", "", "");
        let scattered = item("xcxoxpxy", "", "", "");
        assert!(rank(&prefix, "copy") > rank(&scattered, "copy"));
    }

    #[test]
    fn a_label_match_beats_a_help_only_match() {
        let label = item("Copy", "", "", "");
        let help = item("Duplicate", "", "Copy items next to the originals.", "");
        assert!(rank(&label, "copy") > rank(&help, "copy"));
    }

    #[test]
    fn hints_follow_the_binding_table_and_unbound_actions_stay_empty() {
        let table = BindingTable::defaults();
        let palette = Palette::new(&table);
        let copy = palette.visible().find(|row| row.action() == Action::Copy).expect("copy is listed");
        assert_eq!(copy.hint(), table.get(Action::Copy).join(" "));
        assert_ne!(copy.hint(), "");
        let unbound = palette.visible().find(|row| row.action() == Action::Menu).expect("menu is listed");
        assert_eq!(unbound.hint(), "", "an unbound action has no hint");
    }

    #[test]
    fn select_clamps_to_the_visible_length() {
        let mut palette = palette_with_defaults();
        let len = palette.visible_len();
        palette.select(len.saturating_sub(1));
        assert_eq!(palette.selected_visible(), Some(len - 1));
        palette.select(len + 10);
        assert_eq!(palette.selected_visible(), Some(len - 1), "an out-of-range click changes nothing");
    }
}
