//! The `OpenTUI` adapter for the file grid.

use super::runtime::{GridEvent, RuntimeEvent};
use super::theme_adapter::to_open_color;
use crate::browser::Browser;
use crate::browser::geometry::{TileMetrics, WrapMode, tile_metrics, wrap_label};
use crate::fs::listing::{Entry, EntryKind};
use crate::icons::IconSettings;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::ResolvedTheme;
use opentui::prelude::{Align, Alignment, App, AppProxy, Color, Container, Justify, Text, View, Widget, Wrap};

/// One mounted tile.
struct Tile {
    root: View,
    icon: IconView,
    label: Text,
    visible: bool,
}

/// The mounted grid and its reusable tiles.
pub(crate) struct GridView {
    container: View,
    tiles: Vec<Tile>,
    proxy: AppProxy,
    catalog: Option<Catalog>,
    wrap: WrapMode,
    metrics: TileMetrics,
}

impl GridView {
    /// Build the grid container and attach it to the app root.
    pub(crate) fn new(app: &App, proxy: &AppProxy, wrap: WrapMode) -> Self {
        let container = View::new(app).row().flex_wrap(Wrap::Wrap).gap(1).align_items(Align::Center).visible(true);
        let catalog = Catalog::embedded().ok();
        Self { container, tiles: Vec::new(), proxy: proxy.clone(), catalog, wrap, metrics: tile_metrics(0) }
    }

    /// The container widget that belongs in the file region body.
    pub(crate) fn container(&self) -> &View {
        &self.container
    }

    /// Recolor mounted tiles after a theme change.
    pub(crate) fn apply_theme(&self, resolved: &ResolvedTheme) {
        for tile in &self.tiles {
            tile.label.fg(to_open_color(resolved.text_base));
        }
    }

    /// Sync tiles with the current browser state.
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
            self.rebuild_tiles(app, metrics);
            self.metrics = metrics;
        }

        let entries = browser.visible_entries();
        let roles: Vec<String> = entries.iter().map(|entry| self.role_id(entry)).collect();
        self.ensure_tiles(app, entries.len());

        let focused = focused_path(browser);
        let selection = browser.selection();
        for (index, tile) in self.tiles.iter_mut().enumerate() {
            let Some(entry) = entries.get(index) else {
                if tile.visible {
                    tile.root.visible(false);
                    tile.visible = false;
                }
                continue;
            };
            if !tile.visible {
                tile.root.visible(true);
                tile.visible = true;
            }
            let label_width = usize::from(metrics.width.saturating_sub(2));
            let lines = wrap_label(&entry.name, label_width, self.wrap);
            tile.label.set_text(lines.join("\n"));
            tile.label.fg(to_open_color(resolved.text_base));

            let selected = selection.contains(&entry.path);
            let is_focused = focused.as_ref() == Some(&entry.path);
            let background = if selected {
                to_open_color(resolved.surface_selected)
            } else if is_focused {
                to_open_color(resolved.surface_high)
            } else {
                Color::TRANSPARENT
            };
            tile.root.bg(background);

            let role = roles.get(index).map_or("generic-file", String::as_str);
            let tint = if selected { resolved.text_selected } else { resolved.text_base };
            let request = IconSemanticRequest::new(
                role,
                IconSlotSize::new(metrics.icon_size, metrics.icon_size),
                icons,
                tint,
                resolved.surface_base,
                false,
            );
            let _ = icon_runtime.present_semantic(&mut tile.icon, request);
        }
    }

    fn rebuild_tiles(&mut self, app: &App, metrics: TileMetrics) {
        self.container.clear();
        self.tiles.clear();
        self.ensure_tiles(app, 0);
        let _ = metrics;
    }

    fn ensure_tiles(&mut self, app: &App, needed: usize) {
        while self.tiles.len() < needed {
            let metrics = self.metrics;
            let icon = IconView::new(app, metrics.icon_size, metrics.icon_size);
            let label = Text::new(app, "").width(metrics.width).align(Alignment::Center).selectable(false);
            let root = View::new(app)
                .column()
                .width(metrics.width)
                .height(metrics.height)
                .justify(Justify::Center)
                .align_items(Align::Center)
                .child(icon.slot())
                .child(&label);

            let index = self.tiles.len();
            let proxy = self.proxy.clone();
            root.on_click(move |_, event| {
                let _ = proxy.send(RuntimeEvent::Grid(GridEvent::Click { index, modifiers: event.modifiers }));
            });

            self.container.add(&root);
            self.tiles.push(Tile { root, icon, label, visible: true });
        }
    }

    fn role_id(&self, entry: &Entry) -> String {
        if matches!(entry.kind, EntryKind::Directory) {
            return "folder".to_owned();
        }
        let Some(catalog) = &self.catalog else {
            return "generic-file".to_owned();
        };
        if let Some(name) = entry.name.to_str()
            && let Some(role) = catalog.role_for_filename(name)
        {
            return role.as_str().to_owned();
        }
        if let Some(extension) = entry.path.extension().and_then(|value| value.to_str())
            && let Some(role) = catalog.role_for_extension(extension)
        {
            return role.as_str().to_owned();
        }
        "generic-file".to_owned()
    }
}

fn focused_path(browser: &Browser) -> Option<std::path::PathBuf> {
    match browser.focus() {
        crate::browser::Focus::None => None,
        crate::browser::Focus::Entry { path, .. } => Some(path.clone()),
    }
}
