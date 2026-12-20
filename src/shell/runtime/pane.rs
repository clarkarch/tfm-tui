//! The runtime state owned by one pane.
//!
//! The workspace holds two of these in a side-indexed array, one per
//! [`PaneSide`](crate::panes::layout::PaneSide), and everything that belongs to
//! a pane lives here instead of on the shared runtime: the tab set (each tab
//! carries its browser, history, and scroll memory), the two file views, the
//! folder watch, search and listing jobs, metadata stats, pointer hover and
//! click state, the directory bar, and the status model.
//!
//! Access goes through [`ShellRuntime::active_pane`] and
//! [`ShellRuntime::active_pane_mut`] for the focused pane, or the side
//! selectors for one named pane; the tab API is
//! [`TabSet`](crate::panes::tabs::TabSet)'s own narrow surface. The layout owns
//! which side is active, and a pane swap moves whole runtime values between the
//! two slots.

use super::listing;
use super::search::SearchJob;
use super::topbar::CrumbPress;
use super::watch;
use super::{ClickState, GridView, ListView, StatusModel, TopBarView};
use crate::panes::tabs::TabSet;
use crate::shell::tab_strip_view::TabStripView;
use crate::work::WorkPool;
use opentui::app::TimerId;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The state and mounted views owned by one pane.
#[allow(clippy::struct_excessive_bools, reason = "the stats flags are independent runtime facts of one metadata pass")]
pub(super) struct PaneRuntime {
    /// The pane's tabs. Every tab owns its browser, history, and scroll.
    pub(super) tabs: TabSet,
    pub(super) grid: GridView,
    pub(super) list: ListView,
    /// The live folder watch for the active tab's directory.
    pub(super) watch: watch::FolderWatch,
    pub(super) search_timer: Option<TimerId>,
    pub(super) search_cancel: Option<Arc<AtomicBool>>,
    pub(super) search_pool: Option<Arc<WorkPool<SearchJob>>>,
    pub(super) listing_pool: Option<Arc<WorkPool<listing::ListingJob>>>,
    pub(super) listing_cancel: Option<Arc<AtomicBool>>,
    /// The generation the fetched and failed sets belong to.
    pub(super) listing_generation: u64,
    /// The armed loading delay, stamped by its generation.
    pub(super) loading_timer: Option<(TimerId, u64)>,
    /// The armed stats debounce.
    pub(super) stats_timer: Option<TimerId>,
    pub(super) stats_fetched: BTreeSet<PathBuf>,
    pub(super) stats_failed: BTreeSet<PathBuf>,
    pub(super) stats_in_flight: BTreeSet<PathBuf>,
    /// A full metadata pass already landed for this generation.
    pub(super) stats_complete: bool,
    /// A full metadata pass is queued or in flight for this generation.
    pub(super) stats_full_requested: bool,
    /// The live scan itself stats every entry, so its pages settle the pass.
    pub(super) stats_full_scan: bool,
    /// A metadata change landed while a full pass was in flight, so the pass
    /// must not mark the generation complete.
    pub(super) stats_invalidated: bool,
    pub(super) hovered: Option<usize>,
    pub(super) click_state: ClickState,
    /// The breadcrumb double-click arm for this pane.
    pub(super) crumb_press: CrumbPress,
    pub(super) top_bar: TopBarView,
    pub(super) status: StatusModel,
    /// The mounted tab strip for this pane.
    pub(super) tab_strip: TabStripView,
    /// The armed spinner tick for this pane's loading state.
    pub(super) spinner_timer: Option<TimerId>,
    /// The current spinner frame.
    pub(super) spinner_frame: u8,
    /// The armed transient-status expiry for this pane.
    pub(super) status_timer: Option<TimerId>,
    /// The chip under the pointer, if any.
    pub(super) tab_hovered: Option<usize>,
    /// A pane-wide stamp on listing work, so a late page from a hidden tab
    /// can never land in the visible one even when both browsers share a
    /// generation number.
    pub(super) listing_epoch: u64,
}

impl PaneRuntime {
    /// A pane with one tab and idle jobs.
    pub(super) fn new(
        tabs: TabSet,
        grid: GridView,
        list: ListView,
        top_bar: TopBarView,
        tab_strip: TabStripView,
    ) -> Self {
        Self {
            tabs,
            grid,
            list,
            watch: watch::FolderWatch::off(),
            search_timer: None,
            search_cancel: None,
            search_pool: None,
            listing_pool: None,
            listing_cancel: None,
            listing_generation: 0,
            loading_timer: None,
            stats_timer: None,
            stats_fetched: BTreeSet::new(),
            stats_failed: BTreeSet::new(),
            stats_in_flight: BTreeSet::new(),
            stats_complete: false,
            stats_full_requested: false,
            stats_full_scan: false,
            stats_invalidated: false,
            hovered: None,
            click_state: ClickState::None,
            crumb_press: CrumbPress::Idle,
            top_bar,
            status: StatusModel::new(),
            tab_strip,
            spinner_timer: None,
            spinner_frame: 0,
            status_timer: None,
            tab_hovered: None,
            listing_epoch: 0,
        }
    }
}
