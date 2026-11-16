//! The app shell's pure state and transitions.
//!
//! The shell has one state owner and one transition owner. [`ShellState::transition`]
//! is the only operation that changes the state after construction.
//!
//! Keep these invariants:
//!
//! - A fresh shell focuses the file area.
//! - Exactly one workspace region or the terminal has focus.
//! - Focus never points to a hidden region after a completed resize transition.
//! - Closing the terminal restores the workspace region that had focus before it opened.
//! - A workspace region can take focus while the terminal stays open without losing that restore target.
//! - The shell never owns filesystem entries, preview data, or terminal process state.

use super::layout::{ShellLayout, ShellViewport};

/// A region in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceRegion {
    /// The Places sidebar.
    Sidebar,
    /// The file browser.
    Files,
    /// The file preview.
    Preview,
}

/// Whether the terminal drawer is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalDrawer {
    /// The drawer is hidden.
    Closed,
    /// The drawer is visible and remembers the workspace focus to restore when it closes.
    Open {
        /// The workspace region that had focus when the drawer opened.
        return_to: WorkspaceRegion,
    },
}

/// The mutually exclusive focus and terminal states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellMode {
    /// A workspace region has focus. The terminal drawer may still be visible.
    Workspace {
        /// The focused workspace region.
        focus: WorkspaceRegion,
        /// The terminal drawer state.
        terminal: TerminalDrawer,
    },
    /// The open terminal drawer has focus.
    Terminal {
        /// The workspace region to restore when the terminal closes.
        return_to: WorkspaceRegion,
    },
}

/// A non-blocking message shown above the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellNotice {
    /// The message shown to the user.
    pub(crate) message: String,
}

/// The current focus target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    /// A workspace region has focus.
    Workspace(WorkspaceRegion),
    /// The terminal drawer has focus.
    Terminal,
}

/// An event that may change the shell state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellEvent {
    /// Move focus to the next visible workspace region.
    FocusNext,
    /// Move focus to the previous visible workspace region.
    FocusPrevious,
    /// Move focus to one workspace region.
    FocusRegion(WorkspaceRegion),
    /// Move focus to the open terminal drawer.
    FocusTerminal,
    /// Open and focus the terminal drawer, or close it.
    ToggleTerminal,
    /// Apply a new terminal size.
    ViewportResized {
        /// The new terminal width in cells.
        width: u16,
        /// The new terminal height in cells.
        height: u16,
    },
    /// Show or clear the startup notice.
    NoticeChanged(Option<ShellNotice>),
}

/// An effect that the `OpenTUI` runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellEffect {
    /// Focus moved to a new target.
    Focus(FocusTarget),
    /// The responsive layout changed.
    Layout,
    /// The terminal drawer became visible or hidden.
    TerminalVisibility(bool),
    /// The startup notice changed.
    Notice(Option<ShellNotice>),
}

/// The complete mutable shell state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellState {
    mode: ShellMode,
    viewport: ShellViewport,
    notice: Option<ShellNotice>,
}

impl ShellState {
    /// Create the initial shell state for a terminal size.
    #[must_use]
    pub(crate) fn new(viewport: ShellViewport) -> Self {
        Self {
            mode: ShellMode::Workspace { focus: WorkspaceRegion::Files, terminal: TerminalDrawer::Closed },
            viewport,
            notice: None,
        }
    }

    /// Apply one event and return the effects that the runtime must apply.
    pub(crate) fn transition(&mut self, event: ShellEvent) -> Vec<ShellEffect> {
        match event {
            ShellEvent::FocusNext => self.focus_next(),
            ShellEvent::FocusPrevious => self.focus_previous(),
            ShellEvent::FocusRegion(region) => self.focus_region(region),
            ShellEvent::FocusTerminal => self.focus_terminal(),
            ShellEvent::ToggleTerminal => self.toggle_terminal(),
            ShellEvent::ViewportResized { width, height } => self.resize(width, height),
            ShellEvent::NoticeChanged(notice) => {
                if self.notice == notice {
                    Vec::new()
                } else {
                    self.notice.clone_from(&notice);
                    vec![ShellEffect::Notice(notice)]
                }
            }
        }
    }

    /// The current focus target.
    #[must_use]
    pub(crate) const fn focus_target(&self) -> FocusTarget {
        match self.mode {
            ShellMode::Workspace { focus, .. } => FocusTarget::Workspace(focus),
            ShellMode::Terminal { .. } => FocusTarget::Terminal,
        }
    }

    /// Whether the terminal drawer is visible.
    #[must_use]
    pub(crate) const fn terminal_open(&self) -> bool {
        match self.mode {
            ShellMode::Workspace { terminal, .. } => matches!(terminal, TerminalDrawer::Open { .. }),
            ShellMode::Terminal { .. } => true,
        }
    }

    /// The current startup notice.
    #[must_use]
    pub(crate) const fn notice(&self) -> Option<&ShellNotice> {
        self.notice.as_ref()
    }

    /// The current terminal size.
    #[must_use]
    pub(crate) const fn viewport(&self) -> ShellViewport {
        self.viewport
    }

    fn focus_next(&mut self) -> Vec<ShellEffect> {
        self.cycle_focus(true)
    }

    fn focus_previous(&mut self) -> Vec<ShellEffect> {
        self.cycle_focus(false)
    }

    fn cycle_focus(&mut self, forward: bool) -> Vec<ShellEffect> {
        if let ShellMode::Terminal { return_to } = self.mode {
            self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Open { return_to } };
            return vec![ShellEffect::Focus(FocusTarget::Workspace(return_to))];
        }

        let ShellMode::Workspace { focus, terminal } = self.mode else {
            return Vec::new();
        };
        let layout = ShellLayout::calculate(self.viewport);
        let regions = [WorkspaceRegion::Sidebar, WorkspaceRegion::Files, WorkspaceRegion::Preview];
        let visible: Vec<_> = regions.into_iter().filter(|region| region_is_visible(*region, layout)).collect();
        let current = visible.iter().position(|region| *region == focus);
        let next = match current {
            Some(index) => {
                let length = visible.len();
                let offset = if forward { 1 } else { length - 1 };
                let next_index = (index + offset) % length;
                visible.get(next_index).copied()
            }
            None => Some(WorkspaceRegion::Files),
        };

        match next {
            Some(next) if next != focus => {
                self.mode = ShellMode::Workspace { focus: next, terminal };
                vec![ShellEffect::Focus(FocusTarget::Workspace(next))]
            }
            Some(_) | None => Vec::new(),
        }
    }

    fn focus_region(&mut self, region: WorkspaceRegion) -> Vec<ShellEffect> {
        let layout = ShellLayout::calculate(self.viewport);
        if !region_is_visible(region, layout) {
            return Vec::new();
        }

        let terminal = match self.mode {
            ShellMode::Workspace { terminal, .. } => terminal,
            ShellMode::Terminal { return_to } => TerminalDrawer::Open { return_to },
        };
        if self.focus_target() == FocusTarget::Workspace(region) {
            return Vec::new();
        }

        self.mode = ShellMode::Workspace { focus: region, terminal };
        vec![ShellEffect::Focus(FocusTarget::Workspace(region))]
    }

    fn focus_terminal(&mut self) -> Vec<ShellEffect> {
        match self.mode {
            ShellMode::Workspace { focus: _, terminal: TerminalDrawer::Open { return_to } } => {
                self.mode = ShellMode::Terminal { return_to };
                vec![ShellEffect::Focus(FocusTarget::Terminal)]
            }
            ShellMode::Workspace { terminal: TerminalDrawer::Closed, .. } | ShellMode::Terminal { .. } => Vec::new(),
        }
    }

    fn toggle_terminal(&mut self) -> Vec<ShellEffect> {
        match self.mode {
            ShellMode::Workspace { focus, terminal: TerminalDrawer::Closed } => {
                self.mode = ShellMode::Terminal { return_to: focus };
                vec![ShellEffect::TerminalVisibility(true), ShellEffect::Focus(FocusTarget::Terminal)]
            }
            ShellMode::Workspace { focus, terminal: TerminalDrawer::Open { return_to } } => {
                self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Closed };
                let mut effects = vec![ShellEffect::TerminalVisibility(false)];
                if focus != return_to {
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(return_to)));
                }
                effects
            }
            ShellMode::Terminal { return_to } => {
                self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Closed };
                vec![ShellEffect::TerminalVisibility(false), ShellEffect::Focus(FocusTarget::Workspace(return_to))]
            }
        }
    }

    fn resize(&mut self, width: u16, height: u16) -> Vec<ShellEffect> {
        let viewport = ShellViewport { width, height };
        if viewport == self.viewport {
            return Vec::new();
        }
        self.viewport = viewport;

        let layout = ShellLayout::calculate(viewport);
        let mut effects = vec![ShellEffect::Layout];
        match self.mode {
            ShellMode::Workspace { focus, terminal } => {
                let next_focus = if region_is_visible(focus, layout) { focus } else { WorkspaceRegion::Files };
                if next_focus != focus {
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(next_focus)));
                }

                let next_terminal = match terminal {
                    TerminalDrawer::Closed => TerminalDrawer::Closed,
                    TerminalDrawer::Open { return_to } if !region_is_visible(return_to, layout) => {
                        TerminalDrawer::Open { return_to: WorkspaceRegion::Files }
                    }
                    TerminalDrawer::Open { return_to } => TerminalDrawer::Open { return_to },
                };
                self.mode = ShellMode::Workspace { focus: next_focus, terminal: next_terminal };
            }
            ShellMode::Terminal { return_to } => {
                if !region_is_visible(return_to, layout) {
                    self.mode = ShellMode::Terminal { return_to: WorkspaceRegion::Files };
                }
            }
        }
        effects
    }
}

fn region_is_visible(region: WorkspaceRegion, layout: ShellLayout) -> bool {
    match region {
        WorkspaceRegion::Sidebar => layout.shows_sidebar(),
        WorkspaceRegion::Files => true,
        WorkspaceRegion::Preview => layout.shows_preview(),
    }
}

#[cfg(test)]
mod tests {
    use super::{FocusTarget, ShellEffect, ShellEvent, ShellNotice, ShellState, TerminalDrawer, WorkspaceRegion};
    use crate::shell::layout::ShellViewport;

    fn state(width: u16, height: u16) -> ShellState {
        ShellState::new(ShellViewport { width, height })
    }

    #[test]
    fn a_fresh_shell_focuses_the_file_area() {
        let state = state(120, 24);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(!state.terminal_open());
    }

    #[test]
    fn focus_next_and_previous_visit_visible_workspace_regions() {
        let mut state = state(120, 24);

        state.transition(ShellEvent::FocusNext);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));

        state.transition(ShellEvent::FocusNext);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));

        state.transition(ShellEvent::FocusPrevious);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
    }

    #[test]
    fn focusing_a_hidden_region_is_ignored() {
        let mut state = state(80, 24);

        let effects = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));

        assert_eq!(effects, Vec::new());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_resize_that_hides_the_focused_preview_moves_focus_to_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));

        let effects = state.transition(ShellEvent::ViewportResized { width: 80, height: 24 });

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files,))));
    }

    #[test]
    fn opening_the_terminal_remembers_the_workspace_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        state.transition(ShellEvent::ToggleTerminal);
        assert_eq!(state.focus_target(), FocusTarget::Terminal);
        assert!(state.terminal_open());

        state.transition(ShellEvent::ToggleTerminal);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
        assert!(!state.terminal_open());
    }

    #[test]
    fn the_terminal_cannot_receive_focus_while_it_is_closed() {
        let mut state = state(120, 24);

        let effects = state.transition(ShellEvent::FocusTerminal);

        assert_eq!(effects, Vec::new());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_workspace_region_can_take_focus_while_the_terminal_stays_open() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);

        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
        assert!(state.terminal_open());
    }

    #[test]
    fn toggling_the_terminal_closes_an_open_drawer_and_restores_its_opening_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        let effects = state.transition(ShellEvent::ToggleTerminal);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(!state.terminal_open());
        assert_eq!(
            effects,
            vec![
                ShellEffect::TerminalVisibility(false),
                ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files)),
            ]
        );
    }

    #[test]
    fn a_resize_keeps_the_terminal_open_when_it_moves_hidden_workspace_focus_to_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));

        let effects = state.transition(ShellEvent::ViewportResized { width: 80, height: 24 });

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(state.terminal_open());
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files))));
    }

    #[test]
    fn a_resize_replaces_a_hidden_terminal_return_target_with_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        state.transition(ShellEvent::ToggleTerminal);

        state.transition(ShellEvent::ViewportResized { width: 80, height: 24 });
        state.transition(ShellEvent::ToggleTerminal);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn focusing_the_open_terminal_remembers_the_workspace_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));

        let effects = state.transition(ShellEvent::FocusTerminal);

        assert_eq!(state.focus_target(), FocusTarget::Terminal);
        assert_eq!(effects, vec![ShellEffect::Focus(FocusTarget::Terminal)]);
    }

    #[test]
    fn an_unchanged_notice_produces_no_effect() {
        let mut state = state(120, 24);
        let notice = ShellNotice { message: "config warning".to_owned() };
        state.transition(ShellEvent::NoticeChanged(Some(notice.clone())));

        let effects = state.transition(ShellEvent::NoticeChanged(Some(notice)));

        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn an_unchanged_viewport_produces_no_effect() {
        let mut state = state(120, 24);

        let effects = state.transition(ShellEvent::ViewportResized { width: 120, height: 24 });

        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn a_notice_change_produces_one_effect() {
        let mut state = state(120, 24);
        let notice = ShellNotice { message: "config warning".to_owned() };

        let effects = state.transition(ShellEvent::NoticeChanged(Some(notice.clone())));

        assert_eq!(effects, vec![ShellEffect::Notice(Some(notice.clone()))]);
        assert_eq!(state.notice(), Some(&notice));
    }

    #[test]
    fn the_terminal_drawer_state_has_no_closed_terminal_focus_variant() {
        let state = state(120, 24);

        match state.mode {
            super::ShellMode::Workspace { terminal: TerminalDrawer::Closed, .. } => {}
            other => panic!("expected a closed workspace terminal, got {other:?}"),
        }
    }

    #[test]
    fn an_open_terminal_keeps_the_focus_from_when_it_opened() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));

        match state.mode {
            super::ShellMode::Workspace { terminal: TerminalDrawer::Open { return_to }, .. } => {
                assert_eq!(return_to, WorkspaceRegion::Sidebar);
            }
            other => panic!("expected an open workspace terminal, got {other:?}"),
        }
    }
}
