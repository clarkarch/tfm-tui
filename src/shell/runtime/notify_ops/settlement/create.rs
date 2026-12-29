//! Create settlement: opening the pending placeholder's inline editor.

use super::super::super::ShellRuntime;
use crate::ops::{OpId, Outcome};
use crate::shell::inline_edit::InlineEdit;
use crate::shell::state::ShellEvent;
use crate::sys;
use opentui::prelude::App;
use std::path::Path;

impl ShellRuntime {
    #[allow(clippy::needless_pass_by_value, reason = "one settled outcome owns its message")]
    pub(super) fn create_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some(index) = self.pending_create.iter().position(|create| create.id == id) else {
            return;
        };
        let create = self.pending_create.remove(index);
        if !matches!(outcome, Outcome::Done) {
            crate::log::warn("ops", "could not create the item");
            self.push_error(app, "Couldn't create the item.");
            return;
        }
        let side =
            self.panes.iter().position(|pane| pane.pane_generation == create.pane_generation).and_then(|index| {
                match index {
                    0 => Some(crate::panes::layout::PaneSide::First),
                    1 => Some(crate::panes::layout::PaneSide::Second),
                    _ => None,
                }
            });
        let Some(side) = side else {
            self.delete_orphan_placeholder(app, &create.placeholder);
            return;
        };
        let visible = side == self.active_side() || self.layout.split_visible();
        let tab_index = self.pane(side).tabs.iter().position(|tab| tab.id() == create.tab_id);
        let in_location = tab_index.and_then(|index| self.pane(side).tabs.get(index)).is_some_and(|tab| {
            match tab.browser().location() {
                crate::fs::location::Location::Directory(directory) => directory == &create.location,
                _ => false,
            }
        });
        if !visible || !in_location {
            crate::log::warn("ops", "a create settled after its tab or location closed");
            self.delete_orphan_placeholder(app, &create.placeholder);
            return;
        }
        let Some(tab_index) = tab_index else {
            self.delete_orphan_placeholder(app, &create.placeholder);
            return;
        };
        let placeholder = create.placeholder.clone();
        let location = create.location.clone();
        let kind = create.kind;
        self.in_pane(app, side, false, |this| {
            if this.active_pane().tabs.active_index() != tab_index {
                this.select_tab(app, tab_index);
            }
            // The placeholder is new on disk, so the projection must read it
            // before the row can carry the editor.
            this.apply_browser_event(app, crate::browser::Event::Refresh);
            let edit = InlineEdit::create(
                location,
                kind,
                placeholder.clone(),
                placeholder.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            );
            for effect in this.state.transition(ShellEvent::OpenInlineEdit { edit, path: placeholder.clone() }) {
                this.apply_effect(app, effect);
            }
        });
    }

    /// Removes a placeholder whose original pane, tab, or folder is gone.
    fn delete_orphan_placeholder(&mut self, app: &App, placeholder: &Path) {
        if sys::stat::lstat(placeholder).is_err() {
            return;
        }
        let guard = sys::stat::lstat(placeholder).ok().map_or(crate::ops::Guard::None, |stat| {
            crate::ops::Guard::Same(crate::fs::identity::FileId::from_stat(&stat))
        });
        let mut job = crate::ops::DeleteJob::new(placeholder.to_path_buf());
        job.guard = guard;
        let _ = self.ops.submit(crate::ops::Job::Delete(job), crate::work::Priority::Visible(0));
        self.apply_browser_event(app, crate::browser::Event::Refresh);
    }
}
