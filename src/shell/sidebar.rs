//! The `OpenTUI` adapter for the places sidebar.
//!
//! ## States
//!
//! The adapter owns a scroll box, a pool of mounted place rows, the section
//! chrome (titles or dividers), and the last descriptor presented in each
//! place row. The places domain owns the facts; this adapter projects them.
//!
//! ## Events
//!
//! `sync` diffs the places state against the mounted descriptors. Row clicks
//! and hovers arrive as runtime events keyed by place index or identity.
//!
//! ## Invariants
//!
//! - A place row is re-presented only when its descriptor or the icon
//!   generation changed, so cursor and hover moves never re-upload unchanged
//!   icons.
//! - The row pool rebuilds only when the place list, section mode, or width
//!   changes; a rebuild refreshes the click and hover closures.
//! - The icon slot is two cells wide by one cell tall, a physically square
//!   pixel box, and its flatten background matches the surface behind it.
//! - The current directory paints Selected, the keyboard cursor Focused, the
//!   pointer Hovered; selection wins over cursor, cursor over hover.
//! - The cursor row scrolls into view by measured offsets, because titles
//!   are two rows tall and place rows one.
//! - Row clicks stop propagation; empty-area clicks only focus the region.

use super::label;
use super::runtime::RuntimeEvent;
use super::surfaces::{self, Emphasis};
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::places::{Cursor, Place, PlacesState, Section, opens_directory};
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, App, AppProxy, Color as OpenColor, Container, FlexDirection, Justify, MousePointer, ScrollBox, Text, Theme,
    View, Widget,
};
/// The icon slot: two cells wide by one cell tall.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// Row chrome: left and right padding, the icon slot, and one gap cell.
const ROW_CHROME: u16 = 5;

/// The framework inputs for one sidebar sync pass.
#[allow(clippy::struct_excessive_bools, reason = "the title and folder-icon flags are independent")]
pub(crate) struct SidebarPaint<'a> {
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
    /// Whether groups are named instead of divided.
    pub(crate) section_titles: bool,
    /// Where named section titles sit.
    pub(crate) title_position: crate::config::TitlePosition,
    /// Whether the XDG user folder identity icons are shown.
    pub(crate) folder_icons: bool,
    /// The surface behind resting rows: sidebar chrome, the Outline backdrop
    /// estimate, or the detected terminal background under Force.
    pub(crate) resting_base: Color,
    /// The style's surface that selection blends from. Force changes the
    /// flatten backdrop, not the interaction colors.
    pub(crate) selection_base: Color,
    /// The usable row width and viewport height.
    pub(crate) area: (u16, u16),
    /// The browser's current location, for the Selected highlight.
    pub(crate) current_location: &'a Location,
    /// The place under a live drop, painted like a selection.
    pub(crate) drop_index: Option<usize>,
}

/// One display row in the sidebar body.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Display {
    /// A two-row centered section title.
    Title(&'static str),
    /// A one-row divider between groups.
    Divider,
    /// A place row, by flattened place index.
    Place(usize),
}

impl Display {
    fn height(&self) -> u16 {
        match self {
            Self::Title(_) => 2,
            Self::Divider | Self::Place(_) => 1,
        }
    }
}

/// The display rows for one section list.
fn display_rows(sections: &[Section], titles: bool) -> Vec<Display> {
    let mut rows = Vec::new();
    let mut place_index = 0;
    for (group, section) in sections.iter().enumerate() {
        if titles {
            rows.push(Display::Title(section.title));
        }
        for _ in &section.places {
            rows.push(Display::Place(place_index));
            place_index += 1;
        }
        if !titles && group + 1 < sections.len() {
            rows.push(Display::Divider);
        }
    }
    rows
}

/// The shared presentation inputs for one place-row sync.
struct PlaceContext<'a> {
    app: &'a App,
    icon_runtime: &'a mut IconRuntime,
    icons: IconSettings,
    resolved: &'a ResolvedTheme,
    resting_base: Color,
    label_width: u16,
    selected_surface: Color,
    selected_text: Color,
    generation: u64,
    folder_icons: bool,
}

/// What one place row was last mounted with.
struct Mounted {
    role: &'static str,
    label: String,
    background: OpenColor,
    flatten: Color,
    tint: Color,
    label_fg: OpenColor,
    generation: u64,
}

/// One mounted place row.
struct PlaceRow {
    index: usize,
    root: View,
    icon: IconView,
    label: Text,
    mounted: Option<Mounted>,
}

/// One mounted section title or divider.
struct ChromeRow {
    text: Text,
    is_title: bool,
    mounted_text: String,
    mounted_fg: OpenColor,
}

/// The mounted sidebar body and its reusable rows.
pub(crate) struct SidebarView {
    scroll: ScrollBox,
    proxy: AppProxy,
    place_rows: Vec<PlaceRow>,
    chrome: Vec<ChromeRow>,
    display: Vec<Display>,
    signature: Vec<String>,
    width: u16,
    last_cursor: Option<usize>,
    wheel_stride: std::rc::Rc<std::cell::Cell<u16>>,
}

impl SidebarView {
    pub(crate) fn place_for_point(&self, column: u16, row: u16) -> Option<usize> {
        if !super::layout::point_inside(self.scroll.rect(), column, row) {
            return None;
        }
        self.place_rows
            .iter()
            .find(|place| super::layout::point_inside(place.root.rect(), column, row))
            .map(|place| place.index)
    }

    /// Build the scrollable sidebar body.
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false);
        let wheel_stride = std::rc::Rc::new(std::cell::Cell::new(1));
        super::grid::attach_wheel_instant(&scroll, wheel_stride.clone());
        Self {
            scroll,
            proxy: proxy.clone(),
            place_rows: Vec::new(),
            chrome: Vec::new(),
            display: Vec::new(),
            signature: Vec::new(),
            width: 0,
            last_cursor: None,
            wheel_stride,
        }
    }

    /// The widget that belongs in the sidebar body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// Recolor the scrollbar after a theme change. Row colors follow `sync`.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
    }

    /// Fix the viewport height so scroll limits stay stable across layouts.
    pub(crate) fn set_viewport_height(&mut self, height: u16) {
        self.scroll.height(height);
        if let Some(index) = self.last_cursor {
            let top = self.place_offset(index);
            surfaces::scroll_range_into_view(&self.scroll, f64::from(top), 1.0, height);
        }
        self.last_cursor = None;
    }

    /// The presentation of one place row's icon, for tests.
    #[cfg(test)]
    pub(crate) fn place_icon_presentation(&self, index: usize) -> Option<crate::icons::view::IconSlotPresentation> {
        self.place_rows.get(index).map(|row| row.icon.presentation())
    }

    /// The role one place row currently shows, for tests.
    #[cfg(test)]
    pub(crate) fn place_role(&self, index: usize) -> Option<&str> {
        self.place_rows.get(index)?.mounted.as_ref().map(|mounted| mounted.role)
    }

    /// Sync the sidebar with the places state and the running presentation.
    pub(crate) fn sync(&mut self, places: &PlacesState, paint: &mut SidebarPaint<'_>) {
        let (content_width, content_height) = paint.area;
        let sections = places.sections();
        let flat = places.places();
        let display = display_rows(&sections, paint.section_titles);
        self.wheel_stride.set(paint.wheel_step.max(1));

        let signature = row_signature(&display, &flat, paint.section_titles, content_width);
        if signature != self.signature || content_width != self.width {
            self.rebuild(paint.app, &display, &flat);
            self.signature = signature;
            self.width = content_width;
            self.last_cursor = None;
        }

        // Reserve the scrollbar column like the grid does, so a max-width
        // label keeps its ellipsis when the scrollbar is visible.
        let label_width = content_width.saturating_sub(ROW_CHROME + 1).max(1);
        let (selected_surface, selected_text) = surfaces::selected_colors(paint.resolved, paint.selection_base);
        let generation = paint.icon_runtime.generation();
        let cursor = match places.cursor() {
            Cursor::At(index) => Some(index),
            Cursor::Absent => None,
        };
        let hovered = places.hovered();

        let title_texts: Vec<&str> = display
            .iter()
            .filter_map(|entry| match entry {
                Display::Title(title) => Some(*title),
                _ => None,
            })
            .collect();
        let inner = usize::from(content_width.saturating_sub(2));
        let divider_text = "~".repeat(inner);
        let title_fg = super::theme_adapter::to_open_color(paint.resolved.text_sidebar_muted);
        let divider_fg = super::theme_adapter::to_open_color(paint.resolved.border_normal);
        let mut title_index = 0;
        for row in &mut self.chrome {
            let (text, fg) = if row.is_title {
                let title = title_texts.get(title_index).copied().unwrap_or("");
                title_index += 1;
                let clipped: String = title.chars().take(inner).collect();
                let width = clipped.chars().count();
                let pad = match paint.title_position {
                    crate::config::TitlePosition::Left => 0,
                    crate::config::TitlePosition::Middle => inner.saturating_sub(width) / 2,
                    crate::config::TitlePosition::Right => inner.saturating_sub(width),
                };
                (format!("{}{}", " ".repeat(pad), clipped), title_fg)
            } else {
                (divider_text.clone(), divider_fg)
            };
            if row.mounted_text != text {
                row.text.set_text(text.clone());
                row.mounted_text = text;
            }
            if row.mounted_fg != fg {
                row.text.fg(fg);
                row.mounted_fg = fg;
            }
        }

        let mut context = PlaceContext {
            app: paint.app,
            icon_runtime: &mut *paint.icon_runtime,
            icons: paint.icons,
            resolved: paint.resolved,
            resting_base: paint.resting_base,
            label_width,
            selected_surface,
            selected_text,
            generation,
            folder_icons: paint.folder_icons,
        };
        for (index, place) in flat.iter().enumerate() {
            let emphasis = if opens_directory(place, paint.current_location) || paint.drop_index == Some(index) {
                Emphasis::Selected
            } else if cursor == Some(index) {
                Emphasis::Focused
            } else if hovered == Some(&place.key()) {
                Emphasis::Hovered
            } else {
                Emphasis::Resting
            };
            self.sync_place_row(index, place, emphasis, &mut context);
        }

        if cursor != self.last_cursor {
            if let Some(index) = cursor {
                let top = self.place_offset(index);
                surfaces::scroll_range_into_view(&self.scroll, f64::from(top), 1.0, content_height);
            }
            self.last_cursor = cursor;
        }
    }

    /// The measured top offset of one place row in the display list.
    fn place_offset(&self, index: usize) -> u16 {
        let mut offset = 0;
        for entry in &self.display {
            match entry {
                Display::Place(current) if *current == index => return offset,
                other => offset = offset.saturating_add(other.height()),
            }
        }
        offset
    }

    /// Rebuild every widget after the place list or shape changed.
    fn rebuild(&mut self, app: &App, display: &[Display], flat: &[Place]) {
        self.scroll.clear();
        self.place_rows.clear();
        self.chrome.clear();
        self.display = display.to_vec();

        for entry in display {
            match entry {
                Display::Title(_) => {
                    let text = Text::new(app, "").height(1).selectable(false);
                    // Same one-cell edge breathing room as the place rows, so
                    // a left or right title never touches the sidebar edge.
                    let root = View::new(app).column().height(2).justify(Justify::End).padding_x(1).child(&text);
                    self.scroll.add(&root);
                    self.chrome.push(ChromeRow {
                        text,
                        is_title: true,
                        mounted_text: String::new(),
                        mounted_fg: OpenColor::TRANSPARENT,
                    });
                }
                Display::Divider => {
                    let text = Text::new(app, "").height(1).selectable(false);
                    let root = View::new(app).column().height(1).padding_x(1).child(&text);
                    self.scroll.add(&root);
                    self.chrome.push(ChromeRow {
                        text,
                        is_title: false,
                        mounted_text: String::new(),
                        mounted_fg: OpenColor::TRANSPARENT,
                    });
                }
                Display::Place(index) => self.push_place_row(app, *index, flat),
            }
        }
    }

    fn push_place_row(&mut self, app: &App, index: usize, flat: &[Place]) {
        let icon = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
        let label = Text::new(app, "").height(1).selectable(false);
        let root = View::new(app)
            .row()
            .height(1)
            .padding_x(1)
            .gap(1)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(icon.slot())
            .child(&label);

        let proxy = self.proxy.clone();
        root.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = proxy.send(RuntimeEvent::PlaceClick { index });
        });
        let right_proxy = self.proxy.clone();
        root.on_mouse(move |cx, event| {
            if matches!(event.kind, opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Right)) {
                cx.stop_propagation();
                let _ = right_proxy.send(RuntimeEvent::ContextPlaceClick { index, column: event.x, row: event.y });
            }
        });
        let hover_proxy = self.proxy.clone();
        let key = flat.get(index).map(Place::key);
        root.on_hover(move |_, hovered| {
            let key = if hovered { key.clone() } else { None };
            let _ = hover_proxy.send(RuntimeEvent::PlaceHover(key));
        });

        self.scroll.add(&root);
        self.place_rows.push(PlaceRow { index, root, icon, label, mounted: None });
    }

    /// Diff one place row against its mounted descriptor.
    fn sync_place_row(&mut self, index: usize, place: &Place, emphasis: Emphasis, context: &mut PlaceContext<'_>) {
        let Some(row) = self.place_rows.get_mut(index) else {
            return;
        };
        let rendered = label::truncate_right(context.app, &place.label, context.label_width);
        let colors = surfaces::surfaces(
            emphasis,
            context.resolved,
            context.resting_base,
            context.selected_surface,
            context.selected_text,
        );
        let background = colors.background;
        let flatten = colors.flatten;
        // Sidebar text uses the sidebar role; selection keeps the accent-
        // derived contrast text.
        let (tint, label_fg) = if emphasis == Emphasis::Selected {
            (colors.tint, colors.text_fg)
        } else {
            (context.resolved.text_sidebar, super::theme_adapter::to_open_color(context.resolved.text_sidebar))
        };

        let mounted = row.mounted.as_ref();
        if mounted.is_none_or(|m| m.label != rendered) {
            row.label.set_text(rendered.clone());
        }
        if mounted.is_none_or(|m| m.background != background) {
            row.root.bg(background);
        }
        if mounted.is_none_or(|m| m.label_fg != label_fg) {
            row.label.fg(label_fg);
        }
        let role =
            if !context.folder_icons && place.icon.folder_kind().is_some() { "folder" } else { place.icon.role_id() };
        let icon_stale = row.icon.is_pending()
            || mounted.is_none_or(|m| {
                m.role != role || m.tint != tint || m.flatten != flatten || m.generation != context.generation
            });
        if icon_stale {
            let request = IconSemanticRequest::new(role, ICON_SLOT, context.icons, tint, flatten, false);
            if context.icon_runtime.present_semantic(&mut row.icon, request).is_ok() {
                row.mounted = Some(Mounted {
                    role,
                    label: rendered,
                    background,
                    flatten,
                    tint,
                    label_fg,
                    generation: context.generation,
                });
            } else {
                // Leave the descriptor unset so the next sync retries.
                row.mounted = None;
            }
        } else if let Some(mounted) = &mut row.mounted {
            mounted.label = rendered;
            mounted.background = background;
            mounted.label_fg = label_fg;
        }
    }
}

/// The rebuild signature: section mode, width, and every display identity.
fn row_signature(display: &[Display], flat: &[Place], titles: bool, width: u16) -> Vec<String> {
    let mut signature = vec![format!("titles:{titles}"), format!("width:{width}")];
    for entry in display {
        match entry {
            Display::Title(title) => signature.push(format!("title:{title}")),
            Display::Divider => signature.push("divider".to_owned()),
            Display::Place(index) => {
                let identity = flat.get(*index).map_or_else(String::new, |place| {
                    format!("place:{}:{}:{}", place.label, place.target.identity(), place.icon.role_id())
                });
                signature.push(identity);
            }
        }
    }
    signature
}
