//! Tabs: the pane's tab strip, the tab actions, and switching one tab in.
//!
//! ## States
//!
//! - The tab set itself is [`TabSet`](crate::panes::tabs::TabSet), never empty.
//! - The strip is `Hidden` with one tab unless `tab-bar` forces it, otherwise
//!   `Shown` and the mounted chips track the set.
//!
//! ## Events
//!
//! `NewTab`, `CloseTab`, `NextTab`, and `PreviousTab` from the key layer, and
//! `Activate`, `Close`, `New`, `Hover` from the strip.
//!
//! ## Effects
//!
//! A switch swaps the whole tab value in, cancels the leaving tab's work,
//! resyncs the views, and restarts a load for a tab that is still `Loading`.
//! Closing the last tab quits in this phase; the split-aware policy arrives
//! with dual pane.
//!
//! ## Invariants
//!
//! - The active tab is the only one whose browser the runtime mutates.
//! - A listing or search result stamped for the leaving tab can never land in
//!   the entering one: the pane epoch is bumped on every switch and every
//!   started job carries it.
//! - Switching never starts a read for a tab that already owns entries.

use super::ShellRuntime;
use crate::browser::Phase;
use crate::browser::history::{History, HistoryEvent};
use crate::browser::{Browser, Effect as BrowserEffect, Event as BrowserEvent};
use crate::fs::location::Location;
use crate::panes::layout::PaneSide;
use crate::panes::tabs::{TabEffect, TabEvent, TabSeed};
use crate::shell::state::{ShellEvent, WorkspaceRegion};
use crate::shell::tab_strip_view::{TabInput, TabStripModel, TabStripPaint};
use opentui::prelude::{App, Cx};
use std::path::PathBuf;

impl ShellRuntime {
    /// Whether one pane's strip takes a row right now.
    pub(super) fn tab_strip_visible_for(&self, side: PaneSide) -> bool {
        self.state.tab_bar() || self.pane(side).tabs.len() > 1
    }

    /// Whether the active pane's strip takes a row right now.
    #[cfg(test)]
    pub(super) fn tab_strip_visible(&self) -> bool {
        self.tab_strip_visible_for(self.active_side())
    }

    /// The rows one pane's strip takes from its file area.
    pub(super) fn tab_strip_rows_for(&self, side: PaneSide) -> u16 {
        u16::from(self.tab_strip_visible_for(side))
    }

    /// Project one pane's tab set into its mounted strip.
    pub(super) fn sync_tab_strip_for(&mut self, app: &App, side: PaneSide) {
        self.view.set_tab_strip_visible(side, self.tab_strip_visible_for(side));
        let avail =
            self.file_content_size_for(side).0.saturating_sub(2 * crate::shell::tab_strip_view::TAB_STRIP_PAD_X);
        let forced = self.state.tab_bar();
        let icons = self.state.icons();
        let resolved = self.published_theme;
        // The host paints `theme.background`: the nudged canvas when opaque,
        // transparent under Force. Icons flatten onto what the cell really is.
        let canvas = match self.state.transparent_bg() {
            crate::config::TransparentBg::Force => self.resting_icon_base(resolved.surface_base.bumped()),
            crate::config::TransparentBg::Off => {
                crate::shell::theme_adapter::canvas_color(&resolved, crate::config::TransparentBg::Off)
            }
        };
        let animation = self.state.animation_spec(crate::config::AnimationSurface::TabStrip);
        let index = side.index();
        #[allow(clippy::indexing_slicing, reason = "the side index is 0 or 1 and the array has two panes")]
        let pane = &mut self.panes[index];
        pane.tab_strip.set_animation_spec(animation);
        let titles: Vec<String> =
            pane.tabs.iter().map(|tab| super::files::location_name(tab.browser().location())).collect();
        // Stable per-tab identities: a reorder keeps every id, so only a real
        // add or close starts the chip entrance.
        let ids: Vec<u64> = pane.tabs.iter().map(|tab| tab.id().value()).collect();
        let model = TabStripModel {
            titles: &titles,
            active: pane.tabs.active_index(),
            forced,
            hovered: pane.tab_hovered,
            avail,
        };
        let mut paint =
            TabStripPaint { app, resolved: &resolved, icons, icon_runtime: &mut self.icon_runtime, background: canvas };
        pane.tab_strip.sync_with_ids(&model, &ids, &mut paint);
    }

    /// Project the active pane's tab set into its mounted strip.
    pub(super) fn sync_tab_strip(&mut self, app: &App) {
        self.sync_tab_strip_for(app, self.active_side());
    }

    /// Handle one pointer input from the strip.
    pub(super) fn handle_tab_input(&mut self, cx: &mut Cx<'_>, input: TabInput) {
        match input {
            TabInput::Activate { index } => {
                self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
                self.select_tab(cx.app(), index);
            }
            TabInput::Close { index } => self.close_tab(cx, Some(index)),
            TabInput::New => self.open_tab(cx.app()),
            TabInput::Reorder { from, to } => {
                if matches!(self.active_pane_mut().tabs.transition(TabEvent::Move { from, to }), TabEffect::Changed) {
                    // The active tab keeps its browser and scroll; only the set
                    // order and the active index may have moved.
                    self.sync_file_area(cx.app());
                    self.schedule_session_save(cx.app());
                }
            }
            TabInput::Hover { index, hovered } => {
                self.active_pane_mut().tab_hovered = if hovered {
                    Some(index)
                } else if self.active_pane_mut().tab_hovered == Some(index) {
                    None
                } else {
                    self.active_pane_mut().tab_hovered
                };
                self.sync_tab_strip(cx.app());
            }
        }
    }

    /// Open a tab at the active tab's location with a fresh history.
    pub(super) fn open_tab(&mut self, app: &App) {
        let location = self.active_pane_mut().tabs.browser().location().clone();
        self.open_tab_at(app, location, None);
    }

    /// Open a tab at one location with a fresh history.
    pub(super) fn open_tab_at(&mut self, app: &App, location: Location, selected: Option<PathBuf>) {
        self.capture_scroll();
        let preferences = *self.active_pane_mut().tabs.browser().preferences();
        let (browser, _effect) = Browser::start_with_selection(location.clone(), preferences, selected.clone());
        let mut history = History::new();
        history.transition(HistoryEvent::Visit { location, selected });
        let seed = TabSeed::new(browser, history);
        if !matches!(
            self.active_pane_mut().tabs.transition(TabEvent::Open(Box::new(seed))),
            TabEffect::Activated { .. }
        ) {
            return;
        }
        self.active_pane_mut().listing_epoch = self.active_pane_mut().listing_epoch.saturating_add(1);
        self.after_tab_change(app);
        self.resume_active_tab(app);
        let count = self.active_pane_mut().tabs.len();
        let active = self.active_pane_mut().tabs.active_index().saturating_add(1);
        self.push_info(app, &format!("Tab {active}/{count}"));
    }

    /// Close one tab, or the active one for `None`.
    pub(super) fn close_tab(&mut self, cx: &mut Cx<'_>, index: Option<usize>) {
        let index = index.unwrap_or_else(|| self.active_pane_mut().tabs.active_index());
        let was_active = index == self.active_pane_mut().tabs.active_index();
        if was_active {
            self.capture_scroll();
        }
        match self.active_pane_mut().tabs.transition(TabEvent::Close { index }) {
            TabEffect::LastTabClosed => {
                if self.layout.is_split() {
                    // The last tab of a pane closes that pane; only the last
                    // remaining pane quits. This is a user-initiated close, so
                    // it goes through the same setting update as the toggle:
                    // the layout, the in-memory setting, and the saved config
                    // must agree.
                    let effects = self.state.apply_config_change(crate::config::writer::ConfigChange::DualPane(false));
                    self.set_dual_pane(cx.app(), false);
                    self.apply_shell_effects(cx, effects);
                } else {
                    super::effects::quit::quit(self, cx);
                }
            }
            TabEffect::Changed => {
                if was_active {
                    self.active_pane_mut().listing_epoch = self.active_pane_mut().listing_epoch.saturating_add(1);
                    self.after_tab_change(cx.app());
                    self.resume_active_tab(cx.app());
                } else {
                    self.sync_tab_strip(cx.app());
                    self.schedule_session_save(cx.app());
                }
                let count = self.active_pane_mut().tabs.len();
                let active = self.active_pane_mut().tabs.active_index().saturating_add(1);
                self.push_info(cx.app(), &format!("Tab {active}/{count}"));
            }
            TabEffect::None | TabEffect::Activated { .. } => {}
        }
    }

    /// Activate one tab by index.
    pub(super) fn select_tab(&mut self, app: &App, index: usize) {
        if index != self.active_pane_mut().tabs.active_index() {
            self.capture_scroll();
        }
        if matches!(self.active_pane_mut().tabs.transition(TabEvent::Select { index }), TabEffect::Activated { .. }) {
            self.active_pane_mut().listing_epoch = self.active_pane_mut().listing_epoch.saturating_add(1);
            self.after_tab_change(app);
            self.resume_active_tab(app);
        }
    }

    /// Cycle to the next tab, wrapping.
    pub(super) fn next_tab(&mut self, app: &App) {
        self.capture_scroll();
        if matches!(self.active_pane_mut().tabs.transition(TabEvent::Next), TabEffect::Activated { .. }) {
            self.active_pane_mut().listing_epoch = self.active_pane_mut().listing_epoch.saturating_add(1);
            self.after_tab_change(app);
            self.resume_active_tab(app);
        }
    }

    /// Cycle to the previous tab, wrapping.
    pub(super) fn previous_tab(&mut self, app: &App) {
        self.capture_scroll();
        if matches!(self.active_pane_mut().tabs.transition(TabEvent::Previous), TabEffect::Activated { .. }) {
            self.active_pane_mut().listing_epoch = self.active_pane_mut().listing_epoch.saturating_add(1);
            self.after_tab_change(app);
            self.resume_active_tab(app);
        }
    }

    /// Remember where the leaving tab was scrolled.
    fn capture_scroll(&mut self) {
        let top = match self.active_pane_mut().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane_mut().grid.widget().scroll_position().1,
            crate::browser::ViewMode::List => self.active_pane_mut().list.widget().scroll_position().1,
        };
        self.active_pane_mut().tabs.scroll_mut().set_top(u32::from(super::super::layout::screen_cell(top)));
    }

    /// Restore the entering tab's scroll offset.
    fn restore_scroll(&mut self) {
        let top = f64::from(self.active_pane_mut().tabs.scroll().top());
        match self.active_pane_mut().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => {
                self.active_pane_mut().grid.widget().scroll_to(0.0, top);
            }
            crate::browser::ViewMode::List => {
                self.active_pane_mut().list.widget().scroll_to(0.0, top);
            }
        }
    }

    /// Cancel the leaving tab's work, resync every pane view, and restore the
    /// entering tab's scroll.
    pub(super) fn after_tab_change(&mut self, app: &App) {
        self.cancel_loading_work(app);
        self.cancel_listing_scan(app);
        self.cancel_search_work(app);
        self.cancel_stats_timer(app);
        super::dispatch::status::cancel_timer(self, app);
        let settings = self.state.status_bar();
        let _ = self.active_pane_mut().status.transition(crate::shell::status::StatusEvent::TransientCleared, settings);
        let generation = self.active_pane_mut().tabs.browser().listing_generation();
        self.reset_stats(generation);
        self.active_pane_mut().hovered = None;
        self.active_pane_mut().click_state = super::ClickState::None;
        self.active_pane_mut().crumb_press.clear();
        self.active_pane_mut().tab_hovered = None;
        let side = self.active_side();
        self.thumbs.clear_pane(side);
        self.sync_file_area(app);
        self.sync_watch(app);
        self.restore_scroll();
        self.schedule_session_save(app);
    }

    /// Re-arm the entering tab: close a stream left open, restart a read, and
    /// resume an unsettled search.
    ///
    /// A tab switch cancels the pane's shared work but cannot change the
    /// leaving tab's browser phase, so a tab left mid-`Streaming` or mid-search
    /// is settled here when it becomes active again.
    pub(super) fn resume_active_tab(&mut self, app: &App) {
        let phase = self.active_pane_mut().tabs.browser().phase();
        if matches!(phase, Phase::Loading { .. }) {
            let location = self.active_pane_mut().tabs.browser().location().clone();
            let generation = self.active_pane_mut().tabs.browser().listing_generation();
            self.apply_browser_effect(app, BrowserEffect::Load { location, generation });
        } else if matches!(phase, Phase::Streaming { .. }) {
            // The stream's worker was cancelled, so close it with the partial
            // listing already applied instead of leaving it open forever.
            let epoch = self.active_pane_mut().listing_epoch;
            let generation = self.active_pane_mut().tabs.browser().listing_generation();
            self.apply_listing_batch(app, epoch, generation, Vec::new(), true);
        }
        let unsettled_search = match self.active_pane_mut().tabs.browser().search() {
            crate::browser::Search::Open { query, scope } => {
                let unsettled = matches!(
                    scope,
                    crate::browser::SearchScope::Recursive(
                        crate::browser::SearchPhase::Pending | crate::browser::SearchPhase::Walking { .. },
                    ) | crate::browser::SearchScope::Filter(
                        crate::browser::FilterPhase::Pending | crate::browser::FilterPhase::Ranking { .. },
                    )
                );
                (!query.is_empty() && unsettled)
                    .then(|| (query.to_owned(), matches!(scope, crate::browser::SearchScope::Recursive(_))))
            }
            crate::browser::Search::Closed => None,
        };
        if let Some((query, recursive)) = unsettled_search {
            self.apply_browser_event(app, BrowserEvent::ReplaceSearch { query, recursive });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Phase;
    use crate::fs::listing::{Entry, EntryAccess, EntryKind, ListingError, StatUpdate};
    use crate::fs::location::Location;
    use crate::places::PlacesEnvironment;
    use crate::shell::runtime::ListingBackend;
    use opentui::testing::TestApp;
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Emits one page, then blocks until the test releases it.
    struct Streaming {
        started: Mutex<Sender<()>>,
        release: Mutex<Receiver<()>>,
    }

    impl ListingBackend for Streaming {
        fn scan_stream(
            &self,
            _location: &Location,
            _places: Option<&PlacesEnvironment>,
            _cancel: &AtomicBool,
            _stats: bool,
            emit: &mut dyn FnMut(Vec<Entry>, bool),
        ) -> Result<(), ListingError> {
            emit(
                vec![Entry {
                    path: std::path::PathBuf::from("/tmp/a"),
                    name: "a".into(),
                    kind: EntryKind::File,
                    access: EntryAccess::Unknown,
                    size: Some(1),
                    modified: None,
                    executable: false,
                }],
                false,
            );
            if let Ok(started) = self.started.lock() {
                let _ = started.send(());
            }
            if let Ok(release) = self.release.lock() {
                let _ = release.recv();
            }
            emit(Vec::new(), true);
            Ok(())
        }

        fn stats(&self, _dir: &Path, _names: &[OsString]) -> Vec<StatUpdate> {
            Vec::new()
        }
    }

    #[test]
    fn returning_to_a_streaming_tab_closes_its_stream() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        let (started, started_rx) = channel();
        let (release, release_rx) = channel();
        runtime.borrow_mut().listing_backend =
            Arc::new(Streaming { started: Mutex::new(started), release: Mutex::new(release_rx) });
        runtime.borrow_mut().apply_browser_event(&app, crate::browser::Event::Refresh);
        started_rx.recv_timeout(Duration::from_secs(5)).expect("the read starts");
        app.advance(Duration::ZERO);
        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().phase(), Phase::Streaming { .. }),
            "the first page leaves the tab streaming"
        );

        // Opening a tab cancels the stream, and returning sees it still open.
        runtime.borrow_mut().open_tab(&app);
        runtime.borrow_mut().select_tab(&app, 0);

        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().phase(), Phase::Ready { .. }),
            "the abandoned stream is closed on return instead of staying open forever"
        );
        // Release both held workers so the pools can shut down.
        let _ = release.send(());
        let _ = release.send(());
    }
}
