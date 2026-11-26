//! The directory bar: navigation buttons, breadcrumbs, sort popup, and path
//! editor.
//!
//! The bar is a projection of the browser location, the history, and the shell
//! toolbar state. Nothing here owns its own copy: every handler forwards to the
//! owner and the next sync rebuilds the bar.

use super::ShellRuntime;
use crate::browser::{Event as BrowserEvent, SortMode};
use crate::fs::location::{Location, resolve_target};
use crate::shell::layout::ShellLayout;
use crate::shell::state::{ShellEvent, ToolbarMode, WorkspaceRegion};
use crate::shell::top_bar::{NavButton, TopBarClick, TopBarHover, TopBarModel, TopBarPaint};
use crate::sys;
use opentui::prelude::{App, Cx};
use std::path::Path;

/// Where the root crumb's label comes from.
///
/// Production reads the machine's hostname. An injected label keeps tests
/// deterministic, so they never render the machine's real name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RootLabel {
    /// Read the machine's hostname, falling back to `Root`.
    Machine,
    /// A fixed injected label; an empty label falls back to `Root`.
    Fixed(String),
}

/// The machine's hostname, when one can be read.
///
/// The hostname file is the one source that works without extra crates. An
/// unreadable or empty file leaves the root crumb on its `Root` fallback.
fn machine_name() -> Option<String> {
    let fd = sys::file::open_read(Path::new("/etc/hostname")).ok()?;
    let read = sys::file::read_to_string_capped(&fd, 256).ok()?;
    hostname_from(&read.text)
}

/// The trimmed hostname in raw file contents, when it is usable.
pub(super) fn hostname_from(contents: &str) -> Option<String> {
    let name = contents.trim();
    if name.is_empty() { None } else { Some(name.to_owned()) }
}

/// Resolve the root crumb's label source into a display label.
///
/// The machine source reads the hostname; an injected label is used as it
/// stands, so a test never renders the machine's real name.
pub(super) fn resolve_root_label(source: RootLabel) -> Option<String> {
    match source {
        RootLabel::Machine => machine_name(),
        RootLabel::Fixed(label) => Some(label),
    }
}

impl ShellRuntime {
    /// Sync the top bar from the live browser, history, and shell state.
    pub(super) fn sync_top_bar(&mut self, app: &App) {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let resolved = self.published_theme;
        let resting_base = self.resting_icon_base(resolved.surface_base.bumped());
        let location = self.browser.location().clone();
        let home = self.places_environment.as_ref().map(|env| env.home().to_path_buf());
        let toolbar = self.state.toolbar_mode().cloned();
        let model = TopBarModel {
            location: &location,
            home: home.as_deref(),
            root_label: self.root_label.as_deref(),
            history: &self.history,
            sort: self.browser.preferences().sort,
            direction: self.browser.preferences().direction,
            toolbar: toolbar.as_ref(),
            search: self.browser.query(),
            ui_style: self.state.ui_style(),
            transparent_bg: self.state.transparent_bg(),
            viewport,
            layout,
            notice_visible: self.state.notice().is_some(),
            top_status_rows: if self.state.status_bar().enabled()
                && self.state.status_bar().position() == crate::config::BarPosition::Top
            {
                self.state.status_bar().rows()
            } else {
                0
            },
        };
        let mut paint = TopBarPaint {
            app,
            icon_runtime: &mut self.icon_runtime,
            icons: self.state.icons(),
            resolved: &resolved,
            resting_base,
        };
        self.top_bar.sync(&model, &mut paint);
    }

    pub(super) fn handle_top_bar_click(&mut self, cx: &mut Cx<'_>, click: TopBarClick) {
        match click {
            TopBarClick::Back => self.navigate_history(cx.app(), false),
            TopBarClick::Forward => self.navigate_history(cx.app(), true),
            TopBarClick::Sort => self.open_sort_menu(cx),
            TopBarClick::Search => self.toggle_search(cx),
            TopBarClick::Crumb(target) => self.handle_crumb_click(cx, target),
            TopBarClick::SortRow(mode) => self.activate_sort_row(cx, mode),
        }
    }

    pub(super) fn handle_top_bar_hover(&mut self, app: &App, target: TopBarHover, hovered: bool) {
        match target {
            TopBarHover::Back => self.top_bar.set_nav_hover(NavButton::Back, hovered),
            TopBarHover::Forward => self.top_bar.set_nav_hover(NavButton::Forward, hovered),
            TopBarHover::Sort => self.top_bar.set_sort_hover(hovered),
            TopBarHover::Search => self.top_bar.set_search_hover(hovered),
            TopBarHover::Crumb { generation, index } => self.top_bar.set_crumb_hover(generation, index, hovered),
            TopBarHover::SortRow(mode) => self.top_bar.set_row_hover(mode, hovered),
        }
        self.sync_top_bar(app);
    }

    /// Toggle the search box from the search control.
    fn toggle_search(&mut self, cx: &mut Cx<'_>) {
        if self.state.toolbar_mode() == Some(&ToolbarMode::Search) {
            self.close_search(cx);
            return;
        }
        // Any other toolbar control closes before the box opens.
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(cx.app(), effect);
        }
        for effect in self.state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files)) {
            self.apply_effect(cx.app(), effect);
        }
        let recursive = self.state.recursive_search();
        self.open_search(cx, String::new(), recursive);
    }

    /// Open the sort popup, superseding an open path editor first.
    fn open_sort_menu(&mut self, cx: &mut Cx<'_>) {
        if matches!(self.state.toolbar_mode(), Some(ToolbarMode::PathEditor { .. })) {
            self.apply_state_event(cx, ShellEvent::CloseToolbar);
        }
        let selected = self.browser.preferences().sort;
        self.apply_state_event(cx, ShellEvent::OpenSortMenu { selected });
    }

    fn handle_crumb_click(&mut self, cx: &mut Cx<'_>, target: Location) {
        // Focus the file region; this also closes an open path editor.
        self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
        if target == *self.browser.location() {
            // The current crumb is a no-op beyond restoring file focus.
            return;
        }
        self.navigate_fresh(cx.app(), target, None);
    }

    /// Activate one sort row: a different mode sets it, the active mode reverses.
    fn activate_sort_row(&mut self, cx: &mut Cx<'_>, mode: SortMode) {
        let event = if mode == self.browser.preferences().sort {
            BrowserEvent::ReverseSort
        } else {
            BrowserEvent::SetSort(mode)
        };
        self.apply_browser_event(cx.app(), event);
        self.apply_state_event(cx, ShellEvent::CloseToolbar);
    }

    pub(super) fn handle_path_submit(&mut self, cx: &mut Cx<'_>, text: &str) {
        let home = self.places_environment.as_ref().map(|env| env.home().to_path_buf());
        let current = self.browser.location().clone();
        match resolve_target(text, &current, home.as_deref()) {
            Ok(location) => self.apply_state_event(cx, ShellEvent::CommitPathEditor { location }),
            Err(error) => self.show_notice(cx.app(), error.to_string()),
        }
    }

    /// Route one toolbar Input change to the active toolbar owner.
    pub(super) fn handle_toolbar_changed(&mut self, cx: &mut Cx<'_>, value: &str) {
        match self.state.toolbar_mode() {
            Some(ToolbarMode::PathEditor { .. }) => {
                self.apply_state_event(cx, ShellEvent::ChangePathDraft { draft: value.to_owned() });
            }
            Some(ToolbarMode::Search) => self.replace_search(cx.app(), value.to_owned()),
            Some(ToolbarMode::SortMenu { .. }) | None => {}
        }
    }

    /// Route one toolbar Input submit to the active toolbar owner.
    pub(super) fn handle_toolbar_submit(&mut self, cx: &mut Cx<'_>, value: &str) {
        match self.state.toolbar_mode() {
            Some(ToolbarMode::PathEditor { .. }) => self.handle_path_submit(cx, value),
            Some(ToolbarMode::Search) => self.activate_search(cx),
            Some(ToolbarMode::SortMenu { .. }) | None => {}
        }
    }
}
