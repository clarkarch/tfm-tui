//! The `OpenTUI` adapter for the file-area top bar.
//!
//! The adapter owns the mounted bar widgets and framework-only visual phases.
//! Domain state (location, history, sort, toolbar mode, draft) lives in the
//! browser, history, and tagged shell state; this adapter is their projection.
//!
//! ## States
//!
//! Back and forward use one named phase set: `DisabledResting`,
//! `DisabledHovered`, `EnabledResting`, `EnabledHovered`. The sort control,
//! crumbs, and popup rows use `Resting` or `Hovered`. A crumb rebuild advances
//! a generation so a late hover callback from an old crumb cannot paint a
//! replacement crumb.
//!
//! ## Events
//!
//! `sync` diffs the live domain state against the mounted widgets. Clicks and
//! hovers arrive as runtime events; the path input's change and submit
//! handlers write the draft and ask the runtime to validate it.
//!
//! ## Invariants
//!
//! - The bar stays one row tall and inside the file region in every layout.
//! - A control is re-presented only when its descriptor or the icon
//!   generation changed, so hover and theme moves never re-upload unchanged
//!   icons.
//! - A late crumb hover from an older generation changes nothing.
//! - Only the current location's crumb is lit (theme foreground, bold); every
//!   parent crumb and every separator is muted, in rebuilds, syncs, and live
//!   theme changes alike.
//! - The Home and Root crumbs carry their icon whether they are the base or
//!   the current crumb; the measured crumb width includes the icon slot and
//!   gap so the responsive layout never overflows.
//! - The root crumb's label comes from the injected root label, and the
//!   builder never reads the machine's hostname itself.
//! - The sort control is always icon-only.
//! - The path editor replaces the crumb trail between the navigation buttons
//!   and the tools; the crumbs stay hidden until it closes.
//! - The search box is a fixed-width field at the far right of the bar, after
//!   both tools. While it is open the crumbs stay visible and clickable and
//!   lose only the box's width; while it is closed its field takes no room.
//! - The sort popup is anchored to the sort control, clamped to the viewport,
//!   carries no dimming scrim, and is just the four mode rows with the
//!   direction indicator at the right edge of the active row.
//! - Every sort mode row leads with its own mode icon, and the icon follows
//!   the row: the selected row's icon uses the selected colors, a resting
//!   row's icon uses the primary colors and the popup's surface.
//! - Domain state never uses `Rc`, `Cell`, or `RefCell`; the framework-only
//!   input gate and hover phases stay in this adapter.

use super::label;
use super::layout::{self, SEARCH_ICON_WIDTH, SORT_ICON_WIDTH, TopBarLayout};
use super::runtime::RuntimeEvent;
use super::state::{SortMenuMove, ToolbarMode};
use crate::browser::{SortDirection, SortMode};
use crate::config::UiStyle;
use crate::fs::breadcrumbs::{self, Crumb, CrumbIcon};
use crate::fs::location::Location;
use crate::icons::catalog::{
    CHEVRON_LEFT_ROLE, CHEVRON_RIGHT_ROLE, SEARCH_ROLE, SORT_MODIFIED_ROLE, SORT_NAME_ROLE, SORT_ROLE, SORT_SIZE_ROLE,
    SORT_TYPE_ROLE,
};
use crate::icons::runtime::{IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::panes::layout::PaneSide;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Justify, MouseButton, MouseEventKind,
    MousePointer, Sides, Text, Theme as OpenTheme, View, Widget,
};

mod crumbs;
mod inputs;
mod mount;
mod paint;
mod phases;
mod sort;
mod sync;
mod targets;

use mount::{
    attach_input_handlers, build_nav_button, build_popup, build_popup_rows, build_search_field, crumb_icon_overhead,
    crumb_icon_role, gui_input, nav_colors, sync_crumb_icon, sync_row_icon,
};
pub(crate) use paint::{TopBarModel, TopBarPaint};
use phases::{ButtonPhase, NavPhase, ToolbarPhase};
pub(crate) use phases::{CrumbEmphasis, ToolbarInputAdapter};
pub(crate) use sort::sort_move_for_key;
pub(crate) use targets::{NavButton, TopBarClick, TopBarHover};

/// The compact raster slot used by top-bar icons.
const BAR_ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The gap between a base crumb's icon and its label.
const CRUMB_ICON_GAP: u16 = 1;
/// The sort popup content width in cells.
const POPUP_CONTENT_WIDTH: u16 = 14;
/// The sort popup content height: the four mode rows, no title or close row.
const POPUP_CONTENT_HEIGHT: u16 = 4;
/// The sort popup z-index, below the floating menu.
const POPUP_Z_INDEX: i32 = 90;
/// The fixed search box width, matching the old top bar's 16-cell field.
const SEARCH_INPUT_WIDTH: u16 = 16;

/// What one icon slot was last presented with.
#[derive(Debug, Clone, Copy)]
struct IconMounted {
    tint: Color,
    flatten: Color,
    generation: u64,
    role: &'static str,
}

/// One mounted navigation button.
struct NavButtonWidgets {
    root: View,
    icon: IconView,
    phase: NavPhase,
    mounted: Option<IconMounted>,
}

/// One mounted breadcrumb.
struct CrumbWidgets {
    root: View,
    label: Text,
    target: Location,
    icon: Option<IconView>,
    icon_role: Option<&'static str>,
    icon_mounted: Option<IconMounted>,
    emphasis: CrumbEmphasis,
    hovered: bool,
}

/// One mounted sort-popup row.
struct SortRowWidgets {
    root: View,
    icon: IconView,
    icon_role: &'static str,
    icon_mounted: Option<IconMounted>,
    indicator: Text,
    label: Text,
    mode: SortMode,
    hovered: bool,
}

/// The mounted top-bar widgets and their framework-only phases.
pub(crate) struct TopBarView {
    app: App,
    proxy: AppProxy,
    /// The pane this bar belongs to, stamped on every event it emits.
    side: PaneSide,
    root: View,
    back: NavButtonWidgets,
    forward: NavButtonWidgets,
    middle: View,
    crumb_container: View,
    crumbs: Vec<CrumbWidgets>,
    separators: Vec<Text>,
    ellipsis: Text,
    path_input: opentui::prelude::Input,
    search_input: opentui::prelude::Input,
    sort_control: View,
    sort_icon: IconView,
    sort_phase: ButtonPhase,
    sort_mounted: Option<IconMounted>,
    sort_width: u16,
    search_control: View,
    search_icon: IconView,
    search_phase: ButtonPhase,
    search_mounted: Option<IconMounted>,
    search_width: u16,
    popup: View,
    popup_rows: [SortRowWidgets; 4],
    input_adapter: ToolbarInputAdapter,
    generation: u64,
    last_identity: Vec<(String, Location, Option<CrumbIcon>)>,
    last_widths: Vec<u16>,
    last_layout: Option<TopBarLayout>,
    last_bar_width: u16,
    /// The crumb a live drop hovers, painted like a pointer hover.
    drop_crumb: Option<usize>,
    theme: OpenTheme,
}

impl TopBarView {
    /// Whether one cell sits on the sort control.
    pub(crate) fn sort_contains_point(&self, column: u16, row: u16) -> bool {
        layout::point_inside(self.sort_control.rect(), column, row)
    }

    /// The top-bar control at one cell, if any. Covers every clickable
    /// control so a menu pass-through can replay the click itself.
    pub(crate) fn control_for_point(&self, column: u16, row: u16) -> Option<TopBarClick> {
        if layout::point_inside(self.back.root.rect(), column, row) {
            return Some(TopBarClick::Back);
        }
        if layout::point_inside(self.forward.root.rect(), column, row) {
            return Some(TopBarClick::Forward);
        }
        for crumb in &self.crumbs {
            if crumb.root.is_visible() && layout::point_inside(crumb.root.rect(), column, row) {
                return Some(TopBarClick::Crumb(crumb.target.clone()));
            }
        }
        if self.sort_contains_point(column, row) {
            return Some(TopBarClick::Sort);
        }
        if layout::point_inside(self.search_control.rect(), column, row) {
            return Some(TopBarClick::Search);
        }
        None
    }

    /// Build the bar widgets and the anchored sort popup.
    #[allow(clippy::too_many_lines, reason = "one constructor wires every bar control and its popup rows")]
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &OpenTheme, side: PaneSide) -> Self {
        let back = build_nav_button(app, proxy, NavButton::Back, side);
        let forward = build_nav_button(app, proxy, NavButton::Forward, side);

        let crumb_container = View::new(app).row().shrink(0.0);
        let ellipsis = Text::new(app, "…").fg(theme.muted).selectable(false);
        // The path editor replaces the crumb trail between the navigation
        // buttons and the tools. It is a separate field from the search box so
        // both keep their own place in the bar.
        let path_input =
            gui_input(app).placeholder("Enter a path or address").max_length(4096).grow(1.0).visible(false);
        attach_input_handlers(&path_input, proxy);
        let middle = View::new(app).row().grow(1.0).child(&crumb_container).child(&path_input);

        let sort_icon = IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height());
        let sort_control = View::new(app)
            .row()
            .width(SORT_ICON_WIDTH)
            .height(1)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(sort_icon.slot());
        let sort_proxy = proxy.clone();
        sort_control.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = sort_proxy.send(RuntimeEvent::TopBarClick { side, click: TopBarClick::Sort });
        });
        // A right click on the sort control opens the same popup, like the old
        // app, instead of only closing whatever menu was open.
        let sort_right = proxy.clone();
        sort_control.on_mouse(move |cx, event| {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) {
                cx.stop_propagation();
                let _ = sort_right.send(RuntimeEvent::SortRightClick);
            }
        });
        let sort_hover_proxy = proxy.clone();
        sort_control.on_hover(move |_, hovered| {
            let _ = sort_hover_proxy.send(RuntimeEvent::TopBarHover { side, target: TopBarHover::Sort, hovered });
        });

        let search_icon = IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height());
        let search_control = View::new(app)
            .row()
            .width(SEARCH_ICON_WIDTH)
            .height(1)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(search_icon.slot());
        let search_proxy = proxy.clone();
        search_control.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = search_proxy.send(RuntimeEvent::TopBarClick { side, click: TopBarClick::Search });
        });
        let search_hover_proxy = proxy.clone();
        search_control.on_hover(move |_, hovered| {
            let _ = search_hover_proxy.send(RuntimeEvent::TopBarHover { side, target: TopBarHover::Search, hovered });
        });

        // The search field sits at the far right, directly after its control.
        // It is fixed-width and takes no room while closed.
        let search_input = build_search_field(app, proxy);

        let spacer = || View::new(app).width(1).height(1);
        let root = View::new(app)
            .row()
            .height(1)
            .grow(1.0)
            .align_items(Align::Center)
            .child(&back.root)
            .child(&spacer())
            .child(&forward.root)
            .child(&spacer())
            .child(&middle)
            .child(&spacer())
            .child(&sort_control)
            .child(&spacer())
            .child(&search_control)
            .child(&search_input);

        let popup = build_popup(app, theme);
        let popup_rows = build_popup_rows(app, proxy, theme, side);
        for row in &popup_rows {
            popup.child(&row.root);
        }

        app.root().add(&popup);

        Self {
            app: app.clone(),
            proxy: proxy.clone(),
            side,
            root,
            back,
            forward,
            middle,
            crumb_container,
            crumbs: Vec::new(),
            separators: Vec::new(),
            ellipsis,
            path_input,
            search_input,
            sort_control,
            sort_icon,
            sort_phase: ButtonPhase::Resting,
            sort_mounted: None,
            sort_width: SORT_ICON_WIDTH,
            search_control,
            search_icon,
            search_phase: ButtonPhase::Resting,
            search_mounted: None,
            search_width: 0,
            popup,
            popup_rows,
            input_adapter: ToolbarInputAdapter::new(),
            generation: 0,
            last_identity: Vec::new(),
            last_widths: Vec::new(),
            last_layout: None,
            last_bar_width: 0,
            drop_crumb: None,
            theme: *theme,
        }
    }

    /// The bar widget that belongs inside the directory bar.
    pub(crate) fn widget(&self) -> &View {
        &self.root
    }

    /// The adapter used by the global key router.
    pub(crate) fn input_adapter(&self) -> ToolbarInputAdapter {
        self.input_adapter.clone()
    }

    /// Record a navigation-button hover, preserving its enabled bit.
    pub(crate) fn set_nav_hover(&mut self, button: NavButton, hovered: bool) {
        let widgets = match button {
            NavButton::Back => &mut self.back,
            NavButton::Forward => &mut self.forward,
        };
        widgets.phase = widgets.phase.with_hovered(hovered);
    }

    /// Record a crumb hover only when its generation is still current.
    pub(crate) fn set_crumb_hover(&mut self, generation: u64, index: usize, hovered: bool) {
        if generation != self.generation {
            return;
        }
        if let Some(crumb) = self.crumbs.get_mut(index) {
            crumb.hovered = hovered;
        }
    }

    /// Record a sort-control hover.
    pub(crate) fn set_sort_hover(&mut self, hovered: bool) {
        self.sort_phase = if hovered { ButtonPhase::Hovered } else { ButtonPhase::Resting };
    }

    /// Record a search-control hover.
    pub(crate) fn set_search_hover(&mut self, hovered: bool) {
        self.search_phase = if hovered { ButtonPhase::Hovered } else { ButtonPhase::Resting };
    }

    /// Record a sort-popup row hover.
    pub(crate) fn set_row_hover(&mut self, mode: SortMode, hovered: bool) {
        if let Some(row) = self.popup_rows.iter_mut().find(|row| row.mode == mode) {
            row.hovered = hovered;
        }
    }

    /// Synchronize the bar and popup with the live domain state.
    pub(crate) fn sync(&mut self, model: &TopBarModel<'_>, paint: &mut TopBarPaint<'_>) {
        self.theme = crate::shell::theme_adapter::to_opentui(paint.resolved, model.transparent_bg);
        let theme = self.theme;
        let crumbs = breadcrumbs::build_crumbs(model.location, model.home, model.root_label);
        let identity: Vec<(String, Location, Option<CrumbIcon>)> =
            crumbs.iter().map(|crumb| (crumb.label.clone(), crumb.target.clone(), crumb.icon)).collect();

        // Rebuild the crumb pool only when the crumb identities change.
        if identity != self.last_identity {
            self.generation = self.generation.saturating_add(1);
            self.rebuild_crumbs(paint.app, &theme, &crumbs);
            self.last_identity = identity;
            self.last_widths = Vec::new();
            self.last_layout = None;
        }
        if self.last_widths.is_empty() {
            // The measured width covers the label plus the base icon slot and
            // its gap, so the responsive layout never overflows the bar.
            self.last_widths = crumbs
                .iter()
                .map(|crumb| {
                    let label = u16::try_from(label::width_of(paint.app, &crumb.label)).unwrap_or(u16::MAX);
                    label.saturating_add(crumb_icon_overhead(crumb))
                })
                .collect();
        }

        let (_, _, bar_width) = layout::file_bar_geometry(
            model.viewport,
            model.layout,
            model.ui_style,
            model.notice_visible,
            model.above_bar_rows,
        );
        let editing = matches!(model.toolbar, Some(ToolbarMode::PathEditor { .. }));
        let searching = matches!(model.toolbar, Some(ToolbarMode::Search));
        // The box owns the right edge, after both tools, so only its real
        // width comes out of the crumb budget. The crumbs themselves stay.
        let search_width = if searching { search_input_width(bar_width) } else { 0 };
        self.search_width = search_width;
        let crumb_width = bar_width.saturating_sub(search_width);
        let bar_layout = layout::top_bar_layout(crumb_width, &self.last_widths);
        let sort_open = model.toolbar.is_some_and(|toolbar| matches!(toolbar, ToolbarMode::SortMenu { .. }));

        self.input_adapter.set(match model.toolbar {
            Some(ToolbarMode::PathEditor { .. }) => ToolbarPhase::PathEditor,
            Some(ToolbarMode::SortMenu { .. }) => ToolbarPhase::SortMenu,
            Some(ToolbarMode::Search) => ToolbarPhase::Search,
            None => ToolbarPhase::Off,
        });

        self.sync_nav_buttons(model.history, paint);
        self.sync_search_control(paint);
        self.sync_sort_control(sort_open, paint);
        self.sync_crumbs(&crumbs, &bar_layout, bar_width, editing, paint);
        let text_selection = crate::shell::theme_adapter::text_selection_colors(paint.resolved);
        self.sync_path_input(model.toolbar, editing, &theme, text_selection);
        self.sync_search_input(searching, model.search, search_width, &theme, text_selection);
        self.sync_popup(model, sort_open, search_width, paint);

        // The bar root keeps the directory bar's surface; only controls paint.
        self.root.bg(OpenColor::TRANSPARENT);
        self.middle.bg(OpenColor::TRANSPARENT);
    }

    /// Apply a live theme change to the bar's text chrome.
    pub(crate) fn apply_theme(&mut self, theme: OpenTheme) {
        self.theme = theme;
        self.ellipsis.fg(theme.muted);
        for separator in &self.separators {
            separator.fg(theme.muted);
        }
        for crumb in &self.crumbs {
            // The emphasis survives a theme change: the current crumb stays
            // lit and every ancestor stays muted.
            crumb.label.fg(crumbs::crumb_label_color(crumb.emphasis, &theme));
        }
    }

    /// The current presentation in one navigation button slot.
    #[cfg(test)]
    pub(crate) fn nav_presentation(&self, button: NavButton) -> crate::icons::view::IconSlotPresentation {
        match button {
            NavButton::Back => self.back.icon.presentation(),
            NavButton::Forward => self.forward.icon.presentation(),
        }
    }

    /// Whether one navigation button is enabled.
    #[cfg(test)]
    pub(crate) fn nav_enabled(&self, button: NavButton) -> bool {
        match button {
            NavButton::Back => self.back.phase.enabled(),
            NavButton::Forward => self.forward.phase.enabled(),
        }
    }

    /// Whether one mounted crumb currently carries its hover surface.
    #[cfg(test)]
    pub(crate) fn crumb_hovered(&self, index: usize) -> bool {
        self.crumbs.get(index).is_some_and(|crumb| crumb.hovered)
    }

    /// The mounted sort control's width in cells.
    #[cfg(test)]
    pub(crate) fn sort_control_width(&self) -> u16 {
        self.sort_width
    }

    /// The mounted search control's icon presentation.
    #[cfg(test)]
    pub(crate) fn search_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.search_icon.presentation()
    }
    /// Whether one mounted crumb carries a base icon.
    #[cfg(test)]
    pub(crate) fn crumb_has_icon(&self, index: usize) -> bool {
        self.crumbs.get(index).is_some_and(|crumb| crumb.icon.is_some())
    }

    /// The number of mounted crumbs.
    #[cfg(test)]
    pub(crate) fn crumb_count(&self) -> usize {
        self.crumbs.len()
    }

    /// Whether the crumb trail is currently shown.
    #[cfg(test)]
    pub(crate) fn crumbs_visible(&self) -> bool {
        self.crumb_container.is_visible()
    }

    /// The emphasis of one mounted crumb.
    #[cfg(test)]
    pub(crate) fn crumb_emphasis(&self, index: usize) -> Option<CrumbEmphasis> {
        self.crumbs.get(index).map(|crumb| crumb.emphasis)
    }

    /// The visible crumb labels, in order.
    #[cfg(test)]
    pub(crate) fn visible_crumb_labels(&self) -> Vec<String> {
        let Some(layout) = &self.last_layout else {
            return Vec::new();
        };
        layout.visible.iter().filter_map(|index| self.crumbs.get(*index).map(|crumb| crumb.label.text())).collect()
    }

    /// Whether the sort popup is visible.
    #[cfg(test)]
    pub(crate) fn popup_visible(&self) -> bool {
        self.popup.is_visible()
    }

    /// The mounted icon of one sort-popup row: its tint, the surface it
    /// flattens onto, and its semantic role.
    #[cfg(test)]
    pub(crate) fn sort_row_icon(&self, mode: SortMode) -> Option<(Color, Color, &'static str)> {
        self.popup_rows
            .iter()
            .find(|row| row.mode == mode)
            .and_then(|row| row.icon_mounted)
            .map(|mounted| (mounted.tint, mounted.flatten, mounted.role))
    }

    /// The visible presentation of one sort-popup row's icon.
    #[cfg(test)]
    pub(crate) fn sort_row_presentation(&self, mode: SortMode) -> crate::icons::view::IconSlotPresentation {
        self.popup_rows
            .iter()
            .find(|row| row.mode == mode)
            .map_or(crate::icons::view::IconSlotPresentation::Empty, |row| row.icon.presentation())
    }

    /// The current path-editor draft text.
    #[cfg(test)]
    pub(crate) fn input_value(&self) -> String {
        self.path_input.value()
    }

    /// The current search box text.
    #[cfg(test)]
    pub(crate) fn search_value(&self) -> String {
        self.search_input.value()
    }

    /// Whether the search box is currently shown.
    #[cfg(test)]
    pub(crate) fn search_visible(&self) -> bool {
        self.search_input.is_visible()
    }

    /// The mounted search box width in cells.
    #[cfg(test)]
    pub(crate) fn search_input_width(&self) -> u16 {
        self.search_width
    }
}

/// The search box width for the current bar: the fixed width, clamped so the
/// navigation and tool controls keep their hit areas.
fn search_input_width(bar_width: u16) -> u16 {
    let available = bar_width.saturating_sub(layout::NAV_BLOCK + layout::TOOLS_BLOCK).max(1);
    SEARCH_INPUT_WIDTH.min(available)
}

#[cfg(test)]
mod tests {
    use super::{SEARCH_INPUT_WIDTH, search_input_width};

    #[test]
    fn the_search_field_is_fixed_until_the_bar_runs_out_of_room() {
        assert_eq!(search_input_width(94), SEARCH_INPUT_WIDTH, "a wide bar keeps the fixed field");
        assert_eq!(search_input_width(400), SEARCH_INPUT_WIDTH, "extra room never grows the field");
        // Below the navigation and tool blocks the field gives way so the
        // controls keep their hit areas.
        assert_eq!(search_input_width(20), 8);
        assert_eq!(search_input_width(6), 1);
        assert_eq!(search_input_width(0), 1);
    }
}
