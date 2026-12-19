//! The shell effect sink and its state-event entry points.

use super::super::{ShellEffect, ShellRuntime};
use crate::config::writer::ConfigChange;
use crate::shell::state::ShellEvent;
use opentui::prelude::{App, Cx};

impl ShellRuntime {
    pub(in crate::shell::runtime) fn apply_state_event(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        if matches!(event, ShellEvent::OpenPathEditor { .. } | ShellEvent::CancelPathEditor | ShellEvent::CloseToolbar)
        {
            self.resolve.invalidate();
        }
        if matches!(event, ShellEvent::ResetContextAll) {
            self.pending_dialog = Some(super::super::dialogs::DialogFollowup::ResetAllMenus);
        }
        let effects = self.state.transition(event);
        self.apply_shell_effects(cx, effects);
    }

    pub(in crate::shell::runtime) fn apply_shell_effects(&mut self, cx: &mut Cx<'_>, effects: Vec<ShellEffect>) {
        for effect in effects {
            match effect {
                ShellEffect::Quit => super::quit::quit(self, cx),
                ShellEffect::SettingChanged { settings, change } => {
                    self.apply_setting_change(cx, settings, &change, true);
                }
                ShellEffect::ResetSettings(changes) => self.reset_settings(cx, &changes),
                ShellEffect::ConfigChanged(change) => {
                    if matches!(change, ConfigChange::Binding { .. } | ConfigChange::KeymapPreset(_)) {
                        self.reload_bindings(cx.app());
                    }
                    self.save_config(&change);
                }
                other => self.apply_effect(cx.app(), other),
            }
        }
        self.capture_gate.sync(self.state.capture());
        self.gesture_gate.sync(self.dnd.owns_pointer());
        self.type_search_gate.sync(self.state.type_to_search());
        self.search_arrow_gate.sync(self.state.search_arrow_navigation());
    }

    pub(in crate::shell::runtime) fn apply_effect(&mut self, app: &App, effect: ShellEffect) {
        match effect {
            ShellEffect::Focus(target) => super::focus::focus(self, app, target),
            ShellEffect::ActivatePane(side) => super::focus::activate_pane(self, app, side),
            ShellEffect::ClearPaneSelection(side) => self.clear_pane_selection(app, side),
            ShellEffect::ContextMenuChanged => super::context::changed(self, app),
            ShellEffect::ContextMenuClosed => super::context::closed(self, app),
            ShellEffect::ContextPageChanged => super::menu::page_changed(self, app),
            ShellEffect::DialogChanged => super::dialog::changed(self, app),
            ShellEffect::InlineEditChanged => super::inline::changed(self, app),
            ShellEffect::InlineEditClosed => super::inline::closed(self, app),
            ShellEffect::InlineSubmitted { edit, target } => super::inline::submitted(self, app, &edit, target),
            ShellEffect::InlineCancelled { placeholder } => super::inline::cancelled(self, app, &placeholder),
            ShellEffect::DialogClosed => super::dialog::closed(self, app),
            ShellEffect::OpenCommandEditor(id) => super::dialog::open_command_editor(self, app, id),
            ShellEffect::OpenDialog(dialog) => super::dialog::open(self, app, dialog),
            ShellEffect::Layout => super::layout::apply(self, app),
            ShellEffect::TerminalVisibility(visible) => super::layout::terminal_visibility(self, app, visible),
            ShellEffect::Notice(notice) => super::notice::set(self, app, notice.as_ref()),
            ShellEffect::DebugOverlay { visible, corner } => super::overlay::apply(self, app, visible, corner),
            ShellEffect::MenuChanged => super::menu::changed(self, app),
            ShellEffect::ToolbarChanged => super::toolbar::changed(self, app),
            ShellEffect::SortChosen(mode) => super::files::sort_chosen(self, app, mode),
            ShellEffect::NavigatePath(location) => super::navigation::navigate(self, app, location),
            ShellEffect::ClearCache => super::settings::clear_cache(self, app),
            // ResetSettings and ConfigChanged are handled where the Cx is
            // available; they never reach this widget-only path.
            ShellEffect::ResetSettings(changes) => super::settings::reset(self, app, changes),
            ShellEffect::ConfigChanged(change) => super::settings::config_changed(self, app, change),
            ShellEffect::SettingChanged { settings, change } => {
                super::settings::setting_changed(self, app, settings, change);
            }
            ShellEffect::Quit => super::quit::deferred(self, app),
        }
    }
}
