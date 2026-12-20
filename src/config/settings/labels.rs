//! Row matching, value cycling, and theme labels for the Settings model.
//!
//! These are the pure helpers that carry no state: they format a row value,
//! step a choice index, and find the query ranges a row should tint. They live
//! apart from the row table so `settings.rs` stays inside its size budget.

use super::{SettingDirection, SettingsRow};
use crate::theme::{ThemeMode, ThemeName, builtin_themes};
use std::ops::Range;

pub(super) fn row_matches(row: &SettingsRow, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    !match_ranges(row.label, query).is_empty()
        || !match_ranges(row.help, query).is_empty()
        || !match_ranges(&row.value, query).is_empty()
}

/// The byte ranges of every non-overlapping, ASCII-case-insensitive query
/// occurrence in one text.
///
/// Only ASCII letters fold; every other character must match exactly. Ranges
/// stay on character boundaries, so a caller can tint the text without
/// re-slicing it.
pub(crate) fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = 0;
    while let Some(rest) = text.get(start..) {
        let Some(position) = rest.char_indices().find_map(|(offset, _)| {
            rest.get(offset..offset + query.len())
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(query))
                .then_some(offset)
        }) else {
            break;
        };
        let from = start + position;
        let to = from + query.len();
        if text.get(from..to).is_none() {
            start = from + 1;
            continue;
        }
        ranges.push(from..to);
        start = to;
    }
    ranges
}

/// Step one choice index, wrapping at both ends.
///
/// Returns `None` for an empty choice list, so a caller cannot index into it.
pub(super) fn next_index(current: usize, length: usize, direction: SettingDirection) -> Option<usize> {
    if length == 0 {
        return None;
    }
    match direction {
        SettingDirection::Previous => Some(current.checked_sub(1).unwrap_or(length - 1)),
        SettingDirection::Next => Some((current + 1) % length),
    }
}

pub(super) fn theme_label(name: &ThemeName) -> String {
    if name.is_system() {
        return "System".to_owned();
    }
    builtin_themes()
        .find(|theme| theme.slug == name.as_str())
        .map_or_else(|| name.as_str().to_owned(), |theme| theme.label.to_owned())
}

pub(super) fn mode_label(mode: ThemeMode) -> String {
    match mode {
        ThemeMode::Dark => "Dark".to_owned(),
        ThemeMode::Light => "Light".to_owned(),
        ThemeMode::System => "System".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::next_index;
    use crate::config::settings::SettingDirection;

    #[test]
    fn an_empty_choice_list_has_no_next_index() {
        assert_eq!(next_index(0, 0, SettingDirection::Next), None);
        assert_eq!(next_index(0, 0, SettingDirection::Previous), None);
    }

    #[test]
    fn stepping_wraps_at_both_ends() {
        assert_eq!(next_index(2, 3, SettingDirection::Next), Some(0));
        assert_eq!(next_index(0, 3, SettingDirection::Previous), Some(2));
        assert_eq!(next_index(1, 3, SettingDirection::Next), Some(2));
    }
}
