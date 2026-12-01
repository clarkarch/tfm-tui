//! The right-click menu Settings page.
//!
//! Framework boundary for [`super::context_settings::ContextPage`]. The page
//! owns the projection; this view paints rows and forwards clicks, hover, drag,
//! and wheel events.
//!
//! ## Invariants
//!
//! - Rows are one cell high on an absolute canvas.
//! - The insert gutter is two cells wide and shows `+` on the hovered slot.
//! - The drag handle is two cells and starts a drag.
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
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::{Color as ThemeColor, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, FlexDirection, Length,
    MouseEventKind, MousePointer, ScrollBox, Sides, Text, Theme, View, Widget,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// The gutter width.
const GUTTER: u16 = 2;
/// The drag-handle width.
const HANDLE: u16 = 2;
/// The two-cell icon slot, matching the menu rows.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(HANDLE, 1);
/// One cell of padding on each row, matching the ordinary Settings rows.
const ROW_PADDING: u16 = 1;
/// The right state column, kept clear of the scrollbar.
const STATE_WIDTH: u16 = 4;
/// The reserved scrollbar column.
const SCROLLBAR: u16 = 1;
/// The widest the Add panel grows, so the state column stays visible.
const ADD_PANEL_WIDTH: u16 = 30;
/// The Settings header height: the tab and surface strip.
const HEADER_HEIGHT: u16 = 1;

/// The mounted page widgets.
pub(crate) struct ContextSettingsView {
    root: View,
    surfaces: View,
    scroll: ScrollBox,
    canvas: View,
    add_panel: View,
    add_scroll: ScrollBox,
    ghost: Text,
    rows: Vec<View>,
    row_icons: Vec<Option<(String, IconView)>>,
    gutters: Vec<Text>,
    tab_roots: Vec<View>,
    tab_texts: Vec<Text>,
    surface_texts: Vec<Text>,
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
        let tabs = View::new(app).row().width(Length::Percent(100.0)).height(1).gap(2).padding_x(1);
        let mut tab_texts = Vec::new();
        let mut tab_roots = Vec::new();
        for tab in ContextTab::ALL {
            let root = View::new(app).row().height(1).mouse_pointer(MousePointer::POINTER);
            let text = Text::new(app, tab.label()).height(1).selectable(false);
            let tab_proxy = proxy.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = tab_proxy.send(RuntimeEvent::State(ShellEvent::SetContextTab(tab)));
            });
            root.add(&text);
            tabs.add(&root);
            tab_texts.push(text);
            tab_roots.push(root);
        }
        let surfaces = View::new(app).row().height(1).gap(1).shrink(0.0);
        let mut surface_texts = Vec::new();
        for surface in MenuSurface::ALL {
            let text = Text::new(app, surface.label()).height(1).selectable(false).mouse_pointer(MousePointer::POINTER);
            let surface_proxy = proxy.clone();
            text.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = surface_proxy.send(RuntimeEvent::State(ShellEvent::SetContextSurface(surface)));
            });
            surfaces.add(&text);
            surface_texts.push(text);
        }
        tabs.add(&View::new(app).width(2).height(1));
        tabs.add(&surfaces);
        let scroll = ScrollBox::new(app).direction(FlexDirection::Column).grow(1.0).focusable(false);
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
        let add_scroll = ScrollBox::new(app).direction(FlexDirection::Column).focusable(false).grow(1.0);
        let add_wheel = Rc::new(Cell::new(1));
        super::grid::attach_wheel_instant(&add_scroll, add_wheel);
        add_panel.add(&add_scroll);
        root.add(&tabs);
        root.add(&scroll);
        root.add(&add_panel);
        theme_static(&root, theme);
        Self {
            root,
            surfaces,
            scroll,
            canvas,
            add_panel,
            add_scroll,
            ghost,
            rows: Vec::new(),
            row_icons: Vec::new(),
            gutters: Vec::new(),
            tab_roots,
            tab_texts,
            surface_texts,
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
        self.scroll.width(scroll_width).height(height.saturating_sub(HEADER_HEIGHT));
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
        self.root.bg(open(resolved.surface_base));
        let hover_surface = open(resolved.surface_high);
        let resting_surface = open(resolved.surface_base);
        for (index, child) in self.tab_texts.iter().enumerate() {
            let active = ContextTab::ALL.get(index).is_some_and(|tab| *tab == page.tab());
            child.fg(open(if active { resolved.text_base.readable_on(resolved.accent) } else { resolved.text_muted }));
            let Some(root) = self.tab_roots.get(index) else {
                continue;
            };
            let active_surface = open(resolved.accent);
            root.bg(if active { active_surface } else { resting_surface });
            let hovered_root = root.clone();
            let surface = hover_surface;
            let resting = resting_surface;
            root.on_hover(move |_, hovered| {
                hovered_root.bg(if hovered {
                    surface
                } else if active {
                    active_surface
                } else {
                    resting
                });
            });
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
            child.fg(open(if active { resolved.text_base } else { resolved.text_muted }));
        }
        let rows = page.rows(document);
        // Absolute rows contribute no flow height, so the canvas declares it.
        self.canvas.height(u16::try_from(rows.len()).unwrap_or(u16::MAX));
        let signature: Vec<String> = rows.iter().map(|row| row_signature(row, document, page)).collect();
        // Rebuilding mid-drag would drop the pressed row and with it the captured
        // pointer. The drop slot is previewed by the ghost instead.
        if signature != self.signature && page.drag().is_none() {
            let old = std::mem::take(&mut self.positions);
            self.signature = signature;
            self.rebuild(app, &rows, page, document, resolved, proxy, icons, &old);
            for (index, row) in rows.iter().enumerate() {
                self.positions.insert(format!("{row:?}"), u16::try_from(index).unwrap_or(0));
            }
        }
        let mut y = 0_u16;
        for (index, row) in rows.iter().enumerate() {
            let Some(root) = self.rows.get(index) else {
                continue;
            };
            let focused_row = focused && page.focus() == Some(*row);
            let bg = if focused_row { resolved.surface_selected } else { resolved.surface_base };
            root.bg(open(bg));
            if let Some(gutter) = self.gutters.get(index) {
                gutter.fg(open(if page.insert_slot() == slot_of(row) { resolved.accent } else { resolved.text_muted }));
            }
            if let Some(Some((role, icon))) = self.row_icons.get_mut(index) {
                let tint = match row {
                    ContextRow::Entry { .. } if focused_row => resolved.text_selected,
                    ContextRow::Entry { .. } => resolved.text_base,
                    _ => resolved.text_muted,
                };
                let _ = icons
                    .present_semantic(icon, IconSemanticRequest::new(role, ICON_SLOT, icon_settings, tint, bg, true));
            }
            y = y.saturating_add(1);
        }
        self.sync_add(app, page, document, resolved, proxy);
        self.sync_ghost(page, document, resolved);
        self.scroll_to(page.focus(), &rows);
        let _ = y;
    }

    fn rebuild(
        &mut self,
        app: &App,
        rows: &[ContextRow],
        page: &ContextPage,
        document: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
        icons: &mut IconRuntime,
        old_positions: &HashMap<String, u16>,
    ) {
        let proxy = proxy.clone();
        self.canvas.clear();
        self.rows.clear();
        self.row_icons.clear();
        self.gutters.clear();
        // A padding on both sides, the state column, and the scrollbar stay clear.
        let row_width = self.content_width.saturating_sub(ROW_PADDING.saturating_mul(2) + STATE_WIDTH + SCROLLBAR + 1);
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
                .align_items(Align::Center)
                .mouse_pointer(MousePointer::POINTER);
            let mut row_icon: Option<(String, IconView)> = None;
            let gutter =
                Text::new(app, if matches!(row, ContextRow::Slot(_) | ContextRow::Entry { .. }) { "+" } else { "" })
                    .width(GUTTER)
                    .selectable(false);
            gutter.fg(open(resolved.text_muted));
            root.add(&gutter);
            self.gutters.push(gutter.clone());
            match row {
                ContextRow::Slot(slot) => {
                    let slot = *slot;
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
                    let slot = *index;
                    let gutter_click = proxy.clone();
                    gutter.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = gutter_click.send(RuntimeEvent::State(ShellEvent::OpenContextInsert(slot)));
                    });
                    let mut handle = IconView::new(app, HANDLE, 1);
                    let request = IconSemanticRequest::new(
                        crate::icons::catalog::GRIP_ROLE,
                        ICON_SLOT,
                        IconSettings::default(),
                        resolved.text_muted,
                        resolved.surface_base,
                        true,
                    );
                    let _ = icons.present_semantic(&mut handle, request);
                    root.add(handle.slot());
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
                    let on = Text::new(app, "On").width(STATE_WIDTH).align(Alignment::Right).selectable(false);
                    on.fg(open(resolved.feedback_success));
                    root.add(&on);
                    let index = *index;
                    let suppress = Rc::new(Cell::new(false));
                    let click_suppress = suppress.clone();
                    let click = proxy.clone();
                    let submenu = match entry {
                        crate::config::MenuEntry::Submenu(id) => Some(*id),
                        _ => None,
                    };
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        if click_suppress.replace(false) {
                            return;
                        }
                        if let Some(id) = submenu {
                            let _ = click.send(RuntimeEvent::State(ShellEvent::EnterContextSubmenu(id)));
                        } else {
                            let _ = click.send(RuntimeEvent::State(ShellEvent::ToggleContextRow(index)));
                        }
                    });
                    let down = proxy.clone();
                    let origin = Rc::new(Cell::new(0_u16));
                    let moved = Rc::new(Cell::new(false));
                    let down_origin = origin.clone();
                    let down_moved = moved.clone();
                    let drag_suppress = suppress.clone();
                    let auto_scroll = self.scroll.clone();
                    let drag_height = self.content_height;
                    root.on_mouse(move |cx, event| match event.kind {
                        MouseEventKind::Down(_) => {
                            cx.stop_propagation();
                            down_origin.set(event.y);
                            down_moved.set(false);
                            let _ = down.send(RuntimeEvent::State(ShellEvent::DragContextStart(index)));
                        }
                        MouseEventKind::Drag(_) => {
                            cx.stop_propagation();
                            let delta = i32::from(event.y).saturating_sub(i32::from(down_origin.get()));
                            if delta.abs() >= 1 {
                                down_moved.set(true);
                                let slot = i32::try_from(index).unwrap_or(0) + delta;
                                let _ = down.send(RuntimeEvent::State(ShellEvent::DragContextTo(
                                    usize::try_from(slot.max(0)).unwrap_or(0),
                                )));
                            }
                            let (_, y) = auto_scroll.scroll_position();
                            if event.y + 2 >= drag_height {
                                auto_scroll.scroll_by(0.0, 1.0);
                            } else if event.y <= 1 {
                                let _ = y;
                                auto_scroll.scroll_by(0.0, -1.0);
                            }
                        }
                        MouseEventKind::Up(_) => {
                            cx.stop_propagation();
                            if down_moved.get() {
                                drag_suppress.set(true);
                                let _ = down.send(RuntimeEvent::State(ShellEvent::DragContextDrop));
                            } else {
                                let _ = down.send(RuntimeEvent::State(ShellEvent::DragContextCancel));
                            }
                        }
                        _ => {}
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
                    let off = Text::new(app, "Off").width(STATE_WIDTH).align(Alignment::Right).selectable(false);
                    off.fg(open(resolved.text_muted));
                    root.add(&off);
                    let enable = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ =
                            enable.send(RuntimeEvent::State(ShellEvent::InsertContext { slot: usize::MAX, choice }));
                    });
                    let down = proxy.clone();
                    root.on_mouse(move |cx, event| {
                        if matches!(event.kind, MouseEventKind::Down(_)) {
                            cx.stop_propagation();
                            let _ = down.send(RuntimeEvent::State(ShellEvent::DragContextStartAvailable(choice)));
                        }
                    });
                }
                ContextRow::Insert(_) => {}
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
                    let label = Text::new(app, "Reset this menu").selectable(false).fg(open(resolved.text_muted));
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
                    let label = Text::new(app, "Reset all menus...").selectable(false).fg(open(resolved.text_muted));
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
                    app.animate(move |_, elapsed| {
                        let elapsed = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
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
            return;
        };
        self.add_panel.visible(true);
        let choices = page.insert_menu(document);
        let border = match self.ui_style {
            UiStyle::Solid => 0,
            UiStyle::Outline => 2,
        };
        let left = ROW_PADDING;
        let right = self.content_width.saturating_sub(ROW_PADDING + STATE_WIDTH + SCROLLBAR + 1);
        let width = right.saturating_sub(left).clamp(1, ADD_PANEL_WIDTH);
        let wanted = u16::try_from(choices.len()).unwrap_or(u16::MAX).saturating_add(border + 2);
        let top = u16::try_from(slot).unwrap_or(0).saturating_add(1).min(self.content_height.saturating_sub(wanted));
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
        self.add_scroll.clear();
        for choice in choices {
            let focused = page.focus() == Some(ContextRow::Insert(choice));
            let row = View::new(app)
                .row()
                .height(1)
                .padding_x(1)
                .bg(open(if focused { resolved.surface_selected } else { resolved.surface_raised }))
                .mouse_pointer(MousePointer::POINTER);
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
                    let _ =
                        hover.send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(ContextRow::Insert(choice)))));
                }
            });
            self.add_scroll.add(&row);
        }
    }

    fn sync_ghost(&mut self, page: &ContextPage, document: &ContextMenuSettings, resolved: &ResolvedTheme) {
        if let Some(drag) = page.drag() {
            let label = match drag.source {
                super::context_settings::DragSource::Entry(index) => page
                    .rows(document)
                    .into_iter()
                    .find_map(|row| match row {
                        ContextRow::Entry { index: candidate, entry } if candidate == index => Some(entry),
                        _ => None,
                    })
                    .map_or_else(String::new, |entry| label_of(entry, document, page)),
                super::context_settings::DragSource::Available(choice) => label_of_choice(choice, document),
            };
            self.ghost
                .visible(true)
                .position(Edge::Left, u32::from(GUTTER + 2))
                .position(Edge::Top, u32::from(u16::try_from(drag.slot).unwrap_or(0)))
                .width(self.content_width.saturating_sub(GUTTER + 4))
                .bg(open(resolved.surface_high))
                .fg(open(resolved.text_base));
            self.ghost.set_text(format!("- - - {label} - - -"));
            return;
        }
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
        let mut top = u16::try_from(slot).unwrap_or(0);
        if top >= self.add_top {
            top = self.add_top.saturating_sub(1);
        }
        self.ghost
            .position(Edge::Left, u32::from(GUTTER + 2))
            .position(Edge::Top, u32::from(top))
            .width(self.content_width.saturating_sub(GUTTER + 4))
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
        let viewport = self.content_height.saturating_sub(2);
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
    "↑/↓ wheel · Space · Shift+↑/↓ move · drag ::"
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
