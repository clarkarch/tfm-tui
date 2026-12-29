//! The `OpenTUI` adapter for the places sidebar.
//!
//! ## States
//!
//! The adapter owns a scroll box, a pool of mounted place rows, the section
//! chrome (titles or dividers), the last descriptor presented in each place
//! row, and one item entrance that is `Stable` or `Transition`. The places
//! domain owns the facts; this adapter projects them.
//!
//! ## Events
//!
//! `sync` diffs the places state against the mounted descriptors. Row clicks
//! and hovers arrive as runtime events keyed by place index or identity. The
//! entrance sees `Replace` when the places document changes, `Resync` when a
//! rebuild re-mounts rows mid-transition, and one tick per frame while it runs.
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
//! - Only a changed places document starts the entrance: a cursor move, a
//!   hover, a theme repaint, and a width-only rebuild never do. Places, section
//!   titles, and dividers are the items; the scroll box and its background are
//!   never painted.
//! - One ticker is armed while the entrance runs and dropped on settle. A
//!   stale token paints nothing.

use super::label;
use super::runtime::RuntimeEvent;
use super::surface_entrance::{SurfaceEntrance, arm_entrance};
use super::surfaces::{self, Emphasis};
use crate::config::animation::AnimationSurface;
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::places::{Cursor, Place, PlacesState, Section, opens_directory};
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, Color as OpenColor, Container, FlexDirection, Justify, MousePointer, ScrollBox,
    Text, Theme, View, Widget,
};
use std::cell::RefCell;
use std::rc::Rc;

/// The icon slot: two cells wide by one cell tall.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// Row chrome: left and right padding, the icon slot, and one gap cell.
const ROW_CHROME: u16 = 5;
/// The fewest label cells kept before the free-space text is hidden.
const MIN_LABEL_WIDTH: u16 = 4;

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
    /// The global byte-size display units.
    pub(crate) size_units: crate::config::SizeUnits,
    /// Whether mounted drives show their available free space.
    pub(crate) show_free_space: bool,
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
#[allow(clippy::struct_excessive_bools, reason = "the folder-icon and free-space flags are independent")]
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
    size_units: crate::config::SizeUnits,
    show_free_space: bool,
}

/// What one place row was last mounted with.
struct Mounted {
    role: &'static str,
    label: String,
    background: OpenColor,
    flatten: Color,
    tint: Color,
    label_fg: OpenColor,
    free_text: String,
    free_width: u16,
    free_fg: OpenColor,
    free_shown: bool,
    generation: u64,
}

/// What one mounted place row's pointer handlers may report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaceTarget {
    /// A leaving row: it reports nothing, but still swallows the press.
    Inert,
    /// The live place index this row shows.
    Place(usize),
}

/// One mounted place row.
struct PlaceRow {
    index: usize,
    root: View,
    icon: IconView,
    label: Text,
    free: Text,
    mounted: Option<Mounted>,
}

/// One mounted section title or divider.
struct ChromeRow {
    text: Text,
    is_title: bool,
    mounted_text: String,
    mounted_fg: OpenColor,
}

/// One mounted display row with the target its pointer handlers read.
///
/// A leaving row's target flips to [`PlaceTarget::Inert`], so a handler that
/// survives the exit can never act on the place it used to show.
struct MountedItem {
    id: String,
    root: View,
    target: Rc<std::cell::Cell<PlaceTarget>>,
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
    height: u16,
    last_cursor: Option<usize>,
    wheel_stride: Rc<std::cell::Cell<u16>>,
    /// The one item entrance over display-row identities.
    animation: Rc<RefCell<SurfaceEntrance<String>>>,
    /// The mounted display rows in order, so a replacement can exit the old
    /// document while the new one enters.
    items: Vec<MountedItem>,
    /// The display identities at the last rebuild.
    last_ids: Vec<String>,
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
        let wheel_stride = Rc::new(std::cell::Cell::new(1));
        super::grid::attach_wheel_instant(&scroll, wheel_stride.clone());
        Self {
            scroll,
            proxy: proxy.clone(),
            place_rows: Vec::new(),
            chrome: Vec::new(),
            display: Vec::new(),
            signature: Vec::new(),
            width: 0,
            height: 0,
            last_cursor: None,
            wheel_stride,
            animation: Rc::new(RefCell::new(SurfaceEntrance::new(AnimationSurface::Sidebar))),
            items: Vec::new(),
            last_ids: Vec::new(),
        }
    }

    /// The widget that belongs in the sidebar body.
    pub(crate) fn widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// Adopt the live sidebar animation spec and item ceiling.
    pub(crate) fn set_animation_spec(&self, spec: crate::config::AnimationSpec) {
        self.animation.borrow_mut().set_spec(spec);
    }

    /// Recolor the scrollbar after a theme change. Row colors follow `sync`.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
    }

    /// Fix the viewport height so scroll limits stay stable across layouts.
    pub(crate) fn set_viewport_height(&mut self, height: u16) {
        if height == self.height {
            return;
        }
        self.height = height;
        self.scroll.height(height);
        // A height change can bring the cursor row back into view, but it is
        // still the same cursor: keeping `last_cursor` avoids scrolling again
        // on every later sync.
        if let Some(index) = self.last_cursor {
            let top = self.place_offset(index);
            surfaces::scroll_range_into_view(&self.scroll, f64::from(top), 1.0, height);
        }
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
            // Only a changed document animates. A width-only rebuild keeps
            // every identity, so it repaints without starting a transition.
            let ids = item_ids(&display, &flat);
            let replaced = ids != self.last_ids;
            self.rebuild(paint.app, &display, &flat, &ids, replaced);
            self.signature = signature;
            self.width = content_width;
            self.last_ids = ids;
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
            size_units: paint.size_units,
            show_free_space: paint.show_free_space,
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
    ///
    /// `ids` names each display row in order. A document replacement starts the
    /// entrance and keeps the old rows mounted until its exit settles; any
    /// other rebuild only re-pairs a running entrance with the new rows.
    fn rebuild(&mut self, app: &App, display: &[Display], flat: &[Place], ids: &[String], replaced: bool) {
        let old_items = std::mem::take(&mut self.items);
        self.scroll.clear();
        self.place_rows.clear();
        self.chrome.clear();
        self.display = display.to_vec();

        let mut items = Vec::with_capacity(display.len());
        for (id, entry) in ids.iter().zip(display) {
            let (root, target) = match entry {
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
                    // Chrome has no pointer handlers; its cell stays inert.
                    (root, Rc::new(std::cell::Cell::new(PlaceTarget::Inert)))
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
                    (root, Rc::new(std::cell::Cell::new(PlaceTarget::Inert)))
                }
                Display::Place(index) => self.push_place_row(app, *index, flat),
            };
            items.push(MountedItem { id: id.clone(), root, target });
        }
        self.items = items;

        if replaced {
            self.begin_entrance(app, old_items);
        } else {
            let items: Vec<(String, View)> =
                self.items.iter().map(|item| (item.id.clone(), item.root.clone())).collect();
            self.animation.borrow_mut().resync(&items);
            // A rebuild detached the leaving rows; keep them mounted while a
            // running exit still paints them.
            let leaving_roots = self.animation.borrow().leaving_roots();
            for root in leaving_roots {
                self.scroll.add(&root);
            }
        }
    }

    /// Start the sidebar entrance and arm its one ticker.
    ///
    /// Every leaving row's target flips to `Inert` before its span starts, so
    /// a click that still reaches its widget reports nothing.
    fn begin_entrance(&mut self, app: &App, leaving: Vec<MountedItem>) {
        for item in leaving {
            item.target.set(PlaceTarget::Inert);
        }
        let entering: Vec<(String, View)> =
            self.items.iter().map(|item| (item.id.clone(), item.root.clone())).collect();
        // Exit is clamped on the sidebar: a leaving row would sit in the scroll
        // flow below the new document instead of over it. Entrance only until
        // the exit can paint as an overlay (TD-185).
        let Some(token) = self.animation.borrow_mut().begin(entering, Vec::new()) else {
            return;
        };
        arm_entrance(app, &self.animation, token);
    }

    /// Mount one place row and return its root and shared target cell.
    ///
    /// The click, context, and hover closures share one target cell. It reads
    /// `Inert` once the row starts leaving, which makes them no-ops.
    fn push_place_row(&mut self, app: &App, index: usize, flat: &[Place]) -> (View, Rc<std::cell::Cell<PlaceTarget>>) {
        let icon = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
        let label = Text::new(app, "").height(1).selectable(false);
        let left =
            View::new(app).row().height(1).grow(1.0).gap(1).align_items(Align::Center).child(icon.slot()).child(&label);
        let free = Text::new(app, "").height(1).selectable(false).align(Alignment::Right);
        let root = View::new(app)
            .row()
            .height(1)
            .padding_x(1)
            .gap(0)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(&left)
            .child(&free);

        let target = Rc::new(std::cell::Cell::new(PlaceTarget::Place(index)));
        let proxy = self.proxy.clone();
        let click_target = Rc::clone(&target);
        root.on_click(move |cx, _| {
            cx.stop_propagation();
            let PlaceTarget::Place(index) = click_target.get() else {
                return;
            };
            let _ = proxy.send(RuntimeEvent::PlaceClick { index });
        });
        let right_proxy = self.proxy.clone();
        let right_target = Rc::clone(&target);
        root.on_mouse(move |cx, event| {
            if matches!(event.kind, opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Right)) {
                cx.stop_propagation();
                let PlaceTarget::Place(index) = right_target.get() else {
                    return;
                };
                let _ = right_proxy.send(RuntimeEvent::ContextPlaceClick { index, column: event.x, row: event.y });
            }
        });
        let hover_proxy = self.proxy.clone();
        let hover_target = Rc::clone(&target);
        let key = flat.get(index).map(Place::key);
        root.on_hover(move |_, hovered| {
            if hover_target.get() == PlaceTarget::Inert {
                return;
            }
            let key = if hovered { key.clone() } else { None };
            let _ = hover_proxy.send(RuntimeEvent::PlaceHover(key));
        });

        self.scroll.add(&root);
        self.place_rows.push(PlaceRow { index, root: root.clone(), icon, label, free, mounted: None });
        (root, target)
    }

    /// Diff one place row against its mounted descriptor.
    fn sync_place_row(&mut self, index: usize, place: &Place, emphasis: Emphasis, context: &mut PlaceContext<'_>) {
        let Some(row) = self.place_rows.get_mut(index) else {
            return;
        };
        let (label_width, free_text, free_width, free_shown) = plan_row_text(place, context);
        let rendered = label::truncate_right(context.app, &place.label, label_width);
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
        let free_fg = if emphasis == Emphasis::Selected {
            colors.text_fg
        } else {
            super::theme_adapter::to_open_color(context.resolved.text_sidebar_muted)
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
        if mounted.is_none_or(|m| {
            m.free_text != free_text || m.free_width != free_width || m.free_fg != free_fg || m.free_shown != free_shown
        }) {
            row.free.set_text(free_text.clone());
            row.free.width(free_width);
            row.free.fg(free_fg);
            row.root.gap(i32::from(free_shown));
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
                    free_text,
                    free_width,
                    free_fg,
                    free_shown,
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
            mounted.free_text = free_text;
            mounted.free_width = free_width;
            mounted.free_fg = free_fg;
            mounted.free_shown = free_shown;
        }
    }
}

/// Plan one place row's label width and trailing free-space text.
///
/// The trailing text width is reserved before the label truncates; when the
/// row cannot also keep [`MIN_LABEL_WIDTH`] label cells, the trailing text is
/// hidden and the label keeps the whole budget.
fn plan_row_text(place: &Place, context: &PlaceContext<'_>) -> (u16, String, u16, bool) {
    let Some(bytes) = place.free_space.filter(|_| context.show_free_space) else {
        return (context.label_width, String::new(), 0, false);
    };
    let text = format!("{} free", crate::text::format_size(bytes, context.size_units));
    let measured = u16::try_from(label::width_of(context.app, &text)).unwrap_or(u16::MAX);
    let needed = measured.saturating_add(1).saturating_add(MIN_LABEL_WIDTH);
    if needed > context.label_width {
        return (context.label_width, String::new(), 0, false);
    }
    (context.label_width.saturating_sub(measured.saturating_add(1)), text, measured, true)
}

/// One identity per display row, for the entrance. The order is the paint
/// order, so a frame's paints align with the mounted roots.
fn item_ids(display: &[Display], flat: &[Place]) -> Vec<String> {
    display
        .iter()
        .map(|entry| match entry {
            Display::Title(title) => format!("title:{title}"),
            Display::Divider => "divider".to_owned(),
            Display::Place(index) => flat.get(*index).map_or_else(
                || format!("place:{index}"),
                |place| format!("place:{}:{}:{}", place.label, place.target.identity(), place.icon.role_id()),
            ),
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::{SidebarPaint, SidebarView};
    use crate::config::SizeUnits;
    use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};
    use crate::fs::location::Location;
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::places::{
        Event, GroupVisibility, HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, PlacesState, SectionVisibility,
        TrashPlace,
    };
    use crate::shell::runtime::RuntimeEvent;
    use crate::theme::{TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::{Container, Widget};
    use opentui::testing::{Capture, TestApp};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn place(label: &str) -> Place {
        Place {
            label: label.to_owned(),
            target: PlaceTarget::Openable(Location::Directory(PathBuf::from(format!("/{label}")))),
            icon: PlaceIcon::Folder,
            free_space: None,
        }
    }

    /// A places document with one user-dir row per label.
    fn places(labels: &[&str]) -> PlacesState {
        let data = PlacesData::new(
            HomePlace::NotSet,
            labels.iter().map(|label| place(label)).collect(),
            Vec::new(),
            TrashPlace::Absent,
        );
        PlacesState::new(data, SectionVisibility::default())
    }

    fn resolved() -> crate::theme::ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme resolves");
        *resolution.theme()
    }

    fn settled_runtime() -> IconRuntime {
        let mut runtime = IconRuntime::new();
        runtime.settle();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime
    }

    /// An enabled sidebar spec with a short run so a manual tick settles it.
    fn enabled_spec() -> crate::config::AnimationSpec {
        let mut settings = AnimationSettings::default();
        let surface = AnimationSurface::Sidebar;
        settings.set(surface, AnimationValue::Enabled(true));
        // Long enough that a real render in a test never settles a run; the
        // manual settle tick jumps past it.
        settings.set(surface, AnimationValue::Ms(5_000));
        settings.spec(surface)
    }

    fn sidebar(app: &TestApp) -> SidebarView {
        let sidebar = SidebarView::new(app, &app.proxy());
        app.root().add(sidebar.widget());
        sidebar.animation.borrow_mut().set_spec(enabled_spec());
        sidebar
    }

    fn sync(sidebar: &mut SidebarView, app: &TestApp, places: &PlacesState, width: u16) {
        sync_with(sidebar, app, places, width, SizeUnits::Compact, true);
    }

    fn sync_with(
        sidebar: &mut SidebarView,
        app: &TestApp,
        places: &PlacesState,
        width: u16,
        size_units: SizeUnits,
        show_free_space: bool,
    ) {
        let resolved = resolved();
        let mut runtime = settled_runtime();
        let location = Location::Directory(PathBuf::from("/nowhere"));
        let mut paint = SidebarPaint {
            app,
            icon_runtime: &mut runtime,
            icons: IconSettings::default(),
            resolved: &resolved,
            wheel_step: 1,
            section_titles: false,
            title_position: crate::config::TitlePosition::Left,
            folder_icons: false,
            resting_base: resolved.surface_base.bumped(),
            selection_base: resolved.surface_base,
            area: (width, 24),
            current_location: &location,
            drop_index: None,
            size_units,
            show_free_space,
        };
        sidebar.sync(places, &mut paint);
    }

    /// The mounted devices document with fixed free-space values for tests.
    fn device_places(root_free_space: Option<u64>, stick_free_space: Option<u64>) -> PlacesState {
        let devices_only = SectionVisibility::new(
            GroupVisibility::Hidden,
            GroupVisibility::Hidden,
            GroupVisibility::Hidden,
            GroupVisibility::Hidden,
            GroupVisibility::Hidden,
            GroupVisibility::Shown,
        );
        let data = PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new(), TrashPlace::Absent)
            .with_devices(vec![Place {
                label: "USB Stick".to_owned(),
                target: PlaceTarget::Openable(Location::Directory(PathBuf::from("/media/stick"))),
                icon: PlaceIcon::Usb,
                free_space: stick_free_space,
            }])
            .with_root_free_space(root_free_space);
        PlacesState::new(data, devices_only)
    }

    fn sized_sidebar(app: &TestApp, width: u16) -> SidebarView {
        let sidebar = sidebar(app);
        sidebar.widget().width(width).height(24);
        sidebar
    }

    /// Locate one text's first cell, mapping bytes to columns.
    fn cell_of(frame: &Capture, needle: &str) -> Option<(u32, u32)> {
        for row in 0..frame.height {
            if let Some(byte) = frame.row(row).find(needle) {
                let mut start = 0;
                for column in 0..frame.width {
                    let cell = frame.cell(column, row)?;
                    let end = start + cell.symbol.len();
                    if byte >= start && byte < end {
                        return Some((column, row));
                    }
                    start = end;
                }
            }
        }
        None
    }

    fn settle(sidebar: &SidebarView) {
        let token = sidebar.animation.borrow().token();
        if let Some(token) = token {
            sidebar.animation.borrow_mut().advance(token, 10_000);
        }
    }

    #[test]
    fn a_places_replacement_enters_only() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        let first = places(&["Documents"]);
        sync(&mut sidebar, &app, &first, 24);
        assert!(sidebar.animation.borrow().is_running(), "the first document enters");
        settle(&sidebar);

        let second = places(&["Downloads"]);
        sync(&mut sidebar, &app, &second, 24);
        {
            let animation = sidebar.animation.borrow();
            assert!(animation.is_running(), "the replacement starts a transition");
            assert!(!animation.entering_ids().is_empty(), "the new document enters");
            assert!(
                animation.leaving_ids().is_empty(),
                "exit is clamped: a leaving row would sit in the scroll flow (TD-185)"
            );
        }
        settle(&sidebar);
        assert!(!sidebar.animation.borrow().is_running(), "the transition settles");
    }

    #[test]
    fn a_same_height_sync_does_not_rescroll_the_sidebar() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        sidebar.set_viewport_height(24);
        let labels: Vec<String> = (0..30).map(|index| format!("Place {index}")).collect();
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let mut document = places(&label_refs);
        let _ = document.transition(Event::Click(25));
        sync(&mut sidebar, &app, &document, 24);
        let _ = app.render();
        sidebar.widget().scroll_to(0.0, 0.0);
        let _ = app.render();
        sidebar.set_viewport_height(24);
        sync(&mut sidebar, &app, &document, 24);
        let _ = app.render();
        assert_eq!(sidebar.widget().scroll_position().1, 0.0, "an unchanged cursor stays where the user scrolled");
    }

    #[test]
    fn a_width_change_never_starts_a_transition() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        let document = places(&["Documents"]);
        sync(&mut sidebar, &app, &document, 24);
        settle(&sidebar);

        sync(&mut sidebar, &app, &document, 20);
        assert!(!sidebar.animation.borrow().is_running(), "a resize rebuilds without animating");
    }

    #[test]
    fn cursor_and_hover_moves_never_start_a_transition() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        let mut document = places(&["Documents", "Downloads"]);
        sync(&mut sidebar, &app, &document, 24);
        settle(&sidebar);

        let _ = document.transition(Event::FocusTaken { current_location: Location::Directory(PathBuf::from("/")) });
        sync(&mut sidebar, &app, &document, 24);
        assert!(!sidebar.animation.borrow().is_running(), "a cursor move never animates");

        let key = document.places().first().map(Place::key);
        let _ = document.transition(Event::Hover(key));
        sync(&mut sidebar, &app, &document, 24);
        assert!(!sidebar.animation.borrow().is_running(), "a hover never animates");
    }

    #[test]
    fn a_stale_token_is_ignored() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        sync(&mut sidebar, &app, &places(&["Documents"]), 24);
        let first = sidebar.animation.borrow().token().expect("the first run");
        sync(&mut sidebar, &app, &places(&["Downloads"]), 24);
        let second = sidebar.animation.borrow().token().expect("the second run");
        assert_ne!(first, second, "a replacement starts a new token");

        sidebar.animation.borrow_mut().advance(first, 10_000);
        assert!(sidebar.animation.borrow().is_running(), "the stale tick settles nothing");
        assert_eq!(sidebar.animation.borrow().token(), Some(second));
    }

    #[test]
    fn the_ticker_is_dropped_after_settle() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        sync(&mut sidebar, &app, &places(&["Documents"]), 24);
        assert!(sidebar.animation.borrow().ticker_armed(), "a running entrance arms one ticker");
        settle(&sidebar);
        assert!(!sidebar.animation.borrow().is_running());
        assert!(!sidebar.animation.borrow().ticker_armed(), "the settled entrance drops its ticker");
    }

    #[test]
    #[ignore = "sidebar exit is clamped until it paints as an overlay (TD-185)"]
    fn a_click_on_a_leaving_row_sends_nothing() {
        let app = TestApp::new(80, 24);
        let clicks = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&clicks);
        app.on_message(move |_, event| {
            if let RuntimeEvent::PlaceClick { index } = event {
                sink.borrow_mut().push(*index);
            }
        });
        let mut sidebar = sidebar(&app);
        sync(&mut sidebar, &app, &places(&["Documents"]), 24);
        settle(&sidebar);
        sync(&mut sidebar, &app, &places(&["Downloads"]), 24);
        let _ = app.render();

        let leaving = sidebar.animation.borrow().leaving_roots();
        assert!(!leaving.is_empty(), "the old document is leaving");
        for root in &leaving {
            let rect = root.rect();
            let x = crate::shell::layout::screen_cell(rect.screen_x + f64::from(rect.width) / 2.0);
            let y = crate::shell::layout::screen_cell(rect.screen_y);
            app.click(x, y);
        }
        assert!(clicks.borrow().is_empty(), "a leaving row reports no place: {:?}", clicks.borrow());

        // Positive control: the same click on a live row does report its place.
        let live = sidebar.place_rows.first().expect("a live place row");
        let rect = live.root.rect();
        let index = live.index;
        let x = crate::shell::layout::screen_cell(rect.screen_x + f64::from(rect.width) / 2.0);
        let y = crate::shell::layout::screen_cell(rect.screen_y);
        app.click(x, y);
        assert_eq!(clicks.borrow().as_slice(), &[index], "a live row still reports its place");
    }

    #[test]
    fn one_item_starts_at_its_own_stagger_slot() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sidebar(&app);
        sync(&mut sidebar, &app, &places(&["Documents"]), 24);
        // With one entering item the spread clamps to zero, so its first frame
        // is the start of the run, never a negative or late offset.
        assert!(sidebar.animation.borrow().is_running());
    }

    #[test]
    fn free_space_renders_in_the_global_units_and_stays_muted() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 40);
        let document = device_places(Some(46_413_340_672), Some(46_413_340_672));

        for (units, expected) in [
            (SizeUnits::Compact, "43.2G free"),
            (SizeUnits::Binary, "43.2 GiB free"),
            (SizeUnits::Decimal, "46.4 GB free"),
            (SizeUnits::Bytes, "46413340672 B free"),
        ] {
            sync_with(&mut sidebar, &app, &document, 40, units, true);
            settle(&sidebar);
            let frame = app.render();
            let text = frame.text();
            assert!(text.contains(expected), "{units:?} renders {expected}:\n{text}");
            assert_eq!(text.matches(expected).count(), 2, "both This Device and the USB drive carry the trailing text");
            let (column, row) = cell_of(&frame, expected).expect("the free-space text is painted");
            let cell = frame.cell(column, row).expect("the free-space cell exists");
            let expected_fg = crate::shell::theme_adapter::to_open_color(resolved().text_sidebar_muted);
            assert_eq!(cell.fg, expected_fg, "{units:?} keeps the muted sidebar role");
        }
    }

    #[test]
    fn free_space_hides_when_the_setting_is_off_and_keeps_the_full_label() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 40);
        let document = device_places(Some(46_413_340_672), None);
        sync_with(&mut sidebar, &app, &document, 40, SizeUnits::Compact, false);
        settle(&sidebar);
        let frame = app.render();
        let text = frame.text();
        assert!(!text.contains(" free"), "the setting hides the trailing text:\n{text}");
        assert!(text.contains("This Device"), "the label keeps the freed width:\n{text}");
        assert!(text.contains("USB Stick"));
    }

    #[test]
    fn free_space_reserves_trailing_width_and_truncates_the_label_first() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 24);
        let document = device_places(Some(46_413_340_672), Some(46_413_340_672));
        sync(&mut sidebar, &app, &document, 24);
        settle(&sidebar);
        let frame = app.render();
        let text = frame.text();
        assert!(text.contains("43.2G free"), "the trailing text stays whole:\n{text}");
        assert!(!text.contains("43.2G…"), "the trailing text is never clipped:\n{text}");
        assert!(text.contains("This D…"), "the label truncates first:\n{text}");
        assert!(text.contains("USB St…"), "the drive label also truncates:\n{text}");
        let (column, _) = cell_of(&frame, "43.2G free").expect("the trailing text is painted");
        assert_eq!(column, 24 - 1 - 10, "the trailing text is right-aligned at the inner edge");
    }

    #[test]
    fn free_space_hides_on_a_narrow_sidebar() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 12);
        let document = device_places(Some(46_413_340_672), Some(46_413_340_672));
        sync(&mut sidebar, &app, &document, 12);
        settle(&sidebar);
        let frame = app.render();
        let text = frame.text();
        assert!(!text.contains("free"), "fewer than four label cells hides the value:\n{text}");
        assert!(!text.contains("43.2G"), "no clipped trailing text remains:\n{text}");
        assert!(text.contains("This …"), "the label gets the whole narrow budget:\n{text}");
    }

    #[test]
    fn free_space_updates_in_place_without_starting_the_entrance() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 40);
        let first = device_places(Some(46_413_340_672), Some(46_413_340_672));
        sync_with(&mut sidebar, &app, &first, 40, SizeUnits::Compact, true);
        settle(&sidebar);
        assert!(!sidebar.animation.borrow().is_running(), "the first document settled");

        let second = device_places(Some(107_374_182_400), Some(46_413_340_672));
        sync_with(&mut sidebar, &app, &second, 40, SizeUnits::Compact, true);
        assert!(!sidebar.animation.borrow().is_running(), "a free-space change paints in place");
        let frame = app.render();
        let text = frame.text();
        assert!(text.contains("100.0G free"), "the new free space is painted:\n{text}");
        assert_eq!(text.matches("100.0G free").count(), 1, "only the root row carries the new value:\n{text}");
        assert_eq!(text.matches("43.2G free").count(), 1, "the unchanged drive keeps its value:\n{text}");
    }

    #[test]
    fn a_free_space_change_does_not_restart_a_running_entrance() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 40);
        let first = device_places(Some(46_413_340_672), Some(46_413_340_672));
        sync(&mut sidebar, &app, &first, 40);
        let token = sidebar.animation.borrow().token().expect("the entrance is running");
        let second = device_places(Some(107_374_182_400), Some(46_413_340_672));
        sync(&mut sidebar, &app, &second, 40);
        assert_eq!(sidebar.animation.borrow().token(), Some(token), "the running token is untouched");
    }

    #[test]
    fn selected_free_space_uses_the_selected_text_color() {
        let app = TestApp::new(80, 24);
        let mut sidebar = sized_sidebar(&app, 40);
        let document = device_places(Some(46_413_340_672), None);
        let resolved = resolved();
        let (_, selected_text) = crate::shell::surfaces::selected_colors(&resolved, resolved.surface_base);
        let mut runtime = settled_runtime();
        let location = Location::Directory(PathBuf::from("/"));
        let mut paint = SidebarPaint {
            app: &app,
            icon_runtime: &mut runtime,
            icons: IconSettings::default(),
            resolved: &resolved,
            wheel_step: 1,
            section_titles: false,
            title_position: crate::config::TitlePosition::Left,
            folder_icons: false,
            resting_base: resolved.surface_base.bumped(),
            selection_base: resolved.surface_base,
            area: (40, 24),
            current_location: &location,
            drop_index: None,
            size_units: SizeUnits::Compact,
            show_free_space: true,
        };
        sidebar.sync(&document, &mut paint);
        settle(&sidebar);
        let frame = app.render();
        let (column, row) = cell_of(&frame, "43.2G free").expect("the selected row paints its free space");
        let cell = frame.cell(column, row).expect("the selected cell exists");
        assert_eq!(
            cell.fg,
            crate::shell::theme_adapter::to_open_color(selected_text),
            "the selected row uses its contrast text color for the trailing value"
        );
    }
}
