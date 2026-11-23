//! The file area: its content geometry, pointer handling, and view sync.
//!
//! Movement is geometric: arrows step by a grid row or a list row, and they
//! never change the focused region. The file area is the projection of the
//! browser, so every handler forwards an event and the next sync rebuilds the
//! active view.

use super::{ClickState, ShellRuntime};
use crate::browser::geometry::{GridGeometry, tile_metrics};
use crate::browser::{Event as BrowserEvent, FocusMove, Phase, ViewMode};
use crate::shell::grid::GridPaint;
use crate::shell::layout::ShellLayout;
use crate::shell::list::{ListPaint, human_bytes};
use opentui::prelude::{App, Modifiers};
use std::time::{Duration, Instant, SystemTime};

/// One directional movement key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MoveDirection {
    /// One row up.
    Up,
    /// One row down.
    Down,
    /// One entry left.
    Left,
    /// One entry right.
    Right,
}

impl ShellRuntime {
    /// One page of entries in the active view, from the real content geometry.
    pub(super) fn page_size(&self) -> usize {
        let viewport = self.state.viewport();
        let shell_layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let (width, height) =
            shell_layout.file_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        let layout = self.state.browser_layout();
        let page = match self.browser.preferences().view {
            ViewMode::Grid => {
                let metrics = tile_metrics(layout, self.browser.preferences().zoom);
                GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), layout.gap())
                    .page()
            }
            ViewMode::List => usize::from(height / layout.list_row_height().max(1)),
        };
        page.max(1)
    }

    /// The grid column count from the real content geometry.
    fn grid_columns(&self) -> usize {
        let viewport = self.state.viewport();
        let shell_layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let (width, height) =
            shell_layout.file_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        let layout = self.state.browser_layout();
        let metrics = tile_metrics(layout, self.browser.preferences().zoom);
        usize::from(
            GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), layout.gap())
                .columns(),
        )
        .max(1)
    }

    pub(super) fn handle_file_click(&mut self, app: &App, index: usize, modifiers: Modifiers) {
        let Some(path) = self.browser.visible_entries().get(index).map(|entry| entry.path.clone()) else {
            return;
        };
        if modifiers.contains(Modifiers::CTRL) {
            self.click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::ToggleAt { path });
            return;
        }
        if modifiers.contains(Modifiers::SHIFT) || modifiers.contains(Modifiers::ALT) {
            self.click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::RangeTo { path });
            return;
        }
        let now = Instant::now();
        let double_click = matches!(
            &self.click_state,
            ClickState::Armed { path: previous, at }
                if *previous == path && now.duration_since(*at) <= self.double_click_window()
        );
        self.apply_browser_event(app, BrowserEvent::Click { path: path.clone() });
        if double_click {
            self.click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::OpenFocused);
        } else {
            self.click_state = ClickState::Armed { path, at: now };
        }
    }

    /// The configured window in which a second plain click opens the entry.
    pub(super) fn double_click_window(&self) -> Duration {
        Duration::from_millis(u64::from(self.state.double_click_ms()))
    }

    /// Directional movement: rows in the grid, entries in the list.
    ///
    /// Arrows never change the focused region; Tab owns focus switching.
    pub(super) fn dispatch_move(&mut self, app: &App, direction: MoveDirection, extend: bool) {
        let (vertical, backwards) = match direction {
            MoveDirection::Up => (true, true),
            MoveDirection::Down => (true, false),
            MoveDirection::Left => (false, true),
            MoveDirection::Right => (false, false),
        };
        let step = match self.browser.preferences().view {
            ViewMode::Grid => {
                if vertical {
                    FocusMove::ByCount { count: self.grid_columns(), backwards }
                } else if backwards {
                    FocusMove::Previous
                } else {
                    FocusMove::Next
                }
            }
            ViewMode::List => {
                if !vertical {
                    return;
                }
                if backwards { FocusMove::Previous } else { FocusMove::Next }
            }
        };
        let event = if extend { BrowserEvent::ExtendFocus(step) } else { BrowserEvent::MoveFocus(step) };
        self.apply_browser_event(app, event);
    }

    /// Sync the active file view, the directory bar, and the status bar.
    pub(super) fn sync_file_area(&mut self, app: &App) {
        let mode = self.browser.preferences().view;
        self.state.set_file_view(mode);
        match self.browser.phase() {
            Phase::Loading { .. } => self.view.set_file_message(Some("Loading…")),
            Phase::Failed { error } => self.view.set_file_message(Some(&error.to_string())),
            Phase::Ready { .. } => {
                self.view.set_file_message(None);
                self.view.set_active_view(mode);
                let resolved = self.published_theme;
                let icons = self.state.icons();
                let layout = self.state.browser_layout();
                // Solid tiles sit on the nudged canvas; the helper swaps in
                // the terminal backdrop under Force and the raw estimate
                // under Outline.
                let resting_base = self.resting_icon_base(resolved.surface_base.bumped());
                let viewport = self.state.viewport();
                let shell_layout = ShellLayout::calculate(
                    viewport,
                    self.state.sidebar_width(),
                    self.state.preview_open(),
                    self.state.preview_width(),
                );
                let (content_width, content_height) =
                    shell_layout.file_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
                self.grid.set_viewport_height(content_height);
                self.list.set_viewport_height(content_height);
                match mode {
                    ViewMode::Grid => {
                        let mut paint = GridPaint {
                            app,
                            icon_runtime: &mut self.icon_runtime,
                            icons,
                            resolved: &resolved,
                            wheel_step: self.state.wheel_step(),
                            resting_base,
                        };
                        self.grid.sync(
                            &self.browser,
                            layout,
                            self.hovered,
                            (content_width, content_height),
                            &mut paint,
                        );
                    }
                    ViewMode::List => {
                        let mut paint = ListPaint {
                            app,
                            icon_runtime: &mut self.icon_runtime,
                            icons,
                            resolved: &resolved,
                            wheel_step: self.state.wheel_step(),
                            resting_base,
                        };
                        self.list.sync(
                            &self.browser,
                            layout,
                            self.hovered,
                            (content_width, content_height),
                            &mut paint,
                            SystemTime::now(),
                        );
                    }
                }
            }
        }

        self.sync_top_bar(app);

        let selected = self.browser.selection().len();
        let total = self.browser.visible_entries().len();
        let mut label = format!("{selected} selected of {total}");
        if selected > 0 {
            let bytes: u64 = self
                .browser
                .visible_entries()
                .iter()
                .filter(|entry| self.browser.selection().contains(&entry.path))
                .filter_map(|entry| entry.size)
                .sum();
            label.push_str(" (");
            label.push_str(&human_bytes(bytes));
            label.push(')');
        }
        self.view.set_status(label);
        self.sync_sidebar(app);
    }
}
