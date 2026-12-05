//! The `OpenTUI` adapter for the file grid.
//!
//! ## States
//!
//! The adapter owns a scroll box with one absolute canvas child and a pool of
//! reusable tiles. Only the tile rows named by [`RowWindow`] are mounted. The
//! pool and its geometry sit behind `Rc<RefCell<Slots>>` because the scroll
//! hook needs them while the view holds them; the window itself stays a plain
//! domain value.
//!
//! A pool under the windowing toggle holds at most
//! `(viewport_rows + 4) * columns` slots. With the toggle off it holds one slot
//! per entry. The toggle changes only how many rows are mounted, never the
//! absolute placement path.
//!
//! ## Events
//!
//! `sync` re-derives the geometry, asks the window for an effect, and presents
//! exactly the window rows. The scroll hook runs the same follow synchronously,
//! so a moved row paints in the frame that moved it, then sends
//! `RuntimeEvent::FileViewScrolled` for the runtime-side work. `reset_scroll`
//! returns to the top after a navigation. Tile clicks, tile hovers, and
//! empty-area clicks arrive as runtime events.
//!
//! ## Invariants
//!
//! - Only window rows are mounted, each by one slot at most.
//! - A slot's index cell and `mounted_index` are written together, and the
//!   click and hover closures read the cell, so a reused tile never reports the
//!   entry it held before.
//! - The label cache covers the window plus one viewport of overscan, so a
//!   slide can label every entered tile in the same frame. A missing label
//!   mounts blank and the same sync repaints it.
//! - The pool never exceeds the current bound. A shrink clears the canvas and
//!   re-adds the retained roots.
//! - The mounted indices equal `RowWindow::rows()` after every effect.
//! - A tile is hidden before it leaves the window, so it cannot keep a paint
//!   slot.
//! - The icon slot keeps a 2:1 cell ratio, a physically square pixel box.
//! - The flatten background matches the surface behind the icon.
//! - Selection uses the accent-derived surface, hover the subtle palette
//!   surface, and keyboard focus the transient surface.
//! - The focused tile is scrolled into view when the focus index changes.
//! - A wheel notch moves whole terminal cells, so the first and last tile rows
//!   can be partially visible. The window's two-row overscan covers the extra
//!   row, and `visible_rows` still names every row the viewport touches.
//! - Tile clicks stop propagation; only empty-area clicks clear the selection.
//! - The inline-edited tile hides its label and shows its focused input in the
//!   label's place; every other mounted tile shows the label.

use super::entry_cache::EntryCache;
use super::label;
use super::probe;
use super::runtime::RuntimeEvent;
use super::scroll_glide::{Glide, GlideStep, MAX_GLIDE_CELLS, MIN_GLIDE_CELLS};
use super::surfaces::{self, Emphasis, Surfaces};
use super::view_window::{OVERSCAN_ROWS, RowWindow, WindowEffect};
use crate::browser::ViewMode;
use crate::browser::geometry::{BrowserLayout, GridGeometry, TileMetrics, WrapMode, tile_metrics};
use crate::browser::{Browser, Focus};
use crate::config::ThumbnailFit;
use crate::fs::listing::Entry;
use crate::icons::IconSettings;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::{IconView, MountOutcome};
use crate::places::FolderHints;
use crate::shell::inline_edit::InlineEdit;
use crate::shell::runtime::{ThumbnailDecision, ThumbnailState};
use crate::theme::{Color, ResolvedTheme};
use crate::thumbs::ThumbnailKey;
use crate::thumbs::ThumbnailPixels;
use crate::thumbs::ThumbnailPlan;
use crate::thumbs::pool::ThumbnailPriority;
use opentui::native::ImageFit;
use opentui::prelude::AnimationTick;
use opentui::prelude::{
    Align, Alignment, App, AppProxy, Color as OpenColor, Container, Edge, FlexDirection, Input, Justify, MousePointer,
    ScrollBox, Text, Theme, View, Widget, WrapMode as TextWrap,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Extra pool rows beyond the viewport on each side.
///
/// The window keeps [`OVERSCAN_ROWS`] and the pool keeps twice that, so a slide
/// over a whole screen still fits without growing.
const POOL_OVERSCAN_ROWS: u32 = OVERSCAN_ROWS * 2;

/// Translate wheel events into vertical scroll steps of `cells` terminal cells.
///
/// The adapter owns wheel handling so every scroll surface behaves the same,
/// independent of how the framework routes wheel hits through wrapped rows.
/// The step is in cells, so a caller with multi-cell rows decides whether a
/// notch moves a whole row or a single cell. The push closure receives the
/// signed cell delta, and the wheel stops propagating either way.
pub(crate) fn attach_wheel(scroll: &ScrollBox, cells: Rc<Cell<u16>>, push: impl Fn(i32) + 'static) {
    scroll.on_mouse(move |cx, event| {
        let direction = match event.kind {
            opentui::prelude::MouseEventKind::ScrollUp => -1,
            opentui::prelude::MouseEventKind::ScrollDown => 1,
            _ => return,
        };
        cx.stop_propagation();
        push(direction * i32::from(cells.get().max(1)));
    });
}

/// Attach a wheel handler that writes each notch instantly.
///
/// The sidebar and Settings scrollers keep the pre-glide behavior.
pub(crate) fn attach_wheel_instant(scroll: &ScrollBox, cells: Rc<Cell<u16>>) {
    let owned = scroll.clone();
    attach_wheel(scroll, cells, move |delta| {
        owned.scroll_by(0.0, f64::from(delta));
    });
}

/// The framework inputs for one grid sync pass.
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent paint flag")]
pub(crate) struct GridPaint<'a> {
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
    /// The surface behind resting tiles: the canvas base, or the detected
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
    /// One owner per visible thumbnail slot.
    pub(crate) thumbs: &'a mut ThumbnailState,
}

/// The shared presentation inputs for one sync pass.
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent paint flag")]
struct TileContext<'a> {
    app: &'a App,
    layout: BrowserLayout,
    icon_runtime: &'a mut IconRuntime,
    icons: IconSettings,
    resolved: &'a ResolvedTheme,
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
    thumbs: &'a mut ThumbnailState,
}

/// The layout shape the mounted slots were built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    metrics: TileMetrics,
    gap: u16,
    wrap: WrapMode,
    columns: u32,
    usable_width: u16,
}

/// What one tile was last mounted with.
struct Mounted {
    path: PathBuf,
    role: String,
    label: String,
    ranges: Vec<(usize, usize)>,
    background: OpenColor,
    flatten: Color,
    tint: Color,
    label_fg: OpenColor,
    generation: u64,
    thumb: Option<ThumbnailPlan>,
    thumb_key: Option<ThumbnailKey>,
    thumb_fit: ThumbnailFit,
}

/// The label cells and colors cached for one row.
struct SlotLabels {
    cells: Vec<String>,
    background: OpenColor,
    text_fg: OpenColor,
}

/// One reusable tile.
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

/// The framework-boundary interior mutability for the grid window adapter.
///
/// The scroll hook runs inside the framework while the view still owns the
/// state, so the canvas, the pool, and the cached geometry live in one
/// `Rc<RefCell<Slots>>`. The mounted range itself stays in [`RowWindow`].
#[allow(clippy::struct_excessive_bools, reason = "three independent paint flags")]
struct Slots {
    app: App,
    weak: Weak<RefCell<Slots>>,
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
    stride: u32,
    tile_width: u32,
    gap: u32,
    entry_count: u32,
    label_width: u16,
    columns: u32,
    viewport_rows: u32,
    total_rows: u32,
    metrics: TileMetrics,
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
    view: ViewMode,
    glide: Glide,
    ticker: Option<AnimationTick>,
    smooth_scrolling: bool,
    smooth_scroll_ms: u16,
}

impl Slots {
    /// Apply the folder-icon toggle, clearing cached roles when it changed.
    fn set_folder_icons(&mut self, enabled: bool) {
        if self.folder_icons == enabled {
            return;
        }
        self.folder_icons = enabled;
        self.cache.clear();
    }

    /// The live whole-cell scroll position.
    fn current_cells(&self) -> u32 {
        cell_at(self.scroll.scroll_position().1)
    }

    /// Write one cell, read the clamped landing back, and keep or settle.
    fn write_cell(&mut self, cell: u32) -> bool {
        self.scroll.scroll_to(0.0, f64::from(cell));
        let landed = self.current_cells();
        self.glide.written(cell, landed).gliding
    }

    /// Apply one glide transition, reconcile the ticker, and follow a write
    /// now rather than waiting for the frame's queued scroll report.
    fn apply_step(&mut self, step: GlideStep) {
        let gliding = match step.write {
            Some(cell) => self.write_cell(cell),
            None => step.gliding,
        };
        self.sync_ticker(gliding);
        if step.write.is_some() {
            self.follow(self.view);
        }
    }

    /// Keep exactly one ticker while the glide is armed.
    fn sync_ticker(&mut self, gliding: bool) {
        if !gliding {
            self.ticker = None;
            probe::set_grid_ticker(false);
            return;
        }
        if self.ticker.is_some() {
            return;
        }
        let weak = self.weak.clone();
        let ticker = self.app.on_animation_tick(60.0, move |_, _tick| {
            if let Some(slots) = weak.upgrade()
                && let Ok(mut slots) = slots.try_borrow_mut()
            {
                slots.tick();
            }
        });
        self.ticker = Some(ticker);
        probe::set_grid_ticker(true);
    }

    /// One 60 Hz tick against the live position.
    fn tick(&mut self) {
        let current = self.current_cells();
        let step = self.glide.advance(current, self.app.now());
        self.apply_step(step);
    }

    /// Handle one wheel notch.
    fn push_wheel(&mut self, delta: i32) {
        let current = self.current_cells();
        if !self.smooth_scrolling || self.smooth_scroll_ms == 0 {
            let _ = self.glide.stop();
            self.sync_ticker(false);
            let target = (f64::from(current) + f64::from(delta)).max(0.0);
            self.scroll.scroll_to(0.0, target);
            return;
        }
        let budget = Duration::from_millis(u64::from(self.smooth_scroll_ms));
        let step = self.glide.push(current, delta, self.app.now(), budget);
        self.apply_step(step);
    }

    /// Aim at a keyboard reveal target.
    fn aim_scroll(&mut self, target: u32) {
        let current = self.current_cells();
        let budget = Duration::from_millis(u64::from(self.smooth_scroll_ms));
        let step = self.glide.aim(current, target, self.app.now(), budget);
        self.apply_step(step);
    }

    /// Snap one keyboard reveal without a glide.
    ///
    /// The caller's target wins over a running glide's older target.
    fn snap_scroll(&mut self, target: u32) {
        let _ = self.glide.snap();
        self.sync_ticker(false);
        self.scroll.scroll_to(0.0, f64::from(target));
    }

    /// Stop any glide and drop its ticker.
    fn stop_glide(&mut self) {
        let _ = self.glide.stop();
        self.sync_ticker(false);
    }

    /// The pool bound for the current geometry and toggle.
    fn bound(&self) -> usize {
        let rows = if self.windowed { self.viewport_rows.saturating_add(POOL_OVERSCAN_ROWS) } else { self.total_rows };
        let bound = rows.saturating_mul(self.columns);
        usize::try_from(bound).unwrap_or(usize::MAX)
    }

    /// Record the current counts for the tests.
    fn write_probe(&self) {
        let mounted = self.pool.iter().filter(|slot| slot.mounted_index.is_some()).count();
        probe::write_grid(mounted, self.pool.len(), self.bound());
    }

    /// The first free pool slot.
    fn free_slot(&self) -> Option<usize> {
        self.pool.iter().position(|slot| slot.mounted_index.is_none())
    }

    /// Hide one slot and drop its descriptor.
    fn unmount(&mut self, at: usize) {
        let Some(slot) = self.pool.get_mut(at) else { return };
        if slot.root.is_visible() {
            slot.root.visible(false);
        }
        slot.mounted_index = None;
        slot.mounted = None;
    }

    /// Hide every mounted slot.
    fn unmount_all(&mut self) {
        for at in 0..self.pool.len() {
            self.unmount(at);
        }
    }

    /// Whether one entry index sits outside a window of rows.
    ///
    /// An index past the last entry is outside too, so a filtered listing
    /// hides the slots its shorter row no longer fills.
    fn outside(&self, index: u32, rows: &Range<u32>) -> bool {
        index >= self.entry_count || !rows.contains(&(index / self.columns.max(1)))
    }

    /// Hide every mounted slot outside `rows`.
    fn unmount_outside(&mut self, rows: &Range<u32>) {
        for at in 0..self.pool.len() {
            let outside =
                self.pool.get(at).and_then(|slot| slot.mounted_index).is_some_and(|index| self.outside(index, rows));
            if outside {
                self.unmount(at);
            }
        }
    }

    /// Mount one entry index into a free slot.
    ///
    /// The index cell and `mounted_index` are written together, and the tile is
    /// positioned absolutely before it is shown. The descriptor stays `None` so
    /// the next sync repaints the icon.
    fn mount_at(&mut self, at: usize, index: u32) {
        let Some(rows) = self.window.rows() else { return };
        let columns = self.columns.max(1);
        if !rows.contains(&(index / columns)) {
            return;
        }
        let stride = self.stride.max(1);
        let fallback_text = crate::shell::theme_adapter::to_open_color(self.resolved.text_base);
        let (background, text_fg, cells) = match self.labels.get(&index) {
            Some(labels) => (labels.background, labels.text_fg, Some(&labels.cells)),
            None => (self.fallback.background, fallback_text, None),
        };
        let cell_text = cells.and_then(|cells| cells.first()).cloned().unwrap_or_default();
        let Some(slot) = self.pool.get_mut(at) else { return };
        slot.index.set(index);
        slot.mounted_index = Some(index);
        let row = index / columns;
        let column = index % columns;
        slot.root.position(Edge::Left, column.saturating_mul(self.tile_width.saturating_add(self.gap)));
        slot.root.position(Edge::Top, row.saturating_mul(stride));
        slot.root.bg(background);
        if let Some(cell) = slot.cells.first() {
            cell.set_text(cell_text);
            cell.fg(text_fg);
        }
        slot.root.visible(true);
        slot.mounted = None;
    }

    /// Expand row ranges into the entry indices they mount.
    fn row_entries(&self, rows: Range<u32>) -> Vec<u32> {
        let columns = self.columns.max(1);
        let mut entries = Vec::new();
        for row in rows {
            for column in 0..columns {
                let index = row.saturating_mul(columns).saturating_add(column);
                if index >= self.entry_count {
                    return entries;
                }
                entries.push(index);
            }
        }
        entries
    }

    /// Mount every entry of the current window.
    fn mount_rows(&mut self) {
        let Some(rows) = self.window.rows() else { return };
        for index in self.row_entries(rows) {
            let Some(at) = self.free_slot() else { break };
            self.mount_at(at, index);
        }
    }

    /// Mount the entries of two ordered bands of newly entered rows.
    fn mount_bands(&mut self, top: Range<u32>, bottom: Range<u32>) {
        for index in self.row_entries(top).into_iter().chain(self.row_entries(bottom)) {
            let Some(at) = self.free_slot() else { break };
            self.mount_at(at, index);
        }
    }

    /// Resize the pool to the current bound.
    ///
    /// Growing appends new roots to the canvas. Shrinking unmounts the surplus,
    /// truncates the pool, then rebuilds the canvas from the retained roots in
    /// order, because there is no public per-child removal.
    fn resize_pool(&mut self) {
        let bound = self.bound();
        while self.pool.len() < bound {
            let slot = self.build_slot();
            self.pool.push(slot);
        }
        if self.pool.len() > bound {
            for at in bound..self.pool.len() {
                self.unmount(at);
            }
            self.pool.truncate(bound);
            self.canvas.clear();
            for slot in &self.pool {
                self.canvas.add(&slot.root);
            }
        }
    }

    /// Build one free tile slot.
    fn build_slot(&self) -> Slot {
        let (text_wrap, label_height) = match self.wrap {
            WrapMode::None => (TextWrap::None, 1),
            WrapMode::Char => (TextWrap::Char, self.metrics.label_height()),
            WrapMode::Word => (TextWrap::Word, self.metrics.label_height()),
        };
        let label = Text::new(&self.app, "")
            .width(self.metrics.label_width())
            .height(label_height)
            .wrap(text_wrap)
            .truncate(false)
            .align(Alignment::Center)
            .selectable(false);
        let editor = Input::new(&self.app).width(self.metrics.label_width()).height(1).visible(false);
        let change_proxy = self.proxy.clone();
        editor.on_change(move |_, value| {
            let _ = change_proxy.send(RuntimeEvent::InlineChanged(value.to_owned()));
        });
        let submit_proxy = self.proxy.clone();
        editor.on_submit(move |_, _| {
            let _ = submit_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::SubmitInline));
        });
        editor.on_click(|cx, _| cx.stop_propagation());
        let icon = IconView::new(&self.app, self.metrics.icon_width(), self.metrics.icon_height());
        let root = View::new(&self.app)
            .column()
            .absolute()
            .width(self.metrics.width())
            .height(self.metrics.height())
            .justify(Justify::Start)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(icon.slot())
            .child(&editor)
            .child(&label)
            .visible(false);

        let index = Rc::new(Cell::new(0));
        let proxy = self.proxy.clone();
        let click_index = index.clone();
        root.on_click(move |cx, event| {
            let index = usize::try_from(click_index.get()).unwrap_or(usize::MAX);
            let _ = proxy.send(RuntimeEvent::FileClick { index, modifiers: event.modifiers });
            cx.stop_propagation();
        });
        let right_proxy = self.proxy.clone();
        let right_index = index.clone();
        root.on_mouse(move |cx, event| {
            if matches!(event.kind, opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Right)) {
                cx.stop_propagation();
                let index = usize::try_from(right_index.get()).unwrap_or(usize::MAX);
                let _ = right_proxy.send(RuntimeEvent::ContextClick { index, column: event.x, row: event.y });
            }
        });
        let hover_proxy = self.proxy.clone();
        let hover_index = index.clone();
        root.on_hover(move |_, hovered| {
            let index = hovered.then(|| usize::try_from(hover_index.get()).unwrap_or(usize::MAX));
            let _ = hover_proxy.send(RuntimeEvent::FileHover(index));
        });

        self.canvas.add(&root);
        Slot { root, icon, editor, editor_session: None, cells: vec![label], index, mounted_index: None, mounted: None }
    }

    /// Whether every entry of one band has a cached label.
    fn covers(&self, band: &Range<u32>) -> bool {
        self.row_entries(band.clone()).into_iter().all(|index| self.labels.contains_key(&index))
    }

    /// Follow one scroll move synchronously.
    fn follow(&mut self, view: ViewMode) {
        let top = current_top(&self.scroll, self.stride);
        let observed = self.current_cells();
        let _ = self.glide.observe(observed);
        self.sync_ticker(self.glide.is_gliding());
        let previous = self.hovered;
        let effect = self.window.follow(top, self.viewport_rows, self.total_rows);
        match &effect {
            WindowEffect::Unchanged => return,
            WindowEffect::Slide { entered_top, entered_bottom } => {
                if self.covers(entered_top) && self.covers(entered_bottom) {
                    self.apply(&effect);
                } else {
                    self.apply(&WindowEffect::Rebuild);
                }
            }
            WindowEffect::Rebuild => self.apply(&effect),
        }
        // A hover only survives while its entry stays inside the window.
        if let Some(index) = previous {
            let rows = self.window.rows().unwrap_or(0..0);
            if self.outside(index, &rows) {
                self.hovered = None;
                let _ = self.proxy.send(RuntimeEvent::FileHover(None));
            }
        }
        probe::note_scroll_report();
        let _ = self.proxy.send(RuntimeEvent::FileViewScrolled(view));
        self.write_probe();
    }

    /// Apply one window effect to the pool.
    fn apply(&mut self, effect: &WindowEffect) {
        match effect {
            WindowEffect::Unchanged => {}
            WindowEffect::Rebuild => {
                self.unmount_all();
                self.resize_pool();
                self.mount_rows();
            }
            WindowEffect::Slide { entered_top, entered_bottom } => {
                let rows = self.window.rows().unwrap_or(0..0);
                self.unmount_outside(&rows);
                self.resize_pool();
                self.mount_bands(entered_top.clone(), entered_bottom.clone());
            }
        }
    }

    /// Build the label cache for the window plus one viewport of overscan.
    fn build_labels(
        &mut self,
        browser: &Browser,
        entries: &[&Entry],
        layout: BrowserLayout,
        focused: Option<&PathBuf>,
        hovered: Option<u32>,
        hidden_muted: bool,
    ) {
        self.labels.clear();
        let Some(rows) = self.window.rows() else { return };
        let columns = self.columns.max(1);
        let start_row = rows.start.saturating_sub(self.viewport_rows);
        let end_row = rows.end.saturating_add(self.viewport_rows);
        let start = start_row.saturating_mul(columns);
        let end = end_row.saturating_mul(columns).min(self.entry_count);
        let selection = browser.selection();
        for index in start..end {
            let Some(entry) = entries.get(usize::try_from(index).unwrap_or(usize::MAX)) else { continue };
            let emphasis = if selection.contains(&entry.path) {
                Emphasis::Selected
            } else if focused == Some(&entry.path) {
                Emphasis::Focused
            } else if hovered == Some(index) {
                Emphasis::Hovered
            } else {
                Emphasis::Resting
            };
            let paint = surfaces::surfaces(
                emphasis,
                &self.resolved,
                self.resting_base,
                self.selected_surface,
                self.selected_text,
            );
            let muted = hidden_muted && entry.is_hidden() && emphasis != Emphasis::Selected;
            let text_fg = if muted {
                crate::shell::theme_adapter::to_open_color(self.resolved.text_muted)
            } else {
                paint.text_fg
            };
            let (_, label) = self.cache.get(
                &self.app,
                entry,
                self.label_width,
                layout,
                &self.folder_hints,
                self.catalog.as_ref(),
                self.folder_icons,
            );
            self.labels.insert(index, SlotLabels { cells: vec![label], background: paint.background, text_fg });
        }
    }

    /// Present exactly the window rows.
    fn present_window(&mut self, browser: &Browser, entries: &[&Entry], context: &mut TileContext<'_>) {
        let Some(rows) = self.window.rows() else {
            self.unmount_all();
            return;
        };
        for at in 0..self.pool.len() {
            let outside =
                self.pool.get(at).and_then(|slot| slot.mounted_index).is_some_and(|index| self.outside(index, &rows));
            if outside {
                self.unmount(at);
            }
        }
        for index in self.row_entries(rows) {
            let Some(entry) = entries.get(usize::try_from(index).unwrap_or(usize::MAX)) else { continue };
            let at = if let Some(at) = self.pool.iter().position(|slot| slot.mounted_index == Some(index)) {
                at
            } else {
                let at = self.free_slot().unwrap_or(0);
                self.mount_at(at, index);
                at
            };
            self.present_slot(at, index, entry, browser, context);
        }
        for at in 0..self.pool.len() {
            if self.pool.get(at).is_some_and(|slot| slot.mounted_index.is_none()) {
                self.unmount(at);
            }
        }
    }

    /// Diff one mounted slot against its descriptor.
    #[allow(clippy::too_many_lines, reason = "one tile's text, colors, and thumbnail diff together")]
    fn present_slot(&mut self, at: usize, index: u32, entry: &Entry, browser: &Browser, context: &mut TileContext<'_>) {
        let emphasis = if context.selection.contains(&entry.path) {
            Emphasis::Selected
        } else if context.focused == Some(&entry.path) {
            Emphasis::Focused
        } else if context.hovered == Some(index) {
            Emphasis::Hovered
        } else {
            Emphasis::Resting
        };
        let ranges = if context.match_highlight { browser.match_ranges(entry).unwrap_or_default() } else { Vec::new() };
        let (role, label) = self.cache.get(
            context.app,
            entry,
            self.label_width,
            context.layout,
            &self.folder_hints,
            self.catalog.as_ref(),
            context.folder_icons,
        );
        let paint = surfaces::surfaces(
            emphasis,
            context.resolved,
            context.resting_base,
            context.selected_surface,
            context.selected_text,
        );
        let background = paint.background;
        let flatten = paint.flatten;
        let muted = context.hidden_muted && entry.is_hidden() && emphasis != Emphasis::Selected;
        let tint = if muted { context.resolved.text_muted } else { paint.tint };
        let label_fg =
            if muted { crate::shell::theme_adapter::to_open_color(context.resolved.text_muted) } else { paint.text_fg };
        let match_fg = paint.match_fg;
        let signature: Vec<(usize, usize)> = ranges.iter().map(|range| (range.start, range.end)).collect();
        let thumb_cells = (self.metrics.width().saturating_sub(2).max(4), self.metrics.icon_height());
        let priority = if self.visible_rows.contains(&(index / self.columns.max(1))) {
            ThumbnailPriority::Window
        } else {
            ThumbnailPriority::Backlog
        };
        let decision = context.thumbs.decide(ViewMode::Grid, index, entry, thumb_cells, context.generation, priority);
        let editing = context.inline.map(InlineEdit::editing_path) == Some(entry.path.as_path());

        let Some(slot) = self.pool.get_mut(at) else { return };
        if slot.mounted_index != Some(index) {
            // A slide can present a slot the hook could not mount.
            slot.index.set(index);
            slot.mounted_index = Some(index);
            slot.mounted = None;
        }
        if !slot.root.is_visible() {
            slot.root.visible(true);
        }
        if let Some(cell) = slot.cells.first() {
            cell.visible(!editing);
        }
        if editing {
            let draft = context.inline.map_or_else(|| std::borrow::Cow::Borrowed(""), InlineEdit::display_draft);
            let session = context.inline.map(InlineEdit::session);
            // A recycled slot can remount the same session with the text it held
            // before the tile scrolled away, so reseed on a text mismatch too.
            if slot.editor_session != session || slot.editor.value().as_str() != draft.as_ref() {
                slot.editor_session = session;
                slot.editor.set_value(draft.as_ref());
            }
            let editor_fg = if context.inline.is_some_and(|edit| edit.error().is_some()) {
                crate::shell::theme_adapter::to_open_color(context.resolved.feedback_error)
            } else {
                label_fg
            };
            slot.editor.colors(editor_fg, background).focused_colors(editor_fg, background).visible(true);
        } else {
            slot.editor.visible(false);
        }
        let mounted = slot.mounted.as_ref();
        let text_stale = mounted.is_none_or(|m| m.label != label || m.ranges != signature);
        if let Some(cell) = slot.cells.first() {
            if text_stale {
                if ranges.is_empty() {
                    cell.set_text(label.clone());
                } else {
                    cell.set_text(label::render_content(
                        context.app,
                        &entry.name,
                        self.label_width,
                        context.layout,
                        &ranges,
                        match_fg,
                    ));
                }
            }
            if mounted.is_none_or(|m| m.label_fg != label_fg) {
                cell.fg(label_fg);
            }
        }
        if mounted.is_none_or(|m| m.background != background) {
            slot.root.bg(background);
        }
        let fit = context.thumbs.fit();
        let latest: Option<ThumbnailPlan> = match &decision {
            ThumbnailDecision::Ready { plan, .. } | ThumbnailDecision::Pending { plan, .. } => Some(plan.clone()),
            ThumbnailDecision::Icon => None,
        };
        let latest_key: Option<ThumbnailKey> = match &decision {
            ThumbnailDecision::Ready { key, .. } => Some(key.clone()),
            ThumbnailDecision::Pending { preview, .. } => preview.as_ref().map(|(key, _)| key.clone()),
            ThumbnailDecision::Icon => None,
        };
        let thumb_changed =
            mounted.and_then(|m| m.thumb.clone()) != latest || mounted.is_some_and(|m| m.path != entry.path);
        let key_changed = mounted.and_then(|m| m.thumb_key.clone()) != latest_key;
        let generation_changed = mounted.is_none_or(|m| m.generation != context.generation);
        let fit_changed = mounted.is_some_and(|m| m.thumb_fit != fit);
        let thumb_present = mounted.is_some_and(|m| m.thumb.is_some());

        match &decision {
            ThumbnailDecision::Ready { plan, key, pixels } => {
                if thumb_changed || generation_changed {
                    slot.icon.prepare_thumbnail(
                        thumb_cells.0,
                        thumb_cells.1,
                        context.thumbs.image_fit(),
                        context.generation,
                    );
                    let _ = slot.icon.mount_thumbnail(pixels, context.thumbs.image_fit(), context.generation);
                } else if fit_changed {
                    let _ = slot.icon.refit_thumbnail(context.thumbs.image_fit());
                }
                slot.mounted = Some(Mounted {
                    path: entry.path.clone(),
                    role,
                    label,
                    ranges: signature,
                    background,
                    flatten,
                    tint,
                    label_fg,
                    generation: context.generation,
                    thumb: Some(plan.clone()),
                    thumb_key: Some(key.clone()),
                    thumb_fit: fit,
                });
            }
            ThumbnailDecision::Pending { plan, generation, preview } => {
                if thumb_changed || generation_changed || *generation != context.generation {
                    let _ = slot.icon.prepare_thumbnail(
                        thumb_cells.0,
                        thumb_cells.1,
                        context.thumbs.image_fit(),
                        *generation,
                    );
                    if let Some((_, pixels)) = preview {
                        let _ = slot.icon.mount_thumbnail(pixels, context.thumbs.image_fit(), *generation);
                    } else {
                        slot.icon.show_placeholder(tint);
                    }
                } else if key_changed && let Some((_, pixels)) = preview {
                    let _ = slot.icon.mount_thumbnail(pixels, context.thumbs.image_fit(), *generation);
                } else if fit_changed {
                    let _ = slot.icon.refit_thumbnail(context.thumbs.image_fit());
                }
                slot.mounted = Some(Mounted {
                    path: entry.path.clone(),
                    role,
                    label,
                    ranges: signature,
                    background,
                    flatten,
                    tint,
                    label_fg,
                    generation: *generation,
                    thumb: Some(plan.clone()),
                    thumb_key: latest_key,
                    thumb_fit: fit,
                });
            }
            ThumbnailDecision::Icon => {
                if thumb_present {
                    slot.icon.restore_icon_slot();
                }
                let icon_stale = thumb_changed
                    || slot.icon.is_pending()
                    || mounted.is_none_or(|m| {
                        m.role != role || m.tint != tint || m.flatten != flatten || m.generation != context.generation
                    });
                if icon_stale {
                    let request = IconSemanticRequest::new(
                        &role,
                        IconSlotSize::new(self.metrics.icon_width(), self.metrics.icon_height()),
                        context.icons,
                        tint,
                        flatten,
                        false,
                    );
                    if context.icon_runtime.present_semantic(&mut slot.icon, request).is_ok() {
                        slot.mounted = Some(Mounted {
                            path: entry.path.clone(),
                            role,
                            label,
                            ranges: signature,
                            background,
                            flatten,
                            tint,
                            label_fg,
                            generation: context.generation,
                            thumb: None,
                            thumb_key: None,
                            thumb_fit: fit,
                        });
                    } else {
                        slot.mounted = None;
                    }
                } else if let Some(mounted) = &mut slot.mounted {
                    mounted.label = label;
                    mounted.ranges = signature;
                    mounted.background = background;
                    mounted.label_fg = label_fg;
                }
            }
        }
    }
}

/// The mounted grid and its reusable tiles.
pub(crate) struct GridView {
    slots: Rc<RefCell<Slots>>,
    scroll: ScrollBox,
    wheel_cells: Rc<Cell<u16>>,
    shape: Option<Shape>,
}

impl GridView {
    pub(crate) fn index_for_point(&self, column: u16, row: u16) -> Option<usize> {
        if !super::layout::point_inside(self.scroll.rect(), column, row) {
            return None;
        }
        let slots = self.slots.borrow();
        slots.pool.iter().find_map(|slot| {
            let index = slot.mounted_index?;
            if !super::layout::point_inside(slot.root.rect(), column, row) {
                return None;
            }
            usize::try_from(index).ok()
        })
    }

    pub(crate) fn contains_point(&self, column: u16, row: u16) -> bool {
        super::layout::point_inside(self.scroll.rect(), column, row)
            || self.slots.borrow().pool.iter().any(|slot| super::layout::point_inside(slot.root.rect(), column, row))
    }

    /// Build the scrollable grid container.
    pub(crate) fn new(app: &App, proxy: &AppProxy, resolved: ResolvedTheme) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Column).gap(0).focusable(false);
        let wheel_cells = Rc::new(Cell::new(1));
        let empty_proxy = proxy.clone();
        scroll.on_click(move |_, _| {
            let _ = empty_proxy.send(RuntimeEvent::FileEmptyClick);
        });
        let empty_right = proxy.clone();
        scroll.on_mouse(move |cx, event| {
            if matches!(event.kind, opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Right)) {
                cx.stop_propagation();
                let _ = empty_right.send(RuntimeEvent::ContextEmptyClick { column: event.x, row: event.y });
            }
        });
        let canvas = View::new(app).absolute().position(Edge::Left, 0u32).position(Edge::Top, 0u32);
        scroll.add(&canvas);
        let (selected_surface, selected_text) = surfaces::selected_colors(&resolved, resolved.surface_base);
        let resting_base = resolved.surface_base.bumped();
        let fallback = surfaces::surfaces(Emphasis::Resting, &resolved, resting_base, selected_surface, selected_text);
        let slots = Rc::new_cyclic(|weak| {
            RefCell::new(Slots {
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
                stride: 1,
                tile_width: 1,
                gap: 0,
                entry_count: 0,
                label_width: 1,
                columns: 1,
                viewport_rows: 1,
                total_rows: 0,
                metrics: tile_metrics(BrowserLayout::default(), 0),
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
                view: ViewMode::Grid,
                glide: Glide::new(),
                ticker: None,
                smooth_scrolling: crate::config::SMOOTH_SCROLLING_DEFAULT,
                smooth_scroll_ms: crate::config::SMOOTH_SCROLL_MS_DEFAULT,
            })
        });
        let wheel_slots = Rc::downgrade(&slots);
        attach_wheel(&scroll, wheel_cells.clone(), move |delta| {
            if let Some(slots) = wheel_slots.upgrade()
                && let Ok(mut slots) = slots.try_borrow_mut()
            {
                slots.push_wheel(delta);
            }
        });
        let hook_slots = slots.clone();
        scroll.on_scroll(move |_, _| {
            if let Ok(mut slots) = hook_slots.try_borrow_mut() {
                slots.follow(ViewMode::Grid);
            }
        });
        probe::reset_grid();
        Self { slots, scroll, wheel_cells, shape: None }
    }

    /// The widget that belongs in the file region body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// Replace the XDG folder hints, clearing cached roles when the set changed.
    ///
    /// Returns whether the set actually changed.
    pub(crate) fn set_folder_hints(&mut self, hints: FolderHints) -> bool {
        let mut slots = self.slots.borrow_mut();
        if slots.folder_hints == hints {
            return false;
        }
        slots.folder_hints = hints;
        slots.cache.clear();
        true
    }

    /// Mount one settled thumbnail into the slot that still reserves it.
    ///
    /// The slot must still show the planned descriptor and generation, so a
    /// late result cannot paint into a reused tile.
    pub(crate) fn mount_thumbnail(
        &mut self,
        index: u32,
        key: &ThumbnailKey,
        plan: &ThumbnailPlan,
        pixels: &ThumbnailPixels,
        fit: ThumbnailFit,
        generation: u64,
    ) -> bool {
        let mut slots = self.slots.borrow_mut();
        let Some(at) = slots.pool.iter().position(|slot| slot.mounted_index == Some(index)) else {
            return false;
        };
        let Some(slot) = slots.pool.get_mut(at) else {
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

    /// Focus the mounted tile's inline editor for `path`.
    ///
    /// Returns whether an editor tile was mounted to focus.
    pub(crate) fn focus_inline(&self, path: Option<&std::path::Path>) -> bool {
        let Ok(slots) = self.slots.try_borrow() else {
            return false;
        };
        let Some(slot) = slots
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
        let slots = self.slots.try_borrow().ok()?;
        let slot = slots
            .pool
            .iter()
            .find(|slot| slot.mounted.as_ref().is_some_and(|mounted| Some(mounted.path.as_path()) == path))?;
        Some(slot.editor.selected_text()).filter(|text| !text.is_empty())
    }

    /// Scroll an entry into the window so its editor can mount.
    ///
    /// Returns whether the viewport actually moved.
    pub(crate) fn reveal(&mut self, index: u32) -> bool {
        let mut slots = self.slots.borrow_mut();
        let row = index / slots.columns.max(1);
        let top = slots.window.rows().map_or(0, |rows| rows.start.saturating_add(OVERSCAN_ROWS));
        if row >= top && row < top.saturating_add(slots.viewport_rows) {
            return false;
        }
        let target = row.saturating_mul(slots.stride);
        slots.snap_scroll(target);
        true
    }

    /// The mounted entry indices, visible or overscan.
    pub(crate) fn mounted_indices(&self) -> Vec<u32> {
        let Ok(slots) = self.slots.try_borrow() else {
            return Vec::new();
        };
        slots.pool.iter().filter_map(|slot| slot.mounted_index).collect()
    }

    /// The mounted role for one index, for tests.
    #[cfg(test)]
    pub(crate) fn role_for_index(&self, index: u32) -> Option<String> {
        let slots = self.slots.borrow();
        let slot = slots.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        Some(slot.mounted.as_ref()?.role.clone())
    }

    /// The mounted thumbnail descriptor for one index, for tests.
    #[cfg(test)]
    pub(crate) fn thumbnail_descriptor(
        &self,
        index: u32,
    ) -> Option<(Option<ThumbnailPlan>, Option<ThumbnailKey>, ThumbnailFit, u64)> {
        let slots = self.slots.borrow();
        let slot = slots.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        let mounted = slot.mounted.as_ref()?;
        Some((mounted.thumb.clone(), mounted.thumb_key.clone(), mounted.thumb_fit, mounted.generation))
    }

    /// The icon presentation for one index, for tests.
    #[cfg(test)]
    pub(crate) fn icon_presentation(&self, index: u32) -> Option<crate::icons::view::IconSlotPresentation> {
        let slots = self.slots.borrow();
        let slot = slots.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        Some(slot.icon.presentation())
    }

    /// The raster cell box for one index, for tests.
    #[cfg(test)]
    pub(crate) fn icon_raster_cells(&self, index: u32) -> Option<(u16, u16)> {
        let slots = self.slots.borrow();
        let slot = slots.pool.iter().find(|slot| slot.mounted_index == Some(index))?;
        Some(slot.icon.raster_cells())
    }

    /// Recolor the scrollbar after a theme change. Tile colors follow `sync`.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
    }

    /// Fix the viewport height so scroll limits stay stable across layouts.
    pub(crate) fn set_viewport_height(&self, height: u16) {
        self.scroll.height(height);
    }

    /// Return the scroll position to the top after a navigation.
    pub(crate) fn reset_scroll(&mut self) {
        {
            let mut slots = self.slots.borrow_mut();
            slots.stop_glide();
        }
        self.scroll.scroll_to(0.0, 0.0);
        let mut slots = self.slots.borrow_mut();
        slots.window = RowWindow::new(slots.windowed);
        slots.focused = None;
        slots.hovered = None;
        slots.cache.clear();
        slots.labels.clear();
        slots.pending_replaced = true;
    }

    /// Stop any running glide from outside the view.
    pub(crate) fn stop_scroll_glide(&mut self) {
        self.slots.borrow_mut().stop_glide();
    }

    /// Sync tiles with the browser state and the running layout.
    #[allow(clippy::too_many_lines, reason = "one geometry, effect, cache, and present pass in order")]
    pub(crate) fn sync(
        &mut self,
        browser: &Browser,
        layout: BrowserLayout,
        hovered: Option<usize>,
        area: (u16, u16),
        inline: Option<&InlineEdit>,
        paint: &mut GridPaint<'_>,
    ) {
        let (content_width, content_height) = area;
        let app = paint.app;
        let entries = browser.visible_entries();
        let metrics = tile_metrics(layout, browser.preferences().zoom);
        let stride = metrics.height().saturating_add(layout.gap()).max(1);
        let viewport_rows = (content_height / stride).max(1);
        let columns_full = usize::from(
            GridGeometry::new(content_width, content_height, metrics.width(), metrics.height(), layout.gap()).columns(),
        )
        .max(1);
        let reserve = entries.len() > columns_full.saturating_mul(usize::from(viewport_rows));
        let usable_width = if reserve { content_width.saturating_sub(1) } else { content_width };
        let columns = usize::from(
            GridGeometry::new(usable_width, content_height, metrics.width(), metrics.height(), layout.gap()).columns(),
        )
        .max(1);
        let total_rows = u32::try_from(entries.len().div_ceil(columns)).unwrap_or(u32::MAX);
        let shape = Shape {
            metrics,
            gap: layout.gap(),
            wrap: layout.wrap(),
            columns: u32::try_from(columns).unwrap_or(u32::MAX),
            usable_width,
        };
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
        // A grid row is several cells tall, so the wheel step counts cells
        // here instead of tile rows. One notch then moves one terminal row.
        self.wheel_cells.set(paint.wheel_step.max(1));

        let mut slots = self.slots.borrow_mut();
        slots.resolved = *paint.resolved;
        slots.resting_base = paint.resting_base;
        slots.selected_surface = selected_surface;
        slots.selected_text = selected_text;
        slots.generation = generation;
        slots.fallback =
            surfaces::surfaces(Emphasis::Resting, paint.resolved, paint.resting_base, selected_surface, selected_text);
        slots.stride = u32::from(stride);
        slots.tile_width = u32::from(metrics.width());
        slots.gap = u32::from(layout.gap());
        slots.entry_count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        slots.label_width = metrics.label_width();
        slots.columns = u32::try_from(columns).unwrap_or(u32::MAX);
        slots.viewport_rows = u32::from(viewport_rows);
        slots.hovered = hovered;
        slots.metrics = metrics;
        slots.wrap = layout.wrap();
        slots.smooth_scrolling = paint.smooth_scrolling;
        slots.smooth_scroll_ms = paint.smooth_scroll_ms;
        slots.set_folder_icons(paint.folder_icons);

        let viewport_rows = slots.viewport_rows;
        let visible = visible_rows(&slots.scroll, slots.stride, content_height, total_rows);
        let top = visible.start;
        slots.visible_rows = visible;
        let replaced = slots.pending_replaced || total_rows != slots.total_rows;
        slots.pending_replaced = false;
        let mut effect = if windowed != slots.windowed {
            slots.window.set_windowed(windowed, top, viewport_rows, total_rows)
        } else if replaced {
            slots.window.replaced(top, viewport_rows, total_rows)
        } else if shape_changed {
            slots.window.shape_changed(top, viewport_rows, total_rows)
        } else {
            WindowEffect::Unchanged
        };
        if replaced && matches!(&effect, WindowEffect::Unchanged) {
            effect = slots.window.replaced(top, viewport_rows, total_rows);
        }
        if replaced || shape_changed {
            slots.stop_glide();
        }

        if focused_index != slots.focused {
            if let Some(index) = focused_index {
                let row = index / slots.columns.max(1);
                let current = slots.current_cells();
                let row_top = row.saturating_mul(stride.into());
                if let Some(target) =
                    surfaces::scroll_target(current, row_top, u32::from(stride), u32::from(content_height))
                {
                    let distance = target.abs_diff(current);
                    let instant = !slots.smooth_scrolling || slots.smooth_scroll_ms == 0;
                    if instant || !(MIN_GLIDE_CELLS..=MAX_GLIDE_CELLS).contains(&distance) {
                        slots.snap_scroll(target);
                    } else {
                        slots.aim_scroll(target);
                    }
                }
            }
            slots.focused = focused_index;
        }

        let follow_top = current_top(&slots.scroll, slots.stride);
        let follow = slots.window.follow(follow_top, viewport_rows, total_rows);
        effect = merge_effect(effect, follow);
        slots.total_rows = total_rows;
        slots.windowed = windowed;

        if shape_changed {
            // New metrics need new widgets: the tile size, label geometry, and
            // wrap are baked into each slot at build time.
            slots.unmount_all();
            slots.pool.clear();
            slots.canvas.clear();
            slots.cache.clear();
        }

        slots.build_labels(browser, &entries, layout, focused.as_ref(), hovered, paint.hidden_muted);

        let selection = browser.selection();
        let mut context = TileContext {
            app,
            layout,
            icon_runtime: &mut *paint.icon_runtime,
            icons: paint.icons,
            resolved: paint.resolved,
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
            thumbs: paint.thumbs,
        };
        slots.apply(&effect);
        slots.present_window(browser, &entries, &mut context);

        let canvas_height = if total_rows == 0 {
            u32::from(content_height)
        } else {
            total_rows
                .saturating_mul(slots.stride)
                .saturating_sub(u32::from(layout.gap()))
                .max(u32::from(content_height))
        };
        // The canvas is absolute, so it does not size the scroll content by
        // itself. Setting the content height keeps the scroll range honest.
        slots.scroll.content_view().height(canvas_height);
        slots.canvas.width(usable_width).height(canvas_height);
        slots.write_probe();
        self.shape = Some(shape);
    }
}

/// The row the scroll position names.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the row count is far below f64's exact range"
)]
fn current_top(scroll: &ScrollBox, stride: u32) -> u32 {
    row_at(scroll.scroll_position().1, stride)
}

/// The tile rows the viewport touches at the current cell offset.
///
/// A wheel notch moves whole cells, so the first and last tile rows can be
/// partially visible. The window's overscan covers the extra row.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the row count is far below f64's exact range"
)]
fn visible_rows(scroll: &ScrollBox, stride: u32, viewport: u16, total_rows: u32) -> Range<u32> {
    if total_rows == 0 {
        return 0..0;
    }
    let position = scroll.scroll_position().1.max(0.0);
    let first = row_at(position, stride);
    let last_cell = position + f64::from(viewport.saturating_sub(1));
    let last = row_at(last_cell, stride).min(total_rows.saturating_sub(1));
    first.min(last)..last.saturating_add(1)
}

/// The row a cell offset names.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the row count is far below f64's exact range"
)]
fn row_at(position: f64, stride: u32) -> u32 {
    let row = (position.max(0.0) / f64::from(stride.max(1))).floor();
    u32::try_from(row as u64).unwrap_or(u32::MAX)
}

/// The whole cell a raw scroll offset names.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the cell count is far below f64's exact range"
)]
fn cell_at(position: f64) -> u32 {
    u32::try_from(position.max(0.0).floor() as u64).unwrap_or(u32::MAX)
}

/// Keep the strongest of two effects.
fn merge_effect(current: WindowEffect, next: WindowEffect) -> WindowEffect {
    match (&current, &next) {
        (WindowEffect::Rebuild, _) | (_, WindowEffect::Rebuild) => WindowEffect::Rebuild,
        (WindowEffect::Slide { .. }, _) => current,
        (_, WindowEffect::Slide { .. }) => next,
        _ => WindowEffect::Unchanged,
    }
}

#[cfg(test)]
mod glide_tests {
    use super::GridView;
    use crate::shell::probe::scroll_reports;
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::testing::TestApp;
    use opentui::widget::{Container, Widget};
    use std::time::Duration;

    fn resolved() -> ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        *resolution.theme()
    }

    fn harness() -> (TestApp, GridView) {
        let app = TestApp::new(40, 20);
        let view = GridView::new(&app, &app.proxy(), resolved());
        view.set_viewport_height(20);
        view.widget().content_view().height(1000).width(40);
        {
            let mut slots = view.slots.borrow_mut();
            slots.smooth_scrolling = true;
            slots.total_rows = 100;
            slots.entry_count = 100;
            slots.viewport_rows = 20;
            slots.window = super::RowWindow::new(true);
            let _ = slots.window.follow(0, 20, 100);
            slots.resize_pool();
            slots.mount_rows();
        }
        app.root().add(view.widget());
        let _ = app.render();
        (app, view)
    }

    fn cells(view: &GridView) -> u32 {
        view.slots.borrow().current_cells()
    }

    fn ticker(view: &GridView) -> bool {
        view.slots.borrow().ticker.is_some()
    }

    #[test]
    fn a_wheel_notch_moves_in_the_event_and_settles_without_a_tamper() {
        let (app, view) = harness();
        let before = cells(&view);
        let reports = scroll_reports();
        view.slots.borrow_mut().push_wheel(1);
        assert_eq!(cells(&view), before + 1, "the notch writes its cell in the event");
        assert!(scroll_reports() > reports, "the move reports the scroll");
        let _ = app.idle(Duration::from_millis(200));
        assert!(!ticker(&view), "the lone notch settles");
    }

    #[test]
    fn a_multi_cell_notch_drains_across_ticks() {
        let (app, view) = harness();
        let before = cells(&view);
        view.slots.borrow_mut().push_wheel(4);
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
        view.slots.borrow_mut().push_wheel(20);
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
                let mut slots = view.slots.borrow_mut();
                slots.smooth_scrolling = enabled;
                slots.smooth_scroll_ms = budget;
                slots.push_wheel(3);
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
            view.slots.borrow_mut().push_wheel(1);
        }
        // The first notch moves the view, so the cap is measured from there.
        assert_eq!(cells(&view), 1, "only the first notch moved in the event");
        let _ = app.idle(Duration::from_millis(400));
        assert_eq!(cells(&view), 1 + 24, "the burst drains to the 24-cell cap");
        assert!(!ticker(&view), "the drain ends at the deadline");
    }

    #[test]
    fn idle_after_settling_wants_no_frame() {
        let (app, view) = harness();
        view.slots.borrow_mut().push_wheel(4);
        let _ = app.idle(Duration::from_millis(400));
        assert!(!app.needs_frame(), "a settled glide requests no frame");
        assert!(!ticker(&view));
    }
}
