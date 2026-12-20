//! The dialog action bar: logical action rows packed into visual lines.
//!
//! ## Layout model
//!
//! A dialog exposes [`ActionRow`]s. A row is one logical line group with an
//! optional muted label. Every row is packed greedily into visual lines that
//! fit the panel, so an action label can never be painted outside it.
//!
//! ## Invariants
//!
//! - Every placed slot is inside the available width.
//! - The flat activation index follows the row order and never changes with
//!   the viewport width.
//! - Labeled rows share one label column, so their button groups line up.
//! - An unlabeled row is right aligned.

use super::super::option::{self, OptionState};
use super::super::runtime::RuntimeEvent;
use super::super::state::ShellEvent;
use crate::shell::dialog::{ActionItem, ActionRow};
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Alignment, App, AppProxy, Attributes, Color as OpenColor, Container, Edge, Length, Text, View, Widget,
};

/// One action placed at a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActionSlot {
    /// The flat activation index.
    pub flat: usize,
    /// The painted label.
    pub label: &'static str,
    /// The visual line this slot landed on.
    pub visual_row: usize,
    /// The column inside its visual line.
    pub column: usize,
    /// The left cell, relative to the bar's content.
    pub x: u16,
    /// The button width.
    pub width: u16,
}

/// One row label placed at the start of its first visual line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActionLabel {
    /// The visual line.
    pub visual_row: usize,
    /// The muted text.
    pub text: &'static str,
}

/// The packed bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActionLayout {
    /// Every slot in flat order.
    pub slots: Vec<ActionSlot>,
    /// Every painted row label.
    pub labels: Vec<ActionLabel>,
    /// The packed visual lines.
    pub visual_rows: usize,
    /// The shared label column, zero when it was dropped for room.
    pub label_column: u16,
}

/// The button width for one label: its cells plus two padding cells.
fn button_width(label: &str) -> u16 {
    u16::try_from(label.chars().count()).unwrap_or(u16::MAX).saturating_add(2)
}

/// The label column shared by every labeled row.
fn label_column(rows: &[ActionRow]) -> u16 {
    let widest = rows
        .iter()
        .filter_map(|row| row.label)
        .map(|label| u16::try_from(label.chars().count()).unwrap_or(u16::MAX))
        .max()
        .unwrap_or(0);
    if widest == 0 { 0 } else { widest.saturating_add(1) }
}

/// Packs rows into visual lines inside `available` cells.
///
/// A labeled row starts after the shared label column and shares its leftover
/// cells out as gaps. An unlabeled row is right aligned. The label column is
/// dropped when it would leave less room than the widest button needs, and a
/// button wider than its area is clamped so it can never paint past the bar.
pub(crate) fn pack(rows: &[ActionRow], available: u16, gap: u16) -> ActionLayout {
    let widest = rows
        .iter()
        .flat_map(|row| row.items.iter())
        .map(|item| button_width(item.label).min(available))
        .max()
        .unwrap_or(0);
    let shared = label_column(rows);
    let label_column = if shared > 0 && available.saturating_sub(shared) >= widest { shared } else { 0 };
    let mut slots = Vec::new();
    let mut labels = Vec::new();
    let mut visual_rows = 0_usize;
    let mut flat = 0_usize;
    for row in rows {
        if row.items.is_empty() {
            continue;
        }
        let row_label = row.label.filter(|_| label_column > 0);
        if let Some(text) = row_label {
            labels.push(ActionLabel { visual_row: visual_rows, text });
        }
        let area = available.saturating_sub(label_column);
        let mut line: Vec<ActionItem> = Vec::new();
        let mut line_width = 0_u16;
        let mut line_base = flat;
        let flush = |line: &mut Vec<ActionItem>, visual_row: usize, base: usize, slots: &mut Vec<ActionSlot>| {
            let count = u16::try_from(line.len()).unwrap_or(u16::MAX);
            if count == 0 {
                return;
            }
            let gaps = count.saturating_sub(1);
            let natural: u16 = line
                .iter()
                .map(|item| button_width(item.label).min(area))
                .fold(0_u16, u16::saturating_add)
                .saturating_add(gaps.saturating_mul(gap));
            let extra = area.saturating_sub(natural);
            let start = if row_label.is_some() { label_column } else { available.saturating_sub(natural) };
            let share = if row_label.is_some() && gaps > 0 { extra / gaps } else { 0 };
            let mut x = start;
            for (column, item) in line.iter().enumerate() {
                let width = button_width(item.label).min(area);
                slots.push(ActionSlot {
                    flat: base.saturating_add(column),
                    label: item.label,
                    visual_row,
                    column,
                    x,
                    width,
                });
                x = x.saturating_add(width).saturating_add(gap).saturating_add(share);
            }
            line.clear();
        };
        for item in &row.items {
            let width = button_width(item.label).min(area);
            let needed = if line.is_empty() { width } else { line_width.saturating_add(gap).saturating_add(width) };
            if !line.is_empty() && needed > area {
                flush(&mut line, visual_rows, line_base, &mut slots);
                visual_rows = visual_rows.saturating_add(1);
                line_width = 0;
                line_base = flat;
            }
            line_width = if line.is_empty() { width } else { line_width.saturating_add(gap).saturating_add(width) };
            line.push(*item);
            flat = flat.saturating_add(1);
        }
        flush(&mut line, visual_rows, line_base, &mut slots);
        visual_rows = visual_rows.saturating_add(1);
    }
    ActionLayout { slots, labels, visual_rows, label_column }
}

/// One mounted button.
struct MountedButton {
    flat: usize,
    text: Text,
}

/// The mounted action bar.
pub(crate) struct ActionBarView {
    root: View,
    rows: Vec<View>,
    buttons: Vec<MountedButton>,
    signature: Vec<String>,
}

impl ActionBarView {
    /// Builds the hidden bar.
    pub(crate) fn new(app: &App) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0));
        Self { root, rows: Vec::new(), buttons: Vec::new(), signature: Vec::new() }
    }

    /// The mounted root.
    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    /// Shows or hides the bar.
    pub(crate) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    /// Paints the bar surface.
    pub(crate) fn bg(&self, color: OpenColor) {
        self.root.bg(color);
        for row in &self.rows {
            row.bg(color);
        }
    }

    /// Repaints one packed bar.
    #[allow(
        clippy::too_many_arguments,
        reason = "one paint carries the layout, the cursor, the palette, and the click sink"
    )]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        layout: &ActionLayout,
        selected: usize,
        enabled: bool,
        resolved: &ResolvedTheme,
        surface: OpenColor,
        proxy: &AppProxy,
    ) {
        let signature: Vec<String> = layout
            .slots
            .iter()
            .map(|slot| {
                format!("{}:{}:{}:{}:{}:{}", slot.flat, slot.visual_row, slot.column, slot.x, slot.width, slot.label)
            })
            .chain(layout.labels.iter().map(|label| format!("L{}:{}", label.visual_row, label.text)))
            // The cursor only recolors mounted buttons; keeping it out of the
            // signature means a hover never replaces the widget under the pointer.
            .collect();
        if signature != self.signature {
            self.signature = signature;
            self.root.clear();
            self.rows.clear();
            self.buttons.clear();
            let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
            for visual_row in 0..layout.visual_rows {
                let row = View::new(app).row().width(Length::Percent(100.0)).height(1).padding_edge(Edge::Left, 1);
                let mut cursor = 0_u16;
                if let Some(label) = layout.labels.iter().find(|label| label.visual_row == visual_row) {
                    row.add(
                        &Text::new(app, label.text).height(1).width(layout.label_column).selectable(false).fg(muted),
                    );
                    cursor = layout.label_column;
                }
                for slot in layout.slots.iter().filter(|slot| slot.visual_row == visual_row) {
                    if slot.x > cursor {
                        row.add(&View::new(app).width(slot.x.saturating_sub(cursor)).height(1));
                    }
                    let text = Text::new(app, slot.label)
                        .height(1)
                        .width(slot.width)
                        .align(Alignment::Center)
                        .truncate(true)
                        .selectable(false);
                    let click = proxy.clone();
                    let index = slot.flat;
                    text.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::DialogActivate(index));
                    });
                    let hover = proxy.clone();
                    text.on_hover(move |_, hovered| {
                        if hovered {
                            let _ = hover.send(RuntimeEvent::State(ShellEvent::ActionHover(index)));
                        }
                    });
                    row.add(&text);
                    self.buttons.push(MountedButton { flat: slot.flat, text });
                    cursor = slot.x.saturating_add(slot.width);
                }
                row.bg(surface);
                self.root.add(&row);
                self.rows.push(row);
            }
        }
        for button in &self.buttons {
            let state = if !enabled && button.flat != 0 {
                OptionState::Disabled
            } else if button.flat == selected {
                OptionState::Selected
            } else {
                OptionState::Resting
            };
            let paint = option::paint_action(state, resolved, surface);
            button.text.fg(paint.foreground).bg(paint.background).mouse_pointer(paint.pointer);
            // `attributes` replaces the set: `dim()` alone only ever adds, so a
            // button that becomes enabled would stay dim.
            button.text.attributes(if paint.dim { Attributes::DIM } else { Attributes::NONE });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pack;
    use crate::shell::dialog::{ActionId, ActionItem, ActionRow};

    fn row(labels: &[&'static str]) -> ActionRow {
        ActionRow::plain(labels.iter().map(|label| ActionItem::new(label, ActionId::Cancel)).collect())
    }

    #[test]
    fn every_packed_row_fits_at_every_width() {
        let sets: [&[&'static str]; 4] = [
            &["Cancel", "Confirm"],
            &["Replace", "Keep Both", "Skip"],
            &["Test", "Save", "Delete", "Cancel"],
            &["Replace", "Keep Both", "Skip", "Replace", "Keep Both", "Skip"],
        ];
        for labels in sets {
            for width in [40_u16, 62, 100] {
                let layout = pack(&[row(labels)], width, 2);
                for slot in &layout.slots {
                    assert!(slot.x.saturating_add(slot.width) <= width, "{} overflows {width}: {slot:?}", slot.label);
                }
                assert_eq!(
                    layout.slots.iter().map(|slot| slot.flat).collect::<Vec<_>>(),
                    (0..labels.len()).collect::<Vec<_>>(),
                    "the flat order never changes"
                );
            }
        }
    }

    #[test]
    fn labeled_conflict_rows_share_one_label_column() {
        let dialog = crate::shell::dialog::Dialog::conflict("a.txt", true);
        let rows = dialog.action_rows();
        let layout = pack(&rows, 58, 2);
        let first_columns: Vec<u16> = layout.slots.iter().filter(|slot| slot.column == 0).map(|slot| slot.x).collect();
        assert_eq!(first_columns.len(), 2);
        assert_eq!(first_columns[0], first_columns[1], "both button groups start at the same cell");
        assert!(layout.label_column > 0);
    }

    #[test]
    fn a_tiny_bar_drops_the_label_column_and_clamps_every_button() {
        let dialog = crate::shell::dialog::Dialog::conflict("a.txt", true);
        let rows = dialog.action_rows();
        for available in [20_u16, 18, 10, 8] {
            let layout = pack(&rows, available, 2);
            for slot in &layout.slots {
                assert!(slot.x.saturating_add(slot.width) <= available, "{available}: {slot:?}");
            }
            assert_eq!(
                layout.slots.iter().map(|slot| slot.flat).collect::<Vec<_>>(),
                (0..6).collect::<Vec<_>>(),
                "the flat order survives at {available}"
            );
        }
        let tiny = pack(&rows, 18, 2);
        assert_eq!(tiny.label_column, 0, "the label column yields to the buttons");
        assert_eq!(tiny.labels.len(), 0, "a dropped label column paints no label");
    }

    #[test]
    fn the_second_conflict_row_activates_the_all_choices() {
        use crate::shell::dialog::{ConflictChoice, Dialog, Move};
        let mut dialog = Dialog::conflict("a.txt", true);
        // A conflict starts on Keep Both; walk the cursor home first.
        dialog.move_selection(Move::Left);
        assert_eq!(dialog.selected(), 0);
        let mut answers = vec![dialog.conflict_choice()];
        for direction in [Move::Right, Move::Right, Move::Down, Move::Left, Move::Left] {
            dialog.move_selection(direction);
            answers.push(dialog.conflict_choice());
        }
        assert_eq!(
            answers,
            vec![
                Some(ConflictChoice::Replace),
                Some(ConflictChoice::KeepBoth),
                Some(ConflictChoice::Skip),
                Some(ConflictChoice::SkipAll),
                Some(ConflictChoice::KeepBothAll),
                Some(ConflictChoice::ReplaceAll),
            ]
        );
    }
}
