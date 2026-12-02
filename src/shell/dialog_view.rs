//! The modal dialog view.
//!
//! A full-screen scrim and one centered panel. Destructive rows carry the error
//! tint; the command editor renders labelled fields and the live preview.

use super::dialog::{Dialog, DialogKind};
use super::runtime::RuntimeEvent;
use super::state::ShellEvent;
use crate::config::UiStyle;
use crate::icons::IconSettings;
use crate::icons::catalog::CLOSE_ROLE;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Justify, Length, MouseButton,
    MouseEventKind, MousePointer, Sides, Text, Theme, View, Widget,
};

/// The panel width.
const WIDTH: u16 = 62;
/// The header close slot.
const CLOSE_SLOT: IconSlotSize = IconSlotSize::new(2, 1);

/// The mounted dialog.
pub(crate) struct DialogView {
    scrim: View,
    panel: View,
    header: View,
    title: Text,
    header_gap: View,
    close_root: View,
    close_icon: IconView,
    rows: View,
    action_gap: View,
    buttons: View,
    signature: Vec<String>,
    ui_style: UiStyle,
}

impl DialogView {
    /// Builds the hidden layer.
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &Theme) -> Self {
        let scrim = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .z_index(200)
            .bg(OpenColor::rgba(0, 0, 0, 110))
            .visible(false);
        let click_proxy = proxy.clone();
        scrim.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
        });
        let right_proxy = proxy.clone();
        scrim.on_mouse(move |cx, event| {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) {
                cx.stop_propagation();
                // Dismiss the dialog and retarget the menu to the cell under
                // the pointer, or just dismiss when it lands on chrome.
                let _ = right_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
                let _ = right_proxy.send(RuntimeEvent::ContextRetarget { column: event.x, row: event.y });
            }
        });
        let panel = View::new(app)
            .column()
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(WIDTH)
            .height(8)
            .padding_y(1)
            .bg(theme.surface)
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .visible(false);
        let header = View::new(app)
            .row()
            .width(Length::Percent(100.0))
            .height(1)
            .gap(1)
            .padding_edge(Edge::Right, 1)
            .bg(theme.surface);
        let title = Text::new(app, "").height(1).selectable(false).bold();
        let mut close_icon = IconView::new(app, CLOSE_SLOT.width(), CLOSE_SLOT.height());
        close_icon.exempt_from_dim();
        let close_root = View::new(app)
            .row()
            .width(CLOSE_SLOT.width())
            .height(CLOSE_SLOT.height())
            .justify(Justify::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(close_icon.slot());
        header.add(&title);
        header.add(&View::new(app).grow(1.0));
        header.add(&close_root);
        let header_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let rows = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let action_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let buttons = View::new(app).row().width(Length::Percent(100.0)).justify(Justify::End).gap(2).padding_x(1);
        panel.add(&header);
        panel.add(&header_gap);
        panel.add(&rows);
        panel.add(&action_gap);
        panel.add(&buttons);
        app.root().add(&scrim);
        app.root().add(&panel);
        let mut view = Self {
            scrim,
            panel,
            header,
            title,
            header_gap,
            close_root,
            close_icon,
            rows,
            action_gap,
            buttons,
            signature: Vec::new(),
            ui_style: UiStyle::Solid,
        };
        view.apply_ui_style(UiStyle::Solid);
        view
    }

    /// Applies the live interface style.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        let border = dialog_border_sides(ui_style);
        let surface = match ui_style {
            UiStyle::Solid => OpenColor::rgb(0x18, 0x18, 0x18),
            UiStyle::Outline => OpenColor::TRANSPARENT,
        };
        self.panel.border_sides(border).bg(surface);
        self.header.bg(surface);
        self.header_gap.bg(surface);
        self.action_gap.bg(surface);
        self.rows.bg(surface);
        self.buttons.bg(surface);
        self.close_root.bg(surface);
    }

    pub(crate) fn hide(&mut self) {
        self.scrim.visible(false);
        self.panel.visible(false);
    }

    /// Paints the dialog.
    #[allow(clippy::too_many_arguments, reason = "one dialog paint carries its kind, theme, size, and sink")]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        dialog: &Dialog,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
        viewport: (u16, u16),
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
    ) {
        self.scrim.visible(true);
        self.panel.visible(true);
        let rows = body_rows(dialog);
        let border = match self.ui_style {
            UiStyle::Solid => 0,
            UiStyle::Outline => 2,
        };
        let chrome = border + 6;
        let height = u16::try_from(rows.len()).unwrap_or(1).saturating_add(chrome);
        let left = viewport.0.saturating_sub(WIDTH) / 2;
        let top = viewport.1.saturating_sub(height) / 2;
        let surface = resolved.surface_raised;
        self.panel
            .position(Edge::Left, u32::from(left))
            .position(Edge::Top, u32::from(top))
            .width(WIDTH.min(viewport.0))
            .height(height.min(viewport.1))
            .bg(super::theme_adapter::to_open_color(surface))
            .border_color(super::theme_adapter::to_open_color(resolved.border_strong))
            .border_sides(dialog_border_sides(self.ui_style));
        self.header.bg(super::theme_adapter::to_open_color(surface));
        self.header_gap.bg(super::theme_adapter::to_open_color(surface));
        self.action_gap.bg(super::theme_adapter::to_open_color(surface));
        self.rows.bg(super::theme_adapter::to_open_color(surface));
        self.buttons.bg(super::theme_adapter::to_open_color(surface));
        self.title.set_text(format!("  {}", dialog.title()));
        self.title.fg(super::theme_adapter::to_open_color(resolved.accent));
        self.close_root.bg(super::theme_adapter::to_open_color(surface));
        let _ = icons.present_semantic(
            &mut self.close_icon,
            IconSemanticRequest::new(CLOSE_ROLE, CLOSE_SLOT, icon_settings, resolved.text_muted, surface, true),
        );
        let close_proxy = proxy.clone();
        self.close_root.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = close_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
        });
        let hover_surface = super::theme_adapter::to_open_color(resolved.surface_high);
        let resting_surface = super::theme_adapter::to_open_color(surface);
        let hover_close = self.close_root.clone();
        self.close_root.on_hover(move |_, hovered| {
            hover_close.bg(if hovered { hover_surface } else { resting_surface });
        });
        let mut signature: Vec<String> = rows.iter().map(|(text, _)| text.clone()).collect();
        signature.push(format!("selected:{}", dialog.selected()));
        if signature != self.signature {
            self.signature = signature;
            self.rows.clear();
            for (text, kind) in &rows {
                let row = View::new(app).row().width(Length::Percent(100.0)).height(1).padding_x(1).child(
                    &Text::new(app, text.clone()).height(1).truncate(true).selectable(false).fg(
                        super::theme_adapter::to_open_color(match kind {
                            1 => resolved.feedback_error,
                            2 => resolved.text_muted,
                            _ => resolved.text_base,
                        }),
                    ),
                );
                self.rows.add(&row);
            }
            self.buttons.clear();
            let apply_enabled = dialog.apply_enabled();
            for (index, label) in dialog.actions().iter().enumerate() {
                let text = Text::new(app, *label)
                    .height(1)
                    .width(14)
                    .align(Alignment::Center)
                    .selectable(false)
                    .mouse_pointer(MousePointer::POINTER);
                let focused = dialog.selected() == index;
                let available = apply_enabled || index == 0;
                text.fg(super::theme_adapter::to_open_color(if focused {
                    resolved.text_selected
                } else if available {
                    resolved.text_base
                } else {
                    resolved.text_muted
                }));
                text.bg(super::theme_adapter::to_open_color(if focused { resolved.surface_selected } else { surface }));
                let click = proxy.clone();
                text.on_click(move |cx, _| {
                    cx.stop_propagation();
                    let _ = click.send(RuntimeEvent::DialogActivate(index));
                });
                self.buttons.add(&text);
            }
        }
    }
}

fn body_rows(dialog: &Dialog) -> Vec<(String, u8)> {
    let mut rows = Vec::new();
    match dialog.kind() {
        DialogKind::Confirm { body, .. } => {
            rows.push((body.clone(), 2));
            rows.push((String::new(), 2));
            rows.push(("This cannot be undone.".to_owned(), 1));
        }
        DialogKind::Conflict { name, .. } => {
            rows.push((name.clone(), 2));
        }
        DialogKind::BulkRename { stem, .. } => {
            rows.push((format!("Name: {stem}"), 0));
            match dialog.preview() {
                Some(Ok(plan)) => {
                    for pair in plan.preview() {
                        rows.push((
                            format!(
                                "{} → {}",
                                pair.from
                                    .file_name()
                                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
                                pair.to.to_string_lossy()
                            ),
                            2,
                        ));
                    }
                }
                Some(Err(error)) => rows.push((error.to_string(), 1)),
                None => {}
            }
        }
        DialogKind::Command(editor) => {
            rows.push((format!("Label     [ {} ]", editor.command.label), 0));
            rows.push((format!("Command   [ {} ]", editor.command.run), 0));
            rows.push((
                format!(
                    "Shell {} · Targets {} · Folder {} · Mode {}",
                    on_off(editor.command.shell),
                    editor.command.targets.as_str(),
                    editor.command.folder.as_str(),
                    editor.command.mode.as_str()
                ),
                2,
            ));
            rows.push((
                format!(
                    "Surfaces {} · Confirm {} · Refresh {} · Icon {} · {} ms",
                    editor.command.surface_tokens().join(", "),
                    on_off(editor.command.confirm),
                    on_off(editor.command.refresh),
                    editor.command.icon,
                    editor.command.timeout_ms
                ),
                2,
            ));
            rows.push((format!("Preview   {}", editor.preview()), 2));
            if let Some(error) = &editor.error {
                rows.push((error.clone(), 1));
            }
            if let Some(test) = &editor.test {
                rows.push((test.clone(), 2));
            }
        }
    }
    rows
}

fn on_off(value: bool) -> &'static str {
    if value { "On" } else { "Off" }
}

/// Solid dialogs stay borderless; only an outlined interface draws all sides.
const fn dialog_border_sides(ui_style: UiStyle) -> Sides {
    match ui_style {
        UiStyle::Solid => Sides::NONE,
        UiStyle::Outline => Sides::ALL,
    }
}

#[cfg(test)]
mod tests {
    use super::dialog_border_sides;
    use crate::config::UiStyle;
    use opentui::prelude::Sides;

    #[test]
    fn a_solid_dialog_has_no_sides_and_an_outline_dialog_has_all_four() {
        assert_eq!(dialog_border_sides(UiStyle::Solid), Sides::NONE);
        assert_eq!(dialog_border_sides(UiStyle::Outline), Sides::ALL);
    }
}

/// Framework gate so input knows a dialog is open.
#[derive(Debug, Clone)]
pub(crate) struct DialogGate(std::rc::Rc<std::cell::Cell<bool>>);

impl DialogGate {
    pub(crate) fn new() -> Self {
        Self(std::rc::Rc::new(std::cell::Cell::new(false)))
    }

    pub(crate) fn set(&self, open: bool) {
        self.0.set(open);
    }

    pub(crate) fn open(&self) -> bool {
        self.0.get()
    }
}
