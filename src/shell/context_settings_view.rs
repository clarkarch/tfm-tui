//! The right-click menu Settings page.
//!
//! Framework boundary for [`super::context_settings::ContextPage`]. The page
//! owns the projection; this view paints rows and forwards clicks, hover, and
//! wheel events.
//!
//! ## Invariants
//!
//! - Rows are one cell high on an absolute canvas below the header box.
//! - The header is its own three-row box: a title row with the master toggle
//!   and close icon, the tab and surface row, and a bottom rule.
//! - The close icon always returns focus to the Settings category column.
//! - Only the Available rule carries the two-cell `+` prefix; every other row
//!   starts at its icon or label with no blank gutter.
//! - Enabled rows carry `↑` and `↓` one-cell buttons after the label, directly
//!   left of the Remove cell.
//! - Available rows reserve the same two columns before Add.
//! - Gap rows are blank separators and never take focus.
//! - The instruction slot replaces the ordinary scroll hint on Layout.
//! - An Add panel paints its ghost at the hovered slot.

#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::struct_excessive_bools,
    clippy::indexing_slicing,
    clippy::result_unit_err,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::needless_pass_by_value,
    clippy::cast_lossless,
    clippy::as_conversions,
    reason = "the view is one large paint pass over absolute rows"
)]

use super::context_settings::{ContextPage, ContextRow, ContextTab, InsertChoice};
use super::runtime::RuntimeEvent;
use super::state::ShellEvent;
use crate::config::UiStyle;
use crate::config::context_menu::{ContextMenuSettings, MenuSurface};
use crate::icons::IconSettings;
use crate::icons::catalog::CLOSE_ROLE;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color as ThemeColor, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, FlexDirection, Justify, Length,
    MousePointer, ScrollBox, Sides, Text, Theme, View, Widget,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// The two-cell `+` prefix on the insert rule.
const PLUS: u16 = 2;
/// The label-icon width.
const HANDLE: u16 = 2;
/// The two-cell icon slot, matching the menu rows.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(HANDLE, 1);
/// One cell of padding on each row, matching the ordinary Settings rows.
const ROW_PADDING: u16 = 1;
/// The right state column, kept clear of the scrollbar.
const STATE_WIDTH: u16 = 7;
/// The reserved scrollbar column.
const SCROLLBAR: u16 = 1;
/// The widest the Add panel grows, so the state column stays visible.
const ADD_PANEL_WIDTH: u16 = 30;
/// The Settings header height: the title row, the tab strip, and its bottom rule.
const HEADER_HEIGHT: u16 = 3;

/// The stable paint holders for one tab, so the hover handler is registered once.
#[derive(Clone)]
struct TabPaint {
    hovered: Rc<Cell<bool>>,
    active: Rc<Cell<bool>>,
    resting: Rc<Cell<OpenColor>>,
    active_fill: Rc<Cell<OpenColor>>,
    hover_fill: Rc<Cell<OpenColor>>,
}

impl TabPaint {
    fn fill(&self) -> OpenColor {
        if self.hovered.get() {
            self.hover_fill.get()
        } else if self.active.get() {
            self.active_fill.get()
        } else {
            self.resting.get()
        }
    }

    fn apply(&self, root: &View) {
        root.bg(self.fill());
    }
}

/// The mounted page widgets.
pub(crate) struct ContextSettingsView {
    root: View,
    header: View,
    title_row: View,
    toggle: Text,
    close_root: View,
    close_icon: IconView,
    close_resting: Rc<Cell<OpenColor>>,
    close_hover: Rc<Cell<OpenColor>>,
    header_rule: Text,
    surfaces: View,
    scroll: ScrollBox,
    canvas: View,
    add_panel: View,
    add_scroll: ScrollBox,
    add_slot: Option<usize>,
    add_choices: Vec<InsertChoice>,
    add_rows: Vec<View>,
    ghost: Text,
    rows: Vec<View>,
    row_icons: Vec<Option<(String, IconView)>>,
    slot_plus: Option<Text>,
    tab_roots: Vec<View>,
    tab_texts: Vec<Text>,
    tab_paints: Vec<TabPaint>,
    surface_roots: Vec<View>,
    surface_texts: Vec<Text>,
    surface_paints: Vec<TabPaint>,
    content_width: u16,
    content_height: u16,
    add_top: u16,
    signature: Vec<String>,
    positions: HashMap<String, u16>,
    ui_style: UiStyle,
}

impl std::fmt::Debug for ContextSettingsView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ContextSettingsView").finish_non_exhaustive()
    }
}

impl ContextSettingsView {
    /// Builds the hidden page.
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &Theme) -> Self {
        let root = View::new(app).column().absolute().visible(false).z_index(6);
        let header = View::new(app)
            .column()
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(HEADER_HEIGHT)
            .z_index(5);
        let title_row =
            View::new(app).row().width(Length::Percent(100.0)).height(1).padding_x(1).gap(1).align_items(Align::Center);
        let title = Text::new(app, "Right-click").height(1).selectable(false).bold();
        title.fg(theme.accent);
        let toggle = Text::new(app, "Off").height(1).selectable(false).mouse_pointer(MousePointer::POINTER);
        toggle.fg(theme.muted);
        let toggle_proxy = proxy.clone();
        toggle.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = toggle_proxy.send(RuntimeEvent::State(ShellEvent::ToggleContextExtra(0)));
        });
        let mut close_icon = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
        close_icon.exempt_from_dim();
        let close_root = View::new(app)
            .row()
            .width(ICON_SLOT.width())
            .height(ICON_SLOT.height())
            .justify(Justify::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(close_icon.slot());
        let close_proxy = proxy.clone();
        close_root.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = close_proxy.send(RuntimeEvent::State(ShellEvent::FocusCategory));
        });
        let close_resting = Rc::new(Cell::new(theme.surface));
        let close_hover = Rc::new(Cell::new(theme.surface));
        let hover_root = close_root.clone();
        let hover_resting = close_resting.clone();
        let hover_fill = close_hover.clone();
        close_root.on_hover(move |_, hovered| {
            hover_root.bg(if hovered { hover_fill.get() } else { hover_resting.get() });
        });
        title_row.add(&title);
        title_row.add(&View::new(app).grow(1.0));
        title_row.add(&toggle);
        title_row.add(&close_root);
        let tabs = View::new(app).row().width(Length::Percent(100.0)).height(1).gap(2).padding_x(1);
        let mut tab_texts = Vec::new();
        let mut tab_roots = Vec::new();
        let mut tab_paints = Vec::new();
        for tab in ContextTab::ALL {
            let root = View::new(app).row().height(1).mouse_pointer(MousePointer::POINTER);
            let text = Text::new(app, tab.label()).height(1).selectable(false);
            let tab_proxy = proxy.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = tab_proxy.send(RuntimeEvent::State(ShellEvent::SetContextTab(tab)));
            });
            // The paint holders let the one hover handler stay registered while
            // sync moves the colors around underneath it.
            let paint = TabPaint {
                hovered: Rc::new(Cell::new(false)),
                active: Rc::new(Cell::new(false)),
                resting: Rc::new(Cell::new(theme.surface)),
                active_fill: Rc::new(Cell::new(theme.accent)),
                hover_fill: Rc::new(Cell::new(theme.accent)),
            };
            let hover_root = root.clone();
            let hover_paint = paint.clone();
            root.on_hover(move |_, hovered| {
                hover_paint.hovered.set(hovered);
                hover_paint.apply(&hover_root);
            });
            root.add(&text);
            tabs.add(&root);
            tab_texts.push(text);
            tab_roots.push(root);
            tab_paints.push(paint);
        }
        let surfaces = View::new(app).row().height(1).gap(1).shrink(0.0);
        let mut surface_texts = Vec::new();
        let mut surface_roots = Vec::new();
        let mut surface_paints = Vec::new();
        for surface in MenuSurface::ALL {
            let root = View::new(app).row().height(1).mouse_pointer(MousePointer::POINTER);
            let text = Text::new(app, surface.label()).height(1).selectable(false);
            let surface_proxy = proxy.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = surface_proxy.send(RuntimeEvent::State(ShellEvent::SetContextSurface(surface)));
            });
            let paint = TabPaint {
                hovered: Rc::new(Cell::new(false)),
                active: Rc::new(Cell::new(false)),
                resting: Rc::new(Cell::new(theme.surface)),
                active_fill: Rc::new(Cell::new(theme.accent)),
                hover_fill: Rc::new(Cell::new(theme.accent)),
            };
            let hover_root = root.clone();
            let hover_paint = paint.clone();
            root.on_hover(move |_, hovered| {
                hover_paint.hovered.set(hovered);
                hover_paint.apply(&hover_root);
            });
            root.add(&text);
            surfaces.add(&root);
            surface_texts.push(text);
            surface_roots.push(root);
            surface_paints.push(paint);
        }
        tabs.add(&View::new(app).width(2).height(1));
        tabs.add(&surfaces);
        let header_rule = Text::new(app, "").height(1).selectable(false);
        header.add(&title_row);
        header.add(&tabs);
        header.add(&header_rule);
        let scroll = ScrollBox::new(app)
            .direction(FlexDirection::Column)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, u32::from(HEADER_HEIGHT))
            .focusable(false);
        // Normal flow, so its explicit height gives the scroll box a content size;
        // the rows inside it are absolute.
        let canvas = View::new(app);
        scroll.add(&canvas);
        let add_panel = View::new(app)
            .column()
            .absolute()
            .width(28)
            .height(6)
            .padding_y(1)
            .bg(theme.surface)
            .border(BorderStyle::Rounded)
            .visible(false)
            .z_index(6);
        let ghost = Text::new(app, "").height(1).selectable(false).visible(false).z_index(7);
        root.add(&ghost);
        root.add(&header);
        let add_scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false).grow(1.0);
        let add_wheel = Rc::new(Cell::new(1));
        super::grid::attach_wheel_instant(&add_scroll, add_wheel);
        add_panel.add(&add_scroll);
        root.add(&scroll);
        root.add(&add_panel);
        theme_static(&root, theme);
        Self {
            root,
            header,
            title_row,
            toggle,
            close_root,
            close_icon,
            close_resting,
            close_hover,
            header_rule,
            surfaces,
            scroll,
            canvas,
            add_panel,
            add_scroll,
            add_slot: None,
            add_choices: Vec::new(),
            add_rows: Vec::new(),
            ghost,
            rows: Vec::new(),
            row_icons: Vec::new(),
            slot_plus: None,
            tab_roots,
            tab_texts,
            tab_paints,
            surface_roots,
            surface_texts,
            surface_paints,
            content_width: 60,
            content_height: 20,
            add_top: 0,
            signature: Vec::new(),
            positions: HashMap::new(),
            ui_style: UiStyle::Solid,
        }
    }

    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    /// Applies the live interface style to the Add panel.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
    }

    /// Shows or hides the page.
    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.root.visible(visible);
    }

    /// Applies the available content box in screen cells.
    pub(crate) fn apply_layout(&mut self, left: u16, top: u16, width: u16, height: u16) {
        self.content_width = width;
        self.content_height = height;
        self.root.position(Edge::Left, u32::from(left)).position(Edge::Top, u32::from(top)).width(width).height(height);
        let scroll_width = width.saturating_sub(SCROLLBAR);
        self.header.width(width);
        self.title_row.width(scroll_width);
        self.header_rule.set_text("─".repeat(usize::from(scroll_width)));
        self.scroll
            .position(Edge::Top, u32::from(HEADER_HEIGHT))
            .width(scroll_width)
            .height(height.saturating_sub(HEADER_HEIGHT));
        self.canvas.width(scroll_width);
    }

    /// Applies a new row viewport height without moving the page.
    pub(crate) fn set_height(&mut self, height: u16) {
        self.content_height = height;
        self.root.height(height);
        self.scroll.height(height.saturating_sub(HEADER_HEIGHT));
    }

    /// Rebuilds and paints the page.
    #[allow(clippy::too_many_arguments, reason = "one paint carries the page, document, theme, and sink")]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        page: &ContextPage,
        document: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
        focused: bool,
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
    ) {
        let surface = match self.ui_style {
            UiStyle::Solid => open(resolved.surface_raised),
            UiStyle::Outline => OpenColor::TRANSPARENT,
        };
        self.root.bg(surface);
        self.header.bg(surface);
        self.header_rule.fg(open(resolved.border_normal));
        let enabled = document.enabled();
        self.toggle.set_text(if enabled { "On" } else { "Off" });
        self.toggle.fg(open(if enabled { resolved.feedback_success } else { resolved.text_muted }));
        self.close_resting.set(surface);
        self.close_hover.set(open(resolved.surface_high));
        self.close_root.bg(surface);
        let _ = icons.present_semantic(
            &mut self.close_icon,
            IconSemanticRequest::new(
                CLOSE_ROLE,
                ICON_SLOT,
                icon_settings,
                resolved.text_muted,
                resolved.surface_raised,
                true,
            ),
        );
        let active_surface = open(resolved.accent);
        let hover_surface = open(resolved.surface_high);
        for (index, child) in self.tab_texts.iter().enumerate() {
            let active = ContextTab::ALL.get(index).is_some_and(|tab| *tab == page.tab());
            child.fg(open(if active { resolved.text_base.readable_on(resolved.accent) } else { resolved.text_muted }));
            let Some(root) = self.tab_roots.get(index) else {
                continue;
            };
            let Some(paint) = self.tab_paints.get(index) else {
                continue;
            };
            paint.active.set(active);
            paint.resting.set(surface);
            paint.active_fill.set(active_surface);
            paint.hover_fill.set(hover_surface);
            paint.apply(root);
        }
        self.surfaces.visible(page.tab() == ContextTab::Layout);
        let compact = self.content_width < 66;
        for (index, child) in self.surface_texts.iter().enumerate() {
            let active = MenuSurface::ALL.get(index).is_some_and(|surface| *surface == page.surface());
            let label = if compact {
                match MenuSurface::ALL.get(index) {
                    Some(MenuSurface::Files) => "Files",
                    Some(MenuSurface::Background) => "Bg",
                    Some(MenuSurface::Trash) => "Trash",
                    Some(MenuSurface::Sidebar) => "Side",
                    None => "",
                }
            } else {
                MenuSurface::ALL.get(index).map_or("", |surface| surface.label())
            };
            if child.text() != label {
                child.set_text(label.to_owned());
            }
            child.fg(open(if active { resolved.text_base.readable_on(resolved.accent) } else { resolved.text_muted }));
            let Some(root) = self.surface_roots.get(index) else {
                continue;
            };
            let Some(paint) = self.surface_paints.get(index) else {
                continue;
            };
            paint.active.set(active);
            paint.resting.set(surface);
            paint.active_fill.set(active_surface);
            paint.hover_fill.set(hover_surface);
            paint.apply(root);
        }
        let rows = page.rows(document);
        // Absolute rows contribute no flow height, so the canvas declares it.
        self.canvas.height(u16::try_from(rows.len()).unwrap_or(u16::MAX));
        let signature: Vec<String> = rows.iter().map(|row| row_signature(row, document, page)).collect();
        if signature != self.signature {
            let old = std::mem::take(&mut self.positions);
            self.signature = signature;
            self.rebuild(app, &rows, page, document, resolved, proxy, &old);
            for (index, row) in rows.iter().enumerate() {
                self.positions.insert(format!("{row:?}"), u16::try_from(index).unwrap_or(0));
            }
        }
        for (index, row) in rows.iter().enumerate() {
            let Some(root) = self.rows.get(index) else {
                continue;
            };
            let focused_row = focused && page.focus() == Some(*row);
            root.bg(if focused_row { open(resolved.surface_selected) } else { surface });
            if matches!(row, ContextRow::Slot(_))
                && let Some(plus) = &self.slot_plus
            {
                plus.fg(open(if page.insert_slot() == slot_of(row) { resolved.accent } else { resolved.text_muted }));
            }
            if let Some(Some((role, icon))) = self.row_icons.get_mut(index) {
                let tint = match row {
                    ContextRow::Entry { .. } if focused_row => resolved.text_selected,
                    ContextRow::Entry { .. } => resolved.text_base,
                    _ => resolved.text_muted,
                };
                let icon_bg = if focused_row { resolved.surface_selected } else { resolved.surface_raised };
                let _ = icons.present_semantic(
                    icon,
                    IconSemanticRequest::new(role, ICON_SLOT, icon_settings, tint, icon_bg, true),
                );
            }
        }
        self.sync_add(app, page, document, resolved, proxy);
        self.sync_ghost(page, document, resolved);
        self.scroll_to(page.focus(), &rows);
    }

    fn rebuild(
        &mut self,
        app: &App,
        rows: &[ContextRow],
        page: &ContextPage,
        document: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
        old_positions: &HashMap<String, u16>,
    ) {
        let proxy = proxy.clone();
        self.canvas.clear();
        self.rows.clear();
        self.row_icons.clear();
        self.slot_plus = None;
        // A padding on both sides, the state column, and the scrollbar stay clear.
        let row_width = self.content_width.saturating_sub(ROW_PADDING.saturating_mul(2) + STATE_WIDTH + SCROLLBAR + 1);
        let entry_count = rows.iter().filter(|row| matches!(row, ContextRow::Entry { .. })).count();
        let mut entry_position = 0_usize;
        let mut y = 0_u16;
        for row in rows {
            let root = View::new(app)
                .row()
                .absolute()
                .position(Edge::Left, 0u32)
                .position(Edge::Top, u32::from(y))
                .height(1)
                .width(row_width)
                .padding_x(ROW_PADDING)
                .gap(0)
                .align_items(Align::Center);
            if !matches!(
                row,
                ContextRow::GapBeforeAvailable | ContextRow::GapBeforeReset | ContextRow::GapBeforeResetAll
            ) {
                root.mouse_pointer(MousePointer::POINTER);
            }
            let mut row_icon: Option<(String, IconView)> = None;
            match row {
                ContextRow::Slot(slot) => {
                    let slot = *slot;
                    let plus = Text::new(app, "+").width(PLUS).selectable(false);
                    plus.fg(open(resolved.text_muted));
                    root.add(&plus);
                    self.slot_plus = Some(plus);
                    let label = Text::new(app, "──── Available ─────────────────")
                        .grow(1.0)
                        .truncate(true)
                        .selectable(false)
                        .fg(open(resolved.text_muted));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::OpenContextInsert(slot)));
                    });
                }
                ContextRow::Entry { index, entry } => {
                    let position = entry_position;
                    entry_position = entry_position.saturating_add(1);
                    let role = label_icon(*entry, document, page);
                    if !role.is_empty() {
                        let mut icon = IconView::new(app, HANDLE, 1);
                        icon.exempt_from_dim();
                        root.add(icon.slot());
                        row_icon = Some((role, icon));
                    }
                    root.add(&View::new(app).width(1).height(1));
                    let label = Text::new(app, label_of(*entry, document, page)).height(1).grow(1.0).selectable(false);
                    label.fg(open(resolved.text_base));
                    root.add(&label);
                    for (glyph, enabled, up) in [("↑", position > 0, true), ("↓", position + 1 < entry_count, false)]
                    {
                        let button = Text::new(app, glyph).width(1).selectable(false);
                        button.fg(open(if enabled { resolved.text_base } else { resolved.text_muted }));
                        if enabled {
                            button.mouse_pointer(MousePointer::POINTER);
                            let button_proxy = proxy.clone();
                            let index = *index;
                            button.on_click(move |cx, _| {
                                cx.stop_propagation();
                                let _ =
                                    button_proxy.send(RuntimeEvent::State(ShellEvent::MoveContextEntry { index, up }));
                            });
                        }
                        root.add(&button);
                    }
                    let remove = Text::new(app, "Remove").width(STATE_WIDTH).align(Alignment::Right).selectable(false);
                    remove.fg(open(resolved.feedback_warning));
                    root.add(&remove);
                    let index = *index;
                    // The label of a submenu opens it, so the state cell must
                    // carry its own remove action.
                    let remove_click = proxy.clone();
                    remove.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = remove_click.send(RuntimeEvent::State(ShellEvent::ToggleContextRow(index)));
                    });
                    let click = proxy.clone();
                    let submenu = match entry {
                        crate::config::MenuEntry::Submenu(id) => Some(*id),
                        _ => None,
                    };
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        if let Some(id) = submenu {
                            let _ = click.send(RuntimeEvent::State(ShellEvent::EnterContextSubmenu(id)));
                        } else {
                            let _ = click.send(RuntimeEvent::State(ShellEvent::ToggleContextRow(index)));
                        }
                    });
                }
                ContextRow::Available(choice) => {
                    let choice = *choice;
                    let role = icon_of(choice, document);
                    if !role.is_empty() {
                        let mut icon = IconView::new(app, HANDLE, 1);
                        icon.exempt_from_dim();
                        root.add(icon.slot());
                        row_icon = Some((role, icon));
                    }
                    root.add(&View::new(app).width(1).height(1));
                    let label = Text::new(app, label_of_choice(choice, document)).grow(1.0).selectable(false);
                    label.fg(open(resolved.text_muted));
                    root.add(&label);
                    root.add(&View::new(app).width(2).height(1));
                    let add = Text::new(app, "Add").width(STATE_WIDTH).align(Alignment::Right).selectable(false);
                    add.fg(open(resolved.feedback_success));
                    root.add(&add);
                    let enable = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ =
                            enable.send(RuntimeEvent::State(ShellEvent::InsertContext { slot: usize::MAX, choice }));
                    });
                }
                ContextRow::Insert(_)
                | ContextRow::GapBeforeAvailable
                | ContextRow::GapBeforeReset
                | ContextRow::GapBeforeResetAll => {}
                ContextRow::SubmenuLabel => {
                    let label = Text::new(app, format!("Name: {}▏", page.submenu_label(document).unwrap_or_default()))
                        .grow(1.0)
                        .selectable(false)
                        .fg(open(resolved.text_base));
                    root.add(&label);
                    let focus = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = focus
                            .send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(ContextRow::SubmenuLabel))));
                    });
                }
                ContextRow::Back => {
                    let label = Text::new(app, "← Back").selectable(false).fg(open(resolved.text_muted));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::LeaveContextSubmenu));
                    });
                }
                ContextRow::Reset => {
                    let label = Text::new(app, "Reset this menu").selectable(false).fg(open(resolved.text_base));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::ResetContextSurface));
                    });
                }
                ContextRow::Command(id) => {
                    let command = document.command(*id);
                    let label = Text::new(app, command.map_or("Missing command", |command| command.label.as_str()))
                        .grow(1.0)
                        .selectable(false)
                        .fg(open(resolved.text_base));
                    root.add(&label);
                    let surfaces = command.map_or(String::new(), |command| {
                        command.surfaces.iter().map(|surface| surface.label()).collect::<Vec<_>>().join(", ")
                    });
                    let state = Text::new(app, surfaces).width(18).align(Alignment::Right).selectable(false);
                    state.fg(open(resolved.text_muted));
                    root.add(&state);
                    let id = *id;
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::OpenCommandEditor(Some(id)));
                    });
                }
                ContextRow::NewCommand => {
                    let label = Text::new(app, "New command...").selectable(false).fg(open(resolved.text_base));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::OpenCommandEditor(None));
                    });
                }
                ContextRow::Extra(index) => {
                    let role = EXTRA_ICONS.get(usize::from(*index)).copied().unwrap_or("information");
                    let mut icon = IconView::new(app, HANDLE, 1);
                    icon.exempt_from_dim();
                    root.add(icon.slot());
                    row_icon = Some((role.to_owned(), icon));
                    root.add(&View::new(app).width(1).height(1));
                    let label = Text::new(app, EXTRA_LABELS.get(usize::from(*index)).copied().unwrap_or(""))
                        .grow(1.0)
                        .selectable(false);
                    label.fg(open(resolved.text_base));
                    root.add(&label);
                    let state = Text::new(app, extra_value(*index, document))
                        .align(Alignment::Right)
                        .width(8)
                        .selectable(false);
                    state.fg(open(resolved.text_muted));
                    root.add(&state);
                    let index = *index;
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::ToggleContextExtra(index)));
                    });
                }
                ContextRow::ResetAll => {
                    let label = Text::new(app, "Reset all menus...").selectable(false).fg(open(resolved.text_base));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::ResetContextAll));
                    });
                }
            }
            self.row_icons.push(row_icon);
            if let Some(old) = old_positions.get(&format!("{row:?}")).copied()
                && old != y
            {
                let target = y;
                let original = old;
                root.position(Edge::Top, u32::from(original));
                let moving = root.clone();
                let duration = u64::from(document.reorder_ms().max(1));
                if document.animate_reorder() {
                    // The callback receives the per-frame delta, so the
                    // running total decides when the move is complete. Summing
                    // deltas lets the animation finish and the ticker stop.
                    let mut total = std::time::Duration::ZERO;
                    app.animate(move |_, elapsed| {
                        total = total.saturating_add(elapsed);
                        let elapsed = u64::try_from(total.as_millis()).unwrap_or(u64::MAX);
                        if elapsed >= duration {
                            moving.position(Edge::Top, u32::from(target));
                            return false;
                        }
                        let progress =
                            f64::from(u32::try_from(elapsed).unwrap_or(u32::MAX)) / f64::from(duration as u32);
                        let start = f64::from(original);
                        let value = start + (f64::from(target) - start) * progress;
                        moving.position(Edge::Top, u32::try_from(value as u64).unwrap_or(0));
                        true
                    });
                } else {
                    root.position(Edge::Top, u32::from(target));
                }
            }
            self.canvas.add(&root);
            self.rows.push(root);
            y = y.saturating_add(1);
        }
    }

    fn sync_add(
        &mut self,
        app: &App,
        page: &ContextPage,
        document: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
    ) {
        let proxy = proxy.clone();
        let Some(slot) = page.insert_slot() else {
            self.add_panel.visible(false);
            self.add_slot = None;
            self.add_choices.clear();
            self.add_rows.clear();
            return;
        };
        self.add_panel.visible(true);
        let choices = page.insert_menu(document);
        let border = match self.ui_style {
            UiStyle::Solid => 0,
            UiStyle::Outline => 2,
        };
        let left = 0;
        let right = self.content_width.saturating_sub(ROW_PADDING + STATE_WIDTH + SCROLLBAR + 1);
        let width = right.saturating_sub(left).clamp(1, ADD_PANEL_WIDTH);
        let wanted = u16::try_from(choices.len()).unwrap_or(u16::MAX).saturating_add(border + 2);
        // Rows start below the tab strip, so the panel opens one row under the
        // slot in the row viewport, not over the header.
        let top = HEADER_HEIGHT
            .saturating_add(slot_row(page, document, slot))
            .saturating_add(1)
            .min(self.content_height.saturating_sub(wanted))
            .max(HEADER_HEIGHT);
        self.add_panel
            .position(Edge::Left, u32::from(left))
            .position(Edge::Top, u32::from(top))
            .width(width)
            .height(wanted.min(self.content_height.saturating_sub(top)))
            .border_sides(match self.ui_style {
                UiStyle::Solid => Sides::NONE,
                UiStyle::Outline => Sides::ALL,
            })
            .border_color(open(resolved.border_normal))
            .bg(open(resolved.surface_raised));
        self.add_top = top;
        // Focus changes must not remount the rows: a click sends its Down to
        // one generation and its Up to the next, so the row would never fire.
        if self.add_slot != Some(slot) || self.add_choices != choices {
            self.add_slot = Some(slot);
            self.add_choices.clone_from(&choices);
            self.add_rows.clear();
            self.add_scroll.clear();
            for choice in choices {
                let row = View::new(app).row().height(1).padding_x(1).mouse_pointer(MousePointer::POINTER);
                let label = Text::new(app, label_of_choice(choice, document)).selectable(false);
                label.fg(open(resolved.text_base));
                row.add(&label);
                let click = proxy.clone();
                row.on_click(move |cx, _| {
                    cx.stop_propagation();
                    let _ = click.send(RuntimeEvent::State(ShellEvent::InsertContext { slot, choice }));
                });
                let hover = proxy.clone();
                row.on_hover(move |_, hovered| {
                    if hovered {
                        let _ = hover
                            .send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(ContextRow::Insert(choice)))));
                    }
                });
                self.add_scroll.add(&row);
                self.add_rows.push(row);
            }
        }
        for (index, row) in self.add_rows.iter().enumerate() {
            let focused =
                self.add_choices.get(index).is_some_and(|choice| page.focus() == Some(ContextRow::Insert(*choice)));
            row.bg(open(if focused { resolved.surface_selected } else { resolved.surface_raised }));
        }
    }

    fn sync_ghost(&mut self, page: &ContextPage, document: &ContextMenuSettings, resolved: &ResolvedTheme) {
        let Some(slot) = page.insert_slot() else {
            self.ghost.visible(false);
            return;
        };
        let choice = match page.focus() {
            Some(ContextRow::Insert(choice) | ContextRow::Available(choice)) => Some(choice),
            _ => None,
        };
        let Some(choice) = choice else {
            self.ghost.visible(false);
            return;
        };
        self.ghost.visible(true);
        let mut top = HEADER_HEIGHT.saturating_add(slot_row(page, document, slot));
        if top >= self.add_top {
            top = self.add_top.saturating_sub(1);
        }
        top = top.max(HEADER_HEIGHT);
        self.ghost
            .position(Edge::Left, u32::from(ROW_PADDING))
            .position(Edge::Top, u32::from(top))
            .width(self.content_width.saturating_sub(ROW_PADDING + STATE_WIDTH + SCROLLBAR + 1))
            .bg(open(resolved.surface_high))
            .fg(open(resolved.text_base));
        self.ghost.set_text(format!("- - - {} - - -", label_of_choice(choice, document)));
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a scroll row is small and positive")]
    fn scroll_to(&self, focus: Option<ContextRow>, rows: &[ContextRow]) {
        let Some(focus) = focus else {
            return;
        };
        let Some(index) = rows.iter().position(|row| *row == focus) else {
            return;
        };
        let target = u16::try_from(index).unwrap_or(0);
        let viewport = self.content_height.saturating_sub(HEADER_HEIGHT);
        if target < u16::try_from(self.scroll.scroll_position().1 as u64).unwrap_or(0) {
            self.scroll.scroll_to(0.0, f64::from(target));
        } else if target >= u16::try_from(self.scroll.scroll_position().1 as u64).unwrap_or(0).saturating_add(viewport)
        {
            self.scroll.scroll_to(0.0, f64::from(target.saturating_sub(viewport).saturating_add(1)));
        }
    }
}

/// The Extras labels.
pub(crate) const EXTRA_LABELS: [&str; 9] = [
    "Enable right-click menus",
    "Show icons in menus",
    "Show shortcut hints",
    "Show target header",
    "Show \"Only this item\" row",
    "Show \"Customize this menu\" row",
    "Type-ahead",
    "Animate reordering",
    "Reorder length",
];

/// One semantic icon role for each Extras row.
const EXTRA_ICONS: [&str; 9] =
    ["check", "eye", "category-keys", "information", "mouse-pointer", "pencil", "search", "play", "clock"];

fn extra_value(index: u8, document: &ContextMenuSettings) -> String {
    let on = match index {
        0 => document.enabled(),
        1 => document.show_icons(),
        2 => document.show_shortcuts(),
        3 => document.show_header(),
        4 => document.show_only_this(),
        5 => document.show_customize_row(),
        6 => document.type_ahead(),
        7 => document.animate_reorder(),
        _ => return format!("{} ms", document.reorder_ms()),
    };
    if on { "On".to_owned() } else { "Off".to_owned() }
}

/// The rendered content identity of one row, so a document edit rebuilds it.
fn row_signature(row: &ContextRow, document: &ContextMenuSettings, page: &ContextPage) -> String {
    match row {
        ContextRow::Entry { entry, .. } => {
            format!("e:{}:{}", label_icon(*entry, document, page), label_of(*entry, document, page))
        }
        ContextRow::Available(choice) => format!("a:{}", label_of_choice(*choice, document)),
        ContextRow::Insert(choice) => format!("i:{}", label_of_choice(*choice, document)),
        ContextRow::Command(id) => {
            format!("c:{}", document.command(*id).map_or("", |command| command.label.as_str()))
        }
        ContextRow::Extra(index) => format!("x:{index}:{}", extra_value(*index, document)),
        ContextRow::SubmenuLabel => {
            format!("l:{}", page.submenu_label(document).unwrap_or_default())
        }
        other => format!("{other:?}"),
    }
}

fn slot_of(row: &ContextRow) -> Option<usize> {
    match row {
        ContextRow::Slot(slot) => Some(*slot),
        _ => None,
    }
}

/// The painted row index of the Available rule, which now sits below a gap.
fn slot_row(page: &ContextPage, document: &ContextMenuSettings, fallback: usize) -> u16 {
    let index = page.rows(document).iter().position(|row| matches!(row, ContextRow::Slot(_))).unwrap_or(fallback);
    u16::try_from(index).unwrap_or(u16::MAX)
}

fn label_of(entry: crate::config::MenuEntry, document: &ContextMenuSettings, page: &ContextPage) -> String {
    let _ = page;
    match entry {
        crate::config::MenuEntry::Action(crate::config::MenuCommand::Builtin(command)) => command.label().to_owned(),
        crate::config::MenuEntry::Action(crate::config::MenuCommand::Custom(id)) => {
            document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone())
        }
        crate::config::MenuEntry::Submenu(id) => {
            document.submenu(id).map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone())
        }
        crate::config::MenuEntry::Divider { .. } => "──────── Divider ────────".to_owned(),
        crate::config::MenuEntry::Blank { .. } => "Blank row".to_owned(),
    }
}

fn label_icon(entry: crate::config::MenuEntry, document: &ContextMenuSettings, _page: &ContextPage) -> String {
    match entry {
        crate::config::MenuEntry::Action(crate::config::MenuCommand::Builtin(command)) => command.icon().to_owned(),
        crate::config::MenuEntry::Action(crate::config::MenuCommand::Custom(id)) => document.command(id).map_or_else(
            || "executable-file".to_owned(),
            |command| crate::config::context_menu::catalog_role(&command.icon).to_owned(),
        ),
        crate::config::MenuEntry::Submenu(id) => document.submenu(id).map_or_else(
            || "folder".to_owned(),
            |submenu| crate::config::context_menu::catalog_role(&submenu.icon).to_owned(),
        ),
        crate::config::MenuEntry::Divider { .. } | crate::config::MenuEntry::Blank { .. } => String::new(),
    }
}

fn label_of_choice(choice: InsertChoice, document: &ContextMenuSettings) -> String {
    match choice {
        InsertChoice::Divider => "Divider".to_owned(),
        InsertChoice::Blank => "Blank row".to_owned(),
        InsertChoice::Submenu => "Submenu...".to_owned(),
        InsertChoice::CustomCommand => "Custom command...".to_owned(),
        InsertChoice::Builtin(command) => command.label().to_owned(),
        InsertChoice::Custom(id) => {
            document.command(id).map_or_else(|| "Command".to_owned(), |command| command.label.clone())
        }
        InsertChoice::SubmenuEntry(id) => {
            document.submenu(id).map_or_else(|| "Submenu".to_owned(), |submenu| submenu.label.clone())
        }
    }
}

fn icon_of(choice: InsertChoice, document: &ContextMenuSettings) -> String {
    match choice {
        InsertChoice::Builtin(command) => command.icon().to_owned(),
        InsertChoice::Custom(id) => document.command(id).map_or_else(
            || "executable-file".to_owned(),
            |command| crate::config::context_menu::catalog_role(&command.icon).to_owned(),
        ),
        InsertChoice::SubmenuEntry(id) => document.submenu(id).map_or_else(
            || "folder".to_owned(),
            |submenu| crate::config::context_menu::catalog_role(&submenu.icon).to_owned(),
        ),
        InsertChoice::Divider => "grip".to_owned(),
        InsertChoice::Blank | InsertChoice::Submenu | InsertChoice::CustomCommand => "plus".to_owned(),
    }
}

fn open(color: ThemeColor) -> OpenColor {
    super::theme_adapter::to_open_color(color)
}

fn theme_static(root: &View, theme: &Theme) {
    root.bg(theme.surface);
    root.width(Length::Percent(100.0));
}

/// The instruction line for the Layout tab.
#[must_use]
pub(crate) fn instruction() -> &'static str {
    "↑/↓ wheel · Space add/remove · ↑/↓ buttons move · Shift+↑/↓ move ::"
}

#[cfg(test)]
mod tests {
    use super::ContextSettingsView;
    use crate::config::context_menu::ContextMenuSettings;
    use crate::icons::IconSettings;
    use crate::shell::context_settings::ContextPage;
    use opentui::prelude::Container;
    use opentui::prelude::Theme;
    use opentui::testing::TestApp;

    #[test]
    fn the_page_paints_its_tabs() {
        let app = TestApp::new(120, 30);
        let proxy = app.proxy();
        let mut view = ContextSettingsView::new(&app, &proxy, &Theme::dark());

        app.root().add(view.root());
        view.apply_layout(24, 4, 80, 20);
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = crate::icons::runtime::IconRuntime::new();
        view.sync(&app, &page, &document, &resolved, &proxy, true, &mut icons, IconSettings::default());
        view.set_visible(true);
        let text = app.render().text();
        assert!(text.contains("Layout"), "{text}");
        assert!(text.contains("Commands"), "{text}");
    }
}
