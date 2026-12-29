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
//! replacement crumb. The crumb entrance is `Stable`, or `Transition` while a
//! rebuilt crumb document enters and the old one leaves under one token.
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
//!   input gate, hover phases, and the entrance clock stay in this adapter.
//! - Only a crumb rebuild starts the entrance. Crumbs are the items; the bar
//!   root, its background, and every control are never painted by a frame.
//! - One ticker is armed while the entrance runs and dropped on settle. A
//!   stale token paints nothing.

use super::label;
use super::layout::{self, SEARCH_ICON_WIDTH, SORT_ICON_WIDTH, TopBarLayout};
use super::runtime::RuntimeEvent;
use super::state::{SortMenuMove, ToolbarMode};
use super::surface_entrance::{SurfaceEntrance, arm_entrance};
use crate::browser::{SortDirection, SortMode};
use crate::config::UiStyle;
use crate::config::animation::AnimationSurface;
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
use std::cell::{Cell, RefCell};
use std::rc::Rc;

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
    /// The crumb's identity: its label and target. Stable across repaints.
    id: String,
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
    /// The pane this bar belongs to, stamped on every event it emits. Shared
    /// with every mounted closure, so a pane swap rebinds the whole bar at once.
    side: Rc<Cell<PaneSide>>,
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
    /// The one crumb entrance. Controls keep their hover phases and never
    /// animate.
    animation: Rc<RefCell<SurfaceEntrance<String>>>,
    theme: OpenTheme,
}

impl TopBarView {
    /// Whether one cell sits on the sort control.
    pub(crate) fn sort_contains_point(&self, column: u16, row: u16) -> bool {
        layout::point_inside(self.sort_control.rect(), column, row)
    }

    /// Adopt the live top-bar animation spec and item ceiling.
    pub(crate) fn set_animation_spec(&self, spec: crate::config::AnimationSpec) {
        self.animation.borrow_mut().set_spec(spec);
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
        let side = Rc::new(Cell::new(side));
        let back = build_nav_button(app, proxy, NavButton::Back, Rc::clone(&side));
        let forward = build_nav_button(app, proxy, NavButton::Forward, Rc::clone(&side));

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
        let sort_click_side = Rc::clone(&side);
        sort_control.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ =
                sort_proxy.send(RuntimeEvent::TopBarClick { side: sort_click_side.get(), click: TopBarClick::Sort });
        });
        // A right click on the sort control opens the same popup, like the old
        // app, instead of only closing whatever menu was open.
        let sort_right = proxy.clone();
        let sort_right_side = Rc::clone(&side);
        sort_control.on_mouse(move |cx, event| {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) {
                cx.stop_propagation();
                let _ = sort_right.send(RuntimeEvent::SortRightClick { side: sort_right_side.get() });
            }
        });
        let sort_hover_proxy = proxy.clone();
        let sort_hover_side = Rc::clone(&side);
        sort_control.on_hover(move |_, hovered| {
            let _ = sort_hover_proxy.send(RuntimeEvent::TopBarHover {
                side: sort_hover_side.get(),
                target: TopBarHover::Sort,
                hovered,
            });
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
        let search_click_side = Rc::clone(&side);
        search_control.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = search_proxy
                .send(RuntimeEvent::TopBarClick { side: search_click_side.get(), click: TopBarClick::Search });
        });
        let search_hover_proxy = proxy.clone();
        let search_hover_side = Rc::clone(&side);
        search_control.on_hover(move |_, hovered| {
            let _ = search_hover_proxy.send(RuntimeEvent::TopBarHover {
                side: search_hover_side.get(),
                target: TopBarHover::Search,
                hovered,
            });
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
        let popup_rows = build_popup_rows(app, proxy, theme, &side);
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
            animation: Rc::new(RefCell::new(SurfaceEntrance::new(AnimationSurface::TopBar))),
            theme: *theme,
        }
    }

    /// The bar widget that belongs inside the directory bar.
    pub(crate) fn widget(&self) -> &View {
        &self.root
    }

    /// Point the bar's pointer closures at another pane after a pane swap.
    pub(crate) fn rebind_side(&mut self, side: PaneSide) {
        self.side.set(side);
    }

    /// Share one toolbar input adapter across both panes.
    ///
    /// The toolbar mode is shell-global, so the key closure must see whichever
    /// bar owns the open control, not the boot pane's copy.
    pub(crate) fn share_input_adapter(&mut self, adapter: &ToolbarInputAdapter) {
        self.input_adapter = adapter.clone();
    }

    /// The adapter used by the global key router.
    pub(crate) fn input_adapter(&self) -> ToolbarInputAdapter {
        self.input_adapter.clone()
    }

    /// The shared pane-side cell.
    ///
    /// The bar's pointer closures and the pane's timers both read it, so one
    /// swap rebind moves every side stamp at once.
    pub(crate) fn side_cell(&self) -> Rc<Cell<PaneSide>> {
        Rc::clone(&self.side)
    }

    /// The pane this bar currently stamps on its events, for tests.
    #[cfg(test)]
    pub(crate) fn side(&self) -> PaneSide {
        self.side.get()
    }

    /// The sort control's screen rect, for pointer tests.
    #[cfg(test)]
    pub(crate) fn sort_control_rect(&self) -> opentui::prelude::Rect {
        self.sort_control.rect()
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

        // Rebuild the crumb pool only when the crumb identities change. That
        // is the one crumb document replacement; a hover, theme, or resize
        // repaint never reaches it.
        let rebuilt = identity != self.last_identity;
        if rebuilt {
            self.generation = self.generation.saturating_add(1);
            let leaving: Vec<(String, View)> =
                self.crumbs.iter().map(|crumb| (crumb.id.clone(), crumb.root.clone())).collect();
            self.rebuild_crumbs(paint.app, &theme, &crumbs);
            self.last_identity = identity;
            self.last_widths = Vec::new();
            self.last_layout = None;
            self.begin_crumb_entrance(paint.app, leaving);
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

        let (_, _, fallback_width) = layout::file_bar_geometry(
            model.viewport,
            model.layout,
            model.ui_style,
            model.notice_visible,
            model.above_bar_rows,
        );
        // A split pane mounts its own bar inside half the file region, so the
        // mounted width wins over the whole-region fallback once laid out.
        let mounted_width = self.root.rect().width;
        let bar_width = if mounted_width > 0.0 {
            layout::screen_cell(f64::from(mounted_width)).min(fallback_width)
        } else {
            fallback_width
        };
        let editing = matches!(model.toolbar, Some(ToolbarMode::PathEditor { .. }));
        let searching = matches!(model.toolbar, Some(ToolbarMode::Search));
        // The box owns the right edge, after both tools, so only its real
        // width comes out of the crumb budget. The crumbs themselves stay.
        let search_width = if searching { search_input_width(bar_width) } else { 0 };
        self.search_width = search_width;
        let crumb_width = bar_width.saturating_sub(search_width);
        let bar_layout = layout::top_bar_layout(crumb_width, &self.last_widths);
        let sort_open = model.toolbar.is_some_and(|toolbar| matches!(toolbar, ToolbarMode::SortMenu { .. }));

        self.input_adapter.set(
            self.side.get(),
            match model.toolbar {
                Some(ToolbarMode::PathEditor { .. }) => ToolbarPhase::PathEditor,
                Some(ToolbarMode::SortMenu { .. }) => ToolbarPhase::SortMenu,
                Some(ToolbarMode::Search) => ToolbarPhase::Search,
                None => ToolbarPhase::Off,
            },
        );

        self.sync_nav_buttons(model.history, paint);
        self.sync_search_control(paint);
        self.sync_sort_control(sort_open, paint);
        let crumbs_layout_changed = self.sync_crumbs(&crumbs, &bar_layout, bar_width, editing, paint);
        // A rebuild detached the old crumb roots; keep them mounted while the
        // running exit still paints them. A later layout change clears the
        // container too, so re-add the leaving roots after either.
        if rebuilt || crumbs_layout_changed {
            let leaving = self.animation.borrow().leaving_roots();
            for root in leaving {
                self.crumb_container.add(&root);
            }
        }
        let text_selection = crate::shell::theme_adapter::text_selection_colors(paint.resolved);
        self.sync_path_input(model.toolbar, editing, &theme, text_selection);
        self.sync_search_input(searching, model.search, search_width, &theme, text_selection);
        self.sync_popup(model, sort_open, search_width, paint);

        // The bar root keeps the directory bar's surface; only controls paint.
        self.root.bg(OpenColor::TRANSPARENT);
        self.middle.bg(OpenColor::TRANSPARENT);
    }

    /// Start the crumb entrance and arm its one ticker.
    ///
    /// Only crumb roots are items. The navigation buttons, the sort control,
    /// and the search control keep their hover phases and never animate.
    fn begin_crumb_entrance(&mut self, app: &App, leaving: Vec<(String, View)>) {
        let entering = self.crumbs.iter().map(|crumb| (crumb.id.clone(), crumb.root.clone())).collect();
        let Some(token) = self.animation.borrow_mut().begin(entering, leaving) else {
            return;
        };
        arm_entrance(app, &self.animation, token);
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

    /// Whether one sort-popup row holds pointer hover.
    #[cfg(test)]
    pub(crate) fn sort_row_hovered(&self, mode: SortMode) -> bool {
        self.popup_rows.iter().any(|row| row.mode == mode && row.hovered)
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
    use super::{SEARCH_INPUT_WIDTH, TopBarModel, TopBarPaint, TopBarView, search_input_width};
    use crate::browser::{SortDirection, SortMode};
    use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};
    use crate::config::{TransparentBg, UiStyle};
    use crate::fs::location::Location;
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::panes::layout::PaneSide;
    use crate::shell::layout::{ShellLayout, ShellViewport};
    use crate::shell::state::ToolbarMode;
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::{Container, Edge, View, Widget};
    use opentui::testing::TestApp;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn resolved() -> ResolvedTheme {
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

    /// An enabled top-bar spec with a short run so a manual tick settles it.
    fn enabled_spec() -> crate::config::AnimationSpec {
        let mut settings = AnimationSettings::default();
        let surface = AnimationSurface::TopBar;
        settings.set(surface, AnimationValue::Enabled(true));
        settings.set(surface, AnimationValue::Ms(50));
        settings.spec(surface)
    }

    fn bar(app: &TestApp) -> TopBarView {
        let resolved = resolved();
        let theme = crate::shell::theme_adapter::to_opentui(&resolved, TransparentBg::Off);
        let bar = TopBarView::new(app, &app.proxy(), &theme, PaneSide::First);
        app.root().add(bar.widget());
        bar.animation.borrow_mut().set_spec(enabled_spec());
        bar
    }

    fn sync(bar: &mut TopBarView, app: &TestApp, path: &str, width: u16) {
        let resolved = resolved();
        let location = Location::Directory(PathBuf::from(path));
        let history = crate::browser::history::History::new();
        let viewport = ShellViewport { width, height: 24 };
        let layout = ShellLayout::calculate(viewport, false, 0, false, 0, 0);
        let model = TopBarModel {
            location: &location,
            home: None,
            root_label: Some("/"),
            history: &history,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            toolbar: None,
            search: None,
            ui_style: UiStyle::Solid,
            transparent_bg: TransparentBg::Off,
            viewport,
            layout,
            notice_visible: false,
            above_bar_rows: 0,
        };
        let mut runtime = settled_runtime();
        let mut paint = TopBarPaint {
            app,
            icon_runtime: &mut runtime,
            icons: IconSettings::default(),
            resolved: &resolved,
            resting_base: resolved.surface_base.bumped(),
        };
        bar.sync(&model, &mut paint);
    }

    fn settle(bar: &TopBarView) {
        let token = bar.animation.borrow().token();
        if let Some(token) = token {
            bar.animation.borrow_mut().advance(token, 10_000);
        }
    }

    #[test]
    fn closing_the_sort_popup_clears_row_hover() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        bar.set_row_hover(SortMode::Size, true);
        assert!(bar.sort_row_hovered(SortMode::Size));
        sync(&mut bar, &app, "/a", 120);
        assert!(!bar.sort_row_hovered(SortMode::Size), "a hidden popup drops its row hover");
    }

    #[test]
    fn a_crumb_rebuild_enters_and_exits() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        assert!(bar.animation.borrow().is_running(), "the first crumb document enters");
        settle(&bar);

        sync(&mut bar, &app, "/a/b", 120);
        {
            let animation = bar.animation.borrow();
            assert!(animation.is_running(), "the rebuild starts a transition");
            assert!(!animation.entering_ids().is_empty(), "the new crumbs enter");
            assert!(!animation.leaving_ids().is_empty(), "the old crumbs leave");
        }
        settle(&bar);
        assert!(!bar.animation.borrow().is_running(), "the transition settles");
        assert!(bar.animation.borrow().leaving_ids().is_empty(), "the old crumbs are dropped");
    }

    #[test]
    fn the_leaving_crumb_stays_mounted_during_its_exit() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        settle(&bar);
        let old = bar.crumbs.first().expect("one crumb").root.clone();

        sync(&mut bar, &app, "/a/b", 120);

        assert!(bar.animation.borrow().is_running(), "the rebuild runs an exit");
        assert!(
            bar.crumb_container.children().iter().any(|child| child.is(&old)),
            "the leaving crumb root stays a child of the container while it exits"
        );
    }

    #[test]
    fn a_layout_change_keeps_exiting_crumbs_mounted() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        settle(&bar);
        sync(&mut bar, &app, "/a/b", 120);
        let leaving = bar.animation.borrow().leaving_roots();
        assert!(!leaving.is_empty(), "the old crumbs are leaving");

        sync(&mut bar, &app, "/a/b", 80);
        let children = bar.crumb_container.children();
        for root in &leaving {
            assert!(children.iter().any(|child| child.is(root)), "the exit stays painted across a layout change");
        }
    }

    #[test]
    fn an_open_sort_popup_owns_native_focus() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        let location = Location::Directory(PathBuf::from("/a"));
        let history = crate::browser::history::History::new();
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, false, 0, false, 0, 0);
        let toolbar = ToolbarMode::SortMenu { selected: SortMode::Name };
        let model = TopBarModel {
            location: &location,
            home: None,
            root_label: Some("/"),
            history: &history,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            toolbar: Some(&toolbar),
            search: None,
            ui_style: UiStyle::Solid,
            transparent_bg: TransparentBg::Off,
            viewport,
            layout,
            notice_visible: false,
            above_bar_rows: 0,
        };
        let resolved = resolved();
        let mut runtime = settled_runtime();
        let mut paint = TopBarPaint {
            app: &app,
            icon_runtime: &mut runtime,
            icons: IconSettings::default(),
            resolved: &resolved,
            resting_base: resolved.surface_base.bumped(),
        };
        bar.sync(&model, &mut paint);
        let _ = app.render();
        assert!(bar.popup_visible());
        assert!(bar.popup.is_focused(), "the sort popup takes native focus when it opens");
    }

    #[test]
    fn a_popup_wider_than_its_pane_stays_inside_the_viewport() {
        let app = TestApp::new(120, 24);
        let resolved = resolved();
        let theme = crate::shell::theme_adapter::to_opentui(&resolved, TransparentBg::Off);
        let mut bar = TopBarView::new(&app, &app.proxy(), &theme, PaneSide::First);
        let pane =
            View::new(&app).absolute().position(Edge::Left, 110u32).position(Edge::Top, 0u32).width(10).height(24);
        pane.add(bar.widget());
        app.root().add(&pane);
        let _ = app.render();

        let location = Location::Directory(PathBuf::from("/a"));
        let history = crate::browser::history::History::new();
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, false, 0, false, 0, 0);
        let toolbar = ToolbarMode::SortMenu { selected: SortMode::Name };
        let model = TopBarModel {
            location: &location,
            home: None,
            root_label: Some("/"),
            history: &history,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            toolbar: Some(&toolbar),
            search: None,
            ui_style: UiStyle::Solid,
            transparent_bg: TransparentBg::Off,
            viewport,
            layout,
            notice_visible: false,
            above_bar_rows: 0,
        };
        let mut runtime = settled_runtime();
        let mut paint = TopBarPaint {
            app: &app,
            icon_runtime: &mut runtime,
            icons: IconSettings::default(),
            resolved: &resolved,
            resting_base: resolved.surface_base.bumped(),
        };
        bar.sync(&model, &mut paint);
        let _ = app.render();

        let popup = bar.popup.rect();
        assert!(
            popup.screen_x >= 0.0 && popup.screen_x + f64::from(popup.width) <= 120.0,
            "the popup clamps to the viewport: {popup:?}"
        );
    }

    #[test]
    fn a_hover_theme_or_resize_repaint_never_starts_a_transition() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        settle(&bar);

        bar.set_crumb_hover(bar.generation, 0, true);
        sync(&mut bar, &app, "/a", 120);
        assert!(!bar.animation.borrow().is_running(), "a hover never animates");

        let resolved = resolved();
        bar.apply_theme(crate::shell::theme_adapter::to_opentui(&resolved, TransparentBg::Off));
        sync(&mut bar, &app, "/a", 120);
        assert!(!bar.animation.borrow().is_running(), "a theme repaint never animates");

        sync(&mut bar, &app, "/a", 80);
        assert!(!bar.animation.borrow().is_running(), "a resize never animates");
    }

    #[test]
    fn a_stale_token_is_ignored() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        let first = bar.animation.borrow().token().expect("the first run");
        sync(&mut bar, &app, "/a/b", 120);
        let second = bar.animation.borrow().token().expect("the second run");
        assert_ne!(first, second, "a replacement starts a new token");

        bar.animation.borrow_mut().advance(first, 10_000);
        assert!(bar.animation.borrow().is_running(), "the stale tick settles nothing");
        assert_eq!(bar.animation.borrow().token(), Some(second));
    }

    #[test]
    fn the_ticker_is_dropped_after_settle() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        sync(&mut bar, &app, "/a", 120);
        assert!(bar.animation.borrow().ticker_armed(), "a running entrance arms one ticker");
        settle(&bar);
        assert!(!bar.animation.borrow().is_running());
        assert!(!bar.animation.borrow().ticker_armed(), "the settled entrance drops its ticker");
    }

    #[test]
    fn the_sort_popup_stays_in_the_active_pane() {
        let app = TestApp::new(120, 24);
        let resolved = resolved();
        let theme = crate::shell::theme_adapter::to_opentui(&resolved, TransparentBg::Off);
        let mut bar = TopBarView::new(&app, &app.proxy(), &theme, PaneSide::First);
        // A split's first pane is the left half. The popup must stay inside it,
        // not drift over the second pane from whole-file-region math.
        let pane = View::new(&app).absolute().position(Edge::Left, 0u32).position(Edge::Top, 0u32).width(60).height(24);
        pane.add(bar.widget());
        app.root().add(&pane);
        let _ = app.render();

        let location = Location::Directory(PathBuf::from("/a"));
        let history = crate::browser::history::History::new();
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, false, 0, false, 0, 0);
        let toolbar = ToolbarMode::SortMenu { selected: SortMode::Name };
        let model = TopBarModel {
            location: &location,
            home: None,
            root_label: Some("/"),
            history: &history,
            sort: SortMode::Name,
            direction: SortDirection::Ascending,
            toolbar: Some(&toolbar),
            search: None,
            ui_style: UiStyle::Solid,
            transparent_bg: TransparentBg::Off,
            viewport,
            layout,
            notice_visible: false,
            above_bar_rows: 0,
        };
        let mut runtime = settled_runtime();
        let mut paint = TopBarPaint {
            app: &app,
            icon_runtime: &mut runtime,
            icons: IconSettings::default(),
            resolved: &resolved,
            resting_base: resolved.surface_base.bumped(),
        };
        bar.sync(&model, &mut paint);
        let _ = app.render();

        let popup = bar.popup.rect();
        assert!(popup.width > 0.0 && popup.height > 0.0, "the popup is shown");
        assert_eq!(bar.last_bar_width, 60, "the bar lays out against its mounted pane width");
        assert!(
            popup.screen_x >= 0.0 && popup.screen_x + f64::from(popup.width) <= 60.0,
            "the popup stays inside the first pane: {popup:?}"
        );
    }

    #[test]
    fn a_rebound_bar_stamps_its_new_side_on_a_sort_click() {
        let app = TestApp::new(120, 24);
        let mut bar = bar(&app);
        let _ = app.render();
        let seen = Rc::new(Cell::new(None));
        let sink = Rc::clone(&seen);
        app.on_message(move |_, event: &crate::shell::runtime::RuntimeEvent| {
            if let crate::shell::runtime::RuntimeEvent::TopBarClick { side, .. } = event {
                sink.set(Some(*side));
            }
        });

        bar.rebind_side(PaneSide::Second);
        let rect = bar.sort_control_rect();
        let column = crate::shell::layout::screen_cell(rect.screen_x + f64::from(rect.width) / 2.0);
        let row = crate::shell::layout::screen_cell(rect.screen_y);
        app.click(column, row);

        assert_eq!(seen.get(), Some(PaneSide::Second), "the rebound bar stamps the side it now shows");
    }

    #[test]
    fn an_inactive_bar_cannot_clear_the_shared_toolbar_phase() {
        use super::ToolbarInputAdapter;
        use super::phases::ToolbarPhase;

        let adapter = ToolbarInputAdapter::new();
        adapter.set(PaneSide::First, ToolbarPhase::PathEditor);
        adapter.set(PaneSide::Second, ToolbarPhase::Off);
        assert!(adapter.path_editor(), "the inactive bar's Off cannot wipe the active editor");

        adapter.set(PaneSide::First, ToolbarPhase::Off);
        assert!(!adapter.is_active(), "the owning bar clears its own phase");
    }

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
