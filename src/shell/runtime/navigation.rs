//! Directory reads, history, and open handling.
//!
//! Every navigation source funnels through [`ShellRuntime::navigate_fresh`], so
//! history recording, scroll resets, and the browser load happen exactly once.
//! History replay never records a new visit.
//!
//! Open is tfm-first: the browser opens a directory in process and only a file
//! reaches the desktop. A file member inside an archive is copied out through
//! the staged extraction landing instead of being opened as a real path, and
//! the other in-process views claim a file by emitting their own effect before
//! `OpenFile`. [`ShellRuntime::open_in_default_app`] is the one system
//! hand-off, also used by the `Open With Default App` menu row.

mod listing;
mod open;
mod privileged;

pub(super) use open::{OpenOutcome, launch_detached};

use super::ShellRuntime;
use crate::browser::history::{History, HistoryEffect, HistoryEvent};
use crate::browser::{Effect as BrowserEffect, Event as BrowserEvent};
use crate::fs::location::Location;
use crate::launch::Target;
use crate::notify::text::path_name;
use crate::shell::state::ShellEvent;
use opentui::prelude::App;
use std::path::{Path, PathBuf};

/// Seed the navigation history with the launch location as its first entry.
pub(super) fn seed_history(target: &Target) -> History {
    let mut history = History::new();
    history.transition(HistoryEvent::Visit {
        location: Location::Directory(target.directory.clone()),
        selected: target.selected.clone(),
    });
    history
}

/// What one fresh navigation should focus once its listing lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreshFocus {
    /// Focus the selected path, or the first entry when no path is given.
    Entry,
    /// Focus nothing. The sidebar navigates this way: its cursor keeps the
    /// keyboard, so highlighting the first file would point at an unchosen file.
    None,
}

impl ShellRuntime {
    pub(super) fn apply_browser_event(&mut self, app: &App, event: BrowserEvent) {
        // A changed listing invalidates the hovered index: the same slot can
        // name a different entry under a stationary pointer.
        if matches!(
            event,
            BrowserEvent::Navigate { .. }
                | BrowserEvent::NavigateUnfocused { .. }
                | BrowserEvent::Refresh
                | BrowserEvent::ToggleHiddenFiles
                | BrowserEvent::ZoomIn
                | BrowserEvent::ZoomOut
                | BrowserEvent::SetSort(_)
                | BrowserEvent::ReverseSort
                | BrowserEvent::ResetPreferences(..)
                | BrowserEvent::ListingBatch { .. }
                | BrowserEvent::ListingFailed { .. }
                | BrowserEvent::OpenSearch { .. }
                | BrowserEvent::ReplaceSearch { .. }
                | BrowserEvent::SearchLoaded { .. }
                | BrowserEvent::CloseSearch
                | BrowserEvent::ActivateSearch
        ) {
            self.active_pane_mut().hovered = None;
            let side = self.active_side();
            self.thumbs.clear_pane(side);
        }
        let search_generation = self.active_pane_mut().tabs.browser().search_generation();
        let generation = self.active_pane_mut().tabs.browser().listing_generation();
        let effect = self.active_pane_mut().tabs.browser_mut().transition(event);
        let next_generation = self.active_pane_mut().tabs.browser().listing_generation();
        if next_generation != generation {
            self.cancel_listing_scan(app);
            self.reset_stats(next_generation);
        }
        // A new query and a close both bump the generation; anything stamped
        // with the old one must not land.
        if self.active_pane_mut().tabs.browser().search_generation() != search_generation {
            self.cancel_search_work(app);
        }
        self.sync_file_area(app);
        self.sync_watch(app);
        self.apply_search_effect(app, &effect);
        self.apply_browser_effect(app, effect);
        self.ensure_sort_stats(app);
        self.schedule_session_save(app);
    }

    pub(super) fn apply_browser_effect(&mut self, app: &App, effect: BrowserEffect) {
        match effect {
            BrowserEffect::Load { location, generation } => self.start_listing(app, location, generation),
            BrowserEffect::GoHome => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.push_info(app, "Can't open home: no home folder is set."),
            },
            BrowserEffect::Navigate { location, selected } => self.navigate_fresh(app, location, selected),
            BrowserEffect::OpenFile { path } => self.open_in_default_app(app, &path),
            BrowserEffect::OpenArchiveMember { archive, member } => {
                let destination = archive.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
                self.start_extract_batch(app, vec![archive], destination, &crate::ops::ExtractMembers::One(member));
            }
            BrowserEffect::CannotOpen { path } => {
                self.push_error(app, &format!("Couldn't open {}: not a file or folder.", path_name(&path)));
            }
            // Every Error effect comes from a failed listing, whose typed error
            // is already rendered with a basename in `apply_listing_failed`.
            BrowserEffect::Error(_)
            | BrowserEffect::ErrorThen { .. }
            | BrowserEffect::None
            | BrowserEffect::ScheduleSearch { .. }
            | BrowserEffect::Walk { .. }
            | BrowserEffect::RankFilter { .. } => {}
        }
    }

    /// The single entry point for fresh navigation.
    ///
    /// Every navigation source records a history visit through here. An open
    /// toolbar control is superseded without committing, the file views reset
    /// their scroll, and the browser loads the new location.
    pub(super) fn navigate_fresh(&mut self, app: &App, location: Location, selected: Option<PathBuf>) {
        self.navigate_with(app, location, selected, FreshFocus::Entry);
    }

    /// Navigate from the sidebar, leaving no entry focused.
    ///
    /// The sidebar keeps the keyboard after a place click or Enter, so the
    /// listing shows no focus highlight until the file area takes over.
    pub(super) fn navigate_unfocused(&mut self, app: &App, location: Location) {
        self.navigate_with(app, location, None, FreshFocus::None);
    }

    fn navigate_with(&mut self, app: &App, location: Location, selected: Option<PathBuf>, focus: FreshFocus) {
        self.prepare_navigation(app);
        self.active_pane_mut()
            .tabs
            .history_mut()
            .transition(HistoryEvent::Visit { location: location.clone(), selected: selected.clone() });
        let changed = location != *self.active_pane_mut().tabs.browser().location();
        let target = super::files::location_name(&location);
        let event = match focus {
            FreshFocus::Entry => BrowserEvent::Navigate { location, selected },
            FreshFocus::None => BrowserEvent::NavigateUnfocused { location },
        };
        if changed {
            crate::log::debug("nav", &format!("open {target}"));
        }
        self.announce_navigation(app, target, changed);
        self.apply_browser_event(app, event);
    }

    /// Reset the views for a navigation that leaves the current listing.
    ///
    /// The visible row will unmount, so typing must go to the model until the
    /// listing decides whether the edited path is mounted again.
    fn prepare_navigation(&mut self, app: &App) {
        self.view.focus_adapter().set_inline_focused(false);
        let editor_open =
            matches!(self.state.toolbar_mode(), Some(crate::shell::state::ToolbarMode::PathEditor { .. }));
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        if editor_open {
            self.resolve.invalidate();
        }
        self.active_pane_mut().grid.reset_scroll();
        self.active_pane_mut().list.reset_scroll();
        self.active_pane_mut().click_state = super::ClickState::None;
    }

    /// Announce a navigation that actually leaves the current location.
    fn announce_navigation(&mut self, app: &App, target: String, changed: bool) {
        if changed {
            super::dispatch::status::show_navigation_transient(self, app, target);
        }
    }

    /// Replay history without recording a new visit.
    pub(super) fn navigate_history(&mut self, app: &App, forward: bool) {
        let event = if forward { HistoryEvent::Forward } else { HistoryEvent::Back };
        let HistoryEffect::Navigate { location, selected } =
            self.active_pane_mut().tabs.history_mut().transition(event)
        else {
            return;
        };
        self.prepare_navigation(app);
        let changed = location != *self.active_pane_mut().tabs.browser().location();
        let target = super::files::location_name(&location);
        crate::log::debug("nav", &format!("history {} {target}", if forward { "forward" } else { "back" }));
        self.announce_navigation(app, target, changed);
        self.apply_browser_event(app, BrowserEvent::Navigate { location, selected });
    }
}
