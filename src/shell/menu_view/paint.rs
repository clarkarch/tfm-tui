//! Entrance and exit paint for the menu rows.
//!
//! A document replacement enters the mounted rows, a closing phase exits them,
//! and a cursor move keeps the document key so it starts nothing. The row roots
//! are the only painted widgets; the scrim and panel background never are.

use super::{MenuPaint, MenuView};
use crate::shell::overlay_entrance::drive;
use crate::shell::state::{MenuView as MenuState, ShellEvent};
use opentui::prelude::View;

impl MenuView {
    /// Advance the menu's entrance or exit from the shell phase.
    pub(super) fn sync_animation(&mut self, state: &MenuState, paint: &MenuPaint<'_>) {
        let rows = self.item_roots(state);
        let document = self.document_key(state);
        let container = crate::shell::overlay_entrance::ContainerPaint {
            panel: Some(self.panel.clone()),
            scrim: paint.scrim_fades.then(|| self.scrim.clone()),
        };
        drive(
            &mut self.animation,
            &self.app,
            &self.proxy,
            paint.animation,
            paint.max_items,
            |token| ShellEvent::MenuExitSettled { token },
            paint.phase,
            rows,
            document,
            container,
        );
    }

    /// The row roots the current view paints, in top-to-bottom order.
    fn item_roots(&self, state: &MenuState) -> Vec<View> {
        match state {
            MenuState::Root { .. } => self.root_rows.iter().map(|row| row.root.clone()).collect(),
            MenuState::Settings { .. } => self.settings_rows.iter().map(|row| row.root.clone()).collect(),
            // Help and About are static text blocks with no per-row roots.
            MenuState::Help | MenuState::About => Vec::new(),
        }
    }

    /// The identity of the mounted document. A cursor move keeps it.
    fn document_key(&self, state: &MenuState) -> String {
        match state {
            MenuState::Root { .. } => "root".to_owned(),
            MenuState::Settings { category, .. } => format!("settings:{category:?}:{:?}", self.settings_order),
            MenuState::Help => "help".to_owned(),
            MenuState::About => "about".to_owned(),
        }
    }
}
