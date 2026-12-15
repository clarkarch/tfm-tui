//! A generic filtered choice list.
//!
//! ## States
//!
//! One [`ChoiceList<T>`] owns the items, the filter text, the visible item
//! indices, and the cursor. The owner keeps its own phase: a picker's
//! `Searching`, `Empty`, `Failed`, and retry live in [`crate::shell::picker`],
//! not here.
//!
//! ## Invariants
//!
//! - `visible` only names item indices, in item order.
//! - The cursor is an index into `visible`, or `None`.
//! - A filter change refills `visible` and drops the cursor.
//! - [`ChoiceList::window_start`] keeps the cursor on screen.

#![allow(unreachable_pub, reason = "the shell tree shares this list across its pickers")]

/// One item a [`ChoiceList`] can filter.
pub trait ChoiceItem {
    /// Whether the item matches one lowercase needle. An empty needle matches.
    fn matches(&self, needle: &str) -> bool;
}

/// The first visible row, so a cursor never scrolls out of a window.
#[must_use]
pub fn window_start(selected: Option<usize>, total: usize, rows: usize) -> usize {
    if rows == 0 || total <= rows {
        return 0;
    }
    selected.unwrap_or(0).saturating_sub(rows - 1).min(total - rows)
}

/// A filtered list with one cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceList<T> {
    items: Vec<T>,
    filter: String,
    visible: Vec<usize>,
    selected: Option<usize>,
}

impl<T: ChoiceItem> ChoiceList<T> {
    /// A list over `items` with no filter and no cursor.
    #[must_use]
    pub fn new(items: Vec<T>) -> Self {
        let mut list = Self { items, filter: String::new(), visible: Vec::new(), selected: None };
        list.refill();
        list
    }

    /// Every item, filtered out or not.
    #[must_use]
    pub fn items(&self) -> &[T] {
        &self.items
    }

    /// The filter text.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The visible items.
    pub fn visible(&self) -> impl Iterator<Item = &T> {
        self.visible.iter().filter_map(|index| self.items.get(*index))
    }

    /// The visible count.
    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    /// Replaces every item and drops the cursor.
    pub fn replace(&mut self, items: Vec<T>) {
        self.items = items;
        self.refill();
        self.selected = None;
    }

    /// Empties the list and drops the cursor.
    pub fn clear(&mut self) {
        self.items.clear();
        self.visible.clear();
        self.selected = None;
    }

    /// Replaces the filter and drops the cursor.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.refill();
        self.selected = None;
    }

    /// The cursor as an index into `visible`.
    #[must_use]
    pub const fn selected_visible(&self) -> Option<usize> {
        self.selected
    }

    /// The selected item.
    #[must_use]
    pub fn selected(&self) -> Option<&T> {
        self.items.get(*self.visible.get(self.selected?)?)
    }

    /// Whether a row is selected.
    #[must_use]
    pub const fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    /// Puts the cursor on one visible row.
    pub fn select(&mut self, visible: usize) {
        if visible < self.visible.len() {
            self.selected = Some(visible);
        }
    }

    /// Puts the cursor on one item, when the filter shows it.
    pub fn select_item(&mut self, item: usize) {
        if let Some(visible) = self.visible.iter().position(|index| *index == item) {
            self.selected = Some(visible);
        }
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

    fn refill(&mut self) {
        let needle = self.filter.to_lowercase();
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| needle.is_empty() || item.matches(&needle))
            .map(|(index, _)| index)
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::{ChoiceItem, ChoiceList};

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Word(&'static str);

    impl ChoiceItem for Word {
        fn matches(&self, needle: &str) -> bool {
            self.0.to_lowercase().contains(needle)
        }
    }

    fn list() -> ChoiceList<Word> {
        ChoiceList::new(vec![Word("alpha"), Word("beta"), Word("gamma")])
    }

    #[test]
    fn a_filter_refills_the_visible_indices() {
        let mut list = list();
        assert_eq!(list.visible().map(|word| word.0).collect::<Vec<_>>(), vec!["alpha", "beta", "gamma"]);
        list.set_filter("mm".to_owned());
        assert_eq!(list.visible().map(|word| word.0).collect::<Vec<_>>(), vec!["gamma"], "the filter keeps item order");
    }

    #[test]
    fn a_filter_change_drops_the_cursor() {
        let mut list = list();
        list.move_cursor(true);
        assert!(list.has_selection());
        list.set_filter("b".to_owned());
        assert!(!list.has_selection());
    }

    #[test]
    fn the_cursor_is_always_a_visible_index() {
        let mut list = list();
        list.set_filter("b".to_owned());
        list.select(0);
        assert_eq!(list.selected().map(|word| word.0), Some("beta"));
        list.select(9);
        assert_eq!(list.selected_visible(), Some(0), "an out-of-range click changes nothing");
        list.move_cursor(true);
        assert_eq!(list.selected_visible(), Some(0), "it clamps to the visible length");
    }

    #[test]
    fn the_window_keeps_the_cursor_on_screen() {
        let items: Vec<Word> = (0..30).map(|index| Word(Box::leak(format!("w{index}").into_boxed_str()))).collect();
        let mut list = ChoiceList::new(items);
        for _ in 0..20 {
            list.move_cursor(true);
        }
        let start = super::window_start(list.selected_visible(), list.visible_len(), 10);
        let selected = list.selected_visible().expect("cursor");
        assert!(selected >= start && selected < start + 10, "{selected} not in {start}..{}", start + 10);
        assert_eq!(super::window_start(None, 3, 40), 0, "a list shorter than the window starts at zero");
    }

    #[test]
    fn an_empty_filter_matches_everything() {
        let list = list();
        assert_eq!(list.visible_len(), 3);
    }
}
