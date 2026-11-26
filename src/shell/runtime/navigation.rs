//! Directory reads, history, and open handling.
//!
//! Every navigation source funnels through [`ShellRuntime::navigate_fresh`], so
//! history recording, scroll resets, and the browser load happen exactly once.
//! History replay never records a new visit.

use super::ShellRuntime;
use crate::browser::history::{History, HistoryEffect, HistoryEvent};
use crate::browser::{Effect as BrowserEffect, Event as BrowserEvent};
use crate::fs::listing::{Entry, ListingError, read_directory};
use crate::fs::location::Location;
use crate::fs::path_display;
use crate::fs::virtual_places::{read_recent, read_starred};
use crate::launch::Target;
use crate::shell::state::ShellEvent;
use crate::work::{Priority, WorkPool};
use opentui::prelude::App;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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
                | BrowserEvent::Refresh
                | BrowserEvent::ToggleHiddenFiles
                | BrowserEvent::ZoomIn
                | BrowserEvent::ZoomOut
                | BrowserEvent::SetSort(_)
                | BrowserEvent::ReverseSort
                | BrowserEvent::ResetPreferences(_)
                | BrowserEvent::ListingLoaded { .. }
                | BrowserEvent::ListingFailed { .. }
                | BrowserEvent::OpenSearch { .. }
                | BrowserEvent::ReplaceSearch { .. }
                | BrowserEvent::SearchLoaded { .. }
                | BrowserEvent::CloseSearch
                | BrowserEvent::ActivateSearch
        ) {
            self.hovered = None;
            self.thumbs.clear_slots();
        }
        let generation = self.browser.search_generation();
        let effect = self.browser.transition(event);
        // A new query and a close both bump the generation; anything stamped
        // with the old one must not land.
        if self.browser.search_generation() != generation {
            self.cancel_search_work(app);
        }
        self.sync_file_area(app);
        self.apply_search_effect(app, &effect);
        self.apply_browser_effect(app, effect);
    }

    /// Read one location: a real directory, or a virtual place store.
    ///
    /// A missing store is an empty listing, not an error. Without a home
    /// environment the virtual stores have nowhere to live and stay empty.
    fn read_location(&self, location: &Location) -> Result<Vec<Entry>, ListingError> {
        match location {
            Location::Directory(path) => read_directory(path),
            Location::Recent => {
                Ok(self.places_environment.as_ref().map(|env| read_recent(env.data_home())).unwrap_or_default())
            }
            Location::Starred => {
                Ok(self.places_environment.as_ref().map(|env| read_starred(env.state_home())).unwrap_or_default())
            }
        }
    }

    pub(super) fn apply_browser_effect(&mut self, app: &App, effect: BrowserEffect) {
        match effect {
            BrowserEffect::Load { location, generation } => {
                let result = self.read_location(&location);
                match result {
                    Ok(entries) => self.apply_browser_event(app, BrowserEvent::ListingLoaded { generation, entries }),
                    Err(error) => self.apply_browser_event(app, BrowserEvent::ListingFailed { generation, error }),
                }
            }
            BrowserEffect::GoHome => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.show_notice(app, "the home directory is not set".to_owned()),
            },
            BrowserEffect::Navigate { location, selected } => self.navigate_fresh(app, location, selected),
            BrowserEffect::OpenFile { path } => match std::process::Command::new("xdg-open")
                .arg(&path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    // The desktop handler is the visible outcome. One shared
                    // reaper worker waits children out so none becomes a zombie.
                    let reaper = self.reaper.get_or_insert_with(|| {
                        let processor: Arc<dyn Fn(std::process::Child) + Send + Sync> =
                            Arc::new(|mut child: std::process::Child| {
                                let _ = child.wait();
                            });
                        Arc::new(WorkPool::new(1, processor))
                    });
                    reaper.enqueue(child, Priority::Backlog, Duration::ZERO);
                }
                Err(error) => {
                    self.show_notice(app, format!("could not open {}: {error}", path_display::encode_path(&path)));
                }
            },
            BrowserEffect::CannotOpen { path } => {
                self.show_notice(
                    app,
                    format!("cannot open {}: not a file or directory", path_display::encode_path(&path)),
                );
            }
            BrowserEffect::None | BrowserEffect::ScheduleSearch { .. } | BrowserEffect::Walk { .. } => {}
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
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.history.transition(HistoryEvent::Visit { location: location.clone(), selected: selected.clone() });
        self.grid.reset_scroll();
        self.list.reset_scroll();
        self.click_state = super::ClickState::None;
        let event = match focus {
            FreshFocus::Entry => BrowserEvent::Navigate { location, selected },
            FreshFocus::None => BrowserEvent::NavigateUnfocused { location },
        };
        let target = match &event {
            BrowserEvent::Navigate { location, .. } | BrowserEvent::NavigateUnfocused { location } => {
                super::files::location_name(location)
            }
            _ => String::new(),
        };
        let changed = match &event {
            BrowserEvent::Navigate { location, .. } | BrowserEvent::NavigateUnfocused { location } => {
                location != self.browser.location()
            }
            _ => false,
        };
        if changed {
            self.show_navigation_transient(app, target);
        }
        self.apply_browser_event(app, event);
    }

    /// Replay history without recording a new visit.
    pub(super) fn navigate_history(&mut self, app: &App, forward: bool) {
        let event = if forward { HistoryEvent::Forward } else { HistoryEvent::Back };
        let HistoryEffect::Navigate { location, selected } = self.history.transition(event) else {
            return;
        };
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.grid.reset_scroll();
        self.list.reset_scroll();
        self.click_state = super::ClickState::None;
        let Some((target, changed)) =
            Some((super::files::location_name(&location), location != *self.browser.location()))
        else {
            return;
        };
        if changed {
            self.show_navigation_transient(app, target);
        }
        self.apply_browser_event(app, BrowserEvent::Navigate { location, selected });
    }
}
