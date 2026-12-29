//! The shared `OpenTUI` mounted-row adapter for the grid and list views.
//!
//! ## States
//!
//! The adapter owns a scroll box with one absolute canvas child and a pool of
//! reusable rows. Only the rows named by [`RowWindow`] are mounted. The pool and
//! its geometry sit behind `Rc<RefCell<Rows>>` because the scroll hook needs
//! them while the view holds them; the window itself stays a plain domain value.
//!
//! A pool under the windowing toggle holds at most
//! `(viewport_rows + 4) * columns` slots. With the toggle off it holds one slot
//! per entry. Grid rows can be several entries and several cells tall; list rows
//! are one entry and one column each.
//!
//! The two presentations are [`RowStyle::Grid`] and [`RowStyle::List`]. They
//! differ in geometry, cell planning, and a few paint details: the probe and
//! ticker channel, canvas height, and grid-only thumbnail restoration. Every
//! other method is one shared copy.
//!
//! ## Events
//!
//! `sync` re-derives the geometry, asks the window for an effect, and presents
//! exactly the window rows. The scroll hook runs the same follow synchronously,
//! so a moved row paints in the frame that moved it, then sends
//! `RuntimeEvent::FileViewScrolled` for the runtime-side work. `reset_scroll`
//! returns to the top after a navigation. Row clicks, row hovers, and empty-area
//! clicks arrive as runtime events.
//!
//! ## Invariants
//!
//! - Only window rows are mounted, each by one slot at most.
//! - A slot's pointer target and its state are written together, and the click
//!   and hover closures read the target, so a reused row never reports the
//!   entry it held before and a leaving row reports nothing.
//! - The label cache covers the window plus one viewport of overscan, so a
//!   slide can label every entered row in the same frame. A missing label
//!   mounts blank and the same sync repaints it.
//! - The pool never exceeds the current bound. A shrink clears the canvas and
//!   re-adds the retained roots.
//! - The mounted indices equal `RowWindow::rows()` after every effect.
//! - A row is hidden before it leaves the window, so it cannot keep a paint
//!   slot.
//! - Grid icons keep a 2:1 cell ratio, a physically square pixel box. List icons
//!   are two cells wide by one cell tall, also a square pixel box.
//! - The flatten background matches the surface behind the icon.
//! - Selection uses the accent-derived surface, hover the subtle palette
//!   surface, and keyboard focus the transient surface.
//! - The focused row is scrolled into view when the focus index changes.
//! - A grid wheel notch moves whole terminal cells, so the first and last tile
//!   rows can be partially visible. The window's two-row overscan covers the
//!   extra row, and `visible_rows` still names every row the viewport touches.
//! - Row clicks stop propagation; only empty-area clicks clear the selection.
//! - The inline-edited row hides its primary label and shows its focused input
//!   in the label's place; every other mounted row shows the label.
//! - The two style branches may differ only in geometry, cell composition, and
//!   the documented paint details. A shared method that grows a new style
//!   branch is a smell to fix in review.

use super::entry_cache::EntryCache;
use super::probe;
use super::runtime::RuntimeEvent;
use super::scroll_glide::{Glide, MAX_GLIDE_CELLS, MIN_GLIDE_CELLS};
use super::surfaces::{self, Emphasis, Surfaces};
use super::view_window::{RowWindow, WindowEffect};
use crate::browser::ViewMode;
use crate::browser::geometry::{BrowserLayout, TileMetrics, WrapMode};
use crate::browser::{Browser, Focus};
use crate::config::ThumbnailFit;
use crate::dnd::Target;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSlotSize};
use crate::icons::view::{IconView, MountOutcome};
use crate::icons::{IconRecipe, IconSettings};
use crate::places::FolderHints;
use crate::shell::inline_edit::InlineEdit;
use crate::shell::runtime::ThumbnailState;
use crate::theme::{Color, ResolvedTheme};
use crate::thumbs::ThumbnailKey;
use crate::thumbs::ThumbnailPixels;
use crate::thumbs::ThumbnailPlan;
use opentui::native::ImageFit;
use opentui::prelude::AnimationTick;
use opentui::prelude::{
    App, AppProxy, Color as OpenColor, Container, Edge, FlexDirection, Input, ScrollBox, Text, Theme, View, Widget,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::SystemTime;

mod entrance;
mod geometry;
mod labels;
mod pool;
mod present;
mod sync;
mod window;

use entrance::{RowEntrance, RowTarget, SlotState};
use geometry::{grid_geometry, list_geometry};
pub(crate) use window::{attach_wheel, attach_wheel_instant};
use window::{current_top, merge_effect, visible_rows};

/// The list icon slot: two cells wide by one cell tall.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The list size column width in cells.
const SIZE_WIDTH: u16 = 9;
/// The list modified column width in cells.
const MODIFIED_WIDTH: u16 = 16;
/// The list metadata cell: modified, a separator, and size.
const META_WIDTH: u16 = SIZE_WIDTH + MODIFIED_WIDTH + 1;
/// The list non-name columns and gaps: icon, metadata, and two gaps.
const NAME_CHROME: u16 = ICON_SLOT.width() + META_WIDTH + 2;
/// Which presentation a mounted-row adapter drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowStyle {
    /// Multi-column tiles.
    Grid,
    /// One entry per row with size and modified columns.
    List,
}

impl RowStyle {
    /// The browser view mode this style presents.
    const fn view_mode(self) -> ViewMode {
        match self {
            Self::Grid => ViewMode::Grid,
            Self::List => ViewMode::List,
        }
    }
}

/// The intersection of one slot rectangle with the scroll viewport, as
/// `(left, top, right, bottom)` edges. A fully outside rectangle collapses to
/// an empty span.
fn clipped_rect(viewport: opentui::prelude::Rect, rect: opentui::prelude::Rect) -> (f64, f64, f64, f64) {
    let left = rect.screen_x.max(viewport.screen_x);
    let top = rect.screen_y.max(viewport.screen_y);
    let right = (rect.screen_x + f64::from(rect.width)).min(viewport.screen_x + f64::from(viewport.width));
    let bottom = (rect.screen_y + f64::from(rect.height)).min(viewport.screen_y + f64::from(viewport.height));
    (left, top, right.max(left), bottom.max(top))
}

/// The whole disposition of one mounted-row adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    geometry: RowGeometry,
    wrap: WrapMode,
}

/// The rows one sync pass should mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowGeometry {
    Grid { metrics: TileMetrics, gap: u16, columns: u32, usable_width: u16 },
    List { row_height: u16, name_width: u16, usable_width: u16 },
}

/// The cells and colors one row should present.
struct CellPlan {
    cells: Vec<String>,
    fgs: Vec<OpenColor>,
    background: OpenColor,
    match_ranges: Vec<(usize, usize)>,
}

/// The framework inputs for one row sync pass.
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent paint flag")]
pub(crate) struct RowPaint<'a> {
    /// The app that owns the widgets.
    pub(crate) app: &'a App,
    /// The shared icon engine.
    pub(crate) icon_runtime: &'a mut IconRuntime,
    /// The icon presentation settings.
    pub(crate) icons: IconSettings,
    /// The published theme.
    pub(crate) resolved: &'a ResolvedTheme,
    /// The global byte-size display units.
    pub(crate) size_units: crate::config::SizeUnits,
    /// The wheel step in cells per notch.
    pub(crate) wheel_step: u16,
    /// The surface behind resting rows: the canvas base, or the detected
    /// terminal background under Force.
    pub(crate) resting_base: Color,
    /// Whether matched characters are tinted.
    pub(crate) match_highlight: bool,
    /// Whether dot-prefixed folders use the muted text color.
    pub(crate) hidden_muted: bool,
    /// Whether folder identity, lock, and link artwork is shown.
    pub(crate) folder_icons: bool,
    /// Whether only the visible rows plus overscan are mounted.
    pub(crate) windowed_rendering: bool,
    /// Whether wheel and focus scrolls glide.
    pub(crate) smooth_scrolling: bool,
    /// The drain budget for one scroll burst in milliseconds.
    pub(crate) smooth_scroll_ms: u16,
    /// The file view's entrance and exit spec.
    pub(crate) animation: crate::config::AnimationSpec,
    /// The pane whose rows this pass paints.
    pub(crate) side: crate::panes::layout::PaneSide,
    /// One owner per visible thumbnail slot.
    pub(crate) thumbs: &'a mut ThumbnailState,
}

/// The shared presentation inputs for one sync pass.
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent paint flag")]
struct RowContext<'a> {
    app: &'a App,
    layout: BrowserLayout,
    icon_runtime: &'a mut IconRuntime,
    icons: IconSettings,
    resolved: &'a ResolvedTheme,
    size_units: crate::config::SizeUnits,
    now: SystemTime,
    generation: u64,
    selection: &'a BTreeSet<PathBuf>,
    hovered: Option<u32>,
    focused: Option<&'a PathBuf>,
    resting_base: Color,
    selected_surface: Color,
    selected_text: Color,
    match_highlight: bool,
    hidden_muted: bool,
    folder_icons: bool,
    inline: Option<&'a InlineEdit>,
    drop_hover: Option<&'a Target>,
    thumbs: &'a mut ThumbnailState,
    side: crate::panes::layout::PaneSide,
}

/// What one row was last mounted with.
struct Mounted {
    path: PathBuf,
    recipe: IconRecipe,
    cells: Vec<String>,
    ranges: Vec<(usize, usize)>,
    fgs: Vec<OpenColor>,
    match_fg: OpenColor,
    background: OpenColor,
    flatten: Color,
    tint: Color,
    generation: u64,
    thumb: Option<ThumbnailPlan>,
    thumb_key: Option<ThumbnailKey>,
    thumb_fit: ThumbnailFit,
}

/// The label cells and colors cached for one row.
struct SlotLabels {
    cells: Vec<String>,
    fgs: Vec<OpenColor>,
    background: OpenColor,
}

/// One reusable row.
struct Slot {
    root: View,
    icon: IconView,
    editor: Input,
    editor_session: Option<u64>,
    cells: Vec<Text>,
    /// What the pointer handlers may report.
    target: Rc<Cell<RowTarget>>,
    /// What the row holds.
    state: SlotState,
    mounted: Option<Mounted>,
}

impl Slot {
    /// The entry index, for mounted slots only.
    const fn mounted_index(&self) -> Option<u32> {
        self.state.mounted_index()
    }
}

/// The framework-boundary interior mutability for one mounted-row adapter.
///
/// The scroll hook runs inside the framework while the view still owns the
/// state, so the canvas, the pool, and the cached geometry live in one
/// `Rc<RefCell<Rows>>`. The mounted range itself stays in [`RowWindow`].
#[allow(
    clippy::struct_excessive_bools,
    clippy::struct_field_names,
    reason = "three independent paint flags and unit-suffixed row counts"
)]
struct Rows {
    app: App,
    weak: Weak<RefCell<Rows>>,
    scroll: ScrollBox,
    canvas: View,
    proxy: AppProxy,
    pool: Vec<Slot>,
    window: RowWindow,
    labels: BTreeMap<u32, SlotLabels>,
    cache: EntryCache,
    folder_hints: FolderHints,
    folder_icons: bool,
    size_units: crate::config::SizeUnits,
    catalog: Option<Catalog>,
    focused: Option<u32>,
    hovered: Option<u32>,
    style: RowStyle,
    side: Rc<Cell<crate::panes::layout::PaneSide>>,
    stride: u32,
    entry_count: u32,
    viewport_rows: u32,
    /// The viewport height in cells, for the visible row range.
    viewport_height: u16,
    total_rows: u32,
    geometry: RowGeometry,
    wrap: WrapMode,
    resolved: ResolvedTheme,
    resting_base: Color,
    selected_surface: Color,
    selected_text: Color,
    fallback: Surfaces,
    generation: u64,
    windowed: bool,
    pending_replaced: bool,
    visible_rows: Range<u32>,
    glide: Glide,
    ticker: Option<AnimationTick>,
    smooth_scrolling: bool,
    smooth_scroll_ms: u16,
    /// The entrance and exit spans.
    entrance: RowEntrance,
    /// Whether a live gesture holds the current window.
    frozen: bool,
}

/// The mounted adapter and its reusable rows.
pub(crate) struct RowView {
    rows: Rc<RefCell<Rows>>,
    scroll: ScrollBox,
    wheel_cells: Rc<Cell<u16>>,
    shape: Option<Shape>,
    style: RowStyle,
}

impl RowView {
    /// The next geometry for one pass.
    fn geometry(
        &self,
        layout: BrowserLayout,
        area: (u16, u16),
        zoom: i8,
        entry_count: usize,
        thumbs_active: bool,
    ) -> RowGeometry {
        match self.style {
            RowStyle::Grid => grid_geometry(layout, area, zoom, entry_count),
            RowStyle::List => list_geometry(layout, area, entry_count, thumbs_active),
        }
    }

    pub(crate) fn index_for_point(&self, column: u16, row: u16) -> Option<usize> {
        if !super::layout::point_inside(self.scroll.rect(), column, row) {
            return None;
        }
        let rows = self.rows.borrow();
        rows.pool.iter().find_map(|slot| {
            let index = slot.mounted_index()?;
            if !super::layout::point_inside(slot.root.rect(), column, row) {
                return None;
            }
            usize::try_from(index).ok()
        })
    }

    /// The mounted entry indices whose rows overlap one inclusive rectangle.
    ///
    /// The pool holds every visible row while a gesture freezes the window, so
    /// the rectangle is checked against mounted row rects instead of re-deriving
    /// the grid math.
    pub(crate) fn indexes_in_rect(&self, rect: (u16, u16, u16, u16)) -> Vec<usize> {
        let (left, top, right, bottom) =
            (f64::from(rect.0), f64::from(rect.1), f64::from(rect.2) + 1.0, f64::from(rect.3) + 1.0);
        let rows = self.rows.borrow();
        let viewport = self.scroll.rect();
        rows.pool
            .iter()
            .filter_map(|slot| {
                let index = slot.mounted_index()?;
                // Clip the slot to the scroll viewport: an overscan row outside
                // it is mounted but not selectable by a band.
                let (row_left, row_top, row_right, row_bottom) = clipped_rect(viewport, slot.root.rect());
                let overlaps = row_left < right && row_right > left && row_top < bottom && row_bottom > top;
                overlaps.then(|| usize::try_from(index).ok()).flatten()
            })
            .collect()
    }

    pub(crate) fn contains_point(&self, column: u16, row: u16) -> bool {
        let viewport = self.scroll.rect();
        if super::layout::point_inside(viewport, column, row) {
            return true;
        }
        let x = f64::from(column);
        let y = f64::from(row);
        let rows = self.rows.borrow();
        rows.pool.iter().any(|slot| {
            let (left, top, right, bottom) = clipped_rect(viewport, slot.root.rect());
            x >= left && x < right && y >= top && y < bottom
        })
    }

    /// The auto-scroll a pointer cell on the window edge asks for: -1 up, 1 down.
    ///
    /// Only a mounted row within one row of the first or last visible row
    /// counts, and only while the list still has rows beyond that edge.
    pub(crate) fn edge_scroll(&self, column: u16, row: u16) -> Option<i32> {
        let index = u32::try_from(self.index_for_point(column, row)?).ok()?;
        let rows = self.rows.borrow();
        let row = rows.geometry.row_of(index);
        let total = rows.geometry.total_rows(usize::try_from(rows.entry_count).unwrap_or(usize::MAX));
        let first = rows.visible_rows.start;
        let last = rows.visible_rows.end.saturating_sub(1);
        if row <= first.saturating_add(1) && first > 0 {
            Some(-1)
        } else if row.saturating_add(1) >= last && last.saturating_add(1) < total {
            Some(1)
        } else {
            None
        }
    }

    /// Request a scroll of whole rows: negative up, positive down.
    pub(crate) fn scroll_rows(&self, rows: i32) {
        let stride = f64::from(self.rows.borrow().stride);
        self.scroll.scroll_by(0.0, stride * f64::from(rows));
    }

    /// Build the scrollable container for one style.
    pub(crate) fn new(
        app: &App,
        proxy: &AppProxy,
        resolved: ResolvedTheme,
        style: RowStyle,
        side: crate::panes::layout::PaneSide,
    ) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Column).gap(0).focusable(false);
        let wheel_cells = Rc::new(Cell::new(1));
        // One cell per view: every pointer closure reads the side when the
        // event arrives, so a pane swap can rebind the whole view in place.
        let side = Rc::new(Cell::new(side));
        let empty_proxy = proxy.clone();
        let empty_side = Rc::clone(&side);
        scroll.on_click(move |_, _| {
            let _ = empty_proxy.send(RuntimeEvent::FileEmptyClick { side: empty_side.get() });
        });
        // The three left arms arm, extend, and commit a rubber band. They do
        // not stop propagation, so the click that ends a press without motion
        // still reaches the background click handler below.
        let empty_pointer = proxy.clone();
        let pointer_side = Rc::clone(&side);
        scroll.on_mouse(move |cx, event| {
            let side = pointer_side.get();
            match event.kind {
                opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left) => {
                    let _ = empty_pointer.send(RuntimeEvent::BackgroundPress { side, column: event.x, row: event.y });
                }
                opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left) => {
                    let _ = empty_pointer.send(RuntimeEvent::BackgroundDrag { side, column: event.x, row: event.y });
                }
                opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left) => {
                    let _ = empty_pointer.send(RuntimeEvent::BackgroundRelease { side, column: event.x, row: event.y });
                }
                opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Right) => {
                    cx.stop_propagation();
                    let _ = empty_pointer.send(RuntimeEvent::ContextEmptyClick { side, column: event.x, row: event.y });
                }
                _ => {}
            }
        });
        let canvas = View::new(app).absolute().position(Edge::Left, 0u32).position(Edge::Top, 0u32);
        scroll.add(&canvas);
        let (selected_surface, selected_text) = surfaces::selected_colors(&resolved, resolved.surface_base);
        let resting_base = resolved.surface_base.bumped();
        let fallback = surfaces::surfaces(Emphasis::Resting, &resolved, resting_base, selected_surface, selected_text);
        let rows = Rc::new_cyclic(|weak| {
            RefCell::new(Rows {
                app: app.clone(),
                weak: weak.clone(),
                scroll: scroll.clone(),
                canvas,
                proxy: proxy.clone(),
                pool: Vec::new(),
                window: RowWindow::new(true),
                labels: BTreeMap::new(),
                cache: EntryCache::default(),
                folder_hints: FolderHints::default(),
                folder_icons: true,
                size_units: crate::config::SizeUnits::default(),
                catalog: Catalog::embedded().ok(),
                focused: None,
                hovered: None,
                style,
                side,
                stride: 1,
                entry_count: 0,
                viewport_rows: 1,
                viewport_height: 1,
                total_rows: 0,
                geometry: RowGeometry::initial(style),
                wrap: WrapMode::None,
                resolved,
                resting_base,
                selected_surface,
                selected_text,
                fallback,
                generation: 0,
                windowed: true,
                pending_replaced: false,
                visible_rows: 0..0,
                glide: Glide::new(),
                ticker: None,
                smooth_scrolling: crate::config::SMOOTH_SCROLLING_DEFAULT,
                smooth_scroll_ms: crate::config::SMOOTH_SCROLL_MS_DEFAULT,
                entrance: RowEntrance::new(),
                frozen: false,
            })
        });
        let wheel_rows = Rc::downgrade(&rows);
        attach_wheel(&scroll, wheel_cells.clone(), move |delta| {
            if let Some(rows) = wheel_rows.upgrade()
                && let Ok(mut rows) = rows.try_borrow_mut()
            {
                rows.push_wheel(delta);
            }
        });
        let hook_rows = rows.clone();
        scroll.on_scroll(move |_, _| {
            if let Ok(mut rows) = hook_rows.try_borrow_mut() {
                rows.follow(style.view_mode());
            }
        });
        match style {
            RowStyle::Grid => probe::reset_grid(),
            RowStyle::List => probe::reset_list(),
        }
        Self { rows, scroll, wheel_cells, shape: None, style }
    }

    /// Point every pointer closure at another pane after a pane swap.
    ///
    /// The mounted widgets travel with the swapped runtime, so the side they
    /// report must follow the slot they now paint in.
    pub(crate) fn rebind_side(&mut self, side: crate::panes::layout::PaneSide) {
        self.rows.borrow().side.set(side);
    }

    /// The widget that belongs in the file region body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// Replace the XDG folder hints, clearing cached roles when the set changed.
    ///
    /// Returns whether the set actually changed.
    pub(crate) fn set_folder_hints(&mut self, hints: FolderHints) -> bool {
        let mut rows = self.rows.borrow_mut();
        if rows.folder_hints == hints {
            return false;
        }
        rows.folder_hints = hints;
        rows.cache.clear();
        true
    }

    /// Mount one settled thumbnail into the slot that still reserves it.
    ///
    /// The slot must still show the planned descriptor and generation, so a
    /// late result cannot paint into a reused row.
    pub(crate) fn mount_thumbnail(
        &mut self,
        index: u32,
        key: &ThumbnailKey,
        plan: &ThumbnailPlan,
        pixels: &ThumbnailPixels,
        fit: ThumbnailFit,
        generation: u64,
    ) -> bool {
        let mut rows = self.rows.borrow_mut();
        let Some(at) = rows.pool.iter().position(|slot| slot.mounted_index() == Some(index)) else {
            return false;
        };
        let Some(slot) = rows.pool.get_mut(at) else {
            return false;
        };
        let Some(mounted) = slot.mounted.as_ref() else {
            return false;
        };
        if mounted.thumb.as_ref() != Some(plan) || mounted.generation != generation {
            return false;
        }
        if mounted.thumb_key.as_ref() == Some(key) {
            return true;
        }
        let image_fit = match fit {
            ThumbnailFit::Fit => ImageFit::Contain,
            ThumbnailFit::Crop => ImageFit::Cover,
            ThumbnailFit::Stretch => ImageFit::Fill,
        };
        if !slot
            .icon
            .mount_thumbnail(pixels, image_fit, generation)
            .is_ok_and(|outcome| outcome == MountOutcome::Accepted)
        {
            return false;
        }
        if let Some(mounted) = &mut slot.mounted {
            mounted.thumb_key = Some(key.clone());
            mounted.thumb_fit = fit;
        }
        true
    }

    /// Focus the mounted row's inline editor for `path`.
    ///
    /// Returns whether an editor row was mounted to focus.
    pub(crate) fn focus_inline(&self, path: Option<&std::path::Path>) -> bool {
        let Ok(rows) = self.rows.try_borrow() else {
            return false;
        };
        let Some(slot) = rows.pool.iter().find(|slot| {
            slot.mounted_index().is_some()
                && slot.mounted.as_ref().is_some_and(|mounted| Some(mounted.path.as_path()) == path)
        }) else {
            return false;
        };
        slot.editor.focus();
        true
    }

    /// The selected text of the mounted editor for `path`.
    pub(crate) fn inline_selection(&self, path: Option<&std::path::Path>) -> Option<String> {
        let rows = self.rows.try_borrow().ok()?;
        let slot = rows.pool.iter().find(|slot| {
            slot.mounted_index().is_some()
                && slot.mounted.as_ref().is_some_and(|mounted| Some(mounted.path.as_path()) == path)
        })?;
        Some(slot.editor.selected_text()).filter(|text| !text.is_empty())
    }

    /// Scroll an entry into the window so its editor can mount.
    ///
    /// Returns whether the viewport actually moved.
    pub(crate) fn reveal(&mut self, index: u32) -> bool {
        let mut rows = self.rows.borrow_mut();
        let row = rows.geometry.row_of(index);
        let row_top = row.saturating_mul(rows.stride);
        let row_bottom = row_top.saturating_add(rows.stride);
        let view_top = rows.current_cells();
        let view_bottom = view_top.saturating_add(u32::from(rows.viewport_height));
        // A row that only partly pokes into the viewport still counts as
        // visible, so it is fully revealed rather than left clipped.
        if rows.visible_rows.contains(&row) && row_top >= view_top && row_bottom <= view_bottom {
            return false;
        }
        let before = view_top;
        rows.snap_scroll(row_top);
        rows.current_cells() != before
    }

    /// The mounted entry indices, visible or overscan.
    pub(crate) fn mounted_indices(&self) -> Vec<u32> {
        let Ok(rows) = self.rows.try_borrow() else {
            return Vec::new();
        };
        rows.pool.iter().filter_map(Slot::mounted_index).collect()
    }

    /// The centre cell of one mounted row, for tests.
    #[cfg(test)]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "test-only cell math over a small, non-negative rect"
    )]
    pub(crate) fn cell_for_index(&self, index: u32) -> Option<(u16, u16)> {
        let rows = self.rows.try_borrow().ok()?;
        let slot = rows.pool.iter().find(|slot| slot.mounted_index() == Some(index))?;
        let rect = slot.root.rect();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        let x = u16::try_from((rect.screen_x + (f64::from(rect.width) - 1.0) / 2.0).round() as i64).ok()?;
        let y = u16::try_from((rect.screen_y + (f64::from(rect.height) - 1.0) / 2.0).round() as i64).ok()?;
        Some((x, y))
    }

    /// The mounted semantic role for one index, for tests.
    #[cfg(test)]
    pub(crate) fn role_for_index(&self, index: u32) -> Option<String> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index() == Some(index))?;
        Some(slot.mounted.as_ref()?.recipe.role_id().to_owned())
    }

    /// The mounted thumbnail descriptor for one index, for tests.
    #[cfg(test)]
    pub(crate) fn thumbnail_descriptor(
        &self,
        index: u32,
    ) -> Option<(Option<ThumbnailPlan>, Option<ThumbnailKey>, ThumbnailFit, u64)> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index() == Some(index))?;
        let mounted = slot.mounted.as_ref()?;
        Some((mounted.thumb.clone(), mounted.thumb_key.clone(), mounted.thumb_fit, mounted.generation))
    }

    /// The icon presentation for one index, for tests.
    #[cfg(test)]
    pub(crate) fn icon_presentation(&self, index: u32) -> Option<crate::icons::view::IconSlotPresentation> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index() == Some(index))?;
        Some(slot.icon.presentation())
    }

    /// Whether one index's icon currently carries the scrim exemption, for tests.
    #[cfg(test)]
    pub(crate) fn icon_dim_exempt(&self, index: u32) -> Option<bool> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index() == Some(index))?;
        Some(slot.icon.is_dim_exempt())
    }

    /// The raster cell box for one index, for tests.
    #[cfg(test)]
    pub(crate) fn icon_raster_cells(&self, index: u32) -> Option<(u16, u16)> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index() == Some(index))?;
        Some(slot.icon.raster_cells())
    }

    /// Recolor the scrollbar after a theme change. Row colors follow `sync`.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
    }

    /// Fix the viewport height so scroll limits stay stable across layouts.
    pub(crate) fn set_viewport_height(&self, height: u16) {
        self.scroll.height(height);
    }

    /// Hold the current window while a gesture is live.
    ///
    /// A frozen sync keeps every mounted row and only re-presents it, so the
    /// pointer cannot be left over a row that a scroll rebuilt underneath it.
    pub(crate) fn freeze_window(&mut self, frozen: bool) {
        let mut rows = self.rows.borrow_mut();
        rows.frozen = frozen;
        if frozen {
            // A gesture holds the window, so both spans settle at once.
            rows.settle_entrance();
        }
    }

    /// Return the scroll position to the top after a navigation.
    pub(crate) fn reset_scroll(&mut self) {
        {
            let mut rows = self.rows.borrow_mut();
            rows.stop_glide();
            // Capture before the window and geometry reset: the leaving span
            // belongs to the document that was on screen, not the new one.
            rows.capture_leaving();
        }
        self.scroll.scroll_to(0.0, 0.0);
        let mut rows = self.rows.borrow_mut();
        rows.window = RowWindow::new(rows.windowed);
        rows.focused = None;
        rows.hovered = None;
        rows.cache.clear();
        rows.labels.clear();
        rows.pending_replaced = true;
    }

    /// Stop any running glide from outside the view.
    pub(crate) fn stop_scroll_glide(&mut self) {
        self.rows.borrow_mut().stop_glide();
    }
}

/// Generate one file-view newtype wrapper over [`RowView`].
///
/// The wrapper derefs to the shared adapter, so the shared public methods are
/// forwarded once instead of copied per view. Only `new` and `sync` differ.
macro_rules! row_view_wrapper {
    ($view:ident, $style:ident) => {
        pub(crate) struct $view($crate::shell::row_view::RowView);

        impl $view {
            pub(crate) fn new(
                app: &opentui::prelude::App,
                proxy: &opentui::prelude::AppProxy,
                resolved: $crate::theme::ResolvedTheme,
                side: crate::panes::layout::PaneSide,
            ) -> Self {
                Self($crate::shell::row_view::RowView::new(
                    app,
                    proxy,
                    resolved,
                    $crate::shell::row_view::RowStyle::$style,
                    side,
                ))
            }
        }

        impl std::ops::Deref for $view {
            type Target = $crate::shell::row_view::RowView;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl std::ops::DerefMut for $view {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.0
            }
        }
    };
}
pub(crate) use row_view_wrapper;

/// Generate the wrapper's sync method.
///
/// The grid keeps its old signature and stamps `now` itself; the list carries
/// the caller's clock through.
macro_rules! row_view_now {
    () => {
        std::time::SystemTime::now()
    };
    ($now:ident) => {
        $now
    };
}
pub(crate) use row_view_now;

/// Generate the wrapper's sync method.
///
/// The grid keeps its old signature and stamps `now` itself; the list carries
/// the caller's clock through.
macro_rules! row_view_sync {
    ($($now:ident)?) => {
        #[allow(clippy::too_many_arguments, reason = "one sync pass carries geometry, browser, and paint inputs")]
        pub(crate) fn sync(
            &mut self,
            browser: &$crate::browser::Browser,
            layout: $crate::browser::geometry::BrowserLayout,
            hovered: Option<usize>,
            area: (u16, u16),
            inline: Option<&$crate::shell::inline_edit::InlineEdit>,
            drop_hover: Option<&$crate::dnd::Target>,
            paint: &mut $crate::shell::row_view::RowPaint<'_>,
            $($now: std::time::SystemTime)?
        ) {
            self.0.sync(
                browser,
                layout,
                hovered,
                area,
                inline,
                drop_hover,
                paint,
                $crate::shell::row_view::row_view_now!($($now)?),
            );
        }
    };
}
pub(crate) use row_view_sync;

#[cfg(test)]
mod tests {
    use super::{RowGeometry, RowStyle, RowView};
    use crate::browser::geometry::{BrowserLayout, TruncatePosition, WrapMode, tile_metrics};
    use crate::fs::listing::{Entry, EntryAccess, EntryKind};
    use crate::shell::probe::scroll_reports;
    use crate::shell::surfaces::{self, Emphasis};
    use crate::shell::view_window::RowWindow;
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::testing::TestApp;
    use opentui::widget::{Container, Widget};
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn resolved() -> ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        *resolution.theme()
    }

    fn harness() -> (TestApp, RowView) {
        let app = TestApp::new(40, 20);
        let view = RowView::new(&app, &app.proxy(), resolved(), RowStyle::Grid, crate::panes::layout::PaneSide::First);
        view.set_viewport_height(20);
        view.widget().content_view().height(1000).width(40);
        {
            let mut rows = view.rows.borrow_mut();
            rows.smooth_scrolling = true;
            rows.total_rows = 100;
            rows.entry_count = 100;
            rows.viewport_rows = 20;
            rows.window = RowWindow::new(true);
            let _ = rows.window.follow(0, 20, 100);
            rows.resize_pool();
            rows.mount_rows();
        }
        app.root().add(view.widget());
        let _ = app.render();
        (app, view)
    }

    fn cells(view: &RowView) -> u32 {
        view.rows.borrow().current_cells()
    }

    fn ticker(view: &RowView) -> bool {
        view.rows.borrow().ticker.is_some()
    }

    fn entry() -> Entry {
        Entry {
            path: PathBuf::from("/tmp/example.txt"),
            name: OsString::from("example.txt"),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            size: Some(2_048),
            modified: Some(SystemTime::UNIX_EPOCH),
            executable: false,
        }
    }

    fn paint(theme: &ResolvedTheme) -> surfaces::Surfaces {
        let (selected_surface, selected_text) = surfaces::selected_colors(theme, theme.surface_base);
        surfaces::surfaces(Emphasis::Resting, theme, theme.surface_base.bumped(), selected_surface, selected_text)
    }

    fn plan_for(view: &RowView, theme: &ResolvedTheme) -> super::CellPlan {
        let paint = paint(theme);
        view.rows.borrow().plan_cells(
            &entry(),
            "example.txt".to_owned(),
            paint.text_fg,
            &paint,
            &[],
            false,
            SystemTime::UNIX_EPOCH,
            crate::config::SizeUnits::Compact,
        )
    }

    fn grid_view() -> (TestApp, RowView) {
        let app = TestApp::new(120, 40);
        let view = RowView::new(&app, &app.proxy(), resolved(), RowStyle::Grid, crate::panes::layout::PaneSide::First);
        (app, view)
    }

    fn list_view() -> (TestApp, RowView) {
        let app = TestApp::new(120, 40);
        let view = RowView::new(&app, &app.proxy(), resolved(), RowStyle::List, crate::panes::layout::PaneSide::First);
        (app, view)
    }

    #[test]
    fn grid_geometry_and_plan_name_one_tile() {
        let (app, view) = grid_view();
        let theme = resolved();
        let layout = BrowserLayout::new(20, 5, 0, 3, 1, WrapMode::None, TruncatePosition::Right);
        let geometry = view.geometry(layout, (120, 40), 0, 100, false);
        let columns = match geometry {
            RowGeometry::Grid { columns, .. } => columns,
            RowGeometry::List { .. } => unreachable!("grid geometry"),
        };
        assert!(columns >= 5, "the tile grid fits several columns, got {columns}");
        assert_eq!(geometry.cell_count(), 1);
        assert_eq!(geometry.total_rows(100), 100 / columns + u32::from(100 % columns != 0));
        let metrics = tile_metrics(layout, 0);
        assert_eq!(geometry.thumb_cells(), (metrics.width().saturating_sub(2).max(4), metrics.icon_height()));

        let plan = plan_for(&view, &theme);
        assert_eq!(plan.cells, ["example.txt"]);
        assert_eq!(plan.fgs.len(), 1);
        drop(app);
    }

    #[test]
    fn a_grid_gap_still_counts_the_last_row_that_fits() {
        let (_app, view) = grid_view();
        // Height 5, gap 1: two rows take 11 cells (5 + 1 + 5).
        let layout = BrowserLayout::new(20, 5, 1, 3, 1, WrapMode::None, TruncatePosition::Right);
        let geometry = view.geometry(layout, (120, 11), 0, 100, false);
        assert_eq!(geometry.stride(), 6);
        assert_eq!(geometry.viewport_rows(11), 2, "the trailing gap is not required");
    }

    #[test]
    fn list_geometry_and_plan_name_two_cells() {
        let (app, view) = list_view();
        let theme = resolved();
        let layout = BrowserLayout::new(20, 5, 0, 3, 1, WrapMode::None, TruncatePosition::Right);
        let geometry = view.geometry(layout, (120, 40), 0, 100, true);
        let (usable_width, name_width) = match geometry {
            RowGeometry::List { usable_width, name_width, .. } => (usable_width, name_width),
            RowGeometry::Grid { .. } => unreachable!("list geometry"),
        };
        assert!(usable_width < 120, "the scrollbar column is reserved");
        assert_eq!(name_width, usable_width.saturating_sub(super::NAME_CHROME));
        assert_eq!(geometry.cell_count(), 2);
        assert_eq!(geometry.thumb_cells(), (2, 1));

        let plan = plan_for(&view, &theme);
        assert_eq!(plan.cells, ["example.txt", "just now · 2.0K"]);
        assert_eq!(plan.fgs.len(), 2);
        drop(app);
    }

    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "test cell coordinates are small and non-negative"
    )]
    fn a_reused_slot_reports_the_new_index_on_click() {
        for style in [RowStyle::Grid, RowStyle::List] {
            let app = TestApp::new(40, 20);
            let view = RowView::new(&app, &app.proxy(), resolved(), style, crate::panes::layout::PaneSide::First);
            let seen = std::rc::Rc::new(std::cell::Cell::new(u32::MAX));
            let sink = std::rc::Rc::clone(&seen);
            app.on_message(move |_, event: &crate::shell::runtime::RuntimeEvent| {
                if let crate::shell::runtime::RuntimeEvent::FilePress { index, .. } = event {
                    sink.set(u32::try_from(*index).unwrap_or(u32::MAX));
                }
            });
            {
                let mut rows = view.rows.borrow_mut();
                rows.window = RowWindow::Sliding { first: 0, count: 10 };
                rows.entry_count = 10;
                rows.viewport_rows = 10;
                rows.total_rows = 10;
                rows.geometry = match style {
                    RowStyle::Grid => RowGeometry::Grid {
                        metrics: tile_metrics(BrowserLayout::default(), 0),
                        gap: 0,
                        columns: 1,
                        usable_width: 40,
                    },
                    RowStyle::List => RowGeometry::List { row_height: 1, name_width: 20, usable_width: 40 },
                };
                rows.resize_pool();
                rows.mount_at(0, 0);
            }
            app.root().add(view.widget());
            let _ = app.render();
            {
                let mut rows = view.rows.borrow_mut();
                rows.mount_at(0, 1);
            }
            let _ = app.render();
            let (x, y) = {
                let rows = view.rows.borrow();
                let rect = rows.pool.first().expect("one slot").root.rect();
                (
                    u16::try_from(rect.screen_x.round().max(0.0) as u64).unwrap_or(0) + 1,
                    u16::try_from(rect.screen_y.round().max(0.0) as u64).unwrap_or(0),
                )
            };
            app.click(x, y);
            app.advance(Duration::from_millis(20));
            assert_eq!(seen.get(), 1, "{style:?} reports the new index, not the old one");
        }
    }

    #[test]
    fn a_wheel_notch_moves_in_the_event_and_settles_without_a_tamper() {
        let (app, view) = harness();
        let before = cells(&view);
        let reports = scroll_reports();
        view.rows.borrow_mut().push_wheel(1);
        assert_eq!(cells(&view), before + 1, "the notch writes its cell in the event");
        assert!(scroll_reports() > reports, "the move reports the scroll");
        let _ = app.idle(Duration::from_millis(200));
        assert!(!ticker(&view), "the lone notch settles");
    }

    #[test]
    fn a_multi_cell_notch_drains_across_ticks() {
        let (app, view) = harness();
        let before = cells(&view);
        view.rows.borrow_mut().push_wheel(4);
        assert_eq!(cells(&view), before + 1, "only the first cell lands in the event");
        let _ = app.idle(Duration::from_millis(17));
        assert_eq!(cells(&view), before + 1, "one frame does not dump the queue");
        let _ = app.idle(Duration::from_millis(400));
        assert_eq!(cells(&view), before + 4, "the burst lands on its target");
        assert!(!ticker(&view), "the drain ends at the deadline");
    }

    #[test]
    fn an_external_scroll_to_stops_the_glide() {
        let (app, view) = harness();
        view.rows.borrow_mut().push_wheel(20);
        let _ = app.idle(Duration::from_millis(17));
        assert!(ticker(&view), "the burst is still draining");

        view.widget().scroll_to(0.0, 200.0);
        let _ = app.idle(Duration::from_millis(17));
        assert!(!ticker(&view), "the external write stopped the glide");
        assert_eq!(cells(&view), 200, "the external position wins");
    }

    #[test]
    fn off_and_zero_budget_write_instantly_without_a_ticker() {
        for (enabled, budget) in [(false, 160), (true, 0)] {
            let (app, view) = harness();
            {
                let mut rows = view.rows.borrow_mut();
                rows.smooth_scrolling = enabled;
                rows.smooth_scroll_ms = budget;
                rows.push_wheel(3);
            }
            assert_eq!(cells(&view), 3, "the instant path writes in the event");
            assert!(!ticker(&view), "the instant path arms no ticker");
            let _ = app.render();
        }
    }

    #[test]
    fn the_queue_cap_bounds_one_burst() {
        let (app, view) = harness();
        for _ in 0..60 {
            view.rows.borrow_mut().push_wheel(1);
        }
        // The first notch moves the view, so the cap is measured from there.
        assert_eq!(cells(&view), 1, "only the first notch moved in the event");
        let _ = app.idle(Duration::from_millis(400));
        assert_eq!(cells(&view), 1 + 24, "the burst drains to the 24-cell cap");
        assert!(!ticker(&view), "the drain ends at the deadline");
    }

    #[test]
    fn a_list_row_ends_with_its_metadata_at_the_right_edge() {
        let app = TestApp::new(40, 6);
        let view = RowView::new(&app, &app.proxy(), resolved(), RowStyle::List, crate::panes::layout::PaneSide::First);
        view.set_viewport_height(6);
        app.root().add(view.widget());
        {
            let theme = resolved();
            let paint = paint(&theme);
            let mut rows = view.rows.borrow_mut();
            rows.geometry = RowGeometry::List { row_height: 1, name_width: 10, usable_width: 40 };
            rows.stride = 1;
            rows.entry_count = 1;
            rows.viewport_rows = 6;
            rows.total_rows = 1;
            rows.window = RowWindow::Sliding { first: 0, count: 1 };
            rows.resize_pool();
            rows.labels.insert(
                0,
                super::SlotLabels {
                    cells: vec!["alpha.txt".to_owned(), "just now · 1 B".to_owned()],
                    fgs: vec![paint.text_fg, paint.meta_fg],
                    background: paint.background,
                },
            );
            rows.mount_rows();
        }
        let frame = app.render();
        let row = frame.row(0);
        assert_eq!(row.trim_end().chars().count(), 40, "the metadata ends at the row's right edge: {row:?}");
        assert!(row.ends_with("just now · 1 B"), "the size owns the right edge: {row:?}");
    }

    #[test]
    fn a_shape_change_rebuilds_the_pool_even_when_the_window_is_frozen() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        rows.frozen = true;
        rows.geometry = RowGeometry::List { row_height: 1, name_width: 10, usable_width: 40 };
        rows.reshape();
        assert!(!rows.pool.is_empty(), "the new shape owns a fresh pool");
        assert_eq!(rows.free_slot(), Some(0));
        rows.mount_rows();
        let window = rows.window.rows().expect("a window");
        let expected = rows.row_entries(window).len();
        assert_eq!(rows.pool.iter().filter(|slot| slot.mounted_index().is_some()).count(), expected);
    }

    #[test]
    fn a_full_pool_never_reuses_a_mounted_slot() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        let columns = rows.geometry.columns();
        let index = rows.window.rows().expect("a window").start.saturating_mul(columns);
        rows.pool.truncate(1);
        rows.mount_at(0, index);
        assert_eq!(rows.pool[0].mounted_index(), Some(index));
        assert_eq!(rows.slot_for(index), Some(0), "the mounted slot owns its entry");
        assert_eq!(rows.slot_for(index + 1), None, "a full pool reports no room instead of reusing slot 0");
        rows.unmount(0);
        assert_eq!(rows.slot_for(index + 1), Some(0), "an unmounted slot is free again");
    }

    #[test]
    fn reveal_keeps_a_row_that_is_already_visible_still() {
        let (_app, mut view) = harness();
        {
            let mut rows = view.rows.borrow_mut();
            rows.visible_rows = 0..20;
            rows.viewport_height = 20;
        }
        assert!(!view.reveal(0), "a visible row needs no scroll");
        assert!(!view.reveal(19), "the last visible row needs no scroll");
        assert!(view.reveal(30), "a row below the viewport scrolls");
    }

    #[test]
    fn a_scroll_clears_a_hover_that_leaves_the_viewport() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        rows.window = RowWindow::Sliding { first: 0, count: 40 };
        rows.viewport_rows = 20;
        rows.entry_count = 100;
        rows.total_rows = 100;
        rows.hovered = Some(5);
        rows.scroll.scroll_to(0.0, 10.0);
        rows.follow(crate::browser::ViewMode::Grid);
        assert_eq!(rows.hovered, None, "row 5 left the viewport but stayed in the window");
    }

    #[test]
    fn a_stride_change_keeps_the_top_row() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        rows.stride = 1;
        rows.scroll.scroll_to(0.0, 7.0);
        rows.rescale_for_stride(3);
        assert_eq!(rows.current_cells(), 21, "the top row is restored at the new stride");
        assert_eq!(rows.current_cells() / rows.stride, 7, "the top row is unchanged");
    }

    #[test]
    fn a_pending_replacement_defers_the_row_counts() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        rows.entry_count = 4;
        rows.total_rows = 4;
        rows.apply_counts(9, 9, true);
        assert_eq!((rows.entry_count, rows.total_rows), (4, 4), "a held window keeps the old counts");
        rows.apply_counts(9, 9, false);
        assert_eq!((rows.entry_count, rows.total_rows), (9, 9), "the release applies them");
    }

    #[test]
    fn a_band_does_not_select_rows_outside_the_viewport() {
        let (app, view) = harness();
        {
            let rows = view.rows.borrow();
            rows.pool[0].root.position(opentui::prelude::Edge::Top, 100u32);
        }
        let _ = app.render();
        assert!(view.indexes_in_rect((0, 100, 20, 100)).is_empty(), "the overscan row is clipped out");
        assert!(!view.contains_point(0, 100), "the pointer cannot land on a clipped row");
    }

    #[test]
    fn a_scroll_updates_the_visible_range() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        rows.window = RowWindow::Sliding { first: 0, count: 40 };
        rows.viewport_rows = 20;
        rows.viewport_height = 20;
        rows.entry_count = 100;
        rows.total_rows = 100;
        rows.visible_rows = 0..20;
        rows.scroll.scroll_to(0.0, 10.0);
        rows.follow(crate::browser::ViewMode::Grid);
        assert_eq!(rows.visible_rows.start, 10, "the visible range follows the scroll, not the next sync");
    }

    #[test]
    fn a_follow_that_leaves_the_window_unchanged_still_clears_hover() {
        let (_app, view) = harness();
        let mut rows = view.rows.borrow_mut();
        rows.window = RowWindow::Sliding { first: 0, count: 40 };
        rows.entry_count = 100;
        rows.total_rows = 100;
        rows.viewport_rows = 20;
        rows.visible_rows = 0..20;
        rows.hovered = Some(5);
        rows.scroll.scroll_to(0.0, 10.0);
        rows.window = RowWindow::Full { total: 100 };
        rows.follow(crate::browser::ViewMode::Grid);
        assert_eq!(rows.hovered, None, "hover clears even when the window effect is Unchanged");
    }

    #[test]
    fn mounting_a_recycled_slot_hides_its_editor() {
        let app = TestApp::new(40, 10);
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        let view = RowView::new(
            &app,
            &app.proxy(),
            *resolution.theme(),
            RowStyle::List,
            crate::panes::layout::PaneSide::First,
        );
        let mut rows = view.rows.borrow_mut();
        rows.geometry = RowGeometry::List { row_height: 1, name_width: 10, usable_width: 40 };
        rows.window = RowWindow::Sliding { first: 0, count: 1 };
        rows.entry_count = 1;
        rows.viewport_rows = 1;
        rows.total_rows = 1;
        rows.resize_pool();
        rows.pool[0].editor.visible(true);
        rows.mount_at(0, 0);
        assert!(!rows.pool[0].editor.is_visible(), "a recycled slot hides any old editor");
    }

    #[test]
    fn list_metadata_truncates_to_the_right_edge_before_overflowing() {
        let app = TestApp::new(40, 6);
        let view = RowView::new(&app, &app.proxy(), resolved(), RowStyle::List, crate::panes::layout::PaneSide::First);
        view.set_viewport_height(6);
        app.root().add(view.widget());
        let mut entry = entry();
        entry.size = Some(u64::MAX);
        entry.modified = Some(SystemTime::UNIX_EPOCH);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000_000);
        {
            let mut rows = view.rows.borrow_mut();
            rows.geometry = RowGeometry::List { row_height: 1, name_width: 10, usable_width: 40 };
            rows.stride = 1;
            rows.entry_count = 1;
            rows.viewport_rows = 6;
            rows.total_rows = 1;
            rows.window = RowWindow::Sliding { first: 0, count: 1 };
            rows.resize_pool();
            let theme = resolved();
            let plan = rows.plan_cells(
                &entry,
                "alpha.txt".to_owned(),
                surfaces::surfaces(
                    Emphasis::Resting,
                    &theme,
                    theme.surface_base.bumped(),
                    theme.surface_base,
                    theme.text_base,
                )
                .text_fg,
                &paint(&theme),
                &[],
                false,
                now,
                crate::config::SizeUnits::Bytes,
            );
            assert!(
                crate::shell::label::width_of(&app, &plan.cells[1]) <= u32::from(super::META_WIDTH),
                "the metadata fits its column: {:?}",
                plan.cells[1]
            );
            assert!(plan.cells[1].contains('…'), "the truncated age keeps an ellipsis: {:?}", plan.cells[1]);
            rows.labels.insert(
                0,
                super::SlotLabels { cells: plan.cells.clone(), fgs: plan.fgs.clone(), background: plan.background },
            );
            rows.mount_rows();
        }
        let frame = app.render();
        let row = frame.row(0);
        assert!(row.ends_with('B'), "the size stays at the right edge: {row:?}");
    }

    #[test]
    fn idle_after_settling_wants_no_frame() {
        let (app, view) = harness();
        view.rows.borrow_mut().push_wheel(4);
        let _ = app.idle(Duration::from_millis(400));
        assert!(!app.needs_frame(), "a settled glide requests no frame");
        assert!(!ticker(&view));
    }
}
