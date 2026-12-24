//! The password prompt body: operation label, masked native Input, attempt, error.
//!
//! The native `Input` owns editing, paste, selection, and cursor behavior. The
//! pinned fork has no input mask, so a bullet `Text` overlays the glyph cells
//! with the focused field surface while the Input keeps the real value and its
//! cursor at the end of the bullets.

use super::{
    App, AppProxy, Container, Edge, EditorField, Input, Length, OpenColor, ResolvedTheme, RuntimeEvent, Text, View,
    Widget,
};
use crate::shell::credential::MAX_ATTEMPTS;
use crate::shell::dialog::PasswordPrompt;

/// The mounted password body.
pub(super) struct PasswordView {
    root: View,
    operation: Text,
    input: Input,
    mask: Text,
    attempt: Text,
    error: Text,
}

impl PasswordView {
    pub(super) fn new(app: &App, proxy: &AppProxy) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0)).grow(1.0).gap(0);
        let operation = Text::new(app, "")
            .height(1)
            .width(Length::Percent(100.0))
            .padding_edge(Edge::Left, 1)
            .truncate(true)
            .selectable(false);
        let field = View::new(app).row().height(1).width(Length::Percent(100.0)).padding_x(1).gap(1);
        field.add(&Text::new(app, "Password").width(8).selectable(false));
        let input_box = View::new(app).row().height(1).grow(1.0);
        let input = Input::new(app).height(1).grow(1.0).max_length(256).focusable(true).set_keymap(Input::gui_keymap());
        input.placeholder("Password");
        let change = proxy.clone();
        input.on_change(move |_, value| {
            let _ = change.send(RuntimeEvent::DialogText { field: EditorField::Password, value: value.to_owned() });
        });
        let mask = Text::new(app, "")
            .height(1)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .selectable(false);
        input_box.add(&input);
        input_box.add(&mask);
        field.add(&input_box);
        let attempt = Text::new(app, "")
            .height(1)
            .width(Length::Percent(100.0))
            .padding_edge(Edge::Left, 1)
            .truncate(true)
            .selectable(false);
        let error = Text::new(app, "")
            .height(1)
            .width(Length::Percent(100.0))
            .padding_edge(Edge::Left, 1)
            .truncate(true)
            .selectable(false);
        root.add(&operation);
        root.add(&field);
        root.add(&attempt);
        root.add(&error);
        Self { root, operation, input, mask, attempt, error }
    }

    pub(super) fn root(&self) -> &View {
        &self.root
    }

    pub(super) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    /// The rows the password body always carries.
    pub(super) fn height() -> u16 {
        4
    }

    pub(super) fn sync(&mut self, prompt: &PasswordPrompt, resolved: &ResolvedTheme, surface: OpenColor) {
        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let text_selection = crate::shell::theme_adapter::text_selection_colors(resolved);
        self.input.colors(muted, surface).focused_colors(base, selected).selection_colors(text_selection);
        if self.input.value() != prompt.draft() {
            self.input.set_value(prompt.draft());
        }
        self.mask.set_text(prompt.masked());
        self.mask.fg(base).bg(selected);
        self.operation.set_text(prompt.operation().to_owned());
        self.operation.fg(base);
        self.attempt.set_text(format!("Attempt {} of {MAX_ATTEMPTS}", prompt.attempts().saturating_add(1)));
        self.attempt.fg(muted);
        self.error.set_text(prompt.error().unwrap_or_default().to_owned());
        self.error.fg(crate::shell::theme_adapter::to_open_color(resolved.feedback_error));
        self.error.visible(prompt.error().is_some());
        self.input.focus();
    }

    /// Whether the password Input owns the keyboard, for tests.
    #[cfg(test)]
    pub(super) fn input_focused(&self) -> bool {
        self.input.is_focused()
    }
}
