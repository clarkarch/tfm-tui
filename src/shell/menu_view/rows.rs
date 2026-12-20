//! The root menu, Help, About, and close-button widgets and handlers.

use super::{
    AboutWidgets, Action, App, AppProxy, CloseButtonWidgets, Color, Container, HeaderButtonState, HelpWidgets,
    IconView, Justify, MENU_ICON_SLOT, MousePointer, OpenTheme, RootMenuItem, RootRowWidgets, RuntimeEvent, Text, View,
    Widget,
};

pub(super) fn build_close_button(app: &App, proxy: &AppProxy) -> CloseButtonWidgets {
    let mut icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let root = View::new(app)
        .row()
        .width(MENU_ICON_SLOT.width())
        .height(MENU_ICON_SLOT.height())
        .justify(Justify::Center)
        .bg(Color::TRANSPARENT)
        .child(icon.slot())
        .mouse_pointer(MousePointer::POINTER);

    let click_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = click_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::CloseHeader));
    });

    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        let state = if hovered { HeaderButtonState::Hovered } else { HeaderButtonState::Resting };
        let _ = hover_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::HoverClose(state)));
    });

    CloseButtonWidgets { root, icon }
}

pub(super) fn build_root_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, item: RootMenuItem) -> RootRowWidgets {
    let mut icon = IconView::new(app, MENU_ICON_SLOT.width(), MENU_ICON_SLOT.height());
    icon.exempt_from_dim();
    let text = Text::new(app, item.label()).fg(theme.foreground).selectable(false);
    let root = View::new(app)
        .row()
        .height(1)
        .gap(1)
        .bg(theme.surface)
        .padding_x(1)
        .mouse_pointer(MousePointer::POINTER)
        .child(icon.slot())
        .child(&text);
    let item_proxy = proxy.clone();
    root.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = item_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::ActivateRoot(item)));
    });
    let hover_proxy = proxy.clone();
    root.on_hover(move |_, hovered| {
        if hovered {
            let _ = hover_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::HoverRoot(item)));
        }
    });
    RootRowWidgets { root, icon, text }
}

pub(super) fn attach_scrim_handler(scrim: &View, proxy: &AppProxy) {
    let scrim_proxy = proxy.clone();
    scrim.on_click(move |cx, _| {
        cx.stop_propagation();
        let _ = scrim_proxy.send(RuntimeEvent::State(crate::shell::state::ShellEvent::CloseMenu));
    });
}

pub(super) fn attach_panel_handler(panel: &View) {
    panel.on_click(|cx, _| cx.stop_propagation());
}

/// The actions the Help cheat sheet lists, with their live bindings.
pub(super) const HELP_ACTIONS: [Action; 9] = [
    Action::Quit,
    Action::Help,
    Action::ToggleTerminal,
    Action::DebugOverlay,
    Action::Parent,
    Action::Open,
    Action::MoveDown,
    Action::ToggleSelection,
    Action::SwitchView,
];

/// One Help row: the action label padded to the shared column, then its
/// shortcuts. The initial build and the live repaint share this one owner.
pub(super) fn help_line(action: Action, shortcuts: &[String]) -> String {
    let keys = if shortcuts.is_empty() { "none".to_owned() } else { shortcuts.join(", ") };
    format!("{:<14} {keys}", action.label())
}

pub(super) fn build_help_content(app: &App, theme: &OpenTheme) -> HelpWidgets {
    let title = Text::new(app, "Shortcuts").fg(theme.accent).bold().selectable(false);
    let structural =
        Text::new(app, "Esc opens the menu, Tab moves focus.").shrink(0.0).fg(theme.muted).selectable(false);
    let table = crate::keys::config::KeyConfig::default().binding_table();
    let controls = HELP_ACTIONS.map(|action| {
        let line = help_line(action, table.get(action));
        Text::new(app, line).shrink(0.0).fg(theme.foreground).selectable(false)
    });
    let root = View::new(app).column().padding_x(2).child(&title).child(&structural);
    for control in &controls {
        root.child(control);
    }
    HelpWidgets { root: root.bg(theme.surface), title, structural, controls: controls.to_vec() }
}

pub(super) fn build_about_content(app: &App, theme: &OpenTheme) -> AboutWidgets {
    let title = Text::new(app, "tfm").fg(theme.accent).bold().selectable(false);
    let version = Text::new(app, concat!("Version ", env!("CARGO_PKG_VERSION"))).fg(theme.foreground).selectable(false);
    let rewrite = Text::new(app, "A Rust rewrite of tfm.").fg(theme.muted).selectable(false);
    let link = Text::new(app, "https://github.com/clarkarch/tfm-tui").fg(theme.accent).truncate(true).selectable(false);
    let root = View::new(app)
        .column()
        .gap(1)
        .padding_x(1)
        .bg(theme.surface)
        .child(&title)
        .child(&version)
        .child(&rewrite)
        .child(&link);
    AboutWidgets { root, title, version, rewrite, link }
}
