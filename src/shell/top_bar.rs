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
use super::layout::{
    self, NAV_BUTTON_WIDTH, SEARCH_ICON_WIDTH, SORT_ICON_WIDTH, ShellLayout, ShellViewport, TopBarLayout,
};
use super::runtime::RuntimeEvent;
use super::state::{SortMenuMove, ToolbarMode};
use crate::browser::{SortDirection, SortMode};
use crate::config::{TransparentBg, UiStyle};
use crate::fs::breadcrumbs::{self, Crumb, CrumbIcon, CrumbKind};
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::icons::catalog::{
    CHEVRON_LEFT_ROLE, CHEVRON_RIGHT_ROLE, HARDDISK_ROLE, HOME_ROLE, SEARCH_ROLE, SORT_MODIFIED_ROLE, SORT_NAME_ROLE,
    SORT_ROLE, SORT_SIZE_ROLE, SORT_TYPE_ROLE,
};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{
    Align, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Justify, MouseButton, MouseEventKind,
    MousePointer, Sides, Text, Theme as OpenTheme, View, Widget,
};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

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

/// One top-bar navigation button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavButton {
    /// Go back in history.
    Back,
    /// Go forward in history.
    Forward,
}

/// A click target inside the top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TopBarClick {
    /// The back button.
    Back,
    /// The forward button.
    Forward,
    /// The sort control.
    Sort,
    /// The search control.
    Search,
    /// One breadcrumb's typed target, captured when the crumb was built so a
    /// queued click cannot resolve against a rebuilt crumb list.
    Crumb(Location),
    /// One sort-popup row.
    SortRow(SortMode),
}

/// A hover target inside the top bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopBarHover {
    /// The back button.
    Back,
    /// The forward button.
    Forward,
    /// The sort control.
    Sort,
    /// The search control.
    Search,
    /// One breadcrumb, guarded by its rebuild generation.
    Crumb {
        /// The generation the crumb was built with.
        generation: u64,
        /// The crumb index.
        index: usize,
    },
    /// One sort-popup row.
    SortRow(SortMode),
}

/// The visual phase of one navigation button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavPhase {
    /// Disabled, pointer outside.
    DisabledResting,
    /// Disabled, pointer over.
    DisabledHovered,
    /// Enabled, pointer outside.
    EnabledResting,
    /// Enabled, pointer over.
    EnabledHovered,
}

impl NavPhase {
    const fn with_enabled(self, enabled: bool) -> Self {
        match (enabled, self.hovered()) {
            (false, false) => Self::DisabledResting,
            (false, true) => Self::DisabledHovered,
            (true, false) => Self::EnabledResting,
            (true, true) => Self::EnabledHovered,
        }
    }

    const fn with_hovered(self, hovered: bool) -> Self {
        match (self.enabled(), hovered) {
            (false, false) => Self::DisabledResting,
            (false, true) => Self::DisabledHovered,
            (true, false) => Self::EnabledResting,
            (true, true) => Self::EnabledHovered,
        }
    }

    const fn enabled(self) -> bool {
        matches!(self, Self::EnabledResting | Self::EnabledHovered)
    }

    const fn hovered(self) -> bool {
        matches!(self, Self::DisabledHovered | Self::EnabledHovered)
    }
}

/// The visual phase of one ordinary button or crumb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonPhase {
    /// Pointer outside.
    Resting,
    /// Pointer over.
    Hovered,
}

/// The toolbar phase projected for the global key router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarPhase {
    /// No toolbar control owns input.
    Off,
    /// The path editor owns typing.
    PathEditor,
    /// The sort popup owns the cursor.
    SortMenu,
    /// The search box owns typing.
    Search,
}

/// Framework-only input gate so the key closure knows the toolbar phase.
#[derive(Debug, Clone)]
pub(crate) struct ToolbarInputAdapter {
    phase: Rc<Cell<ToolbarPhase>>,
}

impl ToolbarInputAdapter {
    fn new() -> Self {
        Self { phase: Rc::new(Cell::new(ToolbarPhase::Off)) }
    }

    /// Whether a toolbar control currently owns input.
    pub(crate) fn is_active(&self) -> bool {
        self.phase.get() != ToolbarPhase::Off
    }

    /// Whether the path editor currently owns typing.
    pub(crate) fn path_editor(&self) -> bool {
        self.phase.get() == ToolbarPhase::PathEditor
    }

    /// Whether the search box currently owns typing.
    pub(crate) fn search(&self) -> bool {
        self.phase.get() == ToolbarPhase::Search
    }

    fn set(&self, phase: ToolbarPhase) {
        self.phase.set(phase);
    }
}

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

/// The emphasis of one mounted crumb: the current location is lit, every
/// parent is muted. Set once at rebuild and read by every color path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrumbEmphasis {
    /// The current location's own crumb, directory or virtual.
    Current,
    /// A parent crumb: the Home/Root base or a middle segment.
    Parent,
}

impl CrumbEmphasis {
    /// The emphasis for one crumb kind.
    ///
    /// The current location's own crumb is lit; every ancestor stays muted.
    const fn of(kind: CrumbKind) -> Self {
        match kind {
            CrumbKind::Current | CrumbKind::Virtual => Self::Current,
            CrumbKind::Base | CrumbKind::Segment => Self::Parent,
        }
    }
}

/// The label color for one crumb emphasis under the live theme.
fn crumb_label_color(emphasis: CrumbEmphasis, theme: &OpenTheme) -> OpenColor {
    match emphasis {
        CrumbEmphasis::Current => theme.foreground,
        CrumbEmphasis::Parent => theme.muted,
    }
}

/// The icon role for one base crumb marker.
fn crumb_icon_role(icon: CrumbIcon) -> &'static str {
    match icon {
        CrumbIcon::Home => HOME_ROLE,
        CrumbIcon::Machine => HARDDISK_ROLE,
    }
}

/// The cells a crumb's icon slot and gap add to its measured label width.
fn crumb_icon_overhead(crumb: &Crumb) -> u16 {
    if crumb.icon.is_some() { BAR_ICON_SLOT.width().saturating_add(CRUMB_ICON_GAP) } else { 0 }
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

/// The live domain inputs for one top-bar sync pass.
pub(crate) struct TopBarModel<'a> {
    /// The current browser location.
    pub location: &'a Location,
    /// The injected home directory, when one is set.
    pub home: Option<&'a Path>,
    /// The injected root crumb label, when one is set.
    pub root_label: Option<&'a str>,
    /// The navigation history, read for its back and forward capability.
    pub history: &'a crate::browser::history::History,
    /// The active sort mode.
    pub sort: SortMode,
    /// The active sort direction.
    pub direction: SortDirection,
    /// The active toolbar control, when one owns focus.
    pub toolbar: Option<&'a ToolbarMode>,
    /// The open search query, when one is open.
    pub search: Option<&'a str>,
    /// The running interface style.
    pub ui_style: UiStyle,
    /// The running transparent-background mode.
    pub transparent_bg: TransparentBg,
    /// The terminal size.
    pub viewport: ShellViewport,
    /// The responsive shell layout.
    pub layout: ShellLayout,
    /// Whether the global notice row is visible.
    pub notice_visible: bool,
    /// Status rows sitting above the directory bar, zero unless the bar is at
    /// the top.
    pub top_status_rows: u16,
}

/// The framework inputs for one top-bar sync pass.
pub(crate) struct TopBarPaint<'a> {
    /// The app that owns the widgets.
    pub app: &'a App,
    /// The shared icon engine.
    pub icon_runtime: &'a mut IconRuntime,
    /// The icon presentation settings.
    pub icons: IconSettings,
    /// The published theme.
    pub resolved: &'a ResolvedTheme,
    /// The surface resting icons flatten onto.
    pub resting_base: Color,
}

/// The mounted top-bar widgets and their framework-only phases.
pub(crate) struct TopBarView {
    app: App,
    proxy: AppProxy,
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
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &OpenTheme) -> Self {
        let back = build_nav_button(app, proxy, NavButton::Back);
        let forward = build_nav_button(app, proxy, NavButton::Forward);

        let crumb_container = View::new(app).row().shrink(0.0);
        let ellipsis = Text::new(app, "…").fg(theme.muted).selectable(false);
        // The path editor replaces the crumb trail between the navigation
        // buttons and the tools. It is a separate field from the search box so
        // both keep their own place in the bar.
        let path_input =
            opentui::prelude::Input::new(app).placeholder("Go to path").max_length(4096).grow(1.0).visible(false);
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
            let _ = sort_proxy.send(RuntimeEvent::TopBarClick(TopBarClick::Sort));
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
            let _ = sort_hover_proxy.send(RuntimeEvent::TopBarHover { target: TopBarHover::Sort, hovered });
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
            let _ = search_proxy.send(RuntimeEvent::TopBarClick(TopBarClick::Search));
        });
        let search_hover_proxy = proxy.clone();
        search_control.on_hover(move |_, hovered| {
            let _ = search_hover_proxy.send(RuntimeEvent::TopBarHover { target: TopBarHover::Search, hovered });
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
        let popup_rows = build_popup_rows(app, proxy, theme);
        for row in &popup_rows {
            popup.child(&row.root);
        }

        app.root().add(&popup);

        Self {
            app: app.clone(),
            proxy: proxy.clone(),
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

    /// Give native focus to the active toolbar control.
    pub(crate) fn focus_toolbar(&self, mode: Option<&ToolbarMode>) {
        self.input_adapter.set(match mode {
            Some(ToolbarMode::PathEditor { .. }) => ToolbarPhase::PathEditor,
            Some(ToolbarMode::Search) => ToolbarPhase::Search,
            Some(ToolbarMode::SortMenu { .. }) => ToolbarPhase::SortMenu,
            None => ToolbarPhase::Off,
        });
        match mode {
            Some(ToolbarMode::PathEditor { .. }) => {
                self.path_input.focus();
                // Select the prefilled path when the editor opens so the first
                // keystroke replaces it, as a browser's location bar does.
                self.path_input.perform(opentui::prelude::EditorAction::SelectAll);
            }
            Some(ToolbarMode::Search) => self.search_input.focus(),
            Some(ToolbarMode::SortMenu { .. }) => self.popup.focus(),
            None => {}
        }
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
            model.top_status_rows,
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
        self.sync_path_input(model.toolbar, editing, &theme);
        self.sync_search_input(searching, model.search, search_width, &theme);
        self.sync_popup(model, sort_open, search_width, paint);

        // The bar root keeps the directory bar's surface; only controls paint.
        self.root.bg(OpenColor::TRANSPARENT);
        self.middle.bg(OpenColor::TRANSPARENT);
    }

    fn rebuild_crumbs(&mut self, app: &App, theme: &OpenTheme, crumbs: &[Crumb]) {
        self.crumb_container.clear();
        self.crumbs.clear();
        for (index, crumb) in crumbs.iter().enumerate() {
            let emphasis = CrumbEmphasis::of(crumb.kind);
            let label = Text::new(app, crumb.label.clone())
                .fg(crumb_label_color(emphasis, theme))
                .selectable(false)
                .truncate(false);
            if emphasis == CrumbEmphasis::Current {
                label.bold();
            }
            // The Home and Root crumbs carry their icon in every kind, so the
            // icon is mounted from the marker and not from the crumb kind.
            let icon = crumb.icon.map(|_| IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height()));
            let icon_role = crumb.icon.map(crumb_icon_role);
            let root = View::new(app).row().height(1).shrink(0.0);
            let root = match icon.as_ref() {
                Some(icon) => root.gap(CRUMB_ICON_GAP).child(icon.slot()),
                None => root,
            };
            let root = root.child(&label);
            let generation = self.generation;
            let click_proxy = self.proxy.clone();
            let target = crumb.target.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click_proxy.send(RuntimeEvent::TopBarClick(TopBarClick::Crumb(target.clone())));
            });
            let hover_proxy = self.proxy.clone();
            root.on_hover(move |_, hovered| {
                let _ = hover_proxy
                    .send(RuntimeEvent::TopBarHover { target: TopBarHover::Crumb { generation, index }, hovered });
            });
            root.mouse_pointer(MousePointer::POINTER);
            self.crumbs.push(CrumbWidgets {
                root,
                label,
                target: crumb.target.clone(),
                icon,
                icon_role,
                icon_mounted: None,
                emphasis,
                hovered: false,
            });
        }
    }

    fn sync_nav_buttons(&mut self, history: &crate::browser::history::History, paint: &mut TopBarPaint<'_>) {
        self.back.phase = self.back.phase.with_enabled(history.can_back());
        self.forward.phase = self.forward.phase.with_enabled(history.can_forward());
        let generation = paint.icon_runtime.generation();
        for (widgets, role) in [(&mut self.back, CHEVRON_LEFT_ROLE), (&mut self.forward, CHEVRON_RIGHT_ROLE)] {
            let (tint, flatten, background) = nav_colors(widgets.phase, paint.resolved, paint.resting_base);
            widgets.root.bg(background);
            let stale = widgets.icon.is_pending()
                || widgets.mounted.is_none_or(|mounted| {
                    mounted.tint != tint || mounted.flatten != flatten || mounted.generation != generation
                });
            if stale {
                let request = IconSemanticRequest::new(role, BAR_ICON_SLOT, paint.icons, tint, flatten, false);
                if paint.icon_runtime.present_semantic(&mut widgets.icon, request).is_ok() {
                    widgets.mounted = Some(IconMounted { tint, flatten, generation, role });
                } else {
                    widgets.mounted = None;
                }
            }
        }
    }

    fn sync_search_control(&mut self, paint: &mut TopBarPaint<'_>) {
        self.search_control.width(SEARCH_ICON_WIDTH);
        // The old button paints the hover surface from the pointer only; an
        // open box does not keep the control lit.
        let hovered = self.search_phase == ButtonPhase::Hovered;
        let (tint, flatten, background) = if hovered {
            (
                paint.resolved.text_base,
                paint.resolved.surface_high,
                crate::shell::theme_adapter::to_open_color(paint.resolved.surface_high),
            )
        } else {
            (paint.resolved.text_base, paint.resting_base, OpenColor::TRANSPARENT)
        };
        self.search_control.bg(background);
        let generation = paint.icon_runtime.generation();
        let stale = self.search_icon.is_pending()
            || self.search_mounted.is_none_or(|mounted| {
                mounted.tint != tint || mounted.flatten != flatten || mounted.generation != generation
            });
        if stale {
            let request = IconSemanticRequest::new(SEARCH_ROLE, BAR_ICON_SLOT, paint.icons, tint, flatten, false);
            if paint.icon_runtime.present_semantic(&mut self.search_icon, request).is_ok() {
                self.search_mounted = Some(IconMounted { tint, flatten, generation, role: SEARCH_ROLE });
            } else {
                self.search_mounted = None;
            }
        }
    }

    fn sync_sort_control(&mut self, sort_open: bool, paint: &mut TopBarPaint<'_>) {
        self.sort_control.width(SORT_ICON_WIDTH);
        self.sort_width = SORT_ICON_WIDTH;
        let hovered = self.sort_phase == ButtonPhase::Hovered || sort_open;
        let (tint, flatten, background) = if hovered {
            (
                paint.resolved.text_base,
                paint.resolved.surface_high,
                crate::shell::theme_adapter::to_open_color(paint.resolved.surface_high),
            )
        } else {
            (paint.resolved.text_base, paint.resting_base, OpenColor::TRANSPARENT)
        };
        self.sort_control.bg(background);
        let generation = paint.icon_runtime.generation();
        let stale = self.sort_icon.is_pending()
            || self.sort_mounted.is_none_or(|mounted| {
                mounted.tint != tint || mounted.flatten != flatten || mounted.generation != generation
            });
        if stale {
            let request = IconSemanticRequest::new(SORT_ROLE, BAR_ICON_SLOT, paint.icons, tint, flatten, false);
            if paint.icon_runtime.present_semantic(&mut self.sort_icon, request).is_ok() {
                self.sort_mounted = Some(IconMounted { tint, flatten, generation, role: SORT_ROLE });
            } else {
                self.sort_mounted = None;
            }
        }
    }

    fn sync_crumbs(
        &mut self,
        crumbs: &[Crumb],
        bar_layout: &TopBarLayout,
        bar_width: u16,
        editing: bool,
        paint: &mut TopBarPaint<'_>,
    ) {
        self.crumb_container.visible(!editing);
        if editing {
            return;
        }
        let theme = self.theme;
        let current_index = crumbs.len().saturating_sub(1);
        // Configure each visible crumb's width and text.
        for (index, crumb) in crumbs.iter().enumerate() {
            let Some(widgets) = self.crumbs.get_mut(index) else {
                continue;
            };
            let visible = bar_layout.visible.contains(&index);
            widgets.root.visible(visible);
            if !visible {
                continue;
            }
            let width = if index == current_index {
                bar_layout.current_width
            } else {
                self.last_widths.get(index).copied().unwrap_or(0)
            };
            // The base icon slot and its gap come out of the crumb's width.
            let overhead = crumb_icon_overhead(crumb);
            let label_width = width.saturating_sub(overhead);
            let full_width = self.last_widths.get(index).copied().unwrap_or(0).saturating_sub(overhead);
            let text = if label_width < full_width {
                label::truncate_right(paint.app, &crumb.label, label_width)
            } else {
                crumb.label.clone()
            };
            widgets.label.set_text(text);
            widgets.label.width(label_width);
            widgets.root.width(width);
            let background = if widgets.hovered {
                crate::shell::theme_adapter::to_open_color(paint.resolved.surface_high)
            } else {
                OpenColor::TRANSPARENT
            };
            widgets.root.bg(background);
            // Only the current location's crumb is lit; every ancestor stays
            // muted until the location changes.
            widgets.label.fg(crumb_label_color(widgets.emphasis, &theme));
            sync_crumb_icon(widgets, paint);
        }

        // Rebuild the container children only when the layout signature changes.
        let layout_changed = self.last_layout.as_ref() != Some(bar_layout) || self.last_bar_width != bar_width;
        if layout_changed {
            self.crumb_container.clear();
            let span = bar_layout.crumb_span(&self.last_widths);
            self.crumb_container.width(span);
            let gaps = bar_layout.visible.len().saturating_sub(1) + usize::from(bar_layout.ellipsis.is_present());
            while self.separators.len() < gaps {
                self.separators.push(Text::new(&self.app, " > ").fg(theme.muted).selectable(false));
            }
            let mut separator_index = 0;
            let mut first = true;
            if bar_layout.ellipsis.is_present() {
                self.ellipsis.fg(theme.muted);
                self.crumb_container.add(&self.ellipsis);
                first = false;
            }
            for index in &bar_layout.visible {
                if !first && let Some(separator) = self.separators.get(separator_index) {
                    separator.fg(theme.muted);
                    self.crumb_container.add(separator);
                    separator_index += 1;
                }
                if let Some(widgets) = self.crumbs.get(*index) {
                    self.crumb_container.add(&widgets.root);
                }
                first = false;
            }
            self.last_layout = Some(bar_layout.clone());
            self.last_bar_width = bar_width;
            // Re-parenting a row drops the native image, so present it again
            // even though the descriptor still matches.
            for index in &bar_layout.visible {
                if let Some(widgets) = self.crumbs.get_mut(*index) {
                    widgets.icon_mounted = None;
                    sync_crumb_icon(widgets, paint);
                }
            }
        } else {
            // Repaint separator and ellipsis colors without a rebuild.
            for separator in &self.separators {
                separator.fg(theme.muted);
            }
            self.ellipsis.fg(theme.muted);
        }
    }

    /// Paint the path editor's colors and project the live draft.
    ///
    /// The path editor replaces the crumbs between the navigation buttons and
    /// the tools, and grows into the whole crumb area while it is open.
    fn sync_path_input(&mut self, toolbar: Option<&ToolbarMode>, editing: bool, theme: &OpenTheme) {
        self.path_input.visible(editing);
        self.path_input
            .colors(theme.foreground, theme.input_bg)
            .focused_colors(theme.foreground, theme.input_focused_bg)
            .placeholder_color(theme.muted)
            .cursor_color(theme.cursor);
        if let Some(ToolbarMode::PathEditor { draft }) = toolbar {
            self.path_input.placeholder("Go to path");
            if self.path_input.value() != *draft {
                self.path_input.set_value(draft);
            }
        }
    }

    /// Present the search box: a fixed-width field at the far right, after the
    /// tools, shown only while the search owns input.
    ///
    /// The crumbs stay mounted and visible; only the fixed width comes out of
    /// their budget, exactly as the old bar's trailing search wrap did.
    fn sync_search_input(&mut self, searching: bool, search: Option<&str>, width: u16, theme: &OpenTheme) {
        self.search_input.visible(searching);
        self.search_input
            .width(width.max(1))
            .colors(theme.foreground, theme.input_bg)
            .focused_colors(theme.foreground, theme.input_focused_bg)
            .placeholder_color(theme.muted)
            .cursor_color(theme.cursor);
        if !searching {
            return;
        }
        self.search_input.placeholder("Search");
        let query = search.unwrap_or_default();
        if self.search_input.value() != query {
            self.search_input.set_value(query);
        }
    }

    fn sync_popup(&mut self, model: &TopBarModel<'_>, sort_open: bool, search_width: u16, paint: &mut TopBarPaint<'_>) {
        self.popup.visible(sort_open);
        if !sort_open {
            return;
        }
        let theme = self.theme;
        let border = u16::from(matches!(model.ui_style, UiStyle::Outline));
        let popup_width = POPUP_CONTENT_WIDTH.saturating_add(border.saturating_mul(2));
        let popup_height = POPUP_CONTENT_HEIGHT.saturating_add(border.saturating_mul(2));
        let (left, top) = layout::sort_popup_position(
            model.viewport,
            model.layout,
            model.ui_style,
            model.notice_visible,
            model.top_status_rows,
            SORT_ICON_WIDTH,
            search_width,
            popup_width,
            popup_height,
        );
        let surface = match model.ui_style {
            UiStyle::Solid => theme.surface,
            UiStyle::Outline => OpenColor::TRANSPARENT,
        };
        let border_sides = match model.ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        };
        self.popup
            .width(popup_width)
            .height(popup_height)
            .position(Edge::Left, left)
            .position(Edge::Top, top)
            .bg(surface)
            .border_color(theme.border)
            .border(BorderStyle::Rounded)
            .border_sides(border_sides);

        // A solid popup paints its own raised surface, so a resting row icon
        // flattens onto that. An outline popup is transparent, so the icon
        // flattens onto whatever sits behind it.
        let resting_flatten = match model.ui_style {
            UiStyle::Solid => paint.resolved.surface_raised,
            UiStyle::Outline => paint.resting_base,
        };
        let selected = match model.toolbar {
            Some(ToolbarMode::SortMenu { selected }) => *selected,
            _ => model.sort,
        };
        for row in &mut self.popup_rows {
            let is_selected = row.mode == selected;
            let is_active = row.mode == model.sort;
            let background = if is_selected {
                theme.selection_bg
            } else if row.hovered {
                theme.highlight_bg
            } else {
                surface
            };
            row.root.bg(background);
            let text_color = if is_selected { theme.selection_fg } else { theme.foreground };
            row.label.fg(text_color);
            let arrow = match model.direction {
                SortDirection::Ascending => "↑",
                SortDirection::Descending => "↓",
            };
            row.indicator.set_text(if is_active { arrow.to_owned() } else { " ".to_owned() });
            row.indicator.fg(if is_active { theme.accent } else { theme.muted });
            // The mode icon follows its label: the selected row uses the
            // selected text color, every other row uses the primary color.
            let (tint, flatten) = if is_selected {
                (paint.resolved.text_selected, paint.resolved.surface_selected)
            } else if row.hovered {
                (paint.resolved.text_base, paint.resolved.surface_high)
            } else {
                (paint.resolved.text_base, resting_flatten)
            };
            sync_row_icon(row, tint, flatten, paint);
        }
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
            crumb.label.fg(crumb_label_color(crumb.emphasis, &theme));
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

/// Present one crumb's base icon with the crumb's own emphasis.
///
/// The icon follows the label: the current crumb's icon is lit, a parent
/// crumb's icon is muted. It is re-presented only when the role, the colors,
/// or the icon generation changed.
fn sync_crumb_icon(widgets: &mut CrumbWidgets, paint: &mut TopBarPaint<'_>) {
    let (Some(icon), Some(role)) = (widgets.icon.as_mut(), widgets.icon_role) else {
        return;
    };
    let tint = match widgets.emphasis {
        CrumbEmphasis::Current => paint.resolved.text_base,
        CrumbEmphasis::Parent => paint.resolved.text_muted,
    };
    let flatten = if widgets.hovered { paint.resolved.surface_high } else { paint.resting_base };
    let generation = paint.icon_runtime.generation();
    let stale = icon.is_pending()
        || widgets.icon_mounted.is_none_or(|mounted| {
            mounted.role != role
                || mounted.tint != tint
                || mounted.flatten != flatten
                || mounted.generation != generation
        });
    if !stale {
        return;
    }
    let request = IconSemanticRequest::new(role, BAR_ICON_SLOT, paint.icons, tint, flatten, false);
    if paint.icon_runtime.present_semantic(icon, request).is_ok() {
        widgets.icon_mounted = Some(IconMounted { tint, flatten, generation, role });
    } else {
        // Leave the descriptor unset so the next sync retries.
        widgets.icon_mounted = None;
    }
}

/// Present one sort-row's mode icon with the row's own colors.
///
/// The icon follows the label: the selected row's icon uses the selected
/// text color, every other row uses the primary text color. It is
/// re-presented only when the role, the colors, or the icon generation
/// changed.
fn sync_row_icon(row: &mut SortRowWidgets, tint: Color, flatten: Color, paint: &mut TopBarPaint<'_>) {
    let generation = paint.icon_runtime.generation();
    let stale = row.icon.is_pending()
        || row.icon_mounted.is_none_or(|mounted| {
            mounted.role != row.icon_role
                || mounted.tint != tint
                || mounted.flatten != flatten
                || mounted.generation != generation
        });
    if !stale {
        return;
    }
    // The popup is a floating layer, so its icons stay opaque over the rows.
    let request = IconSemanticRequest::new(row.icon_role, BAR_ICON_SLOT, paint.icons, tint, flatten, true);
    if paint.icon_runtime.present_semantic(&mut row.icon, request).is_ok() {
        row.icon_mounted = Some(IconMounted { tint, flatten, generation, role: row.icon_role });
    } else {
        // Leave the descriptor unset so the next sync retries.
        row.icon_mounted = None;
    }
}

fn nav_colors(phase: NavPhase, resolved: &ResolvedTheme, resting_base: Color) -> (Color, Color, OpenColor) {
    match phase {
        NavPhase::EnabledHovered => (
            resolved.text_base,
            resolved.surface_high,
            crate::shell::theme_adapter::to_open_color(resolved.surface_high),
        ),
        NavPhase::EnabledResting => (resolved.text_base, resting_base, OpenColor::TRANSPARENT),
        NavPhase::DisabledResting | NavPhase::DisabledHovered => {
            (resolved.text_muted, resting_base, OpenColor::TRANSPARENT)
        }
    }
}

fn build_nav_button(app: &App, proxy: &AppProxy, button: NavButton) -> NavButtonWidgets {
    let icon = IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height());
    let root = View::new(app)
        .row()
        .width(NAV_BUTTON_WIDTH)
        .height(1)
        .justify(Justify::Center)
        .align_items(Align::Center)
        .mouse_pointer(MousePointer::POINTER)
        .child(icon.slot());
    let click_proxy = proxy.clone();
    let click = match button {
        NavButton::Back => TopBarClick::Back,
        NavButton::Forward => TopBarClick::Forward,
    };
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::TopBarClick(click.clone()));
    });
    let hover_proxy = proxy.clone();
    let hover = match button {
        NavButton::Back => TopBarHover::Back,
        NavButton::Forward => TopBarHover::Forward,
    };
    root.on_hover(move |_, hovered| {
        let _ = hover_proxy.send(RuntimeEvent::TopBarHover { target: hover, hovered });
    });
    NavButtonWidgets { root, icon, phase: NavPhase::DisabledResting, mounted: None }
}

/// Build the trailing search field.
///
/// It is a fixed-width field at the far right, after both tools, and starts
/// hidden so a closed search reserves no bar cells.
fn build_search_field(app: &App, proxy: &AppProxy) -> opentui::prelude::Input {
    let input = opentui::prelude::Input::new(app)
        .placeholder("Search")
        .max_length(4096)
        .width(SEARCH_INPUT_WIDTH)
        .grow(0.0)
        .visible(false);
    attach_input_handlers(&input, proxy);
    input
}

fn attach_input_handlers(input: &opentui::prelude::Input, proxy: &AppProxy) {
    let change_proxy = proxy.clone();
    input.on_change(move |_, value| {
        let _ = change_proxy.send(RuntimeEvent::ToolbarChanged(value.to_owned()));
    });
    let submit_proxy = proxy.clone();
    input.on_submit(move |_, value| {
        let _ = submit_proxy.send(RuntimeEvent::ToolbarSubmit(value.to_owned()));
    });
    input.on_click(|cx, _| cx.stop_propagation());
}

fn build_popup(app: &App, theme: &OpenTheme) -> View {
    let popup = View::new(app)
        .absolute()
        .position(Edge::Left, 0)
        .position(Edge::Top, 0)
        .z_index(POPUP_Z_INDEX)
        .column()
        .border(BorderStyle::Rounded)
        .border_sides(Sides::NONE)
        .border_color(theme.border)
        .bg(theme.surface)
        .focusable(true)
        .visible(false);
    popup.on_click(|cx, _| cx.stop_propagation());
    popup
}

fn build_popup_rows(app: &App, proxy: &AppProxy, theme: &OpenTheme) -> [SortRowWidgets; 4] {
    super::state::SORT_MODE_ROWS.map(|mode| {
        let icon_role = sort_mode_role(mode);
        let icon = IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height());
        let indicator = Text::new(app, " ").width(1).fg(theme.muted).selectable(false);
        let label = Text::new(app, sort_label(mode)).fg(theme.foreground).selectable(false);
        // The icon leads, the label follows, and the indicator sits at the
        // right edge of the row, so every mode label starts in the same column.
        let root = View::new(app)
            .row()
            .height(1)
            .shrink(0.0)
            .padding_edge(Edge::Left, 1)
            .mouse_pointer(MousePointer::POINTER)
            .child(icon.slot())
            .child(&View::new(app).width(1).height(1))
            .child(&label)
            .child(&View::new(app).grow(1.0))
            .child(&indicator);
        let click_proxy = proxy.clone();
        root.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click_proxy.send(RuntimeEvent::TopBarClick(TopBarClick::SortRow(mode)));
        });
        let hover_proxy = proxy.clone();
        root.on_hover(move |_, hovered| {
            let _ = hover_proxy.send(RuntimeEvent::TopBarHover { target: TopBarHover::SortRow(mode), hovered });
        });
        SortRowWidgets { root, icon, icon_role, icon_mounted: None, indicator, label, mode, hovered: false }
    })
}

/// The search box width for the current bar: the fixed width, clamped so the
/// navigation and tool controls keep their hit areas.
fn search_input_width(bar_width: u16) -> u16 {
    let available = bar_width.saturating_sub(layout::NAV_BLOCK + layout::TOOLS_BLOCK).max(1);
    SEARCH_INPUT_WIDTH.min(available)
}

/// The semantic icon role for one sort mode.
fn sort_mode_role(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Name => SORT_NAME_ROLE,
        SortMode::Size => SORT_SIZE_ROLE,
        SortMode::Modified => SORT_MODIFIED_ROLE,
        SortMode::Type => SORT_TYPE_ROLE,
    }
}

/// The visible label for one sort mode row.
pub(crate) const fn sort_label(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Name => "Name",
        SortMode::Size => "Size",
        SortMode::Modified => "Modified",
        SortMode::Type => "Type",
    }
}

/// The sort-menu movement for one structural key, when it maps to one.
pub(crate) fn sort_move_for_key(key: &opentui::prelude::KeyEvent) -> Option<SortMenuMove> {
    if key.matches("up") {
        Some(SortMenuMove::Previous)
    } else if key.matches("down") {
        Some(SortMenuMove::Next)
    } else if key.matches("home") {
        Some(SortMenuMove::First)
    } else if key.matches("end") {
        Some(SortMenuMove::Last)
    } else {
        None
    }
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
