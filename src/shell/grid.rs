//! The `OpenTUI` adapter for the file grid.
//!
//! ## States
//!
//! The adapter owns a scroll box, a pool of mounted tiles, and the last
//! descriptor presented in each tile. A tile descriptor records the role,
//! label, colors, and icon generation it was mounted with.
//!
//! ## Events
//!
//! `sync` diffs the browser state against the mounted descriptors. `reset`
//! returns the scroll position to the top after a navigation.
//!
//! ## Invariants
//!
//! - A tile is re-presented only when its descriptor or the icon generation
//!   changed, so focus and selection moves never re-upload unchanged icons.
//! - The icon slot keeps a 2:1 cell ratio, a physically square pixel box.
//! - The flatten background matches the surface behind the icon.
//! - The focused tile is scrolled into view when the focus index changes.

use super::runtime::RuntimeEvent;
use super::theme_adapter::to_open_color;
use crate::browser::geometry::{TileMetrics, WrapMode, display_name, tile_metrics};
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
    wrap: WrapMode,
    metrics: TileMetrics,
    focused_index: Option<usize>,
}

impl GridView {
    /// Build the scrollable grid container.
    pub(crate) fn new(app: &App, proxy: &AppProxy, wrap: WrapMode) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Row).flex_wrap(Wrap::Wrap).gap(1).focusable(false);
        let catalog = Catalog::embedded().ok();
        Self {
            scroll,
            tiles: Vec::new(),
            proxy: proxy.clone(),
            catalog,
            wrap,
            metrics: tile_metrics(0),
            focused_index: None,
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

    /// Return the scroll position to the top after a navigation.
    pub(crate) fn reset_scroll(&mut self) {
        self.scroll.scroll_to(0.0, 0.0);
        self.focused_index = None;
    }

    /// Sync tiles with the current browser state, touching only what changed.
    pub(crate) fn sync(
        &mut self,
        app: &App,
        browser: &Browser,
        icon_runtime: &mut IconRuntime,
        icons: IconSettings,
        resolved: &ResolvedTheme,
    ) {
        let metrics = tile_metrics(browser.preferences().zoom);
        if metrics != self.metrics {
            self.scroll.clear();
            self.tiles.clear();
            self.metrics = metrics;
            self.focused_index = None;
        }

        let entries = browser.visible_entries();
        self.ensure_tiles(app, entries.len());

        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let selection = browser.selection();
        let generation = icon_runtime.generation();
        let mut focused_index = None;
        for (index, tile) in self.tiles.iter_mut().enumerate() {
            let Some(entry) = entries.get(index) else {
                if tile.visible {
                    tile.root.visible(false);
                    tile.visible = false;
                }
                tile.mounted = None;
                continue;
            };
            if !tile.visible {
                tile.root.visible(true);
                tile.visible = true;
            }
            if focused.as_ref() == Some(&entry.path) {
                focused_index = Some(index);
            }

            let role = self
                .catalog
                .as_ref()
                .map_or_else(|| "generic-file".to_owned(), |catalog| catalog.role_id_for_entry(entry));
            let label = display_name(&entry.name);
            let selected = selection.contains(&entry.path);
            let is_focused = focused.as_ref() == Some(&entry.path);
            let background = if selected {
                to_open_color(resolved.surface_selected)
            } else if is_focused {
                to_open_color(resolved.surface_high)
            } else {
                OpenColor::TRANSPARENT
            };
            // Flatten onto the surface actually behind the icon. The resting
            // area uses the workspace background in both UI styles; Outline's
            // terminal backdrop is unknown, so the theme background is the
            // documented best estimate.
            let flatten = if selected {
                resolved.surface_selected
            } else if is_focused {
                resolved.surface_high
            } else {
                resolved.surface_base
            };
            let tint = if selected { resolved.text_selected } else { resolved.text_base };
            let label_fg =
                if selected { to_open_color(resolved.text_selected) } else { to_open_color(resolved.text_base) };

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
            let icon_stale = mounted
                .is_none_or(|m| m.role != role || m.tint != tint || m.flatten != flatten || m.generation != generation);
            if icon_stale {
                let request = IconSemanticRequest::new(
                    &role,
                    IconSlotSize::new(metrics.icon_width(), metrics.icon_height()),
                    icons,
                    tint,
                    flatten,
                    false,
                );
                if icon_runtime.present_semantic(&mut tile.icon, request).is_ok() {
                    tile.mounted = Some(Mounted { role, label, background, flatten, tint, label_fg, generation });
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

        if focused_index != self.focused_index {
            if let Some(index) = focused_index
                && let Some(tile) = self.tiles.get(index)
            {
                self.scroll.scroll_into_view(&tile.root);
            }
            self.focused_index = focused_index;
        }
    }

    fn ensure_tiles(&mut self, app: &App, needed: usize) {
        while self.tiles.len() < needed {
            let metrics = self.metrics;
            let icon = IconView::new(app, metrics.icon_width(), metrics.icon_height());
            let (text_wrap, truncate, label_height) = match self.wrap {
                WrapMode::Truncate => (TextWrap::None, true, 1),
                WrapMode::Char => (TextWrap::Char, false, metrics.label_height()),
                WrapMode::Word => (TextWrap::Word, false, metrics.label_height()),
            };
            let label = Text::new(app, "")
                .width(metrics.label_width())
                .height(label_height)
                .wrap(text_wrap)
                .truncate(truncate)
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
            root.on_click(move |_, event| {
                let _ = proxy.send(RuntimeEvent::FileClick { index, modifiers: event.modifiers });
            });

            self.scroll.add(&root);
            self.tiles.push(Tile { root, icon, label, visible: true, mounted: None });
        }
    }
}
