//! The `OpenTUI` adapter for the compact file list.
//!
//! ## States
//!
//! The adapter owns a scroll box, a pool of mounted rows, and the last
//! descriptor presented in each row.
//!
//! ## Events
//!
//! `sync` diffs the browser state and the running layout against the mounted
//! descriptors. `reset_scroll` returns to the top after a navigation. Row
//! clicks, row hovers, and empty-area clicks arrive as runtime events.
//!
//! ## Invariants
//!
//! - A row is re-presented only when its descriptor or the icon generation
//!   changed.
//! - The icon slot is two cells wide by one cell tall, a physically square
//!   pixel box at nominal cell geometry.
//! - The flatten background matches the surface behind the icon.
//! - Selection uses the accent-derived surface, hover the subtle palette
//!   surface, and keyboard focus the transient surface.
//! - The focused row is scrolled into view when the focus index changes.
//! - Row clicks stop propagation; only empty-area clicks clear the selection.

use super::entry_cache::EntryCache;
use super::label;
use super::runtime::RuntimeEvent;
use super::surfaces::{self, Emphasis};
use crate::browser::geometry::{BrowserLayout, WrapMode};
use crate::browser::{Browser, Focus};
use crate::fs::listing::{Entry, EntryKind};
use crate::icons::IconSettings;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, Color as OpenColor, Container, FlexDirection, MousePointer, ScrollBox, Text,
    Theme, View, Widget, WrapMode as TextWrap,
};
use std::time::SystemTime;

/// The icon slot: two cells wide by one cell tall.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The size column width in cells.
const SIZE_WIDTH: u16 = 9;
/// The modified column width in cells.
const MODIFIED_WIDTH: u16 = 16;
/// The non-name columns and gaps: icon 2 + size 9 + modified 16 + three gaps.
const NAME_CHROME: u16 = 30;

/// The framework inputs for one list sync pass.
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent paint flag")]
pub(crate) struct ListPaint<'a> {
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
    /// The surface behind resting rows: the canvas base, or the detected
    /// terminal background under Force.
    pub(crate) resting_base: Color,
    /// Whether matched characters are tinted.
    pub(crate) match_highlight: bool,
    /// Whether dot-prefixed folders use the muted text color.
    pub(crate) hidden_muted: bool,
}

/// The shared presentation inputs for one sync pass.
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent paint flag")]
struct RowContext<'a> {
    app: &'a App,
    layout: BrowserLayout,
    name_width: u16,
    icon_runtime: &'a mut IconRuntime,
    icons: IconSettings,
    resolved: &'a ResolvedTheme,
    now: SystemTime,
    generation: u64,
    selected_surface: Color,
    selected_text: Color,
    resting_base: Color,
    match_highlight: bool,
    hidden_muted: bool,
}

/// What one row was last mounted with.
struct Mounted {
    role: String,
    name: String,
    ranges: Vec<(usize, usize)>,
    size: String,
    modified: String,
    background: OpenColor,
    flatten: Color,
    tint: Color,
    name_fg: OpenColor,
    meta_fg: OpenColor,
    generation: u64,
}

/// One mounted row.
struct Row {
    root: View,
    icon: IconView,
    name: Text,
    size: Text,
    modified: Text,
    visible: bool,
    mounted: Option<Mounted>,
}

/// The mounted list and its reusable rows.
pub(crate) struct ListView {
    scroll: ScrollBox,
    rows: Vec<Row>,
    proxy: AppProxy,
    catalog: Option<Catalog>,
    row_height: u16,
    name_width: u16,
    wrap: WrapMode,
    focused_index: Option<usize>,
    wheel_stride: std::rc::Rc<std::cell::Cell<u16>>,
    cache: EntryCache,
}

impl ListView {
    /// Build the scrollable list container.
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false);
        let empty_proxy = proxy.clone();
        scroll.on_click(move |_, _| {
            let _ = empty_proxy.send(RuntimeEvent::FileEmptyClick);
        });
        let catalog = Catalog::embedded().ok();
        let wheel_stride = std::rc::Rc::new(std::cell::Cell::new(1));
        super::grid::attach_wheel(&scroll, wheel_stride.clone());
        Self {
            scroll,
            rows: Vec::new(),
            proxy: proxy.clone(),
            catalog,
            row_height: 1,
            name_width: 0,
            wrap: WrapMode::None,
            focused_index: None,
            wheel_stride,
            cache: EntryCache::default(),
        }
    }

    /// The widget that belongs in the file region body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// Recolor the scrollbar after a theme change. Row colors follow `sync`.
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

    /// Sync rows with the browser state and the running layout.
    pub(crate) fn sync(
        &mut self,
        browser: &Browser,
        layout: BrowserLayout,
        hovered: Option<usize>,
        area: (u16, u16),
        paint: &mut ListPaint<'_>,
        now: SystemTime,
    ) {
        let (content_width, content_height) = area;
        let app = paint.app;
        let icon_runtime = &mut *paint.icon_runtime;
        let icons = paint.icons;
        let resolved = paint.resolved;
        let name_width = content_width.saturating_sub(NAME_CHROME).max(1);
        self.wheel_stride.set(layout.list_row_height().saturating_mul(paint.wheel_step));
        if layout.list_row_height() != self.row_height || name_width != self.name_width || layout.wrap() != self.wrap {
            self.scroll.clear();
            self.rows.clear();
            self.row_height = layout.list_row_height();
            self.name_width = name_width;
            self.wrap = layout.wrap();
            self.focused_index = None;
            self.cache.clear();
        }

        let entries = browser.visible_entries();
        self.ensure_rows(app, entries.len(), layout);

        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let selection = browser.selection();
        let (selected_surface, selected_text) = surfaces::selected_colors(resolved, resolved.surface_base);
        let generation = icon_runtime.generation();
        let highlight = paint.match_highlight;
        let mut context = RowContext {
            app,
            layout,
            name_width,
            icon_runtime,
            icons,
            resolved,
            now,
            generation,
            selected_surface,
            selected_text,
            resting_base: paint.resting_base,
            match_highlight: highlight,
            hidden_muted: paint.hidden_muted,
        };
        let mut focused_index = None;
        for index in 0..self.rows.len() {
            let Some(entry) = entries.get(index) else {
                if let Some(row) = self.rows.get_mut(index) {
                    if row.visible {
                        row.root.visible(false);
                        row.visible = false;
                    }
                    row.mounted = None;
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
            self.sync_row(index, entry, &browser.match_ranges(entry).unwrap_or_default(), emphasis, &mut context);
        }

        if focused_index != self.focused_index {
            if let Some(index) = focused_index {
                surfaces::scroll_row_into_view(&self.scroll, index, self.row_height, content_height);
            }
            self.focused_index = focused_index;
        }
    }

    /// Diff one row against its mounted descriptor.
    fn sync_row(
        &mut self,
        index: usize,
        entry: &Entry,
        ranges: &[std::ops::Range<usize>],
        emphasis: Emphasis,
        context: &mut RowContext<'_>,
    ) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        let ranges: &[std::ops::Range<usize>] = if context.match_highlight { ranges } else { &[] };
        if !row.visible {
            row.root.visible(true);
            row.visible = true;
        }

        let (role, name) =
            self.cache.get(context.app, entry, context.name_width, context.layout, self.catalog.as_ref());
        let size = format_size(entry);
        let modified = format_modified(entry.modified, context.now);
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
        let name_fg =
            if muted { crate::shell::theme_adapter::to_open_color(context.resolved.text_muted) } else { paint.text_fg };
        let meta_fg = paint.meta_fg;
        let match_fg = paint.match_fg;
        let signature: Vec<(usize, usize)> = ranges.iter().map(|range| (range.start, range.end)).collect();

        let mounted = row.mounted.as_ref();
        if mounted.is_none_or(|m| m.name != name || m.ranges != signature) {
            if ranges.is_empty() {
                row.name.set_text(name.clone());
            } else {
                row.name.set_text(label::render_content(
                    context.app,
                    &entry.name,
                    context.name_width,
                    context.layout,
                    ranges,
                    match_fg,
                ));
            }
        }
        if mounted.is_none_or(|m| m.size != size) {
            row.size.set_text(size.clone());
        }
        if mounted.is_none_or(|m| m.modified != modified) {
            row.modified.set_text(modified.clone());
        }
        if mounted.is_none_or(|m| m.background != background) {
            row.root.bg(background);
        }
        if mounted.is_none_or(|m| m.name_fg != name_fg) {
            row.name.fg(name_fg);
        }
        if mounted.is_none_or(|m| m.meta_fg != meta_fg) {
            row.size.fg(meta_fg);
            row.modified.fg(meta_fg);
        }
        let icon_stale = mounted.is_none_or(|m| {
            m.role != role || m.tint != tint || m.flatten != flatten || m.generation != context.generation
        });
        if icon_stale {
            let request = IconSemanticRequest::new(&role, ICON_SLOT, context.icons, tint, flatten, false);
            if context.icon_runtime.present_semantic(&mut row.icon, request).is_ok() {
                row.mounted = Some(Mounted {
                    role,
                    name,
                    ranges: signature,
                    size,
                    modified,
                    background,
                    flatten,
                    tint,
                    name_fg,
                    meta_fg,
                    generation: context.generation,
                });
            } else {
                row.mounted = None;
            }
        } else if let Some(mounted) = &mut row.mounted {
            mounted.name = name;
            mounted.ranges = signature;
            mounted.size = size;
            mounted.modified = modified;
            mounted.background = background;
            mounted.name_fg = name_fg;
            mounted.meta_fg = meta_fg;
        }
    }

    fn ensure_rows(&mut self, app: &App, needed: usize, layout: BrowserLayout) {
        while self.rows.len() < needed {
            let icon = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
            let (text_wrap, name_height) = match layout.wrap() {
                WrapMode::None => (TextWrap::None, 1),
                WrapMode::Char => (TextWrap::Char, self.row_height),
                WrapMode::Word => (TextWrap::Word, self.row_height),
            };
            let name = Text::new(app, "")
                .width(self.name_width)
                .height(name_height)
                .wrap(text_wrap)
                .truncate(false)
                .selectable(false);
            let size = Text::new(app, "").width(SIZE_WIDTH).align(Alignment::Right).selectable(false);
            let modified = Text::new(app, "").width(MODIFIED_WIDTH).selectable(false);
            let root = View::new(app)
                .row()
                .height(self.row_height)
                .gap(1)
                .align_items(Align::Center)
                .mouse_pointer(MousePointer::POINTER)
                .child(icon.slot())
                .child(&name)
                .child(&size)
                .child(&modified);

            let index = self.rows.len();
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
            self.rows.push(Row { root, icon, name, size, modified, visible: true, mounted: None });
        }
    }
}

/// One entry's size column text.
fn format_size(entry: &Entry) -> String {
    if matches!(entry.kind, EntryKind::Directory) {
        return "--".to_owned();
    }
    match entry.size {
        Some(bytes) => human_bytes(bytes),
        None => "?".to_owned(),
    }
}

/// Human-readable byte size with binary units and one decimal place.
pub(crate) fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes;
    let mut unit = 0;
    let mut tenths = 0;
    while value >= 1024 && unit + 1 < UNITS.len() {
        tenths = (value % 1024) * 10 / 1024;
        value /= 1024;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{value}.{tenths} {}", UNITS.get(unit).copied().unwrap_or("B"))
    }
}

/// One entry's modified column text, relative to `now`.
fn format_modified(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(modified) = modified else {
        return "?".to_owned();
    };
    let Ok(elapsed) = now.duration_since(modified) else {
        return "just now".to_owned();
    };
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        "just now".to_owned()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_modified, human_bytes};
    use std::time::{Duration, SystemTime};

    #[test]
    fn byte_sizes_use_binary_units_with_one_decimal() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn modified_times_read_as_relative_ages() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let ago = |secs: u64| Some(now - Duration::from_secs(secs));

        assert_eq!(format_modified(ago(30), now), "just now");
        assert_eq!(format_modified(ago(120), now), "2m ago");
        assert_eq!(format_modified(ago(7200), now), "2h ago");
        assert_eq!(format_modified(ago(172_800), now), "2d ago");
        assert_eq!(format_modified(None, now), "?");
        assert_eq!(format_modified(Some(now + Duration::from_secs(60)), now), "just now");
    }
}
