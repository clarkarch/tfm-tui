//! Widget construction and icon presentation for the top bar.

use super::sort::sort_mode_role;
use super::{
    Align, App, AppProxy, BAR_ICON_SLOT, BorderStyle, CRUMB_ICON_GAP, Color, Container, Crumb, CrumbEmphasis,
    CrumbIcon, CrumbWidgets, Edge, IconMounted, IconSemanticRequest, IconView, Justify, MousePointer, NavButton,
    NavButtonWidgets, NavPhase, OpenColor, OpenTheme, POPUP_Z_INDEX, ResolvedTheme, RuntimeEvent, SEARCH_INPUT_WIDTH,
    Sides, SortRowWidgets, Text, TopBarClick, TopBarHover, TopBarPaint, View, Widget,
};
use crate::icons::catalog::{ARCHIVE_ROLE, HARDDISK_ROLE, HOME_ROLE};
use crate::panes::layout::PaneSide;
use crate::shell::layout::NAV_BUTTON_WIDTH;
use std::cell::Cell;
use std::rc::Rc;

/// The icon role for one base crumb marker.
pub(super) fn crumb_icon_role(icon: CrumbIcon) -> &'static str {
    match icon {
        CrumbIcon::Home => HOME_ROLE,
        CrumbIcon::Machine => HARDDISK_ROLE,
        CrumbIcon::Archive => ARCHIVE_ROLE,
    }
}

/// The cells a crumb's icon slot and gap add to its measured label width.
pub(super) fn crumb_icon_overhead(crumb: &Crumb) -> u16 {
    if crumb.icon.is_some() { BAR_ICON_SLOT.width().saturating_add(CRUMB_ICON_GAP) } else { 0 }
}

/// Present one crumb's base icon with the crumb's own emphasis.
///
/// The icon follows the label: the current crumb's icon is lit, a parent
/// crumb's icon is muted. It is re-presented only when the role, the colors,
/// or the icon generation changed.
pub(super) fn sync_crumb_icon(widgets: &mut CrumbWidgets, paint: &mut TopBarPaint<'_>) {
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
pub(super) fn sync_row_icon(row: &mut SortRowWidgets, tint: Color, flatten: Color, paint: &mut TopBarPaint<'_>) {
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

pub(super) fn nav_colors(phase: NavPhase, resolved: &ResolvedTheme, resting_base: Color) -> (Color, Color, OpenColor) {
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

pub(super) fn build_nav_button(
    app: &App,
    proxy: &AppProxy,
    button: NavButton,
    side: Rc<Cell<PaneSide>>,
) -> NavButtonWidgets {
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
    let click_side = Rc::clone(&side);
    let click = match button {
        NavButton::Back => TopBarClick::Back,
        NavButton::Forward => TopBarClick::Forward,
    };
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::TopBarClick { side: click_side.get(), click: click.clone() });
    });
    let hover_proxy = proxy.clone();
    let hover = match button {
        NavButton::Back => TopBarHover::Back,
        NavButton::Forward => TopBarHover::Forward,
    };
    root.on_hover(move |_, hovered| {
        let _ = hover_proxy.send(RuntimeEvent::TopBarHover { side: side.get(), target: hover, hovered });
    });
    NavButtonWidgets { root, icon, phase: NavPhase::DisabledResting, mounted: None }
}

/// Build the trailing search field.
///
/// It is a fixed-width field at the far right, after both tools, and starts
/// hidden so a closed search reserves no bar cells.
pub(super) fn build_search_field(app: &App, proxy: &AppProxy) -> opentui::prelude::Input {
    let input =
        gui_input(app).placeholder("Search").max_length(4096).width(SEARCH_INPUT_WIDTH).grow(0.0).visible(false);
    attach_input_handlers(&input, proxy);
    input
}

/// A text field with the GUI editing keys: plain arrows and Backspace stay,
/// Ctrl+A selects all, Ctrl+C/X/V copy, cut and paste, and Ctrl+Z undoes.
pub(super) fn gui_input(app: &App) -> opentui::prelude::Input {
    opentui::prelude::Input::new(app).set_keymap(opentui::prelude::Input::gui_keymap())
}

pub(super) fn attach_input_handlers(input: &opentui::prelude::Input, proxy: &AppProxy) {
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

pub(super) fn build_popup(app: &App, theme: &OpenTheme) -> View {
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

pub(super) fn build_popup_rows(
    app: &App,
    proxy: &AppProxy,
    theme: &OpenTheme,
    side: &Rc<Cell<PaneSide>>,
) -> [SortRowWidgets; 4] {
    crate::shell::state::SORT_MODE_ROWS.map(|mode| {
        let icon_role = sort_mode_role(mode);
        let icon = IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height());
        let indicator = Text::new(app, " ").width(1).fg(theme.muted).selectable(false);
        let label = Text::new(app, mode.label()).fg(theme.foreground).selectable(false);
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
        let click_side = Rc::clone(side);
        root.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click_proxy
                .send(RuntimeEvent::TopBarClick { side: click_side.get(), click: TopBarClick::SortRow(mode) });
        });
        let hover_proxy = proxy.clone();
        let hover_side = Rc::clone(side);
        root.on_hover(move |_, hovered| {
            let _ = hover_proxy.send(RuntimeEvent::TopBarHover {
                side: hover_side.get(),
                target: TopBarHover::SortRow(mode),
                hovered,
            });
        });
        SortRowWidgets { root, icon, icon_role, icon_mounted: None, indicator, label, mode, hovered: false }
    })
}
