//! Region resize transitions: live sizes, limits, and collapse.
//!
//! A drag resize never takes focus; only a collapse repairs it. The size values
//! stay in the workspace settings, so the Settings rows, the layout, and the
//! config writer all read one value.

use super::{ShellEffect, ShellMode, ShellState, TerminalDrawer};
use crate::config::writer::ConfigChange;
use crate::shell::layout::{MIN_PANE_WIDTH, PANE_GUTTER};
use crate::shell::resize::{RegionSize, ResizeEdge, ResizeLimits};

impl ShellState {
    /// The shown size of one resizable region, or hidden.
    #[must_use]
    pub(crate) fn region_size(&self, edge: ResizeEdge) -> RegionSize {
        let layout = self.layout();
        match edge {
            ResizeEdge::Sidebar => {
                if layout.shows_sidebar() {
                    RegionSize::Shown(layout.sidebar_width())
                } else {
                    RegionSize::Hidden
                }
            }
            ResizeEdge::Preview => {
                if layout.shows_preview() {
                    RegionSize::Shown(layout.preview_width())
                } else {
                    RegionSize::Hidden
                }
            }
            ResizeEdge::Terminal => {
                if self.terminal_open() {
                    RegionSize::Shown(layout.terminal_height())
                } else {
                    RegionSize::Hidden
                }
            }
        }
    }

    /// The sizes one region edge may take on this viewport.
    ///
    /// The file area keeps its minimum width, or both panes plus the gutter in a
    /// split, so a drag can never leave the files unusable.
    #[must_use]
    pub(crate) fn resize_limits(&self, edge: ResizeEdge) -> ResizeLimits {
        let layout = self.layout();
        let range = edge.range();
        let available = match edge {
            ResizeEdge::Sidebar => {
                let other = if layout.shows_preview() { layout.preview_width() } else { 0 };
                self.viewport.width.saturating_sub(other).saturating_sub(self.file_area_minimum())
            }
            ResizeEdge::Preview => {
                let other = if layout.shows_sidebar() { layout.sidebar_width() } else { 0 };
                self.viewport.width.saturating_sub(other).saturating_sub(self.file_area_minimum())
            }
            ResizeEdge::Terminal => self.viewport.height.saturating_sub(3),
        };
        ResizeLimits::within(range, available)
    }

    /// The width the file area reserves for its panes.
    const fn file_area_minimum(&self) -> u16 {
        if self.dual_pane { MIN_PANE_WIDTH * 2 + PANE_GUTTER } else { MIN_PANE_WIDTH }
    }

    /// Resize one region live, turning it on when it was off.
    ///
    /// The size clamps here as a total-function guard even though the resize
    /// machine already clamps against the same limits.
    pub(super) fn resize_region(&mut self, region: ResizeEdge, size: u16) -> Vec<ShellEffect> {
        let size = self.resize_limits(region).clamp(size);
        let mut effects = Vec::new();
        match region {
            ResizeEdge::Sidebar => {
                let was_shown = self.sidebar.enabled();
                let before = self.sidebar.width();
                if !was_shown {
                    self.apply_sidebar_change(&ConfigChange::SidebarEnabled(true));
                }
                self.apply_sidebar_change(&ConfigChange::SidebarWidth(size));
                if !was_shown || self.sidebar.width() != before {
                    effects.push(ShellEffect::Layout);
                }
            }
            ResizeEdge::Preview => {
                let changed = !self.preview_open || self.preview_width != size;
                self.preview_open = true;
                self.preview_width = size;
                if changed {
                    effects.push(ShellEffect::Layout);
                }
            }
            ResizeEdge::Terminal => {
                let before = self.terminal.height();
                self.terminal = self.terminal.apply(&ConfigChange::TerminalHeight(size));
                let opened = self.open_terminal_without_focus();
                if opened {
                    effects.push(ShellEffect::TerminalVisibility(true));
                }
                if opened || self.terminal.height() != before {
                    effects.push(ShellEffect::Layout);
                }
            }
        }
        effects
    }

    /// Collapse one region, repairing focus if it owned the region.
    ///
    /// The stored size survives, so the Settings row still shows what a drag
    /// back out restores. The terminal drawer only hides; its session stays.
    pub(super) fn collapse_region(&mut self, region: ResizeEdge) -> Vec<ShellEffect> {
        let mut effects = match region {
            ResizeEdge::Sidebar => {
                if !self.sidebar.enabled() {
                    return Vec::new();
                }
                self.apply_sidebar_change(&ConfigChange::SidebarEnabled(false));
                vec![ShellEffect::Layout]
            }
            ResizeEdge::Preview => {
                if !self.preview_open {
                    return Vec::new();
                }
                self.preview_open = false;
                vec![ShellEffect::Layout]
            }
            ResizeEdge::Terminal => {
                if !self.terminal_open() {
                    return Vec::new();
                }
                let mut effects = self.close_terminal();
                effects.push(ShellEffect::Layout);
                return effects;
            }
        };
        effects.extend(self.repair_hidden_regions());
        effects
    }

    /// Open the drawer behind the workspace without moving focus.
    fn open_terminal_without_focus(&mut self) -> bool {
        let ShellMode::Workspace { focus, terminal: TerminalDrawer::Closed } = self.mode else {
            return false;
        };
        if !self.terminal.enabled() {
            return false;
        }
        self.mode = ShellMode::Workspace { focus, terminal: TerminalDrawer::Open { return_to: focus } };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ShellState;
    use crate::config::writer::ConfigChange;
    use crate::config::{BehaviorSettings, UiSettings};
    use crate::icons::IconSettings;
    use crate::shell::layout::ShellViewport;
    use crate::shell::resize::ResizeEdge;
    use crate::shell::state::{FocusTarget, ShellEffect, ShellEvent, WorkspaceRegion};

    fn state(width: u16, height: u16) -> ShellState {
        ShellState::new_with_settings(
            ShellViewport { width, height },
            UiSettings::default(),
            crate::config::SidebarSettings::default(),
            IconSettings::default(),
            crate::config::browser::BrowserSettings::default(),
            BehaviorSettings::default(),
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

    #[test]
    fn resizing_a_region_changes_the_running_value_and_returns_layout() {
        let mut state = state(120, 24);
        let effects = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Sidebar, size: 30 });
        assert_eq!(state.sidebar().width(), 30);
        assert_eq!(effects, vec![ShellEffect::Layout]);
    }

    #[test]
    fn resizing_turns_a_hidden_region_on_and_opens_the_terminal_without_focus() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::SidebarEnabled(false));
        let _ = state.apply_config_change(ConfigChange::PreviewEnabled(false));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));

        let _ = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Sidebar, size: 20 });
        assert!(state.sidebar().enabled(), "the drag turns the sidebar back on");
        let _ = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Preview, size: 40 });
        assert!(state.preview_open(), "the drag turns the preview back on");
        let effects = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Terminal, size: 10 });
        assert!(state.terminal_open(), "the drag opens the drawer");
        assert!(effects.contains(&ShellEffect::TerminalVisibility(true)));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files), "no focus is taken");
    }

    #[test]
    fn collapsing_a_region_turns_it_off_and_repairs_focus() {
        let mut state = state(120, 24);
        let _ = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        let effects = state.transition(ShellEvent::CollapseRegion { region: ResizeEdge::Sidebar });
        assert!(!state.sidebar().enabled());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));

        let _ = state.transition(ShellEvent::TogglePreview);
        let _ = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        let _ = state.transition(ShellEvent::CollapseRegion { region: ResizeEdge::Preview });
        assert!(!state.preview_open());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn collapsing_the_terminal_hides_it_and_keeps_its_settings() {
        let mut state = state(120, 24);
        let _ = state.transition(ShellEvent::ToggleTerminal);
        assert!(state.terminal_open());
        let effects = state.transition(ShellEvent::CollapseRegion { region: ResizeEdge::Terminal });
        assert!(!state.terminal_open(), "the drawer hides");
        assert!(effects.contains(&ShellEffect::TerminalVisibility(false)));
        assert_eq!(state.terminal().height(), crate::config::TERMINAL_HEIGHT_DEFAULT, "the height is kept");
        assert!(state.terminal().enabled(), "the feature stays enabled");
    }

    #[test]
    fn both_paths_clamp_to_the_range_and_the_file_area_minimum() {
        let mut state = state(60, 24);
        let _ = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Sidebar, size: 999 });
        assert_eq!(state.sidebar().width(), 36, "60 minus the 24-cell file minimum");
        let _ = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Preview, size: 999 });
        assert_eq!(state.preview_width(), crate::config::PREVIEW_WIDTH_RANGE.0, "the range minimum survives");
    }

    #[test]
    fn an_unchanged_size_returns_no_effects() {
        let mut state = state(120, 24);
        let width = state.sidebar().width();
        let effects = state.transition(ShellEvent::ResizeRegion { region: ResizeEdge::Sidebar, size: width });
        assert!(effects.is_empty(), "no layout for an unchanged value: {effects:?}");
    }

    #[test]
    fn resize_limits_never_order_the_max_below_the_min() {
        let state = state(10, 3);
        for edge in [ResizeEdge::Sidebar, ResizeEdge::Preview, ResizeEdge::Terminal] {
            let limits = state.resize_limits(edge);
            assert!(limits.max() >= limits.min(), "{edge:?} keeps an ordered pair");
        }
    }
}
