//! Pure row projection helpers for the right-click menu Settings page.
//!
//! The page owns row order and focus; these helpers derive labels, signatures,
//! arrow availability, and slot positions from the document and page.
//!
//! ## Invariants
//!
//! - A row signature changes when its index, entry identity, or label changes.
//! - Reorder arrows use the full entry count, not the filtered visible count.
//! - The insertion-slot row falls back to the raw slot outside the page.

use crate::config::context_menu::ContextMenuSettings;
use crate::shell::context_settings::{ContextPage, ContextRow, label_of as entry_label, label_of_choice};

/// The Extras labels.
pub(crate) const EXTRA_LABELS: [&str; 9] = [
    "Enable right-click menus",
    "Show icons",
    "Show shortcut hints",
    "Count items in labels",
    "Show item header",
    "Show Customize row",
    "Filter as you type",
    "Animate menu changes",
    "Animation length",
];

/// The On or Off value for one Extras row.
#[must_use]
pub(super) fn extra_value(index: u8, document: &ContextMenuSettings) -> String {
    let on = match index {
        0 => document.enabled(),
        1 => document.show_icons(),
        2 => document.show_shortcuts(),
        3 => document.label_counts(),
        4 => document.show_header(),
        5 => document.show_customize_row(),
        6 => document.type_ahead(),
        7 => document.animate_reorder(),
        _ => return format!("{} ms", document.reorder_ms()),
    };
    if on { "On".to_owned() } else { "Off".to_owned() }
}

/// The rendered content identity of one row, so a document edit rebuilds it.
#[must_use]
pub(super) fn row_signature(row: &ContextRow, document: &ContextMenuSettings, page: &ContextPage) -> String {
    match row {
        ContextRow::Entry { index, entry } => {
            format!("e:{index}:{entry:?}:{}", label_of(*entry, document))
        }
        ContextRow::Available(choice) => format!("a:{choice:?}:{}", label_of_choice(*choice, document)),
        ContextRow::Insert(choice) => format!("i:{choice:?}:{}", label_of_choice(*choice, document)),
        ContextRow::Extra(index) => format!("x:{index}:{}", extra_value(*index, document)),
        ContextRow::SubmenuLabel => {
            format!("l:{}", page.submenu_label(document).unwrap_or_default())
        }
        other => format!("{other:?}"),
    }
}

/// Whether an entry row's reorder arrow is enabled against the full entry list.
#[must_use]
pub(super) fn reorder_enabled(index: usize, entry_count: usize, up: bool) -> bool {
    if up { index > 0 } else { index.saturating_add(1) < entry_count }
}

/// The painted row index of one insertion slot. The open Add panel projects
/// its own slot row, so the panel and its ghost anchor there instead of the
/// Available title.
#[must_use]
pub(super) fn slot_row(page: &ContextPage, document: &ContextMenuSettings, slot: usize) -> u16 {
    let index = page.rows(document).iter().position(|row| *row == ContextRow::Slot(slot)).unwrap_or(slot);
    u16::try_from(index).unwrap_or(u16::MAX)
}

/// The label of one entry row.
#[must_use]
pub(super) fn label_of(entry: crate::config::MenuEntry, document: &ContextMenuSettings) -> String {
    entry_label(entry, document, DIVIDER_LABEL)
}

/// How the page paints a divider row between entry labels.
const DIVIDER_LABEL: &str = "──────── Divider ────────";
