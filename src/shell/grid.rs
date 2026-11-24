//! The `OpenTUI` adapter for the file grid.
//!
//! ## States
//!
//! The adapter owns a scroll box, a pool of mounted tiles, and the last
//! descriptor presented in each tile. A tile descriptor records the role,
//! rendered label, colors, and icon generation it was mounted with.
//!
//! ## Events
//!
//! `sync` diffs the browser state and the running layout against the mounted
//! descriptors. `reset_scroll` returns to the top after a navigation. Tile
//! clicks, tile hovers, and empty-area clicks arrive as runtime events.
//!
//! ## Invariants
//!
//! - A tile is re-presented only when its descriptor or the icon generation
//!   changed, so focus, hover, and selection moves never re-upload unchanged
//!   icons.
//! - The icon slot keeps a 2:1 cell ratio, a physically square pixel box.
//! - The flatten background matches the surface behind the icon.
//! - Selection uses the accent-derived surface, hover the subtle palette
//!   surface, and keyboard focus the transient surface.
//! - The focused tile is scrolled into view when the focus index changes.
//! - Tile clicks stop propagation; only empty-area clicks clear the selection.

use super::entry_cache::EntryCache;
use super::label;
use super::runtime::RuntimeEvent;
use super::surfaces::{self, Emphasis};
use crate::browser::geometry::{BrowserLayout, TileMetrics, WrapMode, tile_metrics};
use crate::browser::{Browser, Focus};
use crate::icons::IconSettings;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, Color as OpenColor, Container, FlexDirection, Justify, MousePointer, ScrollBox,
    Text, Theme, View, Widget, Wrap, WrapMode as TextWrap,
};

/// Translate wheel events into vertical scroll steps.
///
/// The adapter owns wheel handling so every scroll surface behaves the same,
/// independent of how the framework routes wheel hits through wrapped rows.
pub(crate) fn attach_wheel(scroll: &ScrollBox, stride: std::rc::Rc<std::cell::Cell<u16>>) {
    let owned = scroll.clone();
    scroll.on_mouse(move |cx, event| {
        let direction = match event.kind {
            opentui::prelude::MouseEventKind::ScrollUp => -1.0,
            opentui::prelude::MouseEventKind::ScrollDown => 1.0,
            _ => return,
        };
        cx.stop_propagation();
        // One wheel notch moves one row, not one cell.
        owned.scroll_by(0.0, direction * f64::from(stride.get()));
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
    /// The wheel step in rows per notch.
    pub(crate) wheel_step: u16,
    /// The surface behind resting tiles: the canvas base, or the detected
    /// terminal background under Force.
    pub(crate) resting_base: Color,
    /// Whether matched characters are tinted.
    pub(crate) match_highlight: bool,
    /// Whether dot-prefixed folders use the muted text color.
    pub(crate) hidden_muted: bool,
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
    selected_surface: Color,
    selected_text: Color,
    resting_base: Color,
    match_highlight: bool,
    hidden_muted: bool,
}

/// What one tile was last mounted with.
struct Mounted {
    role: String,
    label: String,
    ranges: Vec<(usize, usize)>,
    background: OpenColor,
    flatten: Color,
    tint: Color,
    label_fg: OpenColor,
    generation: u64,
}

/// One mounted tile.
struct Tile {
    root: View,
    icon: IconView,
    label: Text,
    visible: bool,
    mounted: Option<Mounted>,
}

/// The mounted grid and its reusable tiles.
pub(crate) struct GridView {
    scroll: ScrollBox,
    tiles: Vec<Tile>,
    proxy: AppProxy,
    catalog: Option<Catalog>,
    metrics: TileMetrics,
    wrap: WrapMode,
    focused_index: Option<usize>,
    wheel_stride: std::rc::Rc<std::cell::Cell<u16>>,
    cache: EntryCache,
    gap: u16,
}

impl GridView {
    /// Build the scrollable grid container.
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Row).flex_wrap(Wrap::Wrap).gap(0).focusable(false);
        let empty_proxy = proxy.clone();
        scroll.on_click(move |_, _| {
            let _ = empty_proxy.send(RuntimeEvent::FileEmptyClick);
        });
        let catalog = Catalog::embedded().ok();
        let wheel_stride = std::rc::Rc::new(std::cell::Cell::new(5));
        attach_wheel(&scroll, wheel_stride.clone());
        Self {
            scroll,
            tiles: Vec::new(),
            proxy: proxy.clone(),
            catalog,
            metrics: tile_metrics(BrowserLayout::default(), 0),
            wrap: WrapMode::None,
            focused_index: None,
            wheel_stride,
            cache: EntryCache::default(),
            gap: 0,
        }
    }

    /// The widget that belongs in the file region body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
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
        self.scroll.scroll_to(0.0, 0.0);
        self.focused_index = None;
        self.cache.clear();
    }

    /// Sync tiles with the browser state and the running layout.
    pub(crate) fn sync(
        &mut self,
        browser: &Browser,
        layout: BrowserLayout,
        hovered: Option<usize>,
        area: (u16, u16),
        paint: &mut GridPaint<'_>,
    ) {
        let (content_width, content_height) = area;
        let app = paint.app;
        let icon_runtime = &mut *paint.icon_runtime;
        let icons = paint.icons;
        let resolved = paint.resolved;
        let metrics = tile_metrics(layout, browser.preferences().zoom);
        if layout.gap() != self.gap {
            self.scroll.gap(f64::from(layout.gap()));
            self.gap = layout.gap();
        }
        self.wheel_stride.set(metrics.height().saturating_add(layout.gap()).saturating_mul(paint.wheel_step));
        if metrics != self.metrics || layout.wrap() != self.wrap {
            self.scroll.clear();
            self.tiles.clear();
            self.metrics = metrics;
            self.wrap = layout.wrap();
            self.focused_index = None;
            self.cache.clear();
        }

        let entries = browser.visible_entries();
        self.ensure_tiles(app, entries.len(), layout);

        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let selection = browser.selection();
        let generation = icon_runtime.generation();
        let highlight = paint.match_highlight;
        let (selected_surface, selected_text) = surfaces::selected_colors(resolved, resolved.surface_base);
        let mut context = TileContext {
            app,
            layout,
            icon_runtime,
            icons,
            resolved,
            generation,
            selected_surface,
            selected_text,
            resting_base: paint.resting_base,
            match_highlight: highlight,
            hidden_muted: paint.hidden_muted,
        };
        let mut focused_index = None;
        for index in 0..self.tiles.len() {
            let Some(entry) = entries.get(index) else {
                if let Some(tile) = self.tiles.get_mut(index) {
                    if tile.visible {
                        tile.root.visible(false);
                        tile.visible = false;
                    }
                    tile.mounted = None;
                }
                continue;
            };
            if focused.as_ref() == Some(&entry.path) {
                focused_index = Some(index);
            }
            let emphasis = if selection.contains(&entry.path) {
                Emphasis::Selected
            } else if focused.as_ref() == Some(&entry.path) {
                Emphasis::Focused
            } else if hovered == Some(index) {
                Emphasis::Hovered
            } else {
                Emphasis::Resting
            };
            self.sync_tile(index, entry, &browser.match_ranges(entry).unwrap_or_default(), emphasis, &mut context);
        }

        if focused_index != self.focused_index {
            if let Some(index) = focused_index {
                // The scrollbar takes one column when content overflows, so
                // the wrapping width is the content width minus that column.
                let geometry = crate::browser::geometry::GridGeometry::new(
                    content_width.saturating_sub(1),
                    content_height,
                    metrics.width(),
                    metrics.height(),
                    layout.gap(),
                );
                let columns = usize::from(geometry.columns()).max(1);
                let row = index / columns;
                surfaces::scroll_row_into_view(
                    &self.scroll,
                    row,
                    metrics.height().saturating_add(layout.gap()),
                    content_height,
                );
            }
            self.focused_index = focused_index;
        }
    }

    /// Diff one tile against its mounted descriptor.
    fn sync_tile(
        &mut self,
        index: usize,
        entry: &crate::fs::listing::Entry,
        ranges: &[std::ops::Range<usize>],
        emphasis: Emphasis,
        context: &mut TileContext<'_>,
    ) {
        let Some(tile) = self.tiles.get_mut(index) else {
            return;
        };
        let ranges: &[std::ops::Range<usize>] = if context.match_highlight { ranges } else { &[] };
        if !tile.visible {
            tile.root.visible(true);
            tile.visible = true;
        }

        let (role, label) =
            self.cache.get(context.app, entry, self.metrics.label_width(), context.layout, self.catalog.as_ref());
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

        let mounted = tile.mounted.as_ref();
        if mounted.is_none_or(|m| m.label != label || m.ranges != signature) {
            if ranges.is_empty() {
                tile.label.set_text(label.clone());
            } else {
                tile.label.set_text(label::render_content(
                    context.app,
                    &entry.name,
                    self.metrics.label_width(),
                    context.layout,
                    ranges,
                    match_fg,
                ));
            }
        }
        if mounted.is_none_or(|m| m.background != background) {
            tile.root.bg(background);
        }
        if mounted.is_none_or(|m| m.label_fg != label_fg) {
            tile.label.fg(label_fg);
        }
        let icon_stale = mounted.is_none_or(|m| {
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
            if context.icon_runtime.present_semantic(&mut tile.icon, request).is_ok() {
                tile.mounted = Some(Mounted {
                    role,
                    label,
                    ranges: signature,
                    background,
                    flatten,
                    tint,
                    label_fg,
                    generation: context.generation,
                });
            } else {
                // Leave the descriptor unset so the next sync retries.
                tile.mounted = None;
            }
        } else if let Some(mounted) = &mut tile.mounted {
            mounted.label = label;
            mounted.ranges = signature;
            mounted.background = background;
            mounted.label_fg = label_fg;
        }
    }

    fn ensure_tiles(&mut self, app: &App, needed: usize, layout: BrowserLayout) {
        while self.tiles.len() < needed {
            let metrics = self.metrics;
            let icon = IconView::new(app, metrics.icon_width(), metrics.icon_height());
            let (text_wrap, label_height) = match layout.wrap() {
                WrapMode::None => (TextWrap::None, 1),
                WrapMode::Char => (TextWrap::Char, metrics.label_height()),
                WrapMode::Word => (TextWrap::Word, metrics.label_height()),
            };
            let label = Text::new(app, "")
                .width(metrics.label_width())
                .height(label_height)
                .wrap(text_wrap)
                .truncate(false)
                .align(Alignment::Center)
                .selectable(false);
            let root = View::new(app)
                .column()
                .width(metrics.width())
                .height(metrics.height())
                .justify(Justify::Start)
                .align_items(Align::Center)
                .mouse_pointer(MousePointer::POINTER)
                .child(icon.slot())
                .child(&label);

            let index = self.tiles.len();
            let proxy = self.proxy.clone();
            root.on_click(move |cx, event| {
                cx.stop_propagation();
                let _ = proxy.send(RuntimeEvent::FileClick { index, modifiers: event.modifiers });
            });
            let hover_proxy = self.proxy.clone();
            root.on_hover(move |_, hovered| {
                let index = if hovered { Some(index) } else { None };
                let _ = hover_proxy.send(RuntimeEvent::FileHover(index));
            });

            self.scroll.add(&root);
            self.tiles.push(Tile { root, icon, label, visible: true, mounted: None });
        }
    }
}
