//! Row matching, value cycling, and theme labels for the Settings model.
//!
//! These are the pure helpers that carry no state: they format a row value,
//! step a choice index, and find the query ranges a row should tint. They live
//! apart from the row table so `settings.rs` stays inside its size budget.

use super::{SettingDirection, SettingsAdjustment, SettingsModel, SettingsRow, SettingsRowId};
use crate::config::schema::SettingsCategory;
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

/// The visible categories in presentation order.
///
/// Advanced closes the column as the maintenance drawer, after Fun and
/// Animations, so everyday controls come first.
pub(super) fn categories() -> Vec<SettingsCategory> {
    let mut categories = Vec::new();
    for spec in crate::config::schema::visible_specs() {
        if !categories.contains(&spec.category) {
            categories.push(spec.category);
        }
    }
    categories.retain(|category| *category != SettingsCategory::Advanced);
    categories.push(SettingsCategory::Advanced);
    categories
}

/// One collected row plus the row its gate depends on, when that parent is
/// also a schema row.
pub(super) struct GatedRow {
    pub(super) row: SettingsRow,
    pub(super) parent: Option<SettingsRowId>,
}

/// Put rows in category presentation order and keep every gated child below
/// its parent.
///
/// Toggles lead the categories where that reads best, but a child never jumps
/// ahead of the row that gates it. Rows whose parent was filtered out stay in
/// their original relative order.
pub(super) fn order_rows(entries: Vec<GatedRow>, order: &[SettingsCategory]) -> Vec<SettingsRow> {
    let mut buckets: Vec<Vec<GatedRow>> = order.iter().map(|_| Vec::new()).collect();
    for entry in entries {
        if let Some(index) = order.iter().position(|category| *category == entry.row.category)
            && let Some(bucket) = buckets.get_mut(index)
        {
            bucket.push(entry);
        }
    }
    let mut ordered = Vec::new();
    for (category, bucket) in order.iter().zip(buckets) {
        ordered.extend(order_category(bucket, *category));
    }
    ordered
}

fn order_category(mut remaining: Vec<GatedRow>, category: SettingsCategory) -> Vec<SettingsRow> {
    use crate::config::schema::SettingsCategory;

    const TOGGLES_FIRST: [SettingsCategory; 4] =
        [SettingsCategory::Sidebar, SettingsCategory::Preview, SettingsCategory::Terminal, SettingsCategory::StatusBar];
    let toggles_first = TOGGLES_FIRST.contains(&category);
    let mut ordered = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let ready = |entry: &GatedRow, remaining: &[GatedRow]| {
            entry.parent.is_none_or(|parent| remaining.iter().all(|other| other.row.id != parent))
        };
        let index = if toggles_first {
            remaining
                .iter()
                .position(|entry| entry.row.toggle && ready(entry, &remaining))
                .or_else(|| remaining.iter().position(|entry| ready(entry, &remaining)))
        } else {
            remaining.iter().position(|entry| ready(entry, &remaining))
        }
        .unwrap_or(0);
        let entry = remaining.remove(index);
        ordered.push(entry.row);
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
        use super::{GatedRow, order_rows};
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
        let entries = vec![
            GatedRow { row: row(SettingsRowId::ShowRecent, SettingsCategory::Sidebar, true), parent: None },
            GatedRow { row: row(SettingsRowId::SidebarWidth, SettingsCategory::Sidebar, false), parent: None },
            GatedRow { row: row(SettingsRowId::ShowStarred, SettingsCategory::Sidebar, true), parent: None },
            GatedRow { row: row(SettingsRowId::ThemeName, SettingsCategory::Appearance, false), parent: None },
            GatedRow { row: row(SettingsRowId::PreviewWidth, SettingsCategory::Preview, false), parent: None },
            GatedRow { row: row(SettingsRowId::PreviewEnabled, SettingsCategory::Preview, true), parent: None },
        ];
        let order = [SettingsCategory::Appearance, SettingsCategory::Sidebar, SettingsCategory::Preview];

        let ids: Vec<SettingsRowId> = order_rows(entries, &order).iter().map(|row| row.id).collect();

        assert_eq!(
            ids,
            vec![
                SettingsRowId::ThemeName,
                SettingsRowId::ShowRecent,
                SettingsRowId::ShowStarred,
                SettingsRowId::SidebarWidth,
                SettingsRowId::PreviewEnabled,
                SettingsRowId::PreviewWidth,
            ]
        );
    }

    #[test]
    fn a_gated_child_stays_below_its_parent_even_when_toggles_lead() {
        use super::{GatedRow, order_rows};
        use crate::config::schema::SettingsCategory;
        use crate::config::settings::{SettingsRow, SettingsRowId};

        let row = |id, toggle| SettingsRow {
            id,
            category: SettingsCategory::StatusBar,
            label: String::new(),
            help: "",
            tradeoff: None,
            value: String::new(),
            toggle,
        };
        let entries = vec![
            GatedRow { row: row(SettingsRowId::StatusEnabled, true), parent: None },
            GatedRow { row: row(SettingsRowId::StatusShowBreakdown, true), parent: Some(SettingsRowId::StatusCount) },
            GatedRow { row: row(SettingsRowId::StatusCount, false), parent: Some(SettingsRowId::StatusEnabled) },
        ];

        let ids: Vec<SettingsRowId> =
            order_rows(entries, &[SettingsCategory::StatusBar]).iter().map(|row| row.id).collect();

        let parent = ids.iter().position(|id| *id == SettingsRowId::StatusCount).expect("the count row");
        let child = ids.iter().position(|id| *id == SettingsRowId::StatusShowBreakdown).expect("the breakdown row");
        assert!(parent < child, "the gate parent leads its child: {ids:?}");
        assert_eq!(ids[0], SettingsRowId::StatusEnabled, "the master toggle still leads");
    }
}
