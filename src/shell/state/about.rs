//! About selection, hover, activation, and Credits Back transitions.
//!
//! ## States
//!
//! [`super::menu::AboutView`] is the tagged state: `Main` selects one
//! actionable [`super::menu::AboutRow`], and `Credits` selects one
//! [`super::menu::CreditRow`]. Section headings are not selectable rows.
//!
//! ## Events
//!
//! Keyboard moves wrap through selectable rows, hover selects one row,
//! activation opens a link, drills into Credits, or starts the update row,
//! and Back or Escape on Credits returns to the main page.
//!
//! ## Invariants
//!
//! - Opening About selects Credits.
//! - The Credits page opens on Back, and Back returns to the main page with
//!   Credits selected.
//! - Static main rows never enter the selection.

use super::{
    AboutMove, AboutRow, AboutView, CreditRow, GITHUB_URL, MenuView, ShellEffect, ShellMode, ShellState, WEBSITE_URL,
};

impl ShellState {
    /// Move the active About selection, wrapping through the selectable rows.
    pub(super) fn move_about(&mut self, movement: AboutMove) -> Vec<ShellEffect> {
        let ShellMode::Menu { view: MenuView::About { view }, .. } = &mut self.mode else {
            return Vec::new();
        };
        match view {
            AboutView::Main { selected } => {
                let current = AboutRow::ALL.iter().position(|row| row == selected);
                let next = match (current, movement) {
                    (None, AboutMove::Previous | AboutMove::Last) => AboutRow::ALL.len().saturating_sub(1),
                    (None, AboutMove::Next | AboutMove::First) | (Some(_), AboutMove::First) => 0,
                    (Some(index), AboutMove::Previous) => index.checked_sub(1).unwrap_or(AboutRow::ALL.len() - 1),
                    (Some(index), AboutMove::Next) => (index + 1) % AboutRow::ALL.len(),
                    (Some(_), AboutMove::Last) => AboutRow::ALL.len() - 1,
                };
                let Some(next) = AboutRow::ALL.get(next).copied() else {
                    return Vec::new();
                };
                if next == *selected {
                    return Vec::new();
                }
                *selected = next;
                vec![ShellEffect::MenuChanged]
            }
            AboutView::Credits { selected } => {
                let rows = CreditRow::ALL;
                let current = rows.iter().position(|row| row == selected);
                let next = match (current, movement) {
                    (None, AboutMove::Previous | AboutMove::Last) => rows.len().saturating_sub(1),
                    (None, AboutMove::Next | AboutMove::First) | (Some(_), AboutMove::First) => 0,
                    (Some(index), AboutMove::Previous) => index.checked_sub(1).unwrap_or(rows.len() - 1),
                    (Some(index), AboutMove::Next) => (index + 1) % rows.len(),
                    (Some(_), AboutMove::Last) => rows.len() - 1,
                };
                let Some(next) = rows.get(next).copied() else {
                    return Vec::new();
                };
                if next == *selected {
                    return Vec::new();
                }
                *selected = next;
                vec![ShellEffect::MenuChanged]
            }
        }
    }

    /// Return from the Credits detail page to the main page.
    pub(super) fn back_about(&mut self) -> Vec<ShellEffect> {
        let ShellMode::Menu { view: MenuView::About { view }, .. } = &mut self.mode else {
            return Vec::new();
        };
        if !matches!(view, AboutView::Credits { .. }) {
            return Vec::new();
        }
        *view = AboutView::Main { selected: AboutRow::Credits };
        vec![ShellEffect::MenuChanged]
    }

    /// Activate the selected About row with Enter.
    pub(super) fn activate_about(&mut self) -> Vec<ShellEffect> {
        let Some(view) = self.about_view() else {
            return Vec::new();
        };
        match view {
            AboutView::Main { selected } => self.activate_about_main(selected),
            AboutView::Credits { selected } => self.activate_credit_row(selected),
        }
    }

    /// Select and activate one main About row from a click.
    pub(super) fn activate_about_row(&mut self, row: AboutRow) -> Vec<ShellEffect> {
        let ShellMode::Menu { view: MenuView::About { view: AboutView::Main { selected } }, .. } = &mut self.mode
        else {
            return Vec::new();
        };
        *selected = row;
        self.activate_about_main(row)
    }

    /// Highlight one main About row under the pointer.
    pub(super) fn hover_about_row(&mut self, row: AboutRow) -> Vec<ShellEffect> {
        let ShellMode::Menu { view: MenuView::About { view: AboutView::Main { selected } }, .. } = &mut self.mode
        else {
            return Vec::new();
        };
        if *selected == row {
            return Vec::new();
        }
        *selected = row;
        vec![ShellEffect::MenuChanged]
    }

    /// Select and activate one Credits row from a click.
    pub(super) fn activate_credit_row(&mut self, row: CreditRow) -> Vec<ShellEffect> {
        if let ShellMode::Menu { view: MenuView::About { view: AboutView::Credits { selected } }, .. } = &mut self.mode
        {
            *selected = row;
        } else {
            return Vec::new();
        }
        self.activate_credit(row)
    }

    /// Highlight one Credits row under the pointer.
    pub(super) fn hover_credit_row(&mut self, row: CreditRow) -> Vec<ShellEffect> {
        let ShellMode::Menu { view: MenuView::About { view: AboutView::Credits { selected } }, .. } = &mut self.mode
        else {
            return Vec::new();
        };
        if *selected == row {
            return Vec::new();
        }
        *selected = row;
        vec![ShellEffect::MenuChanged]
    }

    fn about_view(&self) -> Option<AboutView> {
        match &self.mode {
            ShellMode::Menu { view: MenuView::About { view }, .. } => Some(*view),
            _ => None,
        }
    }

    fn activate_about_main(&mut self, row: AboutRow) -> Vec<ShellEffect> {
        match row {
            AboutRow::Credits => {
                if let ShellMode::Menu { view: MenuView::About { view }, .. } = &mut self.mode {
                    *view = AboutView::Credits { selected: CreditRow::Back };
                }
                vec![ShellEffect::MenuChanged]
            }
            AboutRow::Website => vec![ShellEffect::OpenUrl(WEBSITE_URL.to_owned())],
            AboutRow::GitHub => vec![ShellEffect::OpenUrl(GITHUB_URL.to_owned())],
            AboutRow::Update => self.activate_update_row(),
        }
    }

    fn activate_credit(&mut self, row: CreditRow) -> Vec<ShellEffect> {
        match row {
            CreditRow::Back => self.back_about(),
            _ => row.url().map_or_else(Vec::new, |url| vec![ShellEffect::OpenUrl(url.to_owned())]),
        }
    }
}
