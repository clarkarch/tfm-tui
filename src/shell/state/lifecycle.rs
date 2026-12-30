//! Open, close, and settle for the overlays that can animate their exit.
//!
//! ## States
//!
//! An overlay mode (menu, context menu, dialog) carries one [`OverlayPhase`]:
//!
//! - `Open`: fully interactive.
//! - `Closing { token }`: still painted, but inert, while its exit animation
//!   runs under `token`.
//!
//! `Closed` is the absence of that mode: the transition that settles restores
//! focus and drops the payload, so a closed overlay owns nothing.
//!
//! ## Events
//!
//! - `Close`: from `Open` it starts `Closing` when the surface's exit runs,
//!   and closes at once otherwise. From `Closing` it skips to `Closed`.
//! - `Settle { token }`: closes only when `token` matches the live `Closing`.
//! - An `Open*` for another overlay finishes the closing exit at once and
//!   opens, so a close-then-open chain is never lost.
//! - Any other overlay input is dropped while closing; workspace, notice,
//!   layout, theme, and save events still run.
//!
//! ## Invariants
//!
//! - The overlay stays painted from `Open` through `Closing`; only `Closed`
//!   hides it.
//! - A token names one closing run. A reopened overlay is `Open` again, so a
//!   late settle from the previous run never closes it.
//! - `Closing` carries no input: only a skip, a matching settle, or a global
//!   event changes the shell.

use super::{ShellEvent, ShellMode, ShellState};
use crate::config::animation::AnimationSurface;

/// The lifecycle phase of one overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum OverlayPhase {
    /// Fully open and interactive.
    #[default]
    Open,
    /// Painted and inert while the exit animation runs under `token`.
    Closing {
        /// The token this closing run must settle under.
        token: u64,
    },
}

impl OverlayPhase {
    /// Whether an exit animation is running.
    #[must_use]
    pub(crate) const fn is_closing(self) -> bool {
        matches!(self, Self::Closing { .. })
    }
}

/// Which overlay a lifecycle step names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverlayKind {
    Menu,
    ContextMenu,
    Dialog,
}

impl OverlayKind {
    const fn surface(self) -> AnimationSurface {
        match self {
            Self::Menu => AnimationSurface::Menu,
            Self::ContextMenu => AnimationSurface::ContextMenu,
            Self::Dialog => AnimationSurface::Dialog,
        }
    }
}

/// What a close request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseStep {
    /// An exit animation started; the overlay stays painted.
    Closing,
    /// The overlay is ready to be closed now.
    Closed,
}

impl ShellState {
    /// The menu lifecycle phase, if the menu is the live overlay.
    #[must_use]
    pub(crate) fn menu_phase(&self) -> Option<OverlayPhase> {
        match &self.mode {
            ShellMode::Menu { phase, .. } => Some(*phase),
            _ => None,
        }
    }

    /// The context-menu lifecycle phase, if it is the live overlay.
    #[must_use]
    pub(crate) fn context_menu_phase(&self) -> Option<OverlayPhase> {
        match &self.mode {
            ShellMode::ContextMenu { phase, .. } => Some(*phase),
            _ => None,
        }
    }

    /// The dialog lifecycle phase, if a dialog is the live overlay.
    #[must_use]
    pub(crate) fn dialog_phase(&self) -> Option<OverlayPhase> {
        match &self.mode {
            ShellMode::Dialog { phase, .. } => Some(*phase),
            _ => None,
        }
    }

    /// Whether the live overlay is finishing its exit.
    pub(super) fn overlay_is_closing(&self) -> bool {
        matches!(
            &self.mode,
            ShellMode::Menu { phase: OverlayPhase::Closing { .. }, .. }
                | ShellMode::ContextMenu { phase: OverlayPhase::Closing { .. }, .. }
                | ShellMode::Dialog { phase: OverlayPhase::Closing { .. }, .. }
        )
    }

    /// The next closing token. Tokens only need to be unique over one shell.
    fn next_overlay_token(&mut self) -> u64 {
        self.next_overlay_token = self.next_overlay_token.wrapping_add(1);
        self.next_overlay_token
    }

    fn phase_mut(&mut self, kind: OverlayKind) -> Option<&mut OverlayPhase> {
        match (&mut self.mode, kind) {
            (ShellMode::Menu { phase, .. }, OverlayKind::Menu)
            | (ShellMode::ContextMenu { phase, .. }, OverlayKind::ContextMenu)
            | (ShellMode::Dialog { phase, .. }, OverlayKind::Dialog) => Some(phase),
            _ => None,
        }
    }

    /// The live overlay kind, if one owns the screen.
    fn overlay_kind(&self) -> Option<OverlayKind> {
        match &self.mode {
            ShellMode::Menu { .. } => Some(OverlayKind::Menu),
            ShellMode::ContextMenu { .. } => Some(OverlayKind::ContextMenu),
            ShellMode::Dialog { .. } => Some(OverlayKind::Dialog),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    /// Close the live overlay at once, skipping any exit animation.
    ///
    /// A chained open or a dispatched action follows in the same step, so
    /// leaving the overlay `Closing` would drop it. The tagged phase stays the
    /// one owner: this drives it straight to `Closed`.
    pub(crate) fn close_overlay_now(&mut self) -> Vec<super::ShellEffect> {
        match self.overlay_kind() {
            Some(OverlayKind::Menu) => self.finish_close_menu(),
            Some(OverlayKind::ContextMenu) => self.finish_close_context_menu(),
            Some(OverlayKind::Dialog) => self.finish_close_dialog(),
            None => Vec::new(),
        }
    }

    /// Ask one overlay to close: start its exit, skip a running one, or finish.
    pub(super) fn close_step(&mut self, kind: OverlayKind) -> CloseStep {
        let spec = self.animations.spec(kind.surface());
        let runs_exit = spec.enabled() && spec.exit() && spec.ms() > 0;
        let token = self.next_overlay_token();
        match self.phase_mut(kind) {
            Some(phase @ OverlayPhase::Open) if runs_exit => {
                *phase = OverlayPhase::Closing { token };
                CloseStep::Closing
            }
            Some(_) | None => CloseStep::Closed,
        }
    }

    /// Whether one settle token matches the live closing run.
    pub(super) fn settle_step(&mut self, kind: OverlayKind, token: u64) -> bool {
        match self.phase_mut(kind) {
            Some(OverlayPhase::Closing { token: held }) => *held == token,
            Some(OverlayPhase::Open) | None => false,
        }
    }

    pub(super) fn settle_menu(&mut self, token: u64) -> Vec<super::ShellEffect> {
        if self.settle_step(OverlayKind::Menu, token) { self.finish_close_menu() } else { Vec::new() }
    }

    pub(super) fn settle_context_menu(&mut self, token: u64) -> Vec<super::ShellEffect> {
        if self.settle_step(OverlayKind::ContextMenu, token) { self.finish_close_context_menu() } else { Vec::new() }
    }

    pub(super) fn settle_dialog(&mut self, token: u64) -> Vec<super::ShellEffect> {
        if self.settle_step(OverlayKind::Dialog, token) { self.finish_close_dialog() } else { Vec::new() }
    }
}

impl ShellEvent {
    /// Whether this event still runs while an overlay finishes its exit.
    ///
    /// The closing overlay is inert: its own content events are dropped. A
    /// settle, a second close (the Escape skip), and events that concern the
    /// workspace or the whole shell still run.
    pub(super) fn runs_while_overlay_closes(&self) -> bool {
        matches!(
            self,
            Self::MenuExitSettled { .. }
                | Self::ContextMenuExitSettled { .. }
                | Self::DialogExitSettled { .. }
                | Self::CloseMenu
                | Self::CloseHeader
                | Self::EscapeMenu
                | Self::CloseContextMenu
                | Self::EscapeContext
                | Self::CloseDialog
                | Self::FocusNext { .. }
                | Self::FocusPrevious { .. }
                | Self::FocusRegion(_)
                | Self::FocusPane(_)
                | Self::FocusTerminal
                | Self::ToggleTerminal
                | Self::CloseTerminal
                | Self::TogglePreview
                | Self::ToggleSidebar
                | Self::ToggleDebugOverlay
                | Self::ViewportResized { .. }
                | Self::NoticeChanged(_)
                | Self::ResizeRegion { .. }
                | Self::CollapseRegion { .. }
                | Self::ThemeSettingsChanged(_)
                | Self::UpdateChecked { .. }
                | Self::UpdateInstalled { .. }
                | Self::DesktopChecked { .. }
                | Self::DesktopDismissed { .. }
                | Self::DesktopAnswerSettled { .. }
                | Self::AnimationsChanged(_)
                | Self::SaveSucceeded
                | Self::SaveFailed(_)
                | Self::NavigatePath(_)
        )
    }

    /// Whether this event opens an overlay, replacing a closing one.
    ///
    /// A close-then-open chain (a dialog replaced by another, a menu opening
    /// the palette or the editor) must not lose its open, so the transition
    /// finishes the closing exit first.
    pub(super) fn reopens_overlay(&self) -> bool {
        matches!(
            self,
            Self::OpenMenu { .. }
                | Self::OpenContextMenu { .. }
                | Self::OpenDialog(_)
                | Self::OpenInlineEdit { .. }
                | Self::OpenSearch
                | Self::OpenPathEditor { .. }
                | Self::OpenSortMenu { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{OverlayPhase, ShellState};
    use crate::config::animation::{AnimationSurface, AnimationValue};
    use crate::config::schema::SettingsCategory;
    use crate::icons::IconSettings;
    use crate::shell::layout::ShellViewport;
    use crate::shell::state::{FocusTarget, MenuDirection, MenuOpenSource, ShellEffect, ShellEvent, WorkspaceRegion};
    use crate::theme::ThemeSettings;

    fn state() -> ShellState {
        ShellState::new_with_settings(
            ShellViewport { width: 120, height: 24 },
            crate::config::UiSettings::default(),
            crate::config::SidebarSettings::default(),
            IconSettings::default(),
            crate::config::browser::BrowserSettings::default(),
            crate::config::BehaviorSettings::default(),
            crate::config::PreviewSettings::default(),
            crate::config::TerminalSettings::default(),
            crate::keys::config::KeyConfig::default(),
            crate::config::StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
            crate::config::AnimationSettings::default(),
            crate::config::FunSettings::default(),
        )
    }

    fn enable_exit(state: &mut ShellState, surface: AnimationSurface) {
        state.animations.set(surface, AnimationValue::Enabled(true));
    }

    fn open_menu(state: &mut ShellState) {
        let _ = state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
    }

    fn closing_token(phase: Option<OverlayPhase>) -> u64 {
        match phase {
            Some(OverlayPhase::Closing { token }) => token,
            other => panic!("expected a closing phase, got {other:?}"),
        }
    }

    fn context_menu() -> crate::shell::context_menu::ContextMenu {
        let document = crate::config::ContextMenuSettings::default();
        crate::shell::context_menu::ContextMenu::build(crate::shell::context_menu::Build {
            document: &document,
            bindings: &crate::keys::config::KeyConfig::default(),
            surface: crate::config::MenuSurface::Files,
            targets: crate::shell::context_menu::MenuTargets::Items(vec![std::path::PathBuf::from("a")]),
            clicked: Some(std::path::PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu
    }

    #[test]
    fn closing_keeps_the_menu_painted_and_inert() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);
        let painted = state.menu_view().cloned();

        let effects = state.transition(ShellEvent::CloseMenu);

        assert_eq!(effects, vec![ShellEffect::MenuChanged], "the view is asked to repaint, not hide");
        assert!(matches!(state.menu_phase(), Some(OverlayPhase::Closing { .. })));
        assert_eq!(state.menu_view(), painted.as_ref(), "the rows stay mounted");

        let ignored = state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(ignored.is_empty(), "a closing menu drops its own input");
        assert_eq!(state.menu_view(), painted.as_ref());
    }

    #[test]
    fn a_matching_token_settles_the_menu_and_restores_focus() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::CloseMenu);
        let token = closing_token(state.menu_phase());

        let effects = state.transition(ShellEvent::MenuExitSettled { token });

        assert!(state.menu_view().is_none(), "the payload is dropped only on settle");
        assert!(effects.contains(&ShellEffect::MenuChanged));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_stale_token_does_not_close_a_reopened_menu() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::CloseMenu);
        let old_token = closing_token(state.menu_phase());
        let _ = state.transition(ShellEvent::MenuExitSettled { token: old_token });
        open_menu(&mut state);

        let effects = state.transition(ShellEvent::MenuExitSettled { token: old_token });

        assert!(effects.is_empty(), "the late settle from the old run is ignored");
        assert!(state.menu_view().is_some(), "the reopened menu stays open");
    }

    #[test]
    fn escape_during_menu_closing_skips_to_closed() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::CloseMenu);

        let effects = state.transition(ShellEvent::EscapeMenu);

        assert!(state.menu_view().is_none(), "Escape settles the exit at once");
        assert!(effects.contains(&ShellEffect::MenuChanged));
    }

    #[test]
    fn an_animation_reload_still_applies_while_an_overlay_closes() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::CloseMenu);
        assert!(state.overlay_is_closing());

        let mut next = state.animations();
        next.set(AnimationSurface::Menu, AnimationValue::Fade(40));
        let effects = state.transition(ShellEvent::AnimationsChanged(next));

        assert_eq!(effects, Vec::new());
        assert_eq!(state.animation_spec(AnimationSurface::Menu).fade(), 40, "the reload is not dropped");
    }

    #[test]
    fn a_closing_dialog_settles_by_token() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Dialog);
        let _ = state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("Title", "Body", "Go")));
        let _ = state.transition(ShellEvent::CloseDialog);
        let token = closing_token(state.dialog_phase());
        assert!(state.dialog().is_some(), "the dialog stays painted while closing");

        let late_effects = state.transition(ShellEvent::DialogExitSettled { token: token.wrapping_add(1) });
        assert_eq!(late_effects, Vec::new());
        assert!(state.dialog().is_some());

        let effects = state.transition(ShellEvent::DialogExitSettled { token });
        assert!(state.dialog().is_none());
        assert!(effects.contains(&ShellEffect::DialogClosed));
    }

    #[test]
    fn exit_disabled_menu_closes_at_once() {
        let mut state = state();
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::CloseMenu);
        assert!(state.menu_view().is_none(), "the default menu spec has exit off");
    }

    #[test]
    fn settings_input_is_inert_while_menu_closing() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::ActivateRoot(crate::shell::state::RootMenuItem::Settings));
        let painted = state.menu_view().cloned();
        let _ = state.transition(ShellEvent::CloseMenu);

        let ignored = state.transition(ShellEvent::SelectCategory(SettingsCategory::Advanced));

        assert_eq!(ignored, Vec::new());
        assert_eq!(state.menu_view(), painted.as_ref());
    }

    #[test]
    fn a_replaced_dialog_opens_while_the_old_exit_runs() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Dialog);
        let _ = state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("One", "Body", "Go")));
        let _ = state.transition(ShellEvent::CloseDialog);
        assert!(state.dialog_phase().is_some_and(OverlayPhase::is_closing), "the first dialog is exiting");

        let effects =
            state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("Two", "Body", "Go")));

        assert!(!effects.is_empty(), "the replacing open is not dropped");
        assert_eq!(state.dialog().map(crate::shell::dialog::Dialog::title), Some("Two".to_owned()));
        assert_eq!(state.dialog_phase(), Some(OverlayPhase::Open));
    }

    #[test]
    fn the_commands_palette_opens_while_the_menu_exit_runs() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Menu);
        open_menu(&mut state);

        let effects = state.transition(ShellEvent::ActivateRoot(crate::shell::state::RootMenuItem::Commands));
        assert!(state.menu_phase().is_some_and(OverlayPhase::is_closing), "the menu starts its exit");
        let dialog = effects
            .into_iter()
            .find_map(|effect| match effect {
                ShellEffect::OpenDialog(dialog) => Some(dialog),
                _ => None,
            })
            .expect("the Commands row asks for the palette");

        // The runtime applies the queued open effect while the menu closes.
        let _ = state.transition(ShellEvent::OpenDialog(dialog));

        assert!(state.dialog().is_some(), "the palette replaces the closing menu");
        assert!(state.menu_view().is_none(), "the menu finished its exit first");
    }

    #[test]
    fn the_context_menu_editor_opens_while_the_menu_exit_runs() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::ContextMenu);
        let _ = state.transition(ShellEvent::OpenContextMenu { menu: context_menu() });
        let _ = state.transition(ShellEvent::CloseContextMenu);
        assert!(state.context_menu_phase().is_some_and(OverlayPhase::is_closing), "the menu is exiting");

        let effects =
            state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Help, settings: ThemeSettings::default() });
        let _ = state.transition(ShellEvent::ActivateRoot(crate::shell::state::RootMenuItem::Settings));
        let _ = state.transition(ShellEvent::SelectCategory(SettingsCategory::ContextMenu));

        assert!(effects.contains(&ShellEffect::MenuChanged));
        assert!(
            matches!(
                state.menu_view(),
                Some(crate::shell::state::MenuView::Settings { category: SettingsCategory::ContextMenu, .. })
            ),
            "the editor opens instead of being dropped"
        );
    }

    #[test]
    fn follow_up_opens_arrive_while_an_overlay_exit_runs() {
        use crate::shell::state::{ToolbarMode, WorkspaceRegion};
        type AppliedCheck = fn(&ShellState) -> bool;
        let path = std::path::PathBuf::from("/tmp/a.txt");
        let edit = crate::shell::inline_edit::InlineEdit::rename(path.clone());
        let cases: Vec<(ShellEvent, AppliedCheck)> = vec![
            (ShellEvent::OpenInlineEdit { edit, path }, |state| state.inline_edit().is_some()),
            (ShellEvent::OpenSearch, |state| matches!(state.toolbar_mode(), Some(ToolbarMode::Search))),
            (
                ShellEvent::OpenPathEditor { draft: "/tmp".to_owned() },
                |state| matches!(state.toolbar_mode(), Some(ToolbarMode::PathEditor { draft }) if draft == "/tmp"),
            ),
            (ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name }, |state| {
                matches!(state.toolbar_mode(), Some(ToolbarMode::SortMenu { .. }))
            }),
        ];
        for (event, applied) in cases {
            let mut state = state();
            enable_exit(&mut state, AnimationSurface::Menu);
            open_menu(&mut state);
            let _ = state.transition(ShellEvent::CloseMenu);
            assert!(state.menu_phase().is_some_and(OverlayPhase::is_closing));
            let effects = state.transition(event);
            assert!(!effects.is_empty(), "the follow-up open is not dropped");
            assert!(applied(&state), "the follow-up open applied: {effects:?}");
            assert!(state.menu_view().is_none(), "the closing menu finished first");
            if let Some(ToolbarMode::Search) = state.toolbar_mode() {
                assert_eq!(state.focus_target(), FocusTarget::Toolbar);
            } else if state.toolbar_mode().is_some() {
                assert_eq!(state.focus_target(), FocusTarget::Toolbar);
            }
            let _ = WorkspaceRegion::Files;
        }
    }

    #[test]
    fn a_chained_action_finishes_a_dialog_exit_at_once() {
        let mut state = state();
        enable_exit(&mut state, AnimationSurface::Dialog);
        let _ = state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("Title", "Body", "Go")));
        let _ = state.transition(ShellEvent::CloseDialog);
        assert!(state.dialog_phase().is_some_and(OverlayPhase::is_closing));

        let effects = state.close_overlay_now();

        assert!(state.dialog().is_none(), "the exit is skipped, not awaited");
        assert!(effects.contains(&ShellEffect::DialogClosed));
    }
}
