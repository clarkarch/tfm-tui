//! The anchored context-menu panel.
//!
//! This module is the framework boundary for the right-click menu. The pure
//! model in `shell::context_menu` owns rows and cursor; this view only paints
//! them, forwards clicks, and clamps the panel inside the viewport.
//!
//! ## Invariants
//!
//! - The root is a full-viewport absolute layer with no scrim.
//! - The panel is either left-of or right-of the pointer, never clipped.
//! - A submenu flips left when it would clip and clamps vertically.
//! - Rows keep one cell height; dividers print a muted rule.
//! - The close button and every row forward an index, never a widget handle.
//! - Only an enabled row activates; a divider, blank, chrome, or disabled row
//!   swallows the click and keeps the menu open.
//! - A closing menu stays painted and inert. Its rows keep their last frame and
//!   the exit token settles the layer, so a reopened menu ignores a late one.

#![allow(
    unreachable_pub,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::struct_excessive_bools,
    clippy::indexing_slicing,
    clippy::match_same_arms,
    clippy::needless_pass_by_value,
    reason = "the one absolute paint pass is one cohesive structure"
)]

mod layout;

pub(crate) use layout::{clamp_anchor, menu_contains, panel_bounds, submenu_anchor};
use layout::{content_window, flyout_window, painted_row, panel_chrome};

use super::context_menu::{ContextMenu, MenuArea, MenuRow};
use super::runtime::RuntimeEvent;
use crate::config::animation::AnimationSurface;
use crate::config::{ContextMenuSettings, UiStyle};
use crate::icons::catalog::CLOSE_ROLE;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::shell::overlay_entrance::{OverlayEntrance, drive};
use crate::shell::state::{OverlayPhase, ShellEvent};
use crate::theme::{Color as ThemeColor, ResolvedTheme};
use opentui::prelude::{
    Align, Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Justify, Length, MouseButton,
    MouseEventKind, MousePointer, Sides, Text, Theme, View, Widget,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The two-cell icon slot.
const ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The shortcut column.
pub(crate) const SHORTCUT_WIDTH: u16 = 12;

/// The mounted context-menu layer.
pub(crate) struct ContextMenuView {
    root: View,
    panel: View,
    header: View,
    title: Text,
    header_gap: View,
    close_root: View,
    close_icon: IconView,
    rows_root: View,
    row_roots: Vec<View>,
    row_icons: Vec<Option<IconView>>,
    submenu_root: View,
    submenu_rows: Vec<View>,
    submenu_icons: Vec<Option<IconView>>,
    signature: Vec<String>,
    submenu_signature: Vec<String>,
    ui_style: UiStyle,
    close_hover_surface: Rc<Cell<OpenColor>>,
    close_resting_surface: Rc<Cell<OpenColor>>,
    close_registered: bool,
    animation: Option<Rc<RefCell<OverlayEntrance>>>,
    phase: OverlayPhase,
    animation_spec: crate::config::AnimationSpec,
}

impl ContextMenuView {
    /// Builds the hidden layer on the app root.
    pub(crate) fn new(app: &App, theme: &Theme) -> Self {
        let root = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .z_index(101)
            .visible(false);
        let panel = View::new(app)
            .column()
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(20)
            .height(2)
            .padding_y(1)
            .bg(theme.surface)
            .border(BorderStyle::Rounded)
            .mouse_pointer(MousePointer::DEFAULT);
        let header = View::new(app)
            .row()
            .width(Length::Percent(100.0))
            .height(1)
            .gap(1)
            .padding_edge(Edge::Right, 1)
            .bg(theme.surface);
        let title = Text::new(app, "").height(1).selectable(false).bold();
        let mut close_icon = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
        close_icon.exempt_from_dim();
        let close_root = View::new(app)
            .row()
            .width(ICON_SLOT.width())
            .height(ICON_SLOT.height())
            .justify(Justify::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(close_icon.slot());
        header.add(&title);
        header.add(&View::new(app).grow(1.0));
        header.add(&close_root);
        let header_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let rows_root = View::new(app).column().width(Length::Percent(100.0));
        let submenu_root = super::nested_menu::panel(app)
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(20)
            .height(1)
            .bg(theme.surface)
            .visible(false);
        panel.add(&header);
        panel.add(&header_gap);
        panel.add(&rows_root);
        // A click on the panel chrome, padding, or a non-actionable row must
        // not fall through to the outside handler and dismiss the menu. A
        // right click on the chrome still reaches the outside handler.
        panel.on_click(|cx, _| cx.stop_propagation());
        submenu_root.on_click(|cx, _| cx.stop_propagation());
        root.add(&panel);
        root.add(&submenu_root);
        app.root().add(&root);
        Self {
            root,
            panel,
            header,
            title,
            header_gap,
            close_root,
            close_icon,
            rows_root,
            row_roots: Vec::new(),
            row_icons: Vec::new(),
            submenu_root,
            submenu_rows: Vec::new(),
            submenu_icons: Vec::new(),
            signature: Vec::new(),
            submenu_signature: Vec::new(),
            ui_style: UiStyle::Solid,
            close_hover_surface: Rc::new(Cell::new(theme.highlight_bg)),
            close_resting_surface: Rc::new(Cell::new(theme.surface)),
            close_registered: false,
            animation: None,
            phase: OverlayPhase::Open,
            animation_spec: crate::config::AnimationSpec::for_surface(AnimationSurface::ContextMenu),
        }
    }

    /// Applies the live interface style.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
    }

    /// Hides the layer and forces the next menu to remount its rows.
    pub(crate) fn hide(&mut self) {
        self.root.visible(false);
        self.signature.clear();
        self.submenu_signature.clear();
        if let Some(animation) = &self.animation {
            animation.borrow_mut().clear();
        }
    }

    /// Sets the shell lifecycle phase for the next paint.
    pub(crate) fn set_phase(&mut self, phase: OverlayPhase) {
        self.phase = phase;
    }

    /// Adopts the live right-click animation spec.
    pub(crate) fn set_animation_spec(&mut self, spec: crate::config::AnimationSpec) {
        self.animation_spec = spec;
    }

    /// The layer root, for the outside-click handler.
    pub(crate) fn root_view(&self) -> View {
        self.root.clone()
    }

    /// Rebuilds and paints the menu.
    #[allow(clippy::too_many_arguments, reason = "one paint call carries the menu, theme, settings, and sink")]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        menu: &ContextMenu,
        settings: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        icons: &mut IconRuntime,
        icon_settings: crate::icons::IconSettings,
        proxy: &AppProxy,
        viewport: (u16, u16),
    ) {
        self.root.visible(true);
        let (column, row, width, height) = panel_bounds(menu, settings, self.ui_style, viewport);
        self.panel
            .position(Edge::Left, u32::from(column))
            .position(Edge::Top, u32::from(row))
            .width(width)
            .height(height);
        self.root.bg(OpenColor::TRANSPARENT);
        self.panel.bg(open(resolved.surface_raised)).border_color(open(resolved.border_normal)).border_sides(
            match self.ui_style {
                UiStyle::Solid => Sides::NONE,
                UiStyle::Outline => Sides::ALL,
            },
        );
        let show_header = settings.show_header() && !menu.title().is_empty();
        self.header.visible(show_header).bg(open(resolved.surface_raised));
        self.header_gap.visible(show_header);
        self.title.set_text(format!("  {}", menu.title()));
        self.title.fg(open(resolved.accent));
        self.close_root.bg(open(resolved.surface_raised));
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
        let hover_surface = open(resolved.surface_high);
        let resting_surface = open(resolved.surface_raised);
        self.close_hover_surface.set(hover_surface);
        self.close_resting_surface.set(resting_surface);
        if !self.close_registered {
            self.close_registered = true;
            let sync_proxy = proxy.clone();
            self.close_root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = sync_proxy.send(RuntimeEvent::CloseContextMenu);
            });
            let hover_close = self.close_root.clone();
            let hover_cell = Rc::clone(&self.close_hover_surface);
            let resting_cell = Rc::clone(&self.close_resting_surface);
            self.close_root.on_hover(move |_, hovered| {
                hover_close.bg(if hovered { hover_cell.get() } else { resting_cell.get() });
            });
        }
        // A clamped panel paints only the rows that fit, windowed to the cursor.
        let visible = usize::from(height.saturating_sub(panel_chrome(menu, settings, self.ui_style)));
        let start = crate::shell::choice::window_start(menu.selected(), menu.rows().len(), visible);
        let signature = signature(menu, settings, (start, visible, width));
        if signature != self.signature {
            self.signature = signature;
            self.mount_rows(app, menu, settings, resolved, icons, icon_settings, proxy, (start, visible, width));
        }
        self.paint_rows(menu, settings, resolved, icons, icon_settings);
        self.sync_submenu(app, menu, settings, resolved, icons, icon_settings, proxy, viewport, column, height, row);
        let document = format!("{:?}:{}", row_signature(menu.rows()).collect::<Vec<_>>(), self.submenu_rows.len());
        drive(
            &mut self.animation,
            app,
            proxy,
            self.animation_spec,
            |token| ShellEvent::ContextMenuExitSettled { token },
            self.phase,
            document,
            crate::shell::overlay_entrance::ContainerPaint { panel: Some(self.panel.clone()), scrim: None },
        );
    }

    fn mount_rows(
        &mut self,
        app: &App,
        menu: &ContextMenu,
        settings: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        icons: &mut IconRuntime,
        icon_settings: crate::icons::IconSettings,
        proxy: &AppProxy,
        window: (usize, usize, u16),
    ) {
        self.rows_root.clear();
        self.row_roots.clear();
        self.row_icons.clear();
        for (index, row) in menu.rows().iter().enumerate().skip(window.0).take(window.1) {
            let mut slot = None;
            let root = self.mount_row(
                app,
                row,
                index,
                MenuArea::Main,
                window.2,
                settings,
                resolved,
                icons,
                icon_settings,
                proxy,
                &mut slot,
            );
            self.rows_root.add(&root);
            self.row_roots.push(root);
            self.row_icons.push(slot);
        }
    }

    #[allow(clippy::too_many_arguments, reason = "one row needs its menu, theme, settings, sink, and panel area")]
    fn mount_row(
        &mut self,
        app: &App,
        row: &MenuRow,
        index: usize,
        area: MenuArea,
        panel_width: u16,
        settings: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        icons: &mut IconRuntime,
        icon_settings: crate::icons::IconSettings,
        proxy: &AppProxy,
        icon_slot: &mut Option<IconView>,
    ) -> View {
        let root = View::new(app)
            .row()
            .width(Length::Percent(100.0))
            .height(1)
            .padding_x(1)
            .gap(1)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER);
        match row {
            MenuRow::Divider => {
                let line =
                    Text::new(app, "─".repeat(divider_width(panel_width, self.ui_style))).height(1).selectable(false);
                line.fg(open(resolved.border_normal));
                root.add(&line);
            }
            MenuRow::Blank => {}
            MenuRow::Command { label, icon, shortcut, enabled, danger, reason, .. } => {
                if settings.show_icons() && !icon.is_empty() {
                    add_row_icon(app, &root, icon, *enabled, resolved, icons, icon_settings, icon_slot);
                }
                let name = Text::new(app, label.clone()).height(1).selectable(false);
                name.grow(1.0);
                name.fg(if !*enabled {
                    open(resolved.text_muted)
                } else if *danger {
                    open(resolved.feedback_error)
                } else {
                    open(resolved.text_base)
                });
                root.add(&name);
                // A disabled row explains itself in the hint column, so the
                // label stays plain. The hint grows past the shortcut width
                // when the reason is longer.
                let hint =
                    reason.as_deref().or_else(|| settings.show_shortcuts().then_some(shortcut.as_deref()).flatten());
                if let Some(hint) = hint {
                    let width = u16::try_from(hint.chars().count()).unwrap_or(SHORTCUT_WIDTH).max(SHORTCUT_WIDTH);
                    let text = Text::new(app, hint.to_owned()).width(width).align(Alignment::Right).selectable(false);
                    text.fg(open(resolved.text_muted));
                    root.add(&text);
                }
            }
            MenuRow::Submenu { label, icon, enabled, reason, .. } => {
                if settings.show_icons() && !icon.is_empty() {
                    add_row_icon(app, &root, icon, *enabled, resolved, icons, icon_settings, icon_slot);
                }
                let name = Text::new(app, label.clone()).height(1).selectable(false);
                name.grow(1.0);
                name.fg(if *enabled { open(resolved.text_base) } else { open(resolved.text_muted) });
                root.add(&name);
                if let Some(reason) = reason {
                    let width = u16::try_from(reason.chars().count()).unwrap_or(SHORTCUT_WIDTH).max(SHORTCUT_WIDTH);
                    let hint =
                        Text::new(app, reason.clone()).height(1).width(width).align(Alignment::Right).selectable(false);
                    hint.fg(open(resolved.text_muted));
                    root.add(&hint);
                } else {
                    let arrow = Text::new(app, "›").height(1).width(2).align(Alignment::Right).selectable(false);
                    arrow.fg(open(resolved.text_muted));
                    root.add(&arrow);
                }
            }
        }
        let actionable = row.actionable();
        // Only an interactive row gets a pointer and a hover highlight, so a
        // divider or a blank row never looks clickable.
        root.mouse_pointer(if actionable { MousePointer::POINTER } else { MousePointer::DEFAULT });
        if !matches!(row, MenuRow::Divider | MenuRow::Blank) {
            let hover_proxy = proxy.clone();
            root.on_hover(move |_, hovered| {
                let _ = hover_proxy.send(RuntimeEvent::ContextMenuHover { area, index: hovered.then_some(index) });
            });
        }
        // Every row stops an interior click so it cannot reach the outside
        // pass-through and dismiss the menu. Only an actionable row activates.
        let click_proxy = proxy.clone();
        root.on_click(move |cx, _| {
            cx.stop_propagation();
            if actionable {
                let _ = click_proxy.send(RuntimeEvent::ContextMenuActivate { area, index: Some(index) });
            }
        });
        // A right click on a row runs it, like the old menu, except a main
        // submenu row always opens its flyout rather than running its primary
        // action. It also keeps the menu open over a divider or a disabled row.
        let right_opens_submenu = area == MenuArea::Main && matches!(row, MenuRow::Submenu { enabled: true, .. });
        let right_proxy = proxy.clone();
        root.on_mouse(move |cx, event| {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) {
                cx.stop_propagation();
                if actionable {
                    if right_opens_submenu {
                        let _ = right_proxy.send(RuntimeEvent::State(ShellEvent::OpenContextSubmenu(index)));
                    } else {
                        let _ = right_proxy.send(RuntimeEvent::ContextMenuActivate { area, index: Some(index) });
                    }
                }
            }
        });
        root
    }

    fn paint_rows(
        &mut self,
        menu: &ContextMenu,
        _settings: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        icons: &mut IconRuntime,
        icon_settings: crate::icons::IconSettings,
    ) {
        let selected = menu.selected();
        let start = crate::shell::choice::window_start(selected, menu.rows().len(), self.row_roots.len());
        for (offset, root) in self.row_roots.iter().enumerate() {
            let index = start.saturating_add(offset);
            let emphasis = if selected == Some(index) { resolved.surface_selected } else { resolved.surface_raised };
            root.bg(open(emphasis));
            let Some(Some(icon)) = self.row_icons.get_mut(offset) else {
                continue;
            };
            let Some(row) = menu.rows().get(index) else {
                continue;
            };
            paint_row_icon(icon, row, emphasis, resolved, icons, icon_settings);
        }
    }

    #[allow(clippy::too_many_arguments, reason = "the submenu shares every menu paint input")]
    fn sync_submenu(
        &mut self,
        app: &App,
        menu: &ContextMenu,
        settings: &ContextMenuSettings,
        resolved: &ResolvedTheme,
        icons: &mut IconRuntime,
        icon_settings: crate::icons::IconSettings,
        proxy: &AppProxy,
        viewport: (u16, u16),
        column: u16,
        panel_height: u16,
        row: u16,
    ) {
        let Some(submenu) = menu.submenu() else {
            if self.submenu_root.is_visible() {
                self.submenu_root.visible(false);
                self.submenu_root.clear();
                self.submenu_rows.clear();
                self.submenu_icons.clear();
                self.submenu_signature.clear();
            }
            return;
        };
        // A flyout taller than the viewport is clamped and windowed like the
        // main panel, so its selection stays painted.
        let height = super::nested_menu::height(submenu.rows().len(), self.ui_style).min(viewport.1);
        let width = ContextMenu::submenu_width().min(viewport.0);
        let (offset, start, visible) = content_window(menu, settings, self.ui_style, panel_height);
        let parent = painted_row(submenu.parent(), start, visible);
        let (left, top) = submenu_anchor(column, row.saturating_add(offset), parent, width, height, viewport);
        self.submenu_root
            .visible(true)
            .position(Edge::Left, u32::from(left))
            .position(Edge::Top, u32::from(top))
            .width(width)
            .height(height);
        super::nested_menu::paint(&self.submenu_root, resolved, self.ui_style);
        let (flyout_start, flyout_visible) =
            flyout_window(submenu.selected(), submenu.rows().len(), height, self.ui_style);
        let mut signature = submenu_signature(submenu.rows(), settings, width);
        signature.push(format!("window:{flyout_start}:{flyout_visible}"));
        if signature != self.submenu_signature {
            self.submenu_signature = signature;
            self.submenu_root.clear();
            self.submenu_rows.clear();
            self.submenu_icons.clear();
            for (index, row) in submenu.rows().iter().enumerate().skip(flyout_start).take(flyout_visible) {
                let mut slot = None;
                let root = self.mount_row(
                    app,
                    row,
                    index,
                    MenuArea::Submenu,
                    width,
                    settings,
                    resolved,
                    icons,
                    icon_settings,
                    proxy,
                    &mut slot,
                );
                self.submenu_root.add(&root);
                self.submenu_rows.push(root);
                self.submenu_icons.push(slot);
            }
        }
        let selected = submenu.selected();
        for (offset, root) in self.submenu_rows.iter().enumerate() {
            let index = flyout_start.saturating_add(offset);
            let emphasis = if selected == Some(index) { resolved.surface_selected } else { resolved.surface_raised };
            root.bg(open(emphasis));
            let Some(Some(icon)) = self.submenu_icons.get_mut(offset) else {
                continue;
            };
            let Some(row) = submenu.rows().get(index) else {
                continue;
            };
            paint_row_icon(icon, row, emphasis, resolved, icons, icon_settings);
        }
    }
}

fn open(color: ThemeColor) -> OpenColor {
    super::theme_adapter::to_open_color(color)
}

/// Add one row's semantic icon cell, when the row carries an icon.
fn add_row_icon(
    app: &App,
    root: &View,
    icon: &str,
    enabled: bool,
    resolved: &ResolvedTheme,
    icons: &mut IconRuntime,
    icon_settings: crate::icons::IconSettings,
    icon_slot: &mut Option<IconView>,
) {
    let mut icon_view = IconView::new(app, ICON_SLOT.width(), ICON_SLOT.height());
    let role = crate::config::context_menu::catalog_role(icon);
    let tint = if enabled { resolved.text_base } else { resolved.text_muted };
    let request = IconSemanticRequest::new(role, ICON_SLOT, icon_settings, tint, resolved.surface_raised, true);
    let _ = icons.present_semantic(&mut icon_view, request);
    root.add(icon_view.slot());
    *icon_slot = Some(icon_view);
}

/// Tint and present one mounted row icon for its row classification.
fn paint_row_icon(
    icon: &mut IconView,
    row: &MenuRow,
    emphasis: ThemeColor,
    resolved: &ResolvedTheme,
    icons: &mut IconRuntime,
    icon_settings: crate::icons::IconSettings,
) {
    let (role, enabled, danger) = match row {
        MenuRow::Command { icon, enabled, danger, .. } => {
            (crate::config::context_menu::catalog_role(icon), *enabled, *danger)
        }
        MenuRow::Submenu { icon, enabled, .. } => (crate::config::context_menu::catalog_role(icon), *enabled, false),
        MenuRow::Divider | MenuRow::Blank => return,
    };
    let tint = if !enabled {
        resolved.text_muted
    } else if danger {
        resolved.feedback_error
    } else {
        resolved.text_base
    };
    let _ =
        icons.present_semantic(icon, IconSemanticRequest::new(role, ICON_SLOT, icon_settings, tint, emphasis, true));
}

/// The divider rule width that fills the row between its one-cell paddings.
fn divider_width(panel_width: u16, ui_style: UiStyle) -> usize {
    let border = match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    };
    usize::from(panel_width.saturating_sub(2 + border))
}

fn signature(menu: &ContextMenu, settings: &ContextMenuSettings, window: (usize, usize, u16)) -> Vec<String> {
    let mut signature = submenu_signature(menu.rows(), settings, window.2);
    signature.push(format!("window:{}:{}", window.0, window.1));
    signature
}

fn submenu_signature(rows: &[MenuRow], settings: &ContextMenuSettings, width: u16) -> Vec<String> {
    let mut signature = settings_signature(settings);
    signature.extend(row_signature(rows).chain(std::iter::once(format!("width:{width}"))));
    signature
}

/// The settings that decide which row widgets exist, so a change remounts them.
fn settings_signature(settings: &ContextMenuSettings) -> Vec<String> {
    vec![format!("o:{}:{}", settings.show_icons(), settings.show_shortcuts())]
}

fn row_signature(rows: &[MenuRow]) -> impl Iterator<Item = String> + '_ {
    // Debug covers every painted field (label, icon, shortcut, danger,
    // enabled, reason, command id) without delimiter collisions.
    rows.iter().map(|row| format!("{row:?}"))
}

/// A framework-boundary gate so input knows an anchored menu is open.
#[derive(Debug, Clone)]
pub(crate) struct ContextMenuGate(Rc<Cell<bool>>);

impl ContextMenuGate {
    pub(crate) fn new() -> Self {
        Self(Rc::new(Cell::new(false)))
    }

    pub(crate) fn set(&self, open: bool) {
        self.0.set(open);
    }

    pub(crate) fn open(&self) -> bool {
        self.0.get()
    }
}

/// Installs the outside-click handler on the layer root.
pub(crate) fn attach_outside(root: &View, proxy: &AppProxy) {
    let proxy = proxy.clone();
    let wheel_proxy = proxy.clone();
    let right_proxy = proxy.clone();
    root.on_click(move |cx, event| {
        cx.stop_propagation();
        let _ =
            proxy.send(RuntimeEvent::ContextPassThrough { column: event.x, row: event.y, modifiers: event.modifiers });
    });
    root.on_mouse(move |cx, event| {
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) {
            cx.stop_propagation();
            let _ = right_proxy.send(RuntimeEvent::ContextRetarget { column: event.x, row: event.y });
            return;
        }
        let direction = match event.kind {
            MouseEventKind::ScrollUp => super::context_menu::Move::Up,
            MouseEventKind::ScrollDown => super::context_menu::Move::Down,
            _ => return,
        };
        cx.stop_propagation();
        let _ = wheel_proxy.send(RuntimeEvent::ContextMenuMove(direction));
    });
}

#[cfg(test)]
mod tests {
    use super::super::context_menu::{Build, ContextMenu, MenuTargets, Move};
    use super::{ContextMenuView, clamp_anchor, divider_width, menu_contains, panel_bounds, submenu_anchor};
    use crate::config::UiStyle;
    use crate::config::context_menu::{BuiltinCommand, ContextMenuSettings, MenuEntry, MenuSurface, Submenu};
    use crate::icons::runtime::IconRuntime;
    use crate::keys::config::KeyConfig;
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::state::ShellEvent;
    use opentui::prelude::Theme;
    use opentui::testing::TestApp;
    use opentui::widget::Widget;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    #[test]
    fn a_divider_fills_the_row_between_equal_side_gaps() {
        // Solid: one padding cell on each side.
        assert_eq!(divider_width(36, UiStyle::Solid), 34);
        // Outline: those paddings plus one border cell on each side.
        assert_eq!(divider_width(36, UiStyle::Outline), 32);
    }

    #[test]
    fn a_panel_resize_changes_the_row_signature() {
        let document = ContextMenuSettings::default();
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (0, 0),
            viewport: (80, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        assert_ne!(
            super::signature(&menu, &document, (0, 5, 20)),
            super::signature(&menu, &document, (0, 5, 36)),
            "divider rows are rebuilt when the panel width changes"
        );
    }

    #[test]
    fn an_anchor_clamps_inside_the_viewport() {
        assert_eq!(clamp_anchor(200, 40, 20, 10, (80, 30)), (60, 20));
    }

    #[test]
    fn a_submenu_flips_left_at_the_right_edge() {
        let (left, _) = submenu_anchor(60, 4, 1, 20, 10, (80, 30));
        assert!(left < 60);
    }

    #[test]
    fn a_submenu_sticks_to_its_parent_on_either_side() {
        // Plenty of room: the flyout starts exactly at the parent's right edge.
        assert_eq!(submenu_anchor(10, 4, 1, 20, 10, (80, 30)).0, 30);
        // Near the right edge it flips and ends exactly at the parent's left edge.
        assert_eq!(submenu_anchor(60, 4, 1, 20, 10, (80, 30)).0, 40);
    }

    #[test]
    fn a_submenu_clamps_vertically() {
        let (_, top) = submenu_anchor(5, 24, 4, 20, 10, (80, 30));
        assert_eq!(top, 20);
    }

    #[test]
    fn a_clamped_submenu_is_hit_where_it_is_painted() {
        let mut document = ContextMenuSettings::default();
        let mut submenu = Submenu::new("open-with".to_owned(), "Open with".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Open)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.insert(0, MenuEntry::Submenu(id));
        let viewport = (80, 24);
        let mut menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (60, 20),
            viewport,
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        menu.open_submenu(id);
        let submenu_height =
            super::super::nested_menu::height(menu.submenu().map_or(1, |open| open.rows().len()), UiStyle::Solid);
        let (left, top, _, panel_height) = panel_bounds(&menu, &document, UiStyle::Solid, viewport);
        let (offset, start, visible) = super::layout::content_window(&menu, &document, UiStyle::Solid, panel_height);
        let parent = super::layout::painted_row(menu.submenu().expect("the submenu is open").parent(), start, visible);
        let (painted_left, painted_top) = submenu_anchor(
            left,
            top.saturating_add(offset),
            parent,
            ContextMenu::submenu_width(),
            submenu_height,
            viewport,
        );
        assert!(
            menu_contains(&menu, &document, UiStyle::Solid, viewport, painted_left, painted_top),
            "the painted submenu cell is inside the menu"
        );
    }

    fn sync_menu(
        app: &TestApp,
        view: &mut ContextMenuView,
        menu: &ContextMenu,
        document: &ContextMenuSettings,
        viewport: (u16, u16),
    ) {
        let proxy = app.proxy();
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        view.sync(
            app.app(),
            menu,
            document,
            &resolved,
            &mut icons,
            crate::icons::IconSettings::default(),
            &proxy,
            viewport,
        );
    }

    #[test]
    fn a_flyout_aligns_with_its_painted_parent_row() {
        let app = TestApp::new(100, 30);
        let mut view = ContextMenuView::new(app.app(), &Theme::dark());
        let mut document = ContextMenuSettings::default();
        document.set_enabled(true);
        document.set_show_header(true);
        let mut submenu = Submenu::new("align".to_owned(), "UniqueFlyout".to_owned());
        let command = crate::config::context_menu::CustomCommand::new(
            "flyout-row".to_owned(),
            "FlyoutRow".to_owned(),
            "true".to_owned(),
        );
        let command_id = command.session;
        document.upsert_command(command);
        submenu.entries = vec![MenuEntry::custom(command_id)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.insert(2, MenuEntry::Submenu(id));
        let viewport = (100, 30);
        let mut menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport,
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        menu.open_submenu(id);
        sync_menu(&app, &mut view, &menu, &document, viewport);
        let frame = app.render();
        let text = frame.text();
        let lines: Vec<&str> = text.lines().collect();
        let parent_y = lines.iter().position(|line| line.contains("UniqueFlyout")).expect("the parent row paints");
        let child_y = lines.iter().position(|line| line.contains("FlyoutRow")).expect("the flyout row paints");
        // The submenu's label adds one blank row above its first entry.
        assert_eq!(child_y, parent_y + 1, "the flyout starts on its parent row, not on the panel top");
        let (_, panel_top, _, _) = panel_bounds(&menu, &document, UiStyle::Solid, viewport);
        assert!(parent_y > usize::from(panel_top), "the header sits above the first row");
    }

    #[test]
    fn a_flyout_taller_than_the_viewport_windows_to_its_selection() {
        let app = TestApp::new(40, 10);
        let mut view = ContextMenuView::new(app.app(), &Theme::dark());
        let mut document = ContextMenuSettings::default();
        document.set_enabled(true);
        let mut submenu = Submenu::new("many".to_owned(), "Many".to_owned());
        for index in 0..20 {
            let command = crate::config::context_menu::CustomCommand::new(
                format!("row-{index}"),
                format!("Row {index}"),
                "true".to_owned(),
            );
            let id = command.session;
            document.upsert_command(command);
            submenu.entries.push(MenuEntry::custom(id));
        }
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.insert(0, MenuEntry::Submenu(id));
        let viewport = (40, 10);
        let mut menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (0, 0),
            viewport,
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        menu.open_submenu(id);
        menu.move_selection(Move::Last);
        let selected =
            menu.submenu().and_then(super::super::context_menu::MenuSubmenu::selected).expect("a flyout selection");
        assert!(selected >= 9, "the selection is past the first window");
        sync_menu(&app, &mut view, &menu, &document, viewport);
        let frame = app.render();
        assert!(view.submenu_root.rect().height <= f32::from(viewport.1), "the flyout is clamped");
        assert!(view.submenu_rows.len() <= 9, "only the window is mounted");
        let label = menu.submenu().expect("the flyout stays open").rows()[selected].label();
        assert!(frame.text().contains(label), "the selected flyout row {label:?} is painted");
    }

    #[test]
    fn a_menu_taller_than_the_viewport_windows_to_its_cursor_row() {
        let app = TestApp::new(60, 8);
        let proxy = app.proxy();
        let mut view = ContextMenuView::new(app.app(), &Theme::dark());
        let mut document = ContextMenuSettings::default();
        document.set_enabled(true);
        document.set_show_header(true);
        let viewport = (60, 8);
        let mut menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 0),
            viewport,
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let (_, top, _, height) = panel_bounds(&menu, &document, UiStyle::Solid, viewport);
        assert!(height <= viewport.1, "the panel is clamped to the viewport");
        menu.move_selection(Move::Last);
        let selected = menu.selected().expect("an actionable row");
        assert!(selected >= usize::from(height), "the cursor is past the first window");

        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        view.sync(
            app.app(),
            &menu,
            &document,
            &resolved,
            &mut icons,
            crate::icons::IconSettings::default(),
            &proxy,
            viewport,
        );
        let frame = app.render();
        let label = menu.rows()[selected].label();
        assert!(frame.text().contains(label), "the selected row {label:?} is painted:\n{}", frame.text());
        for (index, cell) in frame.cells.iter().enumerate() {
            if cell.symbol.trim().is_empty() {
                continue;
            }
            let row = u32::try_from(index).unwrap_or(0) / frame.width;
            assert!(row < u32::from(top.saturating_add(height)), "{} paints below the panel", cell.symbol);
        }
    }

    #[test]
    fn many_paints_register_one_close_click() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = ContextMenuView::new(app.app(), &Theme::dark());
        let mut document = ContextMenuSettings::default();
        document.set_enabled(true);
        document.set_show_header(true);
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (30, 3),
            viewport: (100, 30),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let count = Rc::new(Cell::new(0_usize));
        let counter = Rc::clone(&count);
        app.app().on_message(move |_, event: &RuntimeEvent| {
            if matches!(event, RuntimeEvent::CloseContextMenu) {
                counter.set(counter.get().saturating_add(1));
            }
        });
        let settings = crate::icons::IconSettings::default();
        for _ in 0..50 {
            view.sync(app.app(), &menu, &document, &resolved, &mut icons, settings, &proxy, (100, 30));
        }
        let (left, top, width, _) = panel_bounds(&menu, &document, UiStyle::Solid, (100, 30));
        app.render();
        app.click(left.saturating_add(width).saturating_sub(2), top.saturating_add(1));
        app.advance(std::time::Duration::from_millis(40));
        assert_eq!(count.get(), 1, "one close event per click");
    }
    #[test]
    fn closing_a_submenu_clears_its_mounted_rows_for_the_next_open() {
        let app = TestApp::new(100, 30);
        let mut document = ContextMenuSettings::default();
        document.set_enabled(true);
        let mut submenu = Submenu::new("tools".to_owned(), "Tools".to_owned());
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Copy)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.insert(0, MenuEntry::Submenu(id));
        let viewport = (100, 30);
        let mut menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport,
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        menu.open_submenu(id);
        let mut view = ContextMenuView::new(app.app(), &Theme::dark());
        sync_menu(&app, &mut view, &menu, &document, viewport);
        assert_eq!(view.submenu_rows.len(), 2, "a label gap plus the command row");
        menu.close_submenu();
        sync_menu(&app, &mut view, &menu, &document, viewport);
        assert!(view.submenu_rows.is_empty());
        menu.open_submenu(id);
        sync_menu(&app, &mut view, &menu, &document, viewport);
        assert_eq!(view.submenu_rows.len(), 2, "reopening mounts fresh row widgets");
    }

    #[test]
    fn the_row_signature_distinguishes_icon_and_danger_changes() {
        let mut document = ContextMenuSettings::default();
        let command =
            crate::config::context_menu::CustomCommand::new("one".to_owned(), "One".to_owned(), "true".to_owned());
        let id = command.session;
        document.upsert_command(command.clone());
        let first = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport: (100, 30),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let mut rows = vec![super::MenuRow::Command {
            command: crate::config::MenuCommand::Custom(id),
            label: "One".to_owned(),
            icon: "executable-file".to_owned(),
            shortcut: None,
            danger: false,
            enabled: true,
            reason: None,
        }];
        let first_signature: Vec<String> = super::row_signature(&rows).collect();
        let old = rows.remove(0);
        rows.push(match old {
            super::MenuRow::Command { command, label, shortcut, enabled, reason, .. } => super::MenuRow::Command {
                command,
                label,
                icon: "image-file".to_owned(),
                shortcut,
                danger: true,
                enabled,
                reason,
            },
            other => other,
        });
        let second_signature: Vec<String> = super::row_signature(&rows).collect();
        assert_ne!(first_signature, second_signature);
        let _ = first.rows();
    }

    #[test]
    fn right_clicking_a_submenu_with_a_primary_action_opens_the_flyout() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut document = ContextMenuSettings::default();
        document.set_enabled(true);
        let mut submenu = Submenu::new("open".to_owned(), "Open".to_owned());
        submenu.set_action(Some(BuiltinCommand::Open));
        submenu.entries = vec![MenuEntry::builtin(BuiltinCommand::Copy)];
        let id = submenu.session;
        document.add_submenu(submenu);
        document.layout_mut().files.insert(0, MenuEntry::Submenu(id));
        let viewport = (100, 30);
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: &KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport,
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        let mut view = ContextMenuView::new(app.app(), &Theme::dark());
        sync_menu(&app, &mut view, &menu, &document, viewport);
        let seen = Rc::new(Cell::new(None));
        let sink = Rc::clone(&seen);
        app.app().on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::State(ShellEvent::OpenContextSubmenu(index)) = event {
                sink.set(Some(*index));
            }
        });
        let frame = app.render();
        let text = frame.text();
        let line = text.lines().position(|line| line.contains("Open")).expect("the submenu row");
        let source = text.lines().nth(line).expect("row");
        let column = source[..source.find("Open").expect("Open")].chars().count();
        app.mouse(
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Right),
            u16::try_from(column).expect("column"),
            u16::try_from(line).expect("row"),
        );
        let _ = proxy;
        assert_eq!(seen.get(), Some(0), "the right click asks to open the submenu, not run Open");
    }
}
