//! The right-click menu Settings page.
//!
//! Framework boundary for [`super::context_settings::ContextPage`]. The page
//! owns the projection; this view paints rows and forwards clicks, hover, and
//! wheel events.
//!
//! ## Invariants
//!
//! - Rows are one cell high on an absolute canvas below the header box.
//! - The header is a tab strip, an optional surface strip, and a bottom rule;
//!   Extras drops the surface strip and shortens the box by one row.
//! - The Reset row sits in its own gap-separated section below the
//!   reorderable entry block.
//! - The panel's own close button is the only close control; the page header
//!   carries no second one.
//! - Rows carry no icon gutter; the label starts at the page padding, like the
//!   ordinary Settings rows.
//! - Enabled rows carry `↑` and `↓` one-cell buttons after the label, directly
//!   left of the Remove cell.
//! - The Available section and the entry block both start with a muted title;
//!   neither title is clickable.
//! - Available rows reserve the same two columns before Add; custom command
//!   rows put an Edit cell there instead.
//! - Extras rows put muted `‹ On/Off ›` around every switch, like the Settings
//!   value chevrons.
//! - Gap rows are blank separators and never take focus.
//! - The instruction slot replaces the ordinary scroll hint on Layout.
//! - An Add panel paints its ghost at the hovered slot.
//! - The page has no Settings search field; typed text filters in place.

// The view is one large paint pass over absolute rows, and its scroll math
// converts small positive values.
#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the view is one large paint pass and its scroll math converts small positive values"
)]

use super::context_settings::{ContextPage, ContextRow, ContextTab, InsertChoice, label_of_choice};
use super::runtime::RuntimeEvent;
use super::state::ShellEvent;
use crate::config::UiStyle;
use crate::config::context_menu::{ContextMenuSettings, MenuSurface};
use crate::theme::{Color as ThemeColor, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, FlexDirection, Justify, Length,
    MousePointer, ScrollBox, Sides, Text, Theme, View, Widget,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// One cell of left padding on each row, matching the ordinary Settings rows.
const ROW_PADDING: u16 = 1;
/// Extra room on the right so action cells clear the scrollbar.
const RIGHT_PADDING: u16 = 4;
/// The two-cell chevron cell, matching the ordinary Settings rows.
const CHEVRON_WIDTH: u16 = 2;
/// The right action column: Remove on entries, Add on available rows.
const ACTION_WIDTH: u16 = 7;
/// The centered switch value column, matching the ordinary Settings rows.
const VALUE_WIDTH: u16 = 16;
/// The reserved scrollbar column.
const SCROLLBAR: u16 = 1;
/// The widest the Add panel grows.
const ADD_PANEL_WIDTH: u16 = 30;
/// The Settings header height: the tab strip, the surface strip, and its rule.
const HEADER_HEIGHT: u16 = 3;

/// The recolorable pieces of one Extras row.
struct ExtraParts {
    label: Text,
    left: Text,
    value: Text,
    right: Text,
}

/// The mounted page widgets.
pub(crate) struct ContextSettingsView {
    root: View,
    header: View,
    tabs: View,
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
    extra_parts: Vec<Option<ExtraParts>>,
    tab_texts: Vec<Text>,
    surface_texts: Vec<Text>,
    content_width: u16,
    content_height: u16,
    header_height: u16,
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
        let tabs =
            View::new(app).row().width(Length::Percent(100.0)).height(1).gap(2).padding_x(1).align_items(Align::Center);
        let mut tab_texts = Vec::new();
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
        }
        tabs.add(&View::new(app).grow(1.0));
        let surfaces = View::new(app).row().width(Length::Percent(100.0)).height(1).gap(1).padding_x(1).shrink(0.0);
        let mut surface_texts = Vec::new();
        for surface in MenuSurface::ALL {
            let root = View::new(app).row().height(1).mouse_pointer(MousePointer::POINTER);
            let text = Text::new(app, surface.label()).height(1).selectable(false);
            let surface_proxy = proxy.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = surface_proxy.send(RuntimeEvent::State(ShellEvent::SetContextSurface(surface)));
            });
            root.add(&text);
            surfaces.add(&root);
            surface_texts.push(text);
        }
        let header_rule = Text::new(app, "").height(1).selectable(false);
        header.add(&tabs);
        header.add(&surfaces);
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
            tabs,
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
            extra_parts: Vec::new(),
            tab_texts,
            surface_texts,
            content_width: 60,
            content_height: 20,
            header_height: HEADER_HEIGHT,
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

    /// Recolors both scrollbars after a theme change.
    ///
    /// The framework leaves an existing slider on the colors it was built
    /// with, so they have to be pushed again like the file views and sidebar.
    pub(crate) fn apply_theme(&self, theme: &Theme) {
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
        self.add_scroll.scrollbar_colors(theme.thumb, theme.track);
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
        self.header.width(width).height(self.header_height);
        self.tabs.width(scroll_width);
        self.surfaces.width(scroll_width);
        self.header_rule.set_text("─".repeat(usize::from(scroll_width)));
        self.scroll
            .position(Edge::Top, u32::from(self.header_height))
            .width(scroll_width)
            .height(height.saturating_sub(self.header_height));
        self.canvas.width(scroll_width);
    }

    /// Applies a new row viewport height without moving the page.
    pub(crate) fn set_height(&mut self, height: u16) {
        self.content_height = height;
        self.root.height(height);
        self.scroll.height(height.saturating_sub(self.header_height));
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
    ) {
        // The page is part of the floating menu panel, so it keeps the raised
        // fill in both styles. Outline only adds the panel border.
        let surface = open(resolved.surface_raised);
        // Extras has no surface strip, so its header is one row shorter.
        let header_height =
            if page.tab() == ContextTab::Layout { HEADER_HEIGHT } else { HEADER_HEIGHT.saturating_sub(1) };
        if header_height != self.header_height {
            self.header_height = header_height;
            self.header.height(header_height);
            self.scroll
                .position(Edge::Top, u32::from(header_height))
                .height(self.content_height.saturating_sub(header_height));
        }
        self.root.bg(surface);
        self.header.bg(surface);
        self.header_rule.fg(open(resolved.border_normal));
        let active_text = open(resolved.text_base);
        let resting_text = open(resolved.text_muted);
        for (index, child) in self.tab_texts.iter().enumerate() {
            let active = ContextTab::ALL.get(index).is_some_and(|tab| *tab == page.tab());
            child.fg(if active { active_text } else { resting_text });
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
            child.fg(if active { active_text } else { resting_text });
        }
        let rows = page.rows(document);
        // Absolute rows contribute no flow height, so the canvas declares it.
        self.canvas.height(u16::try_from(rows.len()).unwrap_or(u16::MAX));
        let mut signature: Vec<String> = rows.iter().map(|row| row_signature(row, document, page)).collect();
        signature.push(format!("w:{}", self.content_width));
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
            root.bg(if focused_row { open(resolved.surface_selected) } else { OpenColor::TRANSPARENT });
            if let Some(parts) = self.extra_parts.get(index).and_then(Option::as_ref) {
                let (text, muted) = if focused_row {
                    (open(resolved.text_selected), open(resolved.text_selected))
                } else {
                    (open(resolved.text_base), open(resolved.text_muted))
                };
                parts.label.fg(text);
                parts.left.fg(muted);
                parts.value.fg(muted);
                parts.right.fg(muted);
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
        self.extra_parts.clear();
        // One scrollbar column stays clear; the row padding is inside the width.
        let row_width = self.content_width.saturating_sub(SCROLLBAR);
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
                .padding_edge(Edge::Left, ROW_PADDING)
                .padding_edge(Edge::Right, RIGHT_PADDING)
                .gap(0)
                .align_items(Align::Center);
            if !matches!(
                row,
                ContextRow::Slot(_)
                    | ContextRow::ReorderTitle
                    | ContextRow::GapBeforeAvailable
                    | ContextRow::GapBeforeReset
                    | ContextRow::GapBeforeResetAll
            ) {
                root.mouse_pointer(MousePointer::POINTER);
            }
            let mut extra_parts = None;
            match row {
                ContextRow::Slot(slot) => {
                    let label = Text::new(app, page.slot_title(*slot, document))
                        .grow(1.0)
                        .truncate(true)
                        .selectable(false)
                        .fg(open(resolved.text_sidebar_muted));
                    root.add(&label);
                }
                ContextRow::ReorderTitle => {
                    let label = if page.submenu().is_some() { "Submenu" } else { "Right-click menu" };
                    let text = Text::new(app, label)
                        .grow(1.0)
                        .truncate(true)
                        .selectable(false)
                        .fg(open(resolved.text_sidebar_muted));
                    root.add(&text);
                }
                ContextRow::Entry { index, entry } => {
                    let position = entry_position;
                    entry_position = entry_position.saturating_add(1);
                    let index = *index;
                    let label = Text::new(app, label_of(*entry, document)).height(1).grow(1.0).selectable(false);
                    label.fg(open(resolved.text_base));
                    root.add(&label);
                    for (glyph, enabled, up) in [("↑", position > 0, true), ("↓", position + 1 < entry_count, false)]
                    {
                        let button = Text::new(app, glyph).width(1).selectable(false);
                        button.fg(open(if enabled { resolved.text_base } else { resolved.text_muted }));
                        if enabled {
                            button.mouse_pointer(MousePointer::POINTER);
                            let button_proxy = proxy.clone();
                            button.on_click(move |cx, _| {
                                cx.stop_propagation();
                                let _ =
                                    button_proxy.send(RuntimeEvent::State(ShellEvent::MoveContextEntry { index, up }));
                            });
                        }
                        root.add(&button);
                    }
                    let remove = Text::new(app, "Remove").width(ACTION_WIDTH).align(Alignment::Right).selectable(false);
                    remove.fg(open(resolved.feedback_warning));
                    root.add(&remove);
                    // The label of a submenu opens it, so the action cell must
                    // carry its own remove action.
                    let remove_click = proxy.clone();
                    remove.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = remove_click.send(RuntimeEvent::State(ShellEvent::ToggleContextRow(index)));
                    });
                    let click = proxy.clone();
                    let focused = ContextRow::Entry { index, entry: *entry };
                    let submenu = match entry {
                        crate::config::MenuEntry::Submenu(id) => Some(*id),
                        _ => None,
                    };
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(focused))));
                        if let Some(id) = submenu {
                            let _ = click.send(RuntimeEvent::State(ShellEvent::EnterContextSubmenu(id)));
                        } else {
                            let _ = click.send(RuntimeEvent::State(ShellEvent::ToggleContextRow(index)));
                        }
                    });
                }
                ContextRow::Available(choice) => {
                    let choice = *choice;
                    let label = Text::new(app, label_of_choice(choice, document)).grow(1.0).selectable(false);
                    label.fg(open(resolved.text_muted));
                    root.add(&label);
                    // A custom command has two actions: the row adds it, the
                    // edit cell opens the same editor the old tab used.
                    let edit = match choice {
                        InsertChoice::Custom(id) => Some(id),
                        _ => None,
                    };
                    if let Some(id) = edit {
                        let edit_cell = Text::new(app, "Edit")
                            .width(5)
                            .align(Alignment::Right)
                            .selectable(false)
                            .mouse_pointer(MousePointer::POINTER);
                        edit_cell.fg(open(resolved.text_muted));
                        root.add(&edit_cell);
                        let edit_click = proxy.clone();
                        edit_cell.on_click(move |cx, _| {
                            cx.stop_propagation();
                            let _ = edit_click.send(RuntimeEvent::OpenCommandEditor(Some(id)));
                        });
                    } else {
                        root.add(&View::new(app).width(CHEVRON_WIDTH).height(1));
                    }
                    let add = Text::new(app, "Add").width(ACTION_WIDTH).align(Alignment::Right).selectable(false);
                    add.fg(open(resolved.feedback_success));
                    root.add(&add);
                    let enable = proxy.clone();
                    let focused = ContextRow::Available(choice);
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = enable.send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(focused))));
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
                    let label = Text::new(app, "Reset This Menu").selectable(false).fg(open(resolved.text_base));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::ResetContextSurface));
                    });
                }
                ContextRow::Extra(index) => {
                    let index = *index;
                    let label = Text::new(app, EXTRA_LABELS.get(usize::from(index)).copied().unwrap_or(""))
                        .grow(1.0)
                        .selectable(false);
                    label.fg(open(resolved.text_base));
                    root.add(&label);
                    let left = Text::new(app, "‹").selectable(false).fg(open(resolved.text_muted));
                    let left_cell = View::new(app)
                        .row()
                        .width(CHEVRON_WIDTH)
                        .height(1)
                        .justify(Justify::Center)
                        .mouse_pointer(MousePointer::POINTER)
                        .child(&left);
                    let left_click = proxy.clone();
                    left_cell.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ =
                            left_click.send(RuntimeEvent::State(ShellEvent::AdjustContextExtra { index, up: false }));
                    });
                    root.add(&left_cell);
                    let value = Text::new(app, extra_value(index, document))
                        .align(Alignment::Center)
                        .width(VALUE_WIDTH)
                        .selectable(false)
                        .fg(open(resolved.text_muted))
                        .mouse_pointer(MousePointer::POINTER);
                    let value_click = proxy.clone();
                    let focused = ContextRow::Extra(index);
                    value.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = value_click.send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(focused))));
                        let _ = value_click.send(RuntimeEvent::State(ShellEvent::ToggleContextExtra(index)));
                    });
                    root.add(&value);
                    let right = Text::new(app, "›").selectable(false).fg(open(resolved.text_muted));
                    let right_cell = View::new(app)
                        .row()
                        .width(CHEVRON_WIDTH)
                        .height(1)
                        .justify(Justify::Center)
                        .mouse_pointer(MousePointer::POINTER)
                        .child(&right);
                    let right_click = proxy.clone();
                    right_cell.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ =
                            right_click.send(RuntimeEvent::State(ShellEvent::AdjustContextExtra { index, up: true }));
                    });
                    root.add(&right_cell);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::FocusContextRow(Some(focused))));
                    });
                    extra_parts = Some(ExtraParts { label, left, value, right });
                }
                ContextRow::ResetAll => {
                    let label = Text::new(app, "Reset All Menus…").selectable(false).fg(open(resolved.text_base));
                    root.add(&label);
                    let click = proxy.clone();
                    root.on_click(move |cx, _| {
                        cx.stop_propagation();
                        let _ = click.send(RuntimeEvent::State(ShellEvent::ResetContextAll));
                    });
                }
            }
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
            self.extra_parts.push(extra_parts);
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
        let left = ROW_PADDING;
        let right = self.content_width.saturating_sub(ROW_PADDING + RIGHT_PADDING + SCROLLBAR);
        let width = right.saturating_sub(left).clamp(1, ADD_PANEL_WIDTH);
        // The panel never eats the whole viewport: half of it stays list so the
        // row the slot sits in stays readable.
        let wanted = u16::try_from(choices.len())
            .unwrap_or(u16::MAX)
            .saturating_add(border + 2)
            .min((self.content_height / 2).max(8));
        // Rows start below the tab strip, so the panel opens one row under the
        // slot in the row viewport, not over the header. The slot row is a
        // content row, so subtract the scroll offset before placing it.
        let scroll = u16::try_from(self.scroll.scroll_position().1 as u64).unwrap_or(0);
        let top = self
            .header_height
            .saturating_add(slot_row(page, document, slot).saturating_sub(scroll))
            .saturating_add(1)
            .min(self.content_height.saturating_sub(wanted))
            .max(self.header_height);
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
            // The repeatable structural rows sit last; open on them so they are
            // reachable without scrolling past every command.
            self.add_scroll.scroll_to(0.0, f64::from(u16::try_from(self.add_rows.len()).unwrap_or(u16::MAX)));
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
        let scroll = u16::try_from(self.scroll.scroll_position().1 as u64).unwrap_or(0);
        let mut top = self.header_height.saturating_add(slot_row(page, document, slot).saturating_sub(scroll));
        if top >= self.add_top {
            top = self.add_top.saturating_sub(1);
        }
        top = top.max(self.header_height);
        self.ghost
            .position(Edge::Left, u32::from(ROW_PADDING))
            .position(Edge::Top, u32::from(top))
            .width(self.content_width.saturating_sub(ROW_PADDING + RIGHT_PADDING + SCROLLBAR))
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
        let viewport = self.content_height.saturating_sub(self.header_height);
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
    "Show icons",
    "Show shortcut hints",
    "Count items in labels",
    "Show item header",
    "Show Customize row",
    "Filter as you type",
    "Animate menu changes",
    "Animation length",
];

fn extra_value(index: u8, document: &ContextMenuSettings) -> String {
    let on = match index {
        0 => document.enabled(),
        1 => document.show_icons(),
        2 => document.show_shortcuts(),
        3 => document.label_counts(),
        4 => document.show_header(),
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
        ContextRow::Entry { entry, .. } => format!("e:{}", label_of(*entry, document)),
        ContextRow::Available(choice) => format!("a:{}", label_of_choice(*choice, document)),
        ContextRow::Insert(choice) => format!("i:{}", label_of_choice(*choice, document)),
        ContextRow::Extra(index) => format!("x:{index}:{}", extra_value(*index, document)),
        ContextRow::SubmenuLabel => {
            format!("l:{}", page.submenu_label(document).unwrap_or_default())
        }
        other => format!("{other:?}"),
    }
}

/// The painted row index of one insertion slot. The open Add panel projects
/// its own slot row, so the panel and its ghost anchor there instead of the
/// Available title.
fn slot_row(page: &ContextPage, document: &ContextMenuSettings, slot: usize) -> u16 {
    let index = page.rows(document).iter().position(|row| *row == ContextRow::Slot(slot)).unwrap_or(slot);
    u16::try_from(index).unwrap_or(u16::MAX)
}

fn label_of(entry: crate::config::MenuEntry, document: &ContextMenuSettings) -> String {
    super::context_settings::label_of(entry, document, DIVIDER_LABEL)
}

/// How the page paints a divider row between entry labels.
const DIVIDER_LABEL: &str = "──────── Divider ────────";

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
    "Wheel or ↑/↓ moves · Space adds or removes · ↑/↓ buttons reorder · Shift+↑/↓ moves"
}

#[cfg(test)]
mod tests {
    use super::ContextSettingsView;
    use crate::config::context_menu::ContextMenuSettings;
    use crate::shell::context_settings::ContextPage;
    use opentui::prelude::Container;
    use opentui::prelude::Theme;
    use opentui::testing::TestApp;
    use opentui::widget::Widget;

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
        view.sync(&app, &page, &document, &resolved, &proxy, true);
        view.set_visible(true);
        let text = app.render().text();
        assert!(text.contains("Layout"), "{text}");
        assert!(text.contains("Extras"), "{text}");
    }

    #[test]
    fn the_add_panel_anchors_at_a_middle_insert_slot() {
        let app = TestApp::new(120, 30);
        let proxy = app.proxy();
        let mut view = ContextSettingsView::new(&app, &proxy, &Theme::dark());
        app.root().add(view.root());
        view.apply_layout(24, 4, 80, 20);
        let mut page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let length = document.layout().surface(crate::config::context_menu::MenuSurface::Files).len();
        page.open_insert(2, length);
        page.focus_insert(&document, true);
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        view.sync(&app, &page, &document, &resolved, &proxy, true);
        app.render();
        // Reorder title, two entries, then the real slot row, then the panel's
        // one-row gap below it.
        let slot_row = 3;
        let expected = view.header_height.saturating_add(slot_row).saturating_add(1);
        assert_eq!(view.add_top, expected, "the Add panel opens under the real slot");
        assert!(
            view.ghost.rect().top < f32::from(expected),
            "the ghost stays above the panel: {} vs {expected}",
            view.ghost.rect().top
        );
    }

    #[test]
    fn widening_the_page_rewidths_the_rows() {
        let app = TestApp::new(140, 40);
        let proxy = app.proxy();
        let mut view = ContextSettingsView::new(&app, &proxy, &Theme::dark());
        app.root().add(view.root());
        view.set_visible(true);
        let page = ContextPage::new();
        let document = ContextMenuSettings::default();
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        view.apply_layout(24, 4, 60, 30);
        view.sync(&app, &page, &document, &resolved, &proxy, true);
        app.render();
        let narrow = view.rows.first().map_or(0.0, |row| row.rect().width);
        view.apply_layout(24, 4, 100, 30);
        view.sync(&app, &page, &document, &resolved, &proxy, true);
        app.render();
        let wide = view.rows.first().map_or(0.0, |row| row.rect().width);
        assert!(wide > narrow, "the rows follow the wider content box: {narrow} then {wide}");
        assert_eq!(wide, f32::from(view.content_width.saturating_sub(super::SCROLLBAR)));
    }
}
