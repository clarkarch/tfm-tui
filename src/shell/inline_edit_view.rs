//! The persistent inline editor overlay.
//!
//! One small panel beside the file area. The model owns the draft; this view
//! only paints it and forwards clicks.

use crate::shell::inline_edit::InlineEdit;
use crate::theme::{Color as ThemeColor, ResolvedTheme};
use opentui::prelude::{
    App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Length, Text, Theme, View, Widget,
};

/// The mounted inline editor.
pub(crate) struct InlineEditView {
    panel: View,
    label: Text,
    error: Text,
}

impl InlineEditView {
    /// Builds the hidden panel.
    pub(crate) fn new(app: &App, _proxy: &AppProxy, theme: &Theme) -> Self {
        let panel = View::new(app)
            .column()
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(32)
            .height(3)
            .padding_x(1)
            .bg(theme.surface)
            .border(BorderStyle::Rounded)
            .border_color(theme.accent)
            .visible(false)
            .z_index(120);
        let label = Text::new(app, "").height(1).selectable(false);
        let error = Text::new(app, "").height(1).selectable(false);
        panel.add(&label);
        panel.add(&error);
        app.root().add(&panel);
        Self { panel, label, error }
    }

    pub(crate) fn hide(&mut self) {
        self.panel.visible(false);
    }

    /// Paints the draft.
    pub(crate) fn sync(&mut self, app: &App, edit: &InlineEdit, resolved: &ResolvedTheme, viewport: (u16, u16)) {
        self.panel.visible(true);
        let width = 40_u16.min(viewport.0.saturating_sub(2));
        let left = viewport.0.saturating_sub(width) / 2;
        let top = viewport.1.saturating_sub(2) / 2;
        self.panel
            .position(Edge::Left, u32::from(left))
            .position(Edge::Top, u32::from(top))
            .width(width)
            .height(3)
            .bg(open(resolved.surface_raised))
            .border_color(open(if edit.error().is_some() { resolved.feedback_error } else { resolved.accent }));
        self.label.set_text(format!("{}▏", edit.draft()));
        self.label.fg(open(resolved.text_base));
        self.error.set_text(edit.error().unwrap_or("").to_owned());
        self.error.fg(open(resolved.feedback_error));
        let _ = Length::Auto;
        let _ = app;
    }
}

fn open(color: ThemeColor) -> OpenColor {
    super::theme_adapter::to_open_color(color)
}
