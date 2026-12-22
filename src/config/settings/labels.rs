//! Row matching, value cycling, and theme labels for the Settings model.
//!
//! These are the pure helpers that carry no state: they format a row value,
//! step a choice index, and find the query ranges a row should tint. They live
//! apart from the row table so `settings.rs` stays inside its size budget.

use super::{SettingDirection, SettingsAdjustment, SettingsModel, SettingsRow};
use crate::config::writer::ConfigChange;
use crate::theme::{ThemeMode, ThemeName, builtin_themes};
use std::ops::Range;

pub(super) fn row_matches(row: &SettingsRow, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    !match_ranges(&row.label, query).is_empty()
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

/// Put every On/Off row before numeric and choice rows inside the categories
/// where toggles read best first.
///
/// The schema order still drives `config.example.toml`, so this reorders the
/// collected rows only. Each category arrives as one contiguous run; the sort
/// is stable inside the two groups, so every other row keeps its schema order.
pub(super) fn toggles_first(rows: &[SettingsRow]) -> Vec<SettingsRow> {
    use crate::config::schema::SettingsCategory;

    const TOGGLES_FIRST: [SettingsCategory; 4] =
        [SettingsCategory::Sidebar, SettingsCategory::Preview, SettingsCategory::Terminal, SettingsCategory::StatusBar];
    let mut ordered = Vec::with_capacity(rows.len());
    let mut rest = rows;
    while let Some((first, tail)) = rest.split_first() {
        let run = tail.iter().take_while(|row| row.category == first.category).count() + 1;
        let (group, remaining) = rest.split_at(run);
        if TOGGLES_FIRST.contains(&first.category) {
            ordered.extend(group.iter().filter(|row| row.toggle).cloned());
            ordered.extend(group.iter().filter(|row| !row.toggle).cloned());
        } else {
            ordered.extend_from_slice(group);
        }
        rest = remaining;
    }
    ordered
}

/// The On/Off label for one boolean row.
pub(crate) fn on_off(enabled: bool) -> String {
    if enabled { "On".to_owned() } else { "Off".to_owned() }
}

/// Step one bounded size, wrapping at both ends.
pub(crate) fn step_size(current: u16, range: (u16, u16), step: u16, direction: SettingDirection) -> u16 {
    match direction {
        SettingDirection::Previous => {
            if current <= range.0 {
                range.1
            } else {
                current.saturating_sub(step).max(range.0)
            }
        }
        SettingDirection::Next => {
            if current >= range.1 {
                range.0
            } else {
                current.saturating_add(step).min(range.1)
            }
        }
    }
}

/// Cycle one choice setting through its ordered choices, wrapping at the ends.
pub(crate) fn choice_adjustment<T: Copy + PartialEq>(
    model: &SettingsModel,
    choices: &[T],
    current: T,
    direction: SettingDirection,
    change: fn(T) -> ConfigChange,
) -> Option<SettingsAdjustment> {
    let current_index = choices.iter().position(|choice| *choice == current)?;
    let next_index = next_index(current_index, choices.len(), direction)?;
    let value = *choices.get(next_index)?;
    Some(SettingsAdjustment { settings: model.settings.clone(), change: change(value) })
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

    #[test]
    fn toggles_lead_only_the_named_categories_and_keep_their_order() {
        use super::toggles_first;
        use crate::config::schema::SettingsCategory;
        use crate::config::settings::{SettingsRow, SettingsRowId};

        let row = |id, category, toggle| SettingsRow {
            id,
            category,
            label: String::new(),
            help: "",
            tradeoff: None,
            value: String::new(),
            toggle,
        };
        let rows = vec![
            row(SettingsRowId::ShowRecent, SettingsCategory::Sidebar, true),
            row(SettingsRowId::SidebarWidth, SettingsCategory::Sidebar, false),
            row(SettingsRowId::ShowStarred, SettingsCategory::Sidebar, true),
            row(SettingsRowId::ThemeName, SettingsCategory::Appearance, false),
            row(SettingsRowId::PreviewWidth, SettingsCategory::Preview, false),
            row(SettingsRowId::PreviewEnabled, SettingsCategory::Preview, true),
        ];

        let ids: Vec<SettingsRowId> = toggles_first(&rows).iter().map(|row| row.id).collect();

        assert_eq!(
            ids,
            vec![
                SettingsRowId::ShowRecent,
                SettingsRowId::ShowStarred,
                SettingsRowId::SidebarWidth,
                SettingsRowId::ThemeName,
                SettingsRowId::PreviewEnabled,
                SettingsRowId::PreviewWidth,
            ]
        );
    }
}
