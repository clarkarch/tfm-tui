//! The file area: its content geometry, pointer handling, and view sync.
//!
//! Movement is geometric: arrows step by a grid row or a list row, and they
//! never change the focused region. The file area is the projection of the
//! browser, so every handler forwards an event and the next sync rebuilds the
//! active view.

use super::ShellRuntime;
use crate::browser::geometry::{GridGeometry, tile_metrics};
use crate::browser::{Event as BrowserEvent, FocusMove, Phase, ViewMode};
use crate::fs::listing::{Entry, EntryKind};
use crate::fs::location::Location;
use crate::fs::virtual_places::trash_files_dir;
use crate::icons::catalog::{CLOCK_ROLE, FOLDER_ROLE, INFORMATION_ROLE, STAR_ROLE, TRASH_ROLE};
use crate::panes::layout::PaneSide;
use crate::shell::grid::GridPaint;
use crate::shell::status::{StatusContent, StatusEvent, StatusMessage, StatusSummary};
use crate::shell::view::{FileMessage, FileMessagePaint, StatusMotion};
use opentui::prelude::App;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// The braille frames of the running-search indicator.
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// The forced-glyph frames of the same indicator.
const ASCII_SPINNER_FRAMES: [&str; 4] = ["|", "/", "-", "\\"];
/// The quiet interval between two spinner frames.
const SPIN_INTERVAL: Duration = Duration::from_millis(110);
/// The quiet period before one window stat starts. A new request re-arms it.
const STATS_DEBOUNCE: Duration = Duration::from_millis(25);

/// Count folders and files in one entry run.
fn count_kinds<'a>(entries: impl Iterator<Item = &'a Entry>) -> (usize, usize) {
    let mut folders = 0;
    let mut files = 0;
    for entry in entries {
        match entry.kind {
            EntryKind::Directory | EntryKind::Symlink(crate::fs::listing::SymlinkKind::Directory) => folders += 1,
            EntryKind::File | EntryKind::Symlink(_) | EntryKind::Other => files += 1,
        }
    }
    (folders, files)
}

/// One location's short display name for a transient message.
pub(super) fn location_name(location: &Location) -> String {
    match location {
        Location::Recent => "Recent".to_owned(),
        Location::Starred => "Starred".to_owned(),
        Location::Directory(path) => path
            .file_name()
            .map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned()),
        Location::Archive { file, inner } => {
            let archive = file
                .file_name()
                .map_or_else(|| file.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned());
            if inner.as_os_str().is_empty() { archive } else { format!("{archive}!/{}", inner.display()) }
        }
    }
}

/// One spinner frame for the running-search caption.
pub(crate) fn spinner_frame(index: u8) -> &'static str {
    SPINNER_FRAMES.get(usize::from(index) % SPINNER_FRAMES.len()).copied().unwrap_or("⠋")
}

/// One loading frame, braille or forced glyphs.
pub(super) fn loading_frame(forced: bool, index: u8) -> &'static str {
    let frames: &[&str] = if forced { &ASCII_SPINNER_FRAMES } else { &SPINNER_FRAMES };
    frames.get(usize::from(index) % frames.len()).copied().unwrap_or("⠋")
}

/// The loading caption for one location.
///
/// Recent, Starred, and the trash directory get their place name; a folder
/// gets its basename, or its full path when it has no basename.
#[must_use]
pub(super) fn loading_caption(location: &Location, trash_dir: Option<&Path>) -> String {
    match location {
        Location::Recent => "Loading recent files…".to_owned(),
        Location::Starred => "Loading starred…".to_owned(),
        Location::Directory(path) if trash_dir.is_some_and(|trash| trash == path) => "Loading Trash…".to_owned(),
        Location::Directory(path) => {
            let name = path
                .file_name()
                .map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned());
            format!("Loading {name}…")
        }
        Location::Archive { .. } => format!("Loading {}…", location_name(location)),
    }
}

/// One painted loading line, clamped to the available width.
///
/// The caption is cut with one right ellipsis when it does not fit.
#[must_use]
pub(super) fn loading_line(frame: &str, caption: &str, width: u16) -> String {
    let budget = usize::from(width.saturating_sub(2)).max(8);
    let text = if caption.chars().count() > budget.saturating_sub(2) {
        let keep = budget.saturating_sub(3).max(1);
        let mut text: String = caption.chars().take(keep).collect();
        text.push('…');
        text
    } else {
        caption.to_owned()
    };
    format!("{frame} {text}")
}

/// One centered file-area state.
#[allow(clippy::struct_excessive_bools, reason = "danger and spinning are independent paints")]
pub(super) struct FileState {
    /// The semantic icon role above the caption.
    pub(super) role: &'static str,
    /// The main caption line.
    pub(super) caption: String,
    /// The optional faint query line.
    pub(super) detail: Option<String>,
    /// Whether the caption uses the danger color.
    pub(super) danger: bool,
    /// Whether the caption leads with an animated spinner frame.
    pub(super) spinning: bool,
}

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
    /// The file content size in cells for one pane and the current chrome.
    pub(super) fn file_content_size_for(&self, side: PaneSide) -> (u16, u16) {
        let viewport = self.state.viewport();
        let shell_layout = self.state.layout();
        // An inside-file-view drawer takes rows from the pane that hosts it.
        let terminal_open = self.state.terminal_open() && self.view.terminal_side() == side;
        shell_layout.pane_content_size(
            viewport,
            self.layout.split_visible(),
            side,
            terminal_open,
            self.state.ui_style(),
            self.state.status_bar().rows(),
            self.tab_strip_rows_for(side),
        )
    }

    /// The file content size in cells for the active pane.
    fn file_content_size(&self) -> (u16, u16) {
        self.file_content_size_for(self.active_side())
    }

    /// One page of entries in the active view, from the real content geometry.
    pub(super) fn page_size(&self) -> usize {
        let (width, height) = self.file_content_size();
        let layout = self.state.browser_layout();
        let page = match self.active_pane().tabs.browser().preferences().view {
            ViewMode::Grid => {
                let metrics = tile_metrics(layout, self.active_pane().tabs.browser().preferences().zoom);
                GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), layout.gap())
                    .page()
            }
            ViewMode::List => usize::from(height / layout.list_row_height().max(1)),
        };
        page.max(1)
    }

    /// Whether one pane's file rows are mid entrance or exit.
    ///
    /// Input waits while this is true: a navigation or press during the exit
    /// would target a document that is already being replaced.
    pub(super) fn file_transition_running(&self, side: PaneSide) -> bool {
        let pane = self.pane(side);
        pane.grid.is_transitioning() || pane.list.is_transitioning()
    }

    /// The file content width in cells.
    fn file_content_width(&self) -> u16 {
        self.file_content_size().0
    }

    /// The grid column count from the real content geometry.
    fn grid_columns(&self) -> usize {
        let (width, height) = self.file_content_size();
        let layout = self.state.browser_layout();
        let metrics = tile_metrics(layout, self.active_pane().tabs.browser().preferences().zoom);
        usize::from(
            GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), layout.gap())
                .columns(),
        )
        .max(1)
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
        let step = match self.active_pane_mut().tabs.browser().preferences().view {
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

    /// Sync the active file view from the browser projection.
    fn sync_grid_view(&mut self, app: &App, mode: ViewMode) {
        let resolved = self.published_theme;
        let icons = self.state.icons();
        let layout = self.state.browser_layout();
        // Solid tiles sit on the nudged canvas; the helper swaps in
        // the terminal backdrop under Force and the raw estimate
        // under Outline.
        let resting_base = self.resting_icon_base(resolved.surface_base.bumped());
        let (content_width, content_height) = self.file_content_size();
        let inline = self.state.inline_edit().cloned();
        let side = self.active_side();
        let index = side.index();
        #[allow(clippy::indexing_slicing, reason = "the side index is 0 or 1 and the array has two panes")]
        let pane = &mut self.panes[index];
        pane.grid.set_viewport_height(content_height);
        pane.list.set_viewport_height(content_height);
        let mut paint = GridPaint {
            app,
            icon_runtime: &mut self.icon_runtime,
            icons,
            resolved: &resolved,
            wheel_step: self.state.wheel_step(),
            resting_base,
            size_units: self.state.size_units(),
            match_highlight: self.state.match_highlight(),
            hidden_muted: self.state.hidden_muted(),
            folder_icons: self.state.folder_icons(),
            windowed_rendering: self.state.windowed_rendering(),
            smooth_scrolling: self.state.smooth_scrolling(),
            smooth_scroll_ms: self.state.smooth_scroll_ms(),
            animation: self.state.animation_spec(crate::config::AnimationSurface::Files),
            thumbs: &mut self.thumbs,
            side,
        };
        match mode {
            ViewMode::Grid => {
                pane.grid.sync(
                    pane.tabs.browser(),
                    layout,
                    pane.hovered,
                    (content_width, content_height),
                    inline.as_ref(),
                    self.dnd_hover.as_ref(),
                    &mut paint,
                );
            }
            ViewMode::List => {
                pane.list.sync(
                    pane.tabs.browser(),
                    layout,
                    pane.hovered,
                    (content_width, content_height),
                    inline.as_ref(),
                    self.dnd_hover.as_ref(),
                    &mut paint,
                    SystemTime::now(),
                );
            }
        }
        // The window is the only paintable set: an owner outside it holds a
        // decode that can never show, so prune on every sync that moved it.
        let mounted = match mode {
            ViewMode::Grid => pane.grid.mounted_indices(),
            ViewMode::List => pane.list.mounted_indices(),
        };
        self.thumbs.prune(side, mode, &mounted);
        if inline.is_some() {
            self.focus_inline();
        }
    }

    /// Sync the active file view and its centered state.
    ///
    /// Scroll-only callers use this so a wheel or glide frame does not rebuild
    /// the breadcrumb, status summary, or sidebar.
    pub(super) fn sync_file_view(&mut self, app: &App) {
        let preferences = *self.active_pane_mut().tabs.browser().preferences();
        let mode = preferences.view;
        self.state.set_preferences(preferences);
        // The inactive view must not keep a ticker from before the switch.
        match mode {
            ViewMode::Grid => {
                self.active_pane_mut().list.stop_scroll_glide();
                self.active_pane_mut().list.stop_entrance();
            }
            ViewMode::List => {
                self.active_pane_mut().grid.stop_scroll_glide();
                self.active_pane_mut().grid.stop_entrance();
            }
        }
        let state = self.file_state();
        let resolved = self.published_theme;
        let resting_base = self.resting_icon_base(resolved.surface_base.bumped());
        let icons = self.state.icons();
        {
            let side = self.active_side();
            let mut paint =
                FileMessagePaint { icon_runtime: &mut self.icon_runtime, icons, resolved: &resolved, resting_base };
            match &state {
                Some(state) => {
                    let message = FileMessage {
                        role: state.role,
                        caption: &state.caption,
                        detail: state.detail.as_deref(),
                        danger: state.danger,
                    };
                    self.view.set_file_message(side, Some(message), &mut paint);
                }
                None => self.view.set_file_message(side, None, &mut paint),
            }
        }
        if state.as_ref().is_some_and(|state| state.spinning)
            || (self.active_pane_mut().listing_cancel.is_some()
                && matches!(
                    self.active_pane_mut().tabs.browser().phase(),
                    Phase::Loading { .. } | Phase::Streaming { .. }
                ))
        {
            // The spinner covers the whole load: the placeholder window, the
            // streamed pages, and the progress line that reports them.
            self.ensure_spinner(app);
        } else {
            self.stop_spinner(app);
        }
        if matches!(self.active_pane_mut().tabs.browser().phase(), Phase::Ready { .. } | Phase::Streaming { .. })
            && state.is_none()
        {
            let side = self.active_side();
            self.view.set_active_view(side, mode);
            self.sync_grid_view(app, mode);
        }
        self.request_window_stats(app);
    }

    /// Re-arm the stats debounce while the listing still needs metadata.
    pub(super) fn request_window_stats(&mut self, app: &App) {
        if !matches!(self.active_pane_mut().tabs.browser().phase(), Phase::Ready { .. } | Phase::Streaming { .. }) {
            return;
        }
        let (window, selected) = self.stat_candidates();
        if window.is_empty() && selected.is_empty() {
            // A fully fetched or in-flight window keeps the armed timer as it is.
            return;
        }
        if let Some(timer) = self.active_pane_mut().stats_timer.take() {
            app.cancel_timer(timer);
        }
        let generation = self.active_pane_mut().tabs.browser().listing_generation();
        let epoch = self.active_pane_mut().listing_epoch;
        let pane_generation = self.active_pane().pane_generation;
        let side = Rc::clone(&self.active_pane().side);
        let proxy = self.proxy.clone();
        self.active_pane_mut().stats_timer = Some(app.set_timeout(STATS_DEBOUNCE, move |_| {
            super::listing::send_must_deliver_ui(
                &proxy,
                super::RuntimeEvent::StatsDue { side: side.get(), pane_generation, epoch, generation },
            );
        }));
    }

    /// Sync the active file view, the directory bar, and the status bar.
    pub(super) fn sync_file_area(&mut self, app: &App) {
        self.sync_tab_strip(app);
        let mode = self.active_pane_mut().tabs.browser().preferences().view;
        let viewport = self.state.viewport();
        let shell_layout = self.state.layout();
        self.sync_file_view(app);

        self.sync_top_bar(app);

        let settings = self.state.status_bar();
        let side = self.active_side();
        let split = self.layout.split_visible();
        let index = side.index();
        #[allow(clippy::indexing_slicing, reason = "the side index is 0 or 1 and the array has two panes")]
        let pane = &mut self.panes[index];
        let _ = pane.status.transition(StatusEvent::SummaryChanged, settings);
        let visible = pane.tabs.browser().visible_entries();
        let selection = pane.tabs.browser().selection();
        let selected = selection.len();
        let selected_entries: Vec<&Entry> =
            visible.iter().copied().filter(|entry| selection.contains(&entry.path)).collect();
        let selected_bytes = selected_entries.iter().filter_map(|entry| entry.size).sum();
        let (folders, files) = if selected == 0 {
            count_kinds(visible.iter().copied())
        } else {
            count_kinds(selected_entries.iter().copied())
        };
        let hidden = match pane.tabs.browser().location() {
            Location::Directory(_) => Some(u64::try_from(pane.tabs.browser().hidden_entry_count()).unwrap_or(u64::MAX)),
            Location::Recent | Location::Starred | Location::Archive { .. } => None,
        };
        let view = match mode {
            ViewMode::Grid => "Grid",
            ViewMode::List => "List",
        };
        let location = location_name(pane.tabs.browser().location());
        let summary = StatusSummary {
            selected,
            selected_bytes,
            total: visible.len(),
            folders,
            files,
            hidden,
            sort: pane.tabs.browser().preferences().sort.as_str(),
            descending: pane.tabs.browser().preferences().direction == crate::browser::SortDirection::Descending,
            view,
            location: &location,
        };
        let width =
            shell_layout.pane_status_content_width(viewport, split, side, self.state.ui_style(), settings.padding());
        let (label, align, tone) = pane.status.line(app, &summary, settings, self.state.size_units(), width);
        // Progress lines tick their spinner and counts continuously, so they
        // update at rest. A summary or a navigation/drag transient is a real
        // document change and enters with the live spec.
        let motion = match pane.status.content() {
            StatusContent::Transient { message: StatusMessage::Progress { .. }, .. } => StatusMotion::Skip,
            StatusContent::Summary | StatusContent::Transient { .. } => {
                StatusMotion::Animate(self.state.animation_spec(crate::config::AnimationSurface::StatusBar))
            }
        };
        self.view.set_status(side, label, align, tone, motion);
        self.layout_preview(shell_layout);
        self.sync_preview(app);
        self.paint_preview_info();
        self.sync_sidebar(app);
    }

    /// The centered state the file area shows for the current phase.
    fn file_state(&self) -> Option<FileState> {
        match self.active_pane().tabs.browser().phase() {
            Phase::Loading { stage: crate::browser::LoadingStage::Quiet, .. } => None,
            Phase::Loading { stage: crate::browser::LoadingStage::Placeholder, .. } => {
                let forced = self.state.icons().uses_glyphs();
                let frame = loading_frame(forced, self.active_pane().spinner_frame);
                let trash = self.places_environment.as_ref().map(|env| trash_files_dir(env.data_home()));
                let caption = loading_caption(self.active_pane().tabs.browser().location(), trash.as_deref());
                Some(FileState {
                    role: FOLDER_ROLE,
                    caption: loading_line(frame, &caption, self.file_content_width()),
                    detail: None,
                    danger: false,
                    spinning: true,
                })
            }
            Phase::Failed { error } => Some(FileState {
                role: INFORMATION_ROLE,
                caption: error.to_string(),
                detail: None,
                danger: true,
                spinning: false,
            }),
            Phase::Streaming { .. } | Phase::Ready { .. } => {
                if let Some(state) = self.search_state() {
                    return Some(state);
                }
                // A pending search keeps the old tiles on screen; falling
                // through here would flash "This folder is empty" whenever the
                // previous result set was empty.
                if self.active_pane().tabs.browser().searching() || self.active_pane().tabs.browser().visible_len() > 0
                {
                    return None;
                }
                let (role, caption) = match self.active_pane().tabs.browser().location() {
                    Location::Recent => (CLOCK_ROLE, "No recent files"),
                    Location::Starred => (STAR_ROLE, "Nothing starred yet"),
                    Location::Directory(path)
                        if self
                            .places_environment
                            .as_ref()
                            .is_some_and(|env| *path == trash_files_dir(env.data_home())) =>
                    {
                        (TRASH_ROLE, "Trash is empty")
                    }
                    Location::Directory(_) => (FOLDER_ROLE, "This folder is empty"),
                    Location::Archive { .. } => (FOLDER_ROLE, "This archive is empty"),
                };
                Some(FileState { role, caption: caption.to_owned(), detail: None, danger: false, spinning: false })
            }
        }
    }

    /// Keep one spinner timer alive while a load or search is running.
    pub(super) fn ensure_spinner(&mut self, app: &App) {
        if self.active_pane_mut().spinner_timer.is_some() {
            return;
        }
        let proxy = self.proxy.clone();
        let side = Rc::clone(&self.active_pane().side);
        let pane_generation = self.active_pane().pane_generation;
        self.active_pane_mut().spinner_timer = Some(app.set_timeout(SPIN_INTERVAL, move |_| {
            super::listing::send_must_deliver_ui(
                &proxy,
                super::RuntimeEvent::SpinnerTick { side: side.get(), pane_generation },
            );
        }));
    }

    /// Stop the spinner timer, if one is running.
    pub(super) fn stop_spinner(&mut self, app: &App) {
        if let Some(timer) = self.active_pane_mut().spinner_timer.take() {
            app.cancel_timer(timer);
        }
    }
}

#[cfg(test)]
mod listing_tests {
    use super::{loading_caption, loading_line};
    use crate::fs::location::Location;
    use std::path::{Path, PathBuf};

    #[test]
    fn loading_captions_name_the_place() {
        assert_eq!(loading_caption(&Location::Directory(PathBuf::from("/home/me/docs")), None), "Loading docs…");
        assert_eq!(loading_caption(&Location::Recent, None), "Loading recent files…");
        assert_eq!(loading_caption(&Location::Starred, None), "Loading starred…");
        assert_eq!(
            loading_caption(
                &Location::Directory(PathBuf::from("/data/Trash/files")),
                Some(Path::new("/data/Trash/files"))
            ),
            "Loading Trash…"
        );
    }

    #[test]
    fn a_root_folder_falls_back_to_its_path() {
        assert_eq!(loading_caption(&Location::Directory(PathBuf::from("/")), None), "Loading /…");
    }

    #[test]
    fn the_loading_line_clamps_with_one_right_ellipsis() {
        let line = loading_line("⠋", "loading a-very-long-folder-name…", 20);
        assert!(line.chars().count() <= 18, "{line}");
        assert!(line.ends_with('…'), "{line}");
        assert!(line.starts_with("⠋ loading "), "{line}");
    }
}
