//! The shell effect sink and its state-event entry points.

use super::super::{ShellEffect, ShellRuntime};
use crate::shell::state::ShellEvent;
use opentui::prelude::{App, Cx};

impl ShellRuntime {
    pub(in crate::shell::runtime) fn apply_state_event(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        // Editing the draft supersedes any resolve stamped from the older text:
        // its late result would navigate and discard what the user typed next.
        if matches!(
            event,
            ShellEvent::OpenPathEditor { .. }
                | ShellEvent::ChangePathDraft { .. }
                | ShellEvent::CancelPathEditor
                | ShellEvent::CloseToolbar
        ) {
            self.resolve.invalidate();
        }
        if matches!(event, ShellEvent::ResetContextAll) {
            self.pending_dialog = Some(super::super::dialogs::DialogFollowup::ResetAllMenus);
        }
        if matches!(event, ShellEvent::CloseDialog) {
            self.close_dialog_raw(cx);
            self.sync_effect_gates();
            return;
        }
        // An explicit close tears the terminal session down; every other
        // visibility change only hides the drawer and keeps the shell alive.
        let close_terminal = matches!(event, ShellEvent::CloseTerminal);
        let editor_open =
            matches!(self.state.toolbar_mode(), Some(crate::shell::state::ToolbarMode::PathEditor { .. }));
        let effects = self.state.transition(event);
        // A focus change, menu, or search can close the path editor inside the
        // transition without emitting a separate CloseToolbar event. Retire any
        // resolve stamped for that editor so its late result cannot navigate.
        if editor_open
            && !matches!(self.state.toolbar_mode(), Some(crate::shell::state::ToolbarMode::PathEditor { .. }))
        {
            self.resolve.invalidate();
        }
        for effect in effects {
            match effect {
                ShellEffect::TerminalVisibility(false) if close_terminal => {
                    super::layout::terminal_close(self, cx.app());
                }
                other => self.apply_shell_effect(cx, other),
            }
        }
        self.sync_effect_gates();
    }

    pub(in crate::shell::runtime) fn apply_shell_effects(&mut self, cx: &mut Cx<'_>, effects: Vec<ShellEffect>) {
        for effect in effects {
            self.apply_shell_effect(cx, effect);
        }
        self.sync_effect_gates();
    }

    /// Apply one effect that needs the framework context.
    fn apply_shell_effect(&mut self, cx: &mut Cx<'_>, effect: ShellEffect) {
        match effect {
            ShellEffect::SettingChanged { settings, change } => {
                self.apply_setting_change(cx, settings, &change, true);
            }
            ShellEffect::ResetSettings(changes) => self.reset_settings(cx, &changes),
            other => self.apply_effect(cx.app(), other),
        }
    }

    /// Publish the interaction gates after a batch of effects.
    fn sync_effect_gates(&mut self) {
        self.capture_gate.sync(self.state.capture());
        self.sync_resize_gate();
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
            ShellEffect::OpenUrl(url) => super::super::about::open_url(self, app, &url),
            ShellEffect::UpdateRequest(request) => super::super::about::update_request(self, app, request),
            ShellEffect::DesktopRequest(request) => super::super::desktop::request(self, app, request),
            ShellEffect::DesktopAnswer(result) => super::super::desktop::answer(self, app, result),
            ShellEffect::ToolbarChanged => super::toolbar::changed(self, app),
            ShellEffect::SortChosen(mode) => super::files::sort_chosen(self, app, mode),
            ShellEffect::NavigatePath(location) => super::navigation::navigate(self, app, location),
            ShellEffect::ClearCache => super::settings::clear_cache(self, app),
            // ResetSettings and SettingChanged need a `Cx`; the sink handles
            // them before routing here, so these arms only keep the match
            // exhaustive for direct callers.
            ShellEffect::ResetSettings(changes) => super::settings::reset(self, app, changes),
            ShellEffect::ConfigChanged(change) => super::settings::config_changed(self, app, &change),
            ShellEffect::SettingChanged { settings, change } => {
                super::settings::setting_changed(self, app, settings, change);
            }
            ShellEffect::Quit => super::quit::deferred(self, app),
        }
        // Every effect can change mode, capture, or live config preferences;
        // keep the key-closure gates in step even on direct apply_effect paths.
        self.sync_effect_gates();
    }
}
