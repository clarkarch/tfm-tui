//! The local pointer gesture: press, drag, release, and cancel.
//!
//! ## States
//!
//! [`crate::dnd::Dnd`] owns `Idle`, `Pressed`, `Tripped`, and `Band`. This
//! adapter is its only caller: it resolves the target under a cell, feeds the
//! machine, and applies the effects the machine answers with.
//!
//! ## Events
//!
//! One row press arms the payload and the deferred toggle, motion trips the
//! threshold, motion then resolves a hover target, a release either commits the
//! toggle (an untripped press) or the band (a tripped background press), and
//! Escape cancels without committing anything.
//!
//! ## Invariants
//!
//! - Hit targets are resolved here; the machine never sees a cell or a widget.
//! - The terminal drawer is a target only while its host reports it open.
//! - The payload is built here, so the machine only stores it.
//! - Every effect is applied in one place, so the status line, the hover paint,
//!   the window freeze, and the band commit cannot drift apart.
//! - The release cell is authoritative: the last band hits are recomputed from
//!   it before the machine commits.
//! - The gesture gate follows `Dnd::is_live` after every feed, so Escape and the
//!   key layer never need the runtime.

use super::terminal::TerminalHost;
use super::{ClickState, ShellRuntime};
use crate::browser::Event as BrowserEvent;
use crate::dnd::{DndEffect, DndEvent, Payload, PendingItem, PendingToggle, Point, PressMods, Target};
use crate::fs::location::Location;
use crate::fs::virtual_places::trash_files_dir;
use crate::notify::Level;
use crate::panes::layout::PaneSide;
use crate::places::PlaceTarget;
use crate::shell::state::{FocusTarget, ShellEvent, WorkspaceRegion};
use opentui::prelude::{App, Cx, Modifiers};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How often a drag held on a pane edge scrolls one row.
const EDGE_SCROLL_MS: u64 = 60;

/// Framework-boundary gate that a live local gesture feeds the Escape key.
///
/// Escape cancels the gesture instead of opening the menu, so the key closure
/// needs the fact without borrowing the runtime.
#[derive(Debug, Clone)]
pub(super) struct GestureGate(Rc<Cell<bool>>);

impl GestureGate {
    pub(super) fn new() -> Self {
        Self(Rc::new(Cell::new(false)))
    }

    pub(super) fn sync(&self, live: bool) {
        self.0.set(live);
    }

    pub(super) fn is_live(&self) -> bool {
        self.0.get()
    }
}

impl ShellRuntime {
    /// One context-menu pass-through click: a press and a release at the same
    /// cell, so the selection rules stay in one place.
    pub(super) fn handle_file_click(
        &mut self,
        cx: &mut Cx<'_>,
        index: usize,
        modifiers: Modifiers,
        column: u16,
        row: u16,
    ) {
        self.press(cx, index, modifiers, column, row);
        self.release(cx, column, row);
    }

    /// The entry a press belongs to, by its pressed index or, when that index
    /// outlived its listing, by the geometry mounted under the pointer now.
    ///
    /// A row click is queued through the event loop, so a navigation that
    /// lands in between unmounts the row that was pressed. The slot index then
    /// points past the new listing; the cell under the pointer does not.
    pub(super) fn pressed_entry(&self, index: usize, column: u16, row: u16) -> Option<PathBuf> {
        if let Some(entry) = self.active_pane().tabs.browser().visible_entries().get(index) {
            return Some(entry.path.clone());
        }
        let current = match self.active_pane().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane().grid.index_for_point(column, row),
            crate::browser::ViewMode::List => self.active_pane().list.index_for_point(column, row),
        }?;
        self.active_pane().tabs.browser().visible_entries().get(current).map(|entry| entry.path.clone())
    }

    /// The keyboard owner for one uncovered press cell.
    ///
    /// Hit testing resolves against the last painted frame, so a press that
    /// lands where a widget was removed reaches this fallback with no target.
    /// Every visible region still owns its cells, so claim the one under the
    /// pointer instead of dropping the click.
    ///
    /// A suspended layer (context menu, menu, dialog, inline editor) keeps the
    /// keyboard: its own outside-click rules decide later, and they must not
    /// see the region already claimed here.
    pub(super) fn claim_region_press(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !matches!(self.state.focus_target(), FocusTarget::Workspace(_) | FocusTarget::Terminal) {
            return;
        }
        if self.view.terminal_contains_point(column, row) {
            self.apply_state_event(cx, ShellEvent::FocusTerminal);
        } else if self.view.sidebar_contains_point(column, row) {
            self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        } else if self.view.preview_contains_point(column, row) {
            self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        } else if let Some(side) = self.view.files_contains_point(column, row) {
            self.apply_state_event(cx, ShellEvent::FocusPane(side));
        }
    }

    /// Claim the file area for a press, so a later bare key reaches
    /// type-to-search even when the pressed row has gone stale.
    fn claim_file_press(&mut self, cx: &mut Cx<'_>) {
        self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
        if self.state.toolbar_mode() != Some(&crate::shell::state::ToolbarMode::Search) {
            self.apply_state_event(cx, ShellEvent::CloseToolbar);
        }
        self.apply_state_event(cx, ShellEvent::CloseContextMenu);
    }

    /// Resolve the drop target under one cell, per the plan's hit order.
    pub(super) fn drop_target(&self, column: u16, row: u16) -> Option<Target> {
        if self.terminal.is_open() && self.view.terminal_contains_point(column, row) {
            return Some(Target::Terminal);
        }
        if let Some(index) = self.sidebar.place_for_point(column, row) {
            let place = self.places.place_at(index)?;
            let PlaceTarget::Openable(Location::Directory(path)) = &place.target else {
                return None;
            };
            return Some(Target::Place { key: place.key(), trash: self.in_trash_files(path) });
        }
        // The file region is two panes: resolve the pane by its own rect before
        // anything resolves a row, so a drop on the inactive pane lands there.
        for side in [PaneSide::First, PaneSide::Second] {
            if side == PaneSide::Second && !self.layout.split_visible() {
                continue;
            }
            let pane = self.pane(side);
            // An ancestor crumb is a real directory destination and outranks
            // the rows and the pane under it.
            if let Some((_, path)) = pane.top_bar.droppable_crumb(column, row) {
                return Some(Target::Folder { path: path.clone(), trash: self.in_trash_files(&path) });
            }
            // A chip takes a single dragged folder and opens it in that tab.
            if let Some(index) = pane.tab_strip.chip_at(column, row) {
                let dragged = self.dnd.payload().or_else(|| self.dnd.session_payload());
                let only = dragged.and_then(|payload| {
                    let mut paths = payload.paths();
                    if paths.len() == 1 { paths.pop() } else { None }
                });
                if let Some(path) = only
                    && crate::sys::stat::stat(&path).is_ok_and(|metadata| crate::sys::stat::is_dir(&metadata))
                {
                    return Some(Target::Tab { pane: side, index, path });
                }
            }
            // A directory row is its own target; anything else falls through
            // to the pane, which is a target only for a real directory.
            let row_index = match pane.tabs.browser().preferences().view {
                crate::browser::ViewMode::Grid => pane.grid.index_for_point(column, row),
                crate::browser::ViewMode::List => pane.list.index_for_point(column, row),
            };
            if let Some(entry) = row_index
                .and_then(|index| pane.tabs.browser().visible_entries().get(index).map(|entry| (*entry).clone()))
            {
                // The session payload matters too: an accepted offer clears
                // the local gesture, so without it a dragged folder becomes
                // its own target again and the drop is filtered out.
                let armed = self.dnd.payload().is_some_and(|payload| payload.contains(entry.path.as_path()))
                    || self.dnd.session_payload().is_some_and(|payload| payload.contains(entry.path.as_path()));
                if entry.is_directory() && !armed {
                    return Some(Target::Folder { path: entry.path.clone(), trash: self.in_trash_files(&entry.path) });
                }
            }
            let in_pane = match pane.tabs.browser().preferences().view {
                crate::browser::ViewMode::Grid => pane.grid.contains_point(column, row),
                crate::browser::ViewMode::List => pane.list.contains_point(column, row),
            };
            if in_pane {
                let Location::Directory(cwd) = pane.tabs.browser().location() else {
                    continue;
                };
                return Some(Target::Folder { path: cwd.clone(), trash: self.in_trash_files(cwd) });
            }
        }
        None
    }

    /// Whether a local gesture is live.
    pub(super) fn gesture_live(&self) -> bool {
        self.dnd.is_live()
    }

    /// Whether one path is inside the trash files directory.
    fn in_trash_files(&self, path: &Path) -> bool {
        self.places_environment.as_ref().is_some_and(|environment| path == trash_files_dir(environment.data_home()))
    }

    /// One armed payload item for a path.
    ///
    /// An archive member path is a synthetic URI, so it is parsed back into the
    /// explicit `(archive, member)` pair the payload carries. The member is
    /// never reduced to its archive alone.
    fn payload_item(&self, path: &Path) -> PendingItem {
        let is_dir = self
            .active_pane()
            .tabs
            .browser()
            .visible_entries()
            .iter()
            .any(|entry| entry.path == path && entry.is_directory());
        if let Some((archive, member)) = member_source(path) {
            return PendingItem::member(archive, member, is_dir);
        }
        PendingItem::real(path.to_path_buf(), is_dir)
    }

    /// The armed payload for the live selection.
    fn selection_payload(&self) -> Vec<PendingItem> {
        self.active_pane().tabs.browser().selection().iter().map(|path| self.payload_item(path)).collect()
    }

    /// The configured drag threshold in cells.
    fn drag_threshold(&self) -> u16 {
        self.state.drag_threshold_cells()
    }

    /// Feed one local gesture event and apply its effects.
    fn feed_dnd(&mut self, app: &App, event: DndEvent) {
        let threshold = self.drag_threshold();
        let effects = self.dnd.transition(event, threshold);
        self.apply_dnd_effects(app, effects);
    }

    /// Apply one gesture effect.
    #[allow(clippy::too_many_lines, reason = "one effect sink keeps every gesture paint and frame in order")]
    pub(super) fn apply_dnd_effects(&mut self, app: &App, effects: Vec<DndEffect>) {
        let mut sync = false;
        for effect in effects {
            match effect {
                DndEffect::StatusDrag(count) => {
                    super::dispatch::status::show_drag(self, app, count);
                    sync = true;
                }
                DndEffect::StatusClear => {
                    super::dispatch::status::clear(self, app);
                    sync = true;
                }
                DndEffect::Hover(target) => {
                    self.dnd_hover = target;
                    self.view.set_terminal_drop(matches!(self.dnd_hover, Some(Target::Terminal)));
                    let crumb = self.dnd_hover.as_ref().and(self.dnd_hover_crumb);
                    for side in [PaneSide::First, PaneSide::Second] {
                        let index = crumb.filter(|(hovered, _)| *hovered == side).map(|(_, index)| index);
                        self.pane_mut(side).top_bar.set_drop_crumb(index);
                    }
                    sync = true;
                }
                DndEffect::Freeze(frozen) => {
                    self.active_pane_mut().grid.freeze_window(frozen);
                    self.active_pane_mut().list.freeze_window(frozen);
                }
                DndEffect::Ghost(at) => self.view.set_drag_ghost(at),
                DndEffect::Collapse(path) => {
                    self.apply_browser_event(app, BrowserEvent::Click { path });
                    sync = true;
                }
                DndEffect::Select(paths) => {
                    self.apply_browser_event(app, BrowserEvent::SetSelection(paths));
                    sync = true;
                }
                DndEffect::EmptyClick => {
                    self.apply_browser_event(app, BrowserEvent::EmptyAreaClick);
                    sync = true;
                }
                DndEffect::Write(frame) => super::dnd::write(self, app, &frame),
                DndEffect::Serve(index) => super::dnd::serve(self, app, index),
                DndEffect::SelfDrop { source, target, payload, copy } => {
                    super::dnd::self_drop(self, app, source, target, &payload, copy);
                }
                DndEffect::Trash(paths) => {
                    let paths = super::dnd::real_paths(paths);
                    self.trash_paths(app, paths, None);
                }
                DndEffect::Notify { level, title, message } => {
                    let text = if title.is_empty() { message } else { format!("{title}: {message}") };
                    match level {
                        Level::Info => self.push_info(app, &text),
                        Level::Success => self.push_success(app, &text),
                        Level::Error => self.push_error(app, &text),
                    }
                }
                DndEffect::ArmTimer { token, ms } => super::dnd::arm_timer(self, app, token, ms),
                DndEffect::CancelTimer => super::dnd::cancel_timer(self, app),
                DndEffect::Incoming(effect) => super::dnd::apply_incoming(self, app, effect),
            }
        }
        self.sync_resize_gate();
        if sync {
            self.sync_file_area(app);
        }
    }

    /// Cancel any live gesture and clear what it painted.
    ///
    /// Returns whether a gesture was live, so the caller knows the cancel
    /// already synced the file area and need not do it twice.
    pub(super) fn cancel_dnd(&mut self, app: &App) -> bool {
        self.stop_edge_scroll(app);
        if !self.dnd.owns_pointer() {
            return false;
        }
        self.active_pane_mut().click_state = ClickState::None;
        self.view.set_band(self.active_side(), None);
        self.feed_dnd(app, DndEvent::Cancel);
        true
    }

    /// A left press landed on one row: arm the payload and the deferred toggle.
    pub(super) fn press(&mut self, cx: &mut Cx<'_>, index: usize, modifiers: Modifiers, column: u16, row: u16) {
        let app = cx.app();
        self.cancel_dnd(app);
        let entry = self.pressed_entry(index, column, row);
        if let Some(path) = &entry
            && self.state.inline_path().is_some_and(|editing| editing != *path)
        {
            self.settle_inline_before_navigation(app);
        }
        // A row press stops propagation, so the file region must claim focus
        // itself or a later bare key never reaches type-to-search. Focus is
        // not about the entry, so a stale row claims it too.
        self.claim_file_press(cx);
        let Some(path) = entry else {
            return;
        };
        self.dnd.log(&format!("press index={index} cell={column},{row} path={}", path.display()));
        let selected = self.active_pane_mut().tabs.browser().selection().contains(&path);
        let at: Point = (column, row);
        let ctrl = modifiers.contains(Modifiers::CTRL);
        let extend = modifiers.contains(Modifiers::SHIFT) || modifiers.contains(Modifiers::ALT);
        let mods =
            PressMods { ctrl, shift: modifiers.contains(Modifiers::SHIFT), alt: modifiers.contains(Modifiers::ALT) };
        if ctrl {
            let mut items = self.selection_payload();
            if !selected {
                items.push(self.payload_item(&path));
            }
            self.active_pane_mut().click_state = ClickState::None;
            self.feed_dnd(
                app,
                DndEvent::PressEntry {
                    payload: Payload::new(items),
                    pending: Some(PendingToggle { path, selected: !selected }),
                    collapse: None,
                    mods,
                    at,
                },
            );
            return;
        }
        if extend {
            self.active_pane_mut().click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::RangeTo { path: path.clone() });
            let items = self.selection_payload();
            self.feed_dnd(
                app,
                DndEvent::PressEntry { payload: Payload::new(items), pending: None, collapse: None, mods, at },
            );
            return;
        }
        let now = Instant::now();
        let window = self.double_click_window();
        let double_click = matches!(
            &self.active_pane_mut().click_state,
            ClickState::Armed { path: previous, at }
                if *previous == path && now.duration_since(*at) <= window
        );
        // A press on one of several selected entries keeps the selection, so
        // the drag carries all of them; a plain release then collapses to the
        // pressed entry like any other click.
        let keeps_selection = !double_click && selected && self.active_pane_mut().tabs.browser().selection().len() > 1;
        let items = if keeps_selection {
            self.active_pane_mut().click_state = ClickState::Armed { path: path.clone(), at: now };
            self.apply_browser_event(app, BrowserEvent::FocusAt { path: path.clone() });
            self.selection_payload()
        } else {
            self.apply_browser_event(app, BrowserEvent::Click { path: path.clone() });
            if double_click {
                self.active_pane_mut().click_state = ClickState::None;
                vec![self.payload_item(&path)]
            } else {
                self.active_pane_mut().click_state = ClickState::Armed { path: path.clone(), at: now };
                // The press moved native focus to the tile; hand it back so the
                // search box keeps owning the typing.
                let toolbar_mode = self.state.toolbar_mode().cloned();
                if toolbar_mode == Some(crate::shell::state::ToolbarMode::Search) {
                    self.active_pane_mut().top_bar.focus_toolbar(toolbar_mode.as_ref());
                }
                let selection = self.active_pane_mut().tabs.browser().selection();
                if selected && selection.len() > 1 { self.selection_payload() } else { vec![self.payload_item(&path)] }
            }
        };
        let payload = Payload::new(items);
        let collapse = keeps_selection.then(|| path.clone());
        self.feed_dnd(app, DndEvent::PressEntry { payload, pending: None, collapse, mods, at });
        if double_click {
            self.apply_browser_event(app, BrowserEvent::OpenFocused);
        }
    }

    /// The pointer moved while a row holds the press.
    pub(super) fn drag(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !self.dnd.is_live() {
            return;
        }
        // A live drag is no longer a click, so a later press must not pair
        // with the armed one as a double click.
        self.active_pane_mut().click_state = ClickState::None;
        let app = cx.app();
        self.feed_dnd(app, DndEvent::Move((column, row)));
        if !self.dnd.is_live() {
            return;
        }
        self.dnd_hover_crumb = self.crumb_hover(column, row);
        let target = self.drop_target(column, row);
        self.feed_dnd(app, DndEvent::Hover(target));
        self.follow_edge(app, column, row);
        self.sync_file_area(app);
    }

    /// The left button came up after a row press.
    ///
    /// The release cell is authoritative: it is fed as the final move and
    /// resolves the target before the machine commits a local drop, so a last
    /// drag cell that never arrived cannot drop on the previous hover.
    pub(super) fn release(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !self.dnd.is_live() {
            return;
        }
        let app = cx.app();
        self.dnd.log(&format!("release cell={column},{row}"));
        self.stop_edge_scroll(app);
        self.view.set_band(self.active_side(), None);
        self.feed_dnd(app, DndEvent::Move((column, row)));
        if self.dnd.is_tripped() {
            self.dnd_hover_crumb = self.crumb_hover(column, row);
            let target = self.drop_target(column, row);
            self.feed_dnd(app, DndEvent::Hover(target));
        }
        self.feed_dnd(app, DndEvent::Release((column, row)));
        if let Some(pending) = self.dnd.pending().cloned() {
            self.active_pane_mut().click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::ToggleAt { path: pending.path });
        }
        self.sync_file_area(app);
    }

    /// A left press landed on the empty pane background.
    pub(super) fn background_press(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        let app = cx.app();
        // A background press is not a continuation of a row click.
        self.active_pane_mut().click_state = ClickState::None;
        self.cancel_dnd(app);
        self.view.set_band(self.active_side(), None);
        self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
        self.feed_dnd(app, DndEvent::PressBackground((column, row)));
    }

    /// The pointer moved while the pane background holds the press.
    pub(super) fn background_drag(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !self.dnd.is_live() {
            return;
        }
        let app = cx.app();
        self.feed_dnd(app, DndEvent::Move((column, row)));
        let hits = self.dnd.band_rect().map(|rect| self.band_paths(rect)).unwrap_or_default();
        self.dnd.set_band_hits(hits);
        // The marquee is its own absolute node, so a cell of motion only moves
        // it instead of rebuilding the row window.
        self.view.set_band(self.active_side(), self.dnd.band_rect());
    }

    /// The left button came up after a background press.
    ///
    /// The release cell is authoritative: the reported position is fed as the
    /// final move, the covered paths are recomputed from it, and only then does
    /// the machine commit, so a last drag cell that never arrived cannot leave
    /// the band one cell short.
    pub(super) fn background_release(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !self.dnd.is_live() {
            return;
        }
        let app = cx.app();
        self.stop_edge_scroll(app);
        self.feed_dnd(app, DndEvent::Move((column, row)));
        let hits = self.dnd.band_rect().map(|rect| self.band_paths(rect)).unwrap_or_default();
        self.dnd.set_band_hits(hits);
        self.view.set_band(self.active_side(), None);
        self.feed_dnd(app, DndEvent::Release((column, row)));
    }

    /// The paths whose mounted rows overlap one inclusive cell rectangle.
    fn band_paths(&self, rect: (u16, u16, u16, u16)) -> Vec<PathBuf> {
        let entries = self.active_pane().tabs.browser().visible_entries();
        let indexes = match self.active_pane().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane().grid.indexes_in_rect(rect),
            crate::browser::ViewMode::List => self.active_pane().list.indexes_in_rect(rect),
        };
        indexes.into_iter().filter_map(|index| entries.get(index).map(|entry| entry.path.clone())).collect()
    }

    /// Keep a drag on a pane edge scrolling one row per tick, or cancel it.
    pub(super) fn follow_edge(&mut self, app: &App, column: u16, row: u16) {
        if !self.dnd.is_tripped() && self.dnd.session_payload().is_none() {
            self.stop_edge_scroll(app);
            return;
        }
        if self.edge_direction(column, row).is_none() {
            self.stop_edge_scroll(app);
            return;
        }
        self.edge_scroll_cell = Some((column, row));
        if self.edge_scroll_timer.is_some() {
            return;
        }
        let proxy = self.proxy.clone();
        self.edge_scroll_timer = Some(app.set_timeout(Duration::from_millis(EDGE_SCROLL_MS), move |_| {
            let _ = proxy.send(super::RuntimeEvent::DragEdgeScroll);
        }));
    }

    /// The scroll direction a pane edge cell asks for: -1 up, 1 down.
    fn edge_direction(&self, column: u16, row: u16) -> Option<i32> {
        match self.active_pane().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane().grid.edge_scroll(column, row),
            crate::browser::ViewMode::List => self.active_pane().list.edge_scroll(column, row),
        }
    }

    /// Cancel the edge auto-scroll and forget its cell.
    pub(super) fn stop_edge_scroll(&mut self, app: &App) {
        self.edge_scroll_cell = None;
        if let Some(timer) = self.edge_scroll_timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// One auto-scroll tick: request one row, and let the scroll report re-hover.
    pub(super) fn edge_scroll_tick(&mut self, app: &App) {
        self.edge_scroll_timer = None;
        let Some((column, row)) = self.edge_scroll_cell else {
            return;
        };
        let Some(direction) = self.edge_direction(column, row) else {
            self.edge_scroll_cell = None;
            return;
        };
        match self.active_pane_mut().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => self.active_pane_mut().grid.scroll_rows(direction),
            crate::browser::ViewMode::List => self.active_pane_mut().list.scroll_rows(direction),
        }
        self.sync_file_view(app);
    }

    /// Re-resolve the hover after an auto-scroll moved the window under the pointer.
    pub(super) fn edge_scrolled(&mut self, app: &App) {
        let Some((column, row)) = self.edge_scroll_cell else {
            return;
        };
        if !self.dnd.owns_pointer() {
            self.stop_edge_scroll(app);
            return;
        }
        self.dnd_hover_crumb = self.crumb_hover(column, row);
        let target = self.drop_target(column, row);
        if self.dnd.is_live() {
            self.feed_dnd(app, DndEvent::Hover(target));
            self.sync_file_area(app);
        } else if self.dnd.session_payload().is_some() {
            super::dnd::self_hover(self, app, target, Some((column, row)));
        }
        self.follow_edge(app, column, row);
    }

    /// The pane and crumb index under one cell, checked in both visible panes.
    ///
    /// A split paints one top bar per pane, so the hit is resolved by cell
    /// against each pane's own bar instead of only the active pane's.
    pub(super) fn crumb_hover(&mut self, column: u16, row: u16) -> Option<(PaneSide, usize)> {
        let active = self.active_side();
        let mut sides = vec![active];
        if self.layout.split_visible() {
            sides.push(active.other());
        }
        sides
            .into_iter()
            .find_map(|side| self.pane_mut(side).top_bar.droppable_crumb(column, row).map(|(index, _)| (side, index)))
    }
}
/// The archive and member behind one synthetic member URI.
pub(super) fn resolve_drop_target(runtime: &ShellRuntime, target: &Target) -> Option<PathBuf> {
    match target {
        Target::Folder { path, .. } => Some(path.clone()),
        Target::Terminal | Target::Tab { .. } => None,
        Target::Place { key, .. } => {
            let index = runtime.places.places().iter().position(|place| place.key() == *key)?;
            let PlaceTarget::Openable(Location::Directory(path)) = &runtime.places.place_at(index)?.target else {
                return None;
            };
            Some(path.clone())
        }
    }
}

/// The archive and member behind one synthetic member URI.
fn member_source(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let text = path.to_str()?;
    if !text.starts_with(crate::fs::archive::scheme::SCHEME) {
        return None;
    }
    crate::fs::archive::scheme::parse(text).ok()
}
