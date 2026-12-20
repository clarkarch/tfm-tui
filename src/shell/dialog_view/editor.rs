//! The command editor body: native inputs, behavior fields, and surface toggles.

use super::{
    App, AppProxy, CHECK_ROLE, Container, EditorField, IconRuntime, IconSemanticRequest, IconSettings, IconSlotSize,
    IconView, Input, Length, OpenColor, ResolvedTheme, RuntimeEvent, ShellEvent, Text, View, Widget,
};

/// The checkbox slot for a surface toggle.
const CHECK_SLOT: IconSlotSize = IconSlotSize::new(2, 1);

/// One behavior field painted as a label and a value.
struct FieldCell {
    field: EditorField,
    root: View,
    label: Text,
    value: Text,
}

/// One surface checkbox.
struct SurfaceToggle {
    field: EditorField,
    surface: crate::config::context_menu::MenuSurface,
    root: View,
    icon: IconView,
    label: Text,
}

/// The persistent command editor fields.
pub(super) struct CommandEditorView {
    pub(super) root: View,
    pub(super) label: Input,
    pub(super) command: Input,
    pub(super) icon: Input,
    fields: Vec<FieldCell>,
    surfaces: Vec<SurfaceToggle>,
    preview: Text,
    error: Text,
    test: Text,
    help: Text,
}

impl CommandEditorView {
    #[allow(clippy::too_many_lines, reason = "one mount builds the whole approved editor")]
    pub(super) fn new(app: &App, proxy: &AppProxy) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0)).grow(1.0).gap(0);
        let inputs = |field: EditorField, longest: usize| {
            let input =
                Input::new(app).height(1).grow(1.0).max_length(longest).focusable(true).set_keymap(Input::gui_keymap());
            let focus = proxy.clone();
            input.on_focus(move |_, focused| {
                // The handler runs on blur too; reporting a blur would hand
                // the editor's focus back to the field that just lost it and
                // ping-pong between them on every key.
                if focused {
                    let _ = focus.send(RuntimeEvent::State(ShellEvent::FocusDialogEditor(field)));
                }
            });
            let change = proxy.clone();
            input.on_change(move |_, value| {
                let _ = change.send(RuntimeEvent::DialogText { field, value: value.to_owned() });
            });
            input
        };
        let label = inputs(EditorField::Label, 48);
        let command = inputs(EditorField::Command, 1_000);
        let icon = inputs(EditorField::Icon, 32);

        let mut fields = Vec::new();
        let mut field = |kind: EditorField, name: &str| {
            let root = View::new(app).row().height(1).padding_x(1).gap(1).grow(1.0);
            let label = Text::new(app, name).width(8).selectable(false);
            root.add(&label);
            let value = Text::new(app, "").height(1).grow(1.0).truncate(true).selectable(false);
            root.add(&value);
            let click = proxy.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::State(ShellEvent::FocusDialogEditor(kind)));
            });
            fields.push(FieldCell { field: kind, root: root.clone(), label, value });
            root
        };
        let shell = field(EditorField::Shell, "Shell");
        let targets = field(EditorField::Targets, "Targets");
        let folder = field(EditorField::Folder, "Folder");
        let confirm = field(EditorField::Confirm, "Confirm");
        let refresh = field(EditorField::Refresh, "Refresh");
        let mode = field(EditorField::Mode, "Mode");
        let timeout = field(EditorField::Timeout, "Timeout");

        let mut surfaces = Vec::new();
        let surface_row = View::new(app).row().height(1).padding_x(1).gap(1);
        surface_row.add(&Text::new(app, "Show in").width(8).selectable(false));
        for (kind, surface, name) in [
            (EditorField::Files, crate::config::context_menu::MenuSurface::Files, "Files"),
            (EditorField::Background, crate::config::context_menu::MenuSurface::Background, "Background"),
            (EditorField::Trash, crate::config::context_menu::MenuSurface::Trash, "Trash"),
            (EditorField::Sidebar, crate::config::context_menu::MenuSurface::Sidebar, "Sidebar"),
        ] {
            let root = View::new(app).row().height(1).gap(1);
            let mut checkbox = IconView::new(app, CHECK_SLOT.width(), CHECK_SLOT.height());
            checkbox.exempt_from_dim();
            let slot = View::new(app).width(CHECK_SLOT.width()).height(CHECK_SLOT.height()).child(checkbox.slot());
            let label = Text::new(app, name).height(1).selectable(false);
            root.add(&slot);
            root.add(&label);
            let click = proxy.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::State(ShellEvent::FocusDialogEditor(kind)));
            });
            surface_row.add(&root);
            surfaces.push(SurfaceToggle { field: kind, surface, root, icon: checkbox, label });
        }

        let preview = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        let error = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        let test = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        let help = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);

        root.add(&field_row(app, "Label", &label));
        root.add(&field_row(app, "Command", &command));
        let behavior = View::new(app).row().height(1);
        behavior.add(&shell);
        behavior.add(&targets);
        behavior.add(&folder);
        root.add(&behavior);
        let options = View::new(app).row().height(1);
        options.add(&confirm);
        options.add(&refresh);
        options.add(&mode);
        root.add(&options);
        root.add(&timeout);
        root.add(&surface_row);
        let icon_row = View::new(app).row().height(1).padding_x(1).gap(1);
        icon_row.add(&Text::new(app, "Icon").width(8).selectable(false));
        icon_row.add(&icon);
        root.add(&icon_row);
        root.add(&preview);
        root.add(&error);
        root.add(&test);
        root.add(&help);
        Self { root, label, command, icon, fields, surfaces, preview, error, test, help }
    }

    pub(super) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }
    /// The surface checkbox roles, slots, and mounted presentations.
    #[cfg(test)]
    pub(super) fn surface_checks(
        &self,
    ) -> Vec<(EditorField, &'static str, IconSlotSize, crate::icons::view::IconSlotPresentation)> {
        self.surfaces.iter().map(|toggle| (toggle.field, CHECK_ROLE, CHECK_SLOT, toggle.icon.presentation())).collect()
    }

    /// Whether the label Input currently owns the keyboard.
    #[cfg(test)]
    pub(super) fn label_focused(&self) -> bool {
        self.label.is_focused()
    }

    /// The rows this editor mounts for one state.
    pub(super) fn rows(editor: &crate::shell::dialog::CommandEditor) -> u16 {
        let mut rows: u16 = 9;
        if editor.error.is_some() {
            rows = rows.saturating_add(1);
        }
        if editor.test.is_some() {
            rows = rows.saturating_add(1);
        }
        rows
    }

    #[allow(clippy::too_many_arguments, reason = "one paint carries the editor state, theme, and icon sink")]
    pub(super) fn sync(
        &mut self,
        editor: &crate::shell::dialog::CommandEditor,
        resolved: &ResolvedTheme,
        surface: OpenColor,
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
    ) -> bool {
        load_input(&self.label, &editor.command.label);
        load_input(&self.command, &editor.command.run);
        load_input(&self.icon, &editor.command.icon);

        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let text_selection = crate::shell::theme_adapter::text_selection_colors(resolved);
        for input in [&self.label, &self.command, &self.icon] {
            input.colors(muted, surface).focused_colors(base, selected).selection_colors(text_selection);
        }

        for cell in &self.fields {
            let focused = editor.focus == cell.field;
            let paint = crate::shell::option::paint(
                if focused {
                    crate::shell::option::OptionState::Selected
                } else {
                    crate::shell::option::OptionState::Resting
                },
                resolved,
                surface,
            );
            cell.root.bg(paint.background);
            cell.label.fg(paint.foreground).bg(paint.background);
            cell.value.fg(paint.foreground).bg(paint.background);
            let text = match cell.field {
                EditorField::Shell => on_off(editor.command.shell).to_owned(),
                EditorField::Targets => format!("‹ {} ›", editor.command.targets.as_str()),
                EditorField::Folder => format!("‹ {} ›", editor.command.folder.as_str()),
                EditorField::Mode => format!("‹ {} ›", editor.command.mode.as_str()),
                EditorField::Confirm => on_off(editor.command.confirm).to_owned(),
                EditorField::Refresh => on_off(editor.command.refresh).to_owned(),
                EditorField::Timeout => format!("{} ms", editor.command.timeout_ms),
                _ => String::new(),
            };
            cell.value.set_text(text);
        }

        for toggle in &mut self.surfaces {
            let focused = editor.focus == toggle.field;
            let checked = editor.command.surfaces.contains(&toggle.surface);
            let paint = crate::shell::option::paint(
                if focused {
                    crate::shell::option::OptionState::Selected
                } else {
                    crate::shell::option::OptionState::Resting
                },
                resolved,
                surface,
            );
            toggle.root.bg(paint.background);
            toggle.label.fg(paint.foreground).bg(paint.background);
            let _ = icons.present_semantic(
                &mut toggle.icon,
                IconSemanticRequest::new(
                    CHECK_ROLE,
                    CHECK_SLOT,
                    icon_settings,
                    if checked {
                        crate::shell::theme_adapter::from_open_color(paint.foreground)
                    } else {
                        crate::shell::theme_adapter::from_open_color(muted)
                    },
                    crate::shell::theme_adapter::from_open_color(surface),
                    true,
                ),
            );
        }

        self.preview.set_text(format!("Preview   {}", editor.preview()));
        self.preview.fg(muted);
        self.error.set_text(editor.error.clone().unwrap_or_default());
        self.error.fg(crate::shell::theme_adapter::to_open_color(resolved.feedback_error));
        self.error.visible(editor.error.is_some());
        self.test.set_text(editor.test.clone().unwrap_or_default());
        self.test.fg(muted);
        self.test.visible(editor.test.is_some());
        self.help.set_text(editor.focus.description());
        self.help.fg(muted);

        match editor.focus {
            EditorField::Label => {
                self.label.focus();
                true
            }
            EditorField::Command => {
                self.command.focus();
                true
            }
            EditorField::Icon => {
                self.icon.focus();
                true
            }
            _ => false,
        }
    }
}

fn field_row(app: &App, title: &str, input: &Input) -> View {
    let row = View::new(app).row().height(1).padding_x(1).gap(1);
    row.add(&Text::new(app, title).width(8).selectable(false));
    row.add(input);
    row
}

fn on_off(value: bool) -> &'static str {
    if value { "On" } else { "Off" }
}

fn load_input(input: &Input, value: &str) {
    // A focused Input owns its text and undo history; the editor's copy trails
    // it by one runtime event. Rewriting it between keystrokes would clear undo.
    if !input.is_focused() && input.value() != value {
        input.set_value(value);
    }
}
