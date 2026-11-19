//! The `OpenTUI` adapter for the compact file list.
//!
//! ## States
//!
//! The adapter owns a scroll box, a pool of mounted rows, and the last
//! descriptor presented in each row.
//!
//! ## Events
//!
//! `sync` diffs the browser state against the mounted descriptors. `reset`
//! returns the scroll position to the top after a navigation.
//!
//! ## Invariants
//!
//! - A row is re-presented only when its descriptor or the icon generation
//!   changed.
//! - The icon slot is two cells wide by one cell tall, a physically square
//!   pixel box at nominal cell geometry.
//! - The flatten background matches the surface behind the icon.
//! - The focused row is scrolled into view when the focus index changes.

use super::runtime::RuntimeEvent;
use super::theme_adapter::to_open_color;
use crate::browser::geometry::display_name;
use crate::browser::{Browser, Focus};
use crate::fs::listing::{Entry, EntryKind};
use crate::icons::IconSettings;
use crate::icons::catalog::Catalog;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, Color as OpenColor, Container, FlexDirection, ScrollBox, Text, Theme, View, Widget,
};
use std::time::SystemTime;

/// The icon slot: two cells wide by one cell tall.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The size column width in cells.
const SIZE_WIDTH: u16 = 9;
/// The modified column width in cells.
const MODIFIED_WIDTH: u16 = 16;

/// What one row was last mounted with.
struct Mounted {
    role: String,
    name: String,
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

/// The shared presentation inputs for one sync pass.
struct RowContext<'a> {
    icon_runtime: &'a mut IconRuntime,
    icons: IconSettings,
    resolved: &'a ResolvedTheme,
    now: SystemTime,
    generation: u64,
}

/// The visual emphasis of one row. Selection wins over focus.
#[derive(Clone, Copy)]
enum RowEmphasis {
    Resting,
    Focused,
    Selected,
}

/// The mounted list and its reusable rows.
pub(crate) struct ListView {
    scroll: ScrollBox,
    rows: Vec<Row>,
    proxy: AppProxy,
    catalog: Option<Catalog>,
    focused_index: Option<usize>,
}

impl ListView {
    /// Build the scrollable list container.
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false);
        let catalog = Catalog::embedded().ok();
        Self { scroll, rows: Vec::new(), proxy: proxy.clone(), catalog, focused_index: None }
    }

    /// The widget that belongs in the file region body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// Recolor the scrollbar after a theme change. Row colors follow `sync`.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
    }

    /// Return the scroll position to the top after a navigation.
    pub(crate) fn reset_scroll(&mut self) {
        self.scroll.scroll_to(0.0, 0.0);
        self.focused_index = None;
    }

    /// Sync rows with the current browser state, touching only what changed.
    pub(crate) fn sync(
        &mut self,
        app: &App,
        browser: &Browser,
        icon_runtime: &mut IconRuntime,
        icons: IconSettings,
        resolved: &ResolvedTheme,
        now: SystemTime,
    ) {
        let entries = browser.visible_entries();
        self.ensure_rows(app, entries.len());

        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let selection = browser.selection();
        let generation = icon_runtime.generation();
        let mut context = RowContext { icon_runtime, icons, resolved, now, generation };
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
            let selected = selection.contains(&entry.path);
            let is_focused = focused.as_ref() == Some(&entry.path);
            if is_focused {
                focused_index = Some(index);
            }
            let emphasis = if selected {
                RowEmphasis::Selected
            } else if is_focused {
                RowEmphasis::Focused
            } else {
                RowEmphasis::Resting
            };
            self.sync_row(index, entry, emphasis, &mut context);
        }

        if focused_index != self.focused_index {
            if let Some(index) = focused_index
                && let Some(row) = self.rows.get(index)
            {
                self.scroll.scroll_into_view(&row.root);
            }
            self.focused_index = focused_index;
        }
    }

    /// Diff one row against its mounted descriptor.
    fn sync_row(&mut self, index: usize, entry: &Entry, emphasis: RowEmphasis, context: &mut RowContext<'_>) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if !row.visible {
            row.root.visible(true);
            row.visible = true;
        }

        let role =
            self.catalog.as_ref().map_or_else(|| "generic-file".to_owned(), |catalog| catalog.role_id_for_entry(entry));
        let name = display_name(&entry.name);
        let size = format_size(entry);
        let modified = format_modified(entry.modified, context.now);
        let resolved = context.resolved;
        let (background, flatten, selected) = match emphasis {
            RowEmphasis::Selected => (to_open_color(resolved.surface_selected), resolved.surface_selected, true),
            RowEmphasis::Focused => (to_open_color(resolved.surface_high), resolved.surface_high, false),
            RowEmphasis::Resting => (OpenColor::TRANSPARENT, resolved.surface_base, false),
        };
        let tint = if selected { resolved.text_selected } else { resolved.text_base };
        let text_fg = if selected { to_open_color(resolved.text_selected) } else { to_open_color(resolved.text_base) };
        let meta_fg = if selected { to_open_color(resolved.text_selected) } else { to_open_color(resolved.text_muted) };

        let mounted = row.mounted.as_ref();
        if mounted.is_none_or(|m| m.name != name) {
            row.name.set_text(name.clone());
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
        if mounted.is_none_or(|m| m.name_fg != text_fg) {
            row.name.fg(text_fg);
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
                    size,
                    modified,
                    background,
                    flatten,
                    tint,
                    name_fg: text_fg,
                    meta_fg,
                    generation: context.generation,
                });
            } else {
                row.mounted = None;
            }
        } else if let Some(mounted) = &mut row.mounted {
            mounted.name = name;
            mounted.size = size;
            mounted.modified = modified;
            mounted.background = background;
            mounted.name_fg = text_fg;
            mounted.meta_fg = meta_fg;
        }
    }

    fn ensure_rows(&mut self, app: &App, needed: usize) {
        while self.rows.len() < needed {
            let icon = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
            let name = Text::new(app, "").grow(1.0).truncate(true).selectable(false);
            let size = Text::new(app, "").width(SIZE_WIDTH).align(Alignment::Right).selectable(false);
            let modified = Text::new(app, "").width(MODIFIED_WIDTH).selectable(false);
            let root = View::new(app)
                .row()
                .height(1)
                .gap(1)
                .align_items(Align::Center)
                .child(icon.slot())
                .child(&name)
                .child(&size)
                .child(&modified);

            let index = self.rows.len();
            let proxy = self.proxy.clone();
            root.on_click(move |_, event| {
                let _ = proxy.send(RuntimeEvent::FileClick { index, modifiers: event.modifiers });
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
