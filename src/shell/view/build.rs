//! Widget construction for the shell regions.

use super::{
    Align, Alignment, App, AppProxy, BorderStyle, Color, Container, Edge, FileWidgets, IconView, Justify,
    MESSAGE_ICON_SLOT, MessageWidgets, ResolvedTheme, RuntimeEvent, SidebarTitleView, SidebarWidgets, StatusTone,
    TAB_STRIP_PAD_X, Target, Text, Theme, TransparentBg, UiStyle, View, Widget, WrapMode,
};

pub(super) fn build_sidebar(app: &App, theme: &Theme, resolved: &ResolvedTheme) -> SidebarWidgets {
    let title = SidebarTitleView::new(app, resolved);
    let header = title.widget().clone().bg(theme.surface);
    let body = View::new(app).column().grow(1.0).bg(theme.surface);
    let root = View::new(app).column().width(24).bg(theme.surface).focusable(true).child(&header).child(&body);

    SidebarWidgets { root, header, body, title }
}

pub(super) fn build_files(
    app: &App,
    _target: &Target,
    theme: &Theme,
    resolved: &ResolvedTheme,
    proxy: &AppProxy,
    side: crate::panes::layout::PaneSide,
) -> FileWidgets {
    let tab_strip =
        View::new(app).row().height(1).min_height(1).bg(theme.background).padding_x(TAB_STRIP_PAD_X).visible(false);
    let directory_bar = View::new(app).row().height(1).bg(theme.background).padding_x(1);
    let title = Text::new(app, "Files").fg(theme.muted).selectable(false);
    let empty = Text::new(app, "Files can't be shown yet.").fg(theme.muted).selectable(false);
    let message = build_message(app, theme);
    // A border and no fill: any box fill, even a fully transparent one,
    // unreserves the image cells it covers, so a filled marquee blanks every
    // icon and thumbnail inside it. Turning the fill off leaves only the
    // accent border painting.
    let band = View::new(app)
        .absolute()
        .position(Edge::Left, 0u32)
        .position(Edge::Top, 0u32)
        .size(1u32, 1u32)
        .border(BorderStyle::Rounded)
        .border_color(crate::shell::theme_adapter::to_open_color(resolved.accent))
        .fill(false)
        .z_index(10)
        .visible(false);
    let body = View::new(app)
        .column()
        .grow(1.0)
        .bg(theme.background)
        .padding_x(1)
        .gap(1)
        .child(&title)
        .child(&empty)
        .child(&band);
    let status_text =
        Text::new(app, "0 selected").fg(theme.muted).wrap(WrapMode::None).truncate(true).selectable(false);
    status_text.grow(1.0);
    let status = View::new(app).row().height(1).bg(theme.background).padding_x(1).child(&status_text);
    let status_animation =
        std::rc::Rc::new(std::cell::RefCell::new(super::status::StatusEntrance::new(status_text.clone())));
    let status_proxy = proxy.clone();
    status.on_click(move |_, _| {
        let _ = status_proxy.send(RuntimeEvent::StatusBarClick);
    });
    let root = View::new(app)
        .column()
        .grow(1.0)
        .bg(theme.background)
        .focusable(true)
        .child(&tab_strip)
        .child(&directory_bar)
        .child(&body)
        .child(&status);

    FileWidgets {
        root,
        side: std::rc::Rc::new(std::cell::Cell::new(side)),
        tab_strip,
        directory_bar,
        body,
        band,
        title,
        message,
        grid: None,
        list: None,
        status,
        status_text,
        status_animation,
        status_tone: StatusTone::Summary,
    }
}

pub(super) fn build_message(app: &App, theme: &Theme) -> MessageWidgets {
    let icon = IconView::new(app, MESSAGE_ICON_SLOT.width(), MESSAGE_ICON_SLOT.height());
    let caption = Text::new(app, "")
        .fg(theme.muted)
        .wrap(WrapMode::Word)
        .max_width(60)
        .align(Alignment::Center)
        .selectable(false);
    let detail = Text::new(app, "")
        .fg(theme.muted)
        .wrap(WrapMode::Word)
        .max_width(60)
        .align(Alignment::Center)
        .selectable(false)
        .visible(false);
    let root = View::new(app)
        .column()
        .grow(1.0)
        .justify(Justify::Center)
        .align_items(Align::Center)
        .child(icon.slot())
        .child(&View::new(app).height(1))
        .child(&caption)
        .child(&detail);
    MessageWidgets { root, icon, caption, detail, mounted: None }
}

/// The fill behind the terminal header's close glyph.
///
/// The drawer is chrome, not a floating panel: under Force (or Outline, which
/// has no rest fill) the glyph keeps straight alpha instead of painting an
/// opaque square on the transparent bar.
pub(super) fn terminal_close_background(transparent_bg: TransparentBg, ui_style: UiStyle, surface: Color) -> Color {
    if transparent_bg == TransparentBg::Force || ui_style == UiStyle::Outline {
        Color::from_rgba(0, 0, 0, 0)
    } else {
        surface
    }
}

/// The close fill under the resize tint.
///
/// A flattened raster ignores the fill's alpha, so the highlight must be an
/// opaque color. A transparent resting fill falls back to the raised surface
/// instead of flattening onto black.
pub(super) fn terminal_close_highlight(
    transparent_bg: TransparentBg,
    ui_style: UiStyle,
    surface: Color,
    accent: Color,
) -> Color {
    let rest = terminal_close_background(transparent_bg, ui_style, surface);
    let base = if rest.alpha() == 0 { surface } else { rest };
    base.blend(accent, 25)
}
