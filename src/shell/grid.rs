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

use super::label;
use super::runtime::RuntimeEvent;
use super::theme_adapter::to_open_color;
use crate::browser::geometry::{BrowserLayout, TileMetrics, WrapMode, tile_metrics};
use crate::browser::{Browser, Focus};
use crate::icons::IconSettings;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, Color as OpenColor, Container, FlexDirection, Justify, ScrollBox, Text, Theme,
    View, Widget, Wrap, WrapMode as TextWrap,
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

/// The label rows available in wrap modes: everything below the icon.
///
/// Truncated labels keep a spacer row; wrapped labels use the full remainder
/// so the default tile still shows two lines.
fn wrapped_label_height(metrics: TileMetrics) -> u16 {
    let rows = metrics.height().saturating_sub(metrics.icon_height());
    if rows == 0 { 1 } else { rows }
}

/// The visual emphasis of one tile. Selection wins over focus, focus over hover.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Emphasis {
    Resting,
    Hovered,
    Focused,
    Selected,
}

/// The framework inputs for one grid sync pass.
pub(crate) struct GridPaint<'a> {
    /// The app that owns the widgets.
    pub(crate) app: &'a App,
    /// The shared icon engine.
    pub(crate) icon_runtime: &'a mut IconRuntime,
    /// The icon presentation settings.
    pub(crate) icons: IconSettings,
    /// The published theme.
    pub(crate) resolved: &'a ResolvedTheme,
}

/// The shared presentation inputs for one sync pass.
struct TileContext<'a> {
    app: &'a App,
    layout: BrowserLayout,
    icon_runtime: &'a mut IconRuntime,
    icons: IconSettings,
    resolved: &'a ResolvedTheme,
    generation: u64,
    selected_surface: Color,
    selected_text: Color,
}

/// What one tile was last mounted with.
struct Mounted {
    role: String,
    label: String,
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
}

impl GridView {
    /// Build the scrollable grid container.
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Row).flex_wrap(Wrap::Wrap).gap(1).focusable(false);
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
        self.wheel_stride.set(metrics.height().saturating_add(1));
        if metrics != self.metrics || layout.wrap() != self.wrap {
            self.scroll.clear();
            self.tiles.clear();
            self.metrics = metrics;
            self.wrap = layout.wrap();
            self.focused_index = None;
        }

        let entries = browser.visible_entries();
        self.ensure_tiles(app, entries.len(), layout);

        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let selection = browser.selection();
        let generation = icon_runtime.generation();
        let selected_surface = resolved.surface_base.blend(resolved.accent, 30);
        let selected_text = resolved.accent.readable_on(selected_surface);
        let mut context =
            TileContext { app, layout, icon_runtime, icons, resolved, generation, selected_surface, selected_text };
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
            self.sync_tile(index, entry, emphasis, &mut context);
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
                    1,
                );
                let columns = usize::from(geometry.columns()).max(1);
                let row = index / columns;
                self.scroll_to_row(row, metrics.height(), content_height);
            }
            self.focused_index = focused_index;
        }
    }

    /// Scroll the least distance that keeps one tile row fully in view.
    fn scroll_to_row(&self, row: usize, tile_height: u16, viewport_height: u16) {
        let stride = f64::from(tile_height) + 1.0;
        let row_top = f64::from(u16::try_from(row).unwrap_or(u16::MAX)) * stride;
        let row_bottom = row_top + f64::from(tile_height);
        let viewport = f64::from(viewport_height);
        let current = self.scroll.scroll_position().1;
        let target = if row_top < current {
            row_top
        } else if row_bottom > current + viewport {
            row_bottom - viewport
        } else {
            current
        };
        self.scroll.scroll_to(0.0, target.max(0.0));
    }

    /// Diff one tile against its mounted descriptor.
    fn sync_tile(
        &mut self,
        index: usize,
        entry: &crate::fs::listing::Entry,
        emphasis: Emphasis,
        context: &mut TileContext<'_>,
    ) {
        let Some(tile) = self.tiles.get_mut(index) else {
            return;
        };
        if !tile.visible {
            tile.root.visible(true);
            tile.visible = true;
        }

        let role =
            self.catalog.as_ref().map_or_else(|| "generic-file".to_owned(), |catalog| catalog.role_id_for_entry(entry));
        let label = label::render(context.app, &entry.name, self.metrics.label_width(), context.layout);
        let resolved = context.resolved;
        let (background, flatten, tint, label_fg) = match emphasis {
            Emphasis::Selected => (
                to_open_color(context.selected_surface),
                context.selected_surface,
                context.selected_text,
                to_open_color(context.selected_text),
            ),
            Emphasis::Focused => (
                to_open_color(resolved.surface_high),
                resolved.surface_high,
                resolved.text_base,
                to_open_color(resolved.text_base),
            ),
            Emphasis::Hovered => (
                to_open_color(resolved.surface_selected),
                resolved.surface_selected,
                resolved.text_base,
                to_open_color(resolved.text_base),
            ),
            Emphasis::Resting => {
                (OpenColor::TRANSPARENT, resolved.surface_base, resolved.text_base, to_open_color(resolved.text_base))
            }
        };

        let mounted = tile.mounted.as_ref();
        if mounted.is_none_or(|m| m.label != label) {
            tile.label.set_text(label.clone());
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
                tile.mounted =
                    Some(Mounted { role, label, background, flatten, tint, label_fg, generation: context.generation });
            } else {
                // Leave the descriptor unset so the next sync retries.
                tile.mounted = None;
            }
        } else if let Some(mounted) = &mut tile.mounted {
            mounted.label = label;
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
                WrapMode::Char => (TextWrap::Char, wrapped_label_height(metrics)),
                WrapMode::Word => (TextWrap::Word, wrapped_label_height(metrics)),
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
                .justify(Justify::Center)
                .align_items(Align::Center)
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
