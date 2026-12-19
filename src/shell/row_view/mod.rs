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
//! - A slot's index cell and `mounted_index` are written together, and the
//!   click and hover closures read the cell, so a reused row never reports the
//!   entry it held before.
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
use super::view_window::{OVERSCAN_ROWS, RowWindow, WindowEffect};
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

mod geometry;
mod labels;
mod pool;
mod present;
mod window;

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
    icon: bool,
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
    index: Rc<Cell<u32>>,
    mounted_index: Option<u32>,
    mounted: Option<Mounted>,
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
    catalog: Option<Catalog>,
    focused: Option<u32>,
    hovered: Option<u32>,
    style: RowStyle,
    side: crate::panes::layout::PaneSide,
    stride: u32,
    entry_count: u32,
    viewport_rows: u32,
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
            let index = slot.mounted_index?;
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
        rows.pool
            .iter()
            .filter_map(|slot| {
                let index = slot.mounted_index?;
                let row = slot.root.rect();
                let overlaps = row.screen_x < right
                    && row.screen_x + f64::from(row.width) > left
                    && row.screen_y < bottom
                    && row.screen_y + f64::from(row.height) > top;
                overlaps.then(|| usize::try_from(index).ok()).flatten()
            })
            .collect()
    }

    pub(crate) fn contains_point(&self, column: u16, row: u16) -> bool {
        super::layout::point_inside(self.scroll.rect(), column, row)
            || self.rows.borrow().pool.iter().any(|slot| super::layout::point_inside(slot.root.rect(), column, row))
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
        let empty_proxy = proxy.clone();
        scroll.on_click(move |_, _| {
            let _ = empty_proxy.send(RuntimeEvent::FileEmptyClick { side });
        });
        // The three left arms arm, extend, and commit a rubber band. They do
        // not stop propagation, so the click that ends a press without motion
        // still reaches the background click handler below.
        let empty_pointer = proxy.clone();
        scroll.on_mouse(move |cx, event| match event.kind {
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
                catalog: Catalog::embedded().ok(),
                focused: None,
                hovered: None,
                style,
                side,
                stride: 1,
                entry_count: 0,
                viewport_rows: 1,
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
        let Some(at) = rows.pool.iter().position(|slot| slot.mounted_index == Some(index)) else {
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
        let Some(slot) = rows
            .pool
            .iter()
            .find(|slot| slot.mounted.as_ref().is_some_and(|mounted| Some(mounted.path.as_path()) == path))
        else {
            return false;
        };
        slot.editor.focus();
        true
    }

    /// The selected text of the mounted editor for `path`.
    pub(crate) fn inline_selection(&self, path: Option<&std::path::Path>) -> Option<String> {
        let rows = self.rows.try_borrow().ok()?;
        let slot = rows
            .pool
            .iter()
            .find(|slot| slot.mounted.as_ref().is_some_and(|mounted| Some(mounted.path.as_path()) == path))?;
        Some(slot.editor.selected_text()).filter(|text| !text.is_empty())
    }

    /// Scroll an entry into the window so its editor can mount.
    ///
    /// Returns whether the viewport actually moved.
    pub(crate) fn reveal(&mut self, index: u32) -> bool {
        let mut rows = self.rows.borrow_mut();
        let row = rows.geometry.row_of(index);
        let top = rows.window.rows().map_or(0, |rows| rows.start.saturating_add(OVERSCAN_ROWS));
        if row >= top && row < top.saturating_add(rows.viewport_rows) {
            return false;
        }
        let target = row.saturating_mul(rows.stride);
        rows.snap_scroll(target);
        true
    }

    /// The mounted entry indices, visible or overscan.
    pub(crate) fn mounted_indices(&self) -> Vec<u32> {
        let Ok(rows) = self.rows.try_borrow() else {
            return Vec::new();
        };
        rows.pool.iter().filter_map(|slot| slot.mounted_index).collect()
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
        let slot = rows.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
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
        let slot = rows.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        Some(slot.mounted.as_ref()?.recipe.role_id().to_owned())
    }

    /// The mounted thumbnail descriptor for one index, for tests.
    #[cfg(test)]
    pub(crate) fn thumbnail_descriptor(
        &self,
        index: u32,
    ) -> Option<(Option<ThumbnailPlan>, Option<ThumbnailKey>, ThumbnailFit, u64)> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        let mounted = slot.mounted.as_ref()?;
        Some((mounted.thumb.clone(), mounted.thumb_key.clone(), mounted.thumb_fit, mounted.generation))
    }

    /// The icon presentation for one index, for tests.
    #[cfg(test)]
    pub(crate) fn icon_presentation(&self, index: u32) -> Option<crate::icons::view::IconSlotPresentation> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        Some(slot.icon.presentation())
    }

    /// Whether one index's icon currently carries the scrim exemption, for tests.
    #[cfg(test)]
    pub(crate) fn icon_dim_exempt(&self, index: u32) -> Option<bool> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        Some(slot.icon.is_dim_exempt())
    }

    /// The raster cell box for one index, for tests.
    #[cfg(test)]
    pub(crate) fn icon_raster_cells(&self, index: u32) -> Option<(u16, u16)> {
        let rows = self.rows.borrow();
        let slot = rows.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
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
        self.rows.borrow_mut().frozen = frozen;
    }

    /// Return the scroll position to the top after a navigation.
    pub(crate) fn reset_scroll(&mut self) {
        {
            let mut rows = self.rows.borrow_mut();
            rows.stop_glide();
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

    /// Sync rows with the browser state and the running layout.
    #[allow(
        clippy::too_many_lines,
        clippy::too_many_arguments,
        reason = "one geometry, effect, cache, and present pass in order"
    )]
    pub(crate) fn sync(
        &mut self,
        browser: &Browser,
        layout: BrowserLayout,
        hovered: Option<usize>,
        area: (u16, u16),
        inline: Option<&InlineEdit>,
        drop_hover: Option<&Target>,
        paint: &mut RowPaint<'_>,
        now: SystemTime,
    ) {
        let (_, content_height) = area;
        let app = paint.app;
        let entries = browser.visible_entries();
        let geometry = self.geometry(layout, area, browser.preferences().zoom, entries.len(), paint.thumbs.active());
        let stride = geometry.stride();
        let viewport_rows = geometry.viewport_rows(content_height);
        let total_rows = geometry.total_rows(entries.len());
        let shape = Shape { geometry, wrap: layout.wrap() };
        let shape_changed = self.shape != Some(shape);
        let windowed = paint.windowed_rendering;
        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let focused_index = focused
            .as_ref()
            .and_then(|path| entries.iter().position(|entry| &entry.path == path))
            .and_then(|index| u32::try_from(index).ok());
        let hovered = hovered.and_then(|index| u32::try_from(index).ok());
        let (selected_surface, selected_text) = surfaces::selected_colors(paint.resolved, paint.resolved.surface_base);
        let generation = paint.icon_runtime.generation();
        self.wheel_cells.set(geometry.wheel_cells(paint.wheel_step));

        let mut rows = self.rows.borrow_mut();
        rows.resolved = *paint.resolved;
        rows.resting_base = paint.resting_base;
        rows.selected_surface = selected_surface;
        rows.selected_text = selected_text;
        rows.generation = generation;
        rows.fallback =
            surfaces::surfaces(Emphasis::Resting, paint.resolved, paint.resting_base, selected_surface, selected_text);
        rows.stride = stride;
        rows.entry_count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        rows.viewport_rows = viewport_rows;
        rows.hovered = hovered;
        rows.geometry = geometry;
        rows.wrap = layout.wrap();
        rows.smooth_scrolling = paint.smooth_scrolling;
        rows.smooth_scroll_ms = paint.smooth_scroll_ms;
        rows.set_folder_icons(paint.folder_icons);

        let viewport_rows = rows.viewport_rows;
        let (visible, top) = match self.style {
            RowStyle::Grid => {
                let visible = visible_rows(&rows.scroll, rows.stride, content_height, total_rows);
                let top = visible.start;
                (visible, top)
            }
            RowStyle::List => {
                let top = current_top(&rows.scroll, rows.stride);
                (top..top.saturating_add(viewport_rows), top)
            }
        };
        rows.visible_rows = visible;
        let replaced = rows.pending_replaced || total_rows != rows.total_rows;
        rows.pending_replaced = false;
        let mut effect = if rows.frozen {
            WindowEffect::Unchanged
        } else if windowed != rows.windowed {
            rows.window.set_windowed(windowed, top, viewport_rows, total_rows)
        } else if replaced {
            rows.window.replaced(top, viewport_rows, total_rows)
        } else if shape_changed {
            rows.window.shape_changed(top, viewport_rows, total_rows)
        } else {
            WindowEffect::Unchanged
        };
        if replaced && !rows.frozen && matches!(&effect, WindowEffect::Unchanged) {
            effect = rows.window.replaced(top, viewport_rows, total_rows);
        }
        if replaced || shape_changed {
            rows.stop_glide();
        }

        if focused_index != rows.focused {
            if let Some(index) = focused_index {
                let current = rows.current_cells();
                let row_top = rows.geometry.row_of(index).saturating_mul(stride);
                if let Some(target) = surfaces::scroll_target(current, row_top, stride, u32::from(content_height)) {
                    let distance = target.abs_diff(current);
                    let instant = !rows.smooth_scrolling || rows.smooth_scroll_ms == 0;
                    if instant || !(MIN_GLIDE_CELLS..=MAX_GLIDE_CELLS).contains(&distance) {
                        rows.snap_scroll(target);
                    } else {
                        rows.aim_scroll(target);
                    }
                }
            }
            rows.focused = focused_index;
        }

        let follow_top = current_top(&rows.scroll, rows.stride);
        if !rows.frozen {
            let follow = rows.window.follow(follow_top, viewport_rows, total_rows);
            effect = merge_effect(effect, follow);
        }
        rows.total_rows = total_rows;
        rows.windowed = windowed;

        if shape_changed {
            // New metrics need new widgets: the size, label geometry, and wrap
            // are baked into each slot at build time.
            rows.unmount_all();
            rows.pool.clear();
            rows.canvas.clear();
            rows.cache.clear();
        }

        rows.build_labels(browser, &entries, layout, focused.as_ref(), hovered, now, paint.hidden_muted, paint.icons);

        let selection = browser.selection();
        let mut context = RowContext {
            app,
            layout,
            icon_runtime: &mut *paint.icon_runtime,
            icons: paint.icons,
            resolved: paint.resolved,
            now,
            generation,
            selection,
            hovered,
            focused: focused.as_ref(),
            resting_base: paint.resting_base,
            selected_surface,
            selected_text,
            match_highlight: paint.match_highlight,
            hidden_muted: paint.hidden_muted,
            folder_icons: paint.folder_icons,
            inline,
            drop_hover,
            thumbs: paint.thumbs,
            side: paint.side,
        };
        rows.apply(&effect);
        rows.present_window(browser, &entries, &mut context);

        let canvas_height = rows.geometry.content_height(total_rows, content_height);
        // The canvas is absolute, so it does not size the scroll content by
        // itself. Setting the content height keeps the scroll range honest.
        rows.scroll.content_view().height(canvas_height);
        rows.canvas.width(rows.geometry.usable_width()).height(canvas_height);
        rows.write_probe();
        self.shape = Some(shape);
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
        assert!(plan.icon);
        drop(app);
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
        assert_eq!(plan.cells, ["example.txt", "just now · 2.0 KiB"]);
        assert_eq!(plan.fgs.len(), 2);
        assert!(plan.icon);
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
    fn idle_after_settling_wants_no_frame() {
        let (app, view) = harness();
        view.rows.borrow_mut().push_wheel(4);
        let _ = app.idle(Duration::from_millis(400));
        assert!(!app.needs_frame(), "a settled glide requests no frame");
        assert!(!ticker(&view));
    }
}
