//! Entrance and exit paint for the menu container.
//!
//! A document replacement enters the panel and its fill scrim, a closing phase
//! exits them, and a cursor move keeps the document key so it starts nothing.
//! The inside rows never animate.

use super::{MenuPaint, MenuView};
use crate::shell::overlay_entrance::drive;
use crate::shell::state::{MenuView as MenuState, ShellEvent};

impl MenuView {
    /// Advance the menu's entrance or exit from the shell phase.
    pub(super) fn sync_animation(&mut self, state: &MenuState, paint: &MenuPaint<'_>) {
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
            document,
            container,
        );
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
