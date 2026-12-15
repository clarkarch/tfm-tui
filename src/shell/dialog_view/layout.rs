//! One dialog sizing owner.
//!
//! Every dialog body reports rows; this module turns the viewport, the
//! preferred body width, and the packed action bar into one panel rectangle.
//!
//! ## Invariants
//!
//! - The panel is `clamp(preferred, 20, viewport - 2)` wide, then capped to the
//!   viewport.
//! - The panel never exceeds the viewport in either axis.
//! - The action bar is packed from the panel's real content width.

use super::action_bar::{self, ActionLayout};
use crate::config::UiStyle;
use crate::shell::dialog::ActionRow;

/// The narrowest panel.
pub(crate) const MIN_WIDTH: u16 = 20;
/// The gap between action buttons.
const ACTION_GAP: u16 = 2;

/// The inputs one panel is solved from.
pub(crate) struct DialogSpec<'a> {
    /// The body's preferred width.
    pub preferred_width: u16,
    /// The body's rows, already measured at the content width.
    pub body_rows: u16,
    /// The action rows, empty when the body paints its own.
    pub action_rows: &'a [ActionRow],
    /// The interface style.
    pub ui_style: UiStyle,
}

/// The solved panel rectangle and its action layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DialogLayout {
    /// The panel width.
    pub width: u16,
    /// The panel height.
    pub height: u16,
    /// The panel's left cell.
    pub left: u16,
    /// The panel's top cell.
    pub top: u16,
    /// The packed action bar.
    pub action: ActionLayout,
    /// Whether the bar has any action.
    pub has_actions: bool,
    /// The row content width, inside the border and one cell of padding.
    pub available: u16,
    /// The border cells, zero for a solid style.
    pub border: u16,
}

/// The border cells one style draws.
pub(crate) const fn border(ui_style: UiStyle) -> u16 {
    match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    }
}

/// The panel width for one viewport and preferred body width.
pub(crate) fn width(viewport: (u16, u16), preferred: u16) -> u16 {
    let max = viewport.0.saturating_sub(2).max(MIN_WIDTH);
    preferred.clamp(MIN_WIDTH, max).min(viewport.0)
}

/// The row content width for one viewport and preferred body width.
pub(crate) fn available(viewport: (u16, u16), preferred: u16, ui_style: UiStyle) -> u16 {
    width(viewport, preferred).saturating_sub(border(ui_style)).saturating_sub(2)
}

/// Solves one panel.
pub(crate) fn solve(viewport: (u16, u16), spec: &DialogSpec<'_>) -> DialogLayout {
    let border = border(spec.ui_style);
    let width = width(viewport, spec.preferred_width);
    let available = width.saturating_sub(border).saturating_sub(2);
    let action = action_bar::pack(spec.action_rows, available, ACTION_GAP);
    let has_actions = !spec.action_rows.is_empty();
    let action_height = if has_actions { u16::try_from(action.visual_rows).unwrap_or(1).saturating_add(1) } else { 0 };
    let height = spec.body_rows.saturating_add(border).saturating_add(4).saturating_add(action_height).min(viewport.1);
    let left = viewport.0.saturating_sub(width) / 2;
    let top = viewport.1.saturating_sub(height) / 2;
    DialogLayout { width, height, left, top, action, has_actions, available, border }
}

#[cfg(test)]
mod tests {
    use super::{DialogSpec, available, border, solve, width};
    use crate::config::UiStyle;
    use crate::shell::dialog::Dialog;

    #[test]
    fn the_width_clamps_to_the_viewport() {
        assert_eq!(width((100, 30), 62), 62);
        assert_eq!(width((40, 12), 62), 38, "viewport - 2");
        assert_eq!(width((18, 12), 62), 18, "a tiny viewport still caps the panel");
        assert_eq!(width((100, 30), 4), 20, "the minimum width");
    }

    #[test]
    fn the_panel_never_exceeds_the_viewport() {
        for viewport in [(100_u16, 30_u16), (40, 12), (20, 5), (10, 3)] {
            let dialog =
                Dialog::confirm("Delete", "Permanent?", crate::shell::dialog::Consequence::Destructive, "Delete");
            let rows = dialog.action_rows();
            let solved = solve(
                viewport,
                &DialogSpec { preferred_width: 62, body_rows: 4, action_rows: &rows, ui_style: UiStyle::Outline },
            );
            assert!(solved.width <= viewport.0, "{solved:?}");
            assert!(solved.height <= viewport.1, "{solved:?}");
            assert!(solved.left.saturating_add(solved.width) <= viewport.0);
            assert!(solved.top.saturating_add(solved.height) <= viewport.1);
        }
    }

    #[test]
    fn a_solid_style_has_no_border_cells() {
        assert_eq!(border(UiStyle::Solid), 0);
        assert_eq!(border(UiStyle::Outline), 2);
        assert_eq!(available((100, 30), 62, UiStyle::Solid), 60);
        assert_eq!(available((100, 30), 62, UiStyle::Outline), 58);
    }

    #[test]
    fn the_action_height_grows_with_wrapped_rows() {
        let dialog = Dialog::conflict("a.txt", true);
        let rows = dialog.action_rows();
        let wide = solve(
            (100, 30),
            &DialogSpec { preferred_width: 62, body_rows: 1, action_rows: &rows, ui_style: UiStyle::Solid },
        );
        let narrow = solve(
            (40, 20),
            &DialogSpec { preferred_width: 62, body_rows: 1, action_rows: &rows, ui_style: UiStyle::Solid },
        );
        assert!(narrow.action.visual_rows >= wide.action.visual_rows);
        assert!(narrow.height >= wide.height.saturating_sub(2));
    }
}
