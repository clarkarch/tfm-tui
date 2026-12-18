//! The modal dialog view.
//!
//! A full-screen scrim and one centered panel. Destructive rows carry the error
//! tint; the command editor mounts native `Input` fields and a live preview.

mod action_bar;
mod choice;
mod layout;
mod properties;
mod props_toggles;

use super::dialog::{Dialog, DialogKind, EditorField};
use super::palette::Palette;
use super::runtime::RuntimeEvent;
use super::state::ShellEvent;
use crate::config::UiStyle;
use crate::fs::bulk_rename::{NumberStyle, preview_names};
use crate::icons::IconSettings;
use crate::icons::catalog::{CHECK_ROLE, CLOSE_ROLE};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::ResolvedTheme;
use action_bar::ActionBarView;
use choice::{ChoiceBody, ChoiceModel, ChoiceRow, ChoiceStatus};
use opentui::prelude::{
    App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Input, Justify, Length, MouseButton,
    MouseEventKind, MousePointer, Sides, Text, Theme, View, Widget, WrapMode,
};
use properties::PropertiesBody;
use props_toggles::PropsToggles;

/// The panel width.
const WIDTH: u16 = 62;
/// The wider panel the bulk preview needs.
const BULK_WIDTH: u16 = 76;
/// The picker panel width.
const PICKER_WIDTH: u16 = 60;
/// The properties panel width.
const PROPS_WIDTH: u16 = 46;
/// The command editor panel width.
const EDITOR_WIDTH: u16 = 76;
/// The header close slot.
const CLOSE_SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The bulk name column label width.
const BULK_LABEL_W: u16 = 9;

/// The mounted dialog.
pub(crate) struct DialogView {
    scrim: View,
    panel: View,
    header: View,
    title: Text,
    header_gap: View,
    close_root: View,
    close_icon: IconView,
    editor: CommandEditorView,
    bulk: BulkView,
    choice: ChoiceBody,
    properties: PropertiesBody,
    props_toggles: PropsToggles,
    rows: View,
    action_gap: View,
    action_bar: ActionBarView,
    signature: Vec<String>,
    ui_style: UiStyle,
    surface: OpenColor,
    close_hover_surface: std::rc::Rc<std::cell::Cell<OpenColor>>,
    close_resting_surface: std::rc::Rc<std::cell::Cell<OpenColor>>,
    close_registered: bool,
    panel_rect: (u16, u16, u16, u16),
}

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
struct CommandEditorView {
    root: View,
    label: Input,
    command: Input,
    icon: Input,
    fields: Vec<FieldCell>,
    surfaces: Vec<SurfaceToggle>,
    preview: Text,
    error: Text,
    test: Text,
    help: Text,
}

impl CommandEditorView {
    #[allow(clippy::too_many_lines, reason = "one mount builds the whole approved editor")]
    fn new(app: &App, proxy: &AppProxy) -> Self {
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

    fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    /// The surface checkbox roles, slots, and mounted presentations.
    #[cfg(test)]
    fn surface_checks(
        &self,
    ) -> Vec<(EditorField, &'static str, IconSlotSize, crate::icons::view::IconSlotPresentation)> {
        self.surfaces.iter().map(|toggle| (toggle.field, CHECK_ROLE, CHECK_SLOT, toggle.icon.presentation())).collect()
    }

    /// Whether the label Input currently owns the keyboard.
    #[cfg(test)]
    fn label_focused(&self) -> bool {
        self.label.is_focused()
    }

    /// The rows this editor mounts for one state.
    fn rows(editor: &super::dialog::CommandEditor) -> u16 {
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
    fn sync(
        &mut self,
        editor: &super::dialog::CommandEditor,
        resolved: &ResolvedTheme,
        surface: OpenColor,
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
    ) -> bool {
        load_input(&self.label, &editor.command.label);
        load_input(&self.command, &editor.command.run);
        load_input(&self.icon, &editor.command.icon);

        let base = super::theme_adapter::to_open_color(resolved.text_base);
        let muted = super::theme_adapter::to_open_color(resolved.text_muted);
        let selected = super::theme_adapter::to_open_color(resolved.surface_selected);
        let text_selection = super::theme_adapter::text_selection_colors(resolved);
        for input in [&self.label, &self.command, &self.icon] {
            input.colors(muted, surface).focused_colors(base, selected).selection_colors(text_selection);
        }

        for cell in &self.fields {
            let focused = editor.focus == cell.field;
            let paint = super::option::paint(
                if focused { super::option::OptionState::Selected } else { super::option::OptionState::Resting },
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
            let paint = super::option::paint(
                if focused { super::option::OptionState::Selected } else { super::option::OptionState::Resting },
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
                        super::theme_adapter::from_open_color(paint.foreground)
                    } else {
                        super::theme_adapter::from_open_color(muted)
                    },
                    crate::shell::theme_adapter::from_open_color(surface),
                    true,
                ),
            );
        }

        self.preview.set_text(format!("Preview   {}", editor.preview()));
        self.preview.fg(muted);
        self.error.set_text(editor.error.clone().unwrap_or_default());
        self.error.fg(super::theme_adapter::to_open_color(resolved.feedback_error));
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

/// The bulk-rename fields: stem input, numbering chips, and live preview.
struct BulkView {
    root: View,
    input: Input,
    chips: [Text; 3],
    labels: [Text; 3],
    preview: View,
    error: Text,
}

impl BulkView {
    fn new(app: &App, proxy: &AppProxy) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let input_row = View::new(app).row().height(1).padding_x(1).gap(1);
        let input = Input::new(app).height(1).grow(1.0).max_length(255).focusable(true).set_keymap(Input::gui_keymap());
        let change = proxy.clone();
        input.on_change(move |_, value| {
            let _ = change.send(RuntimeEvent::DialogStem(value.to_owned()));
        });
        let submit = proxy.clone();
        input.on_submit(move |_, _| {
            let _ = submit.send(RuntimeEvent::DialogActivate(usize::MAX));
        });
        input.on_click(|cx, _| cx.stop_propagation());
        let name_label = Text::new(app, "New name").width(BULK_LABEL_W).selectable(false);
        input_row.add(&name_label);
        input_row.add(&input);
        let number_row = View::new(app).row().height(1).padding_x(1).gap(1);
        let number_label = Text::new(app, "Number").width(BULK_LABEL_W).selectable(false);
        number_row.add(&number_label);
        let chips = NumberStyle::ALL.map(|style| {
            let chip = Text::new(app, style.label())
                .height(1)
                .padding_x(1)
                .selectable(false)
                .mouse_pointer(MousePointer::POINTER);
            let click = proxy.clone();
            chip.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::DialogStyle(style));
            });
            chip
        });
        for chip in &chips {
            number_row.add(chip);
        }
        let gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let preview_label = Text::new(app, "Preview").height(1).padding_x(1).selectable(false);
        let labels = [name_label, number_label, preview_label];
        let preview = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let error = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        root.add(&input_row);
        root.add(&number_row);
        root.add(&gap);
        root.add(&labels[2]);
        root.add(&preview);
        root.add(&error);
        Self { root, input, chips, labels, preview, error }
    }

    fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    fn color(&self, resolved: &ResolvedTheme, surface: crate::theme::Color, style: NumberStyle) {
        let surface = super::theme_adapter::to_open_color(surface);
        let text = super::theme_adapter::to_open_color(resolved.text_base);
        let selected = super::theme_adapter::to_open_color(resolved.surface_selected);
        self.input
            .colors(text, surface)
            .focused_colors(text, selected)
            .selection_colors(super::theme_adapter::text_selection_colors(resolved));
        let muted = super::theme_adapter::to_open_color(resolved.text_muted);
        for label in &self.labels {
            label.fg(muted);
        }
        for chip in &self.chips {
            let active = chip.text() == style.label();
            let paint = super::option::paint(
                if active { super::option::OptionState::Selected } else { super::option::OptionState::Resting },
                resolved,
                surface,
            );
            // The active numbering chip keeps the accent as its text color.
            chip.fg(if active { super::theme_adapter::to_open_color(resolved.accent) } else { paint.foreground })
                .bg(paint.background)
                .mouse_pointer(paint.pointer);
        }
        self.error.fg(super::theme_adapter::to_open_color(resolved.feedback_error));
    }
}

fn field_row(app: &App, title: &str, input: &Input) -> View {
    let row = View::new(app).row().height(1).padding_x(1).gap(1);
    row.add(&Text::new(app, title).width(8).selectable(false));
    row.add(input);
    row
}

impl DialogView {
    /// Builds the hidden layer.
    #[allow(clippy::too_many_lines, reason = "one mount sets up every body and field")]
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &Theme) -> Self {
        let scrim = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .z_index(200)
            .bg(super::surfaces::scrim_fill(crate::config::ScrimSettings::default().plan().fill_alpha()))
            .fill_dims_images(true)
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
            .z_index(201)
            .focusable(true)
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
        let title =
            Text::new(app, "").height(1).grow(1.0).truncate(true).padding_edge(Edge::Left, 1).selectable(false).bold();
        let mut close_icon = IconView::new(app, CLOSE_SLOT.width(), CLOSE_SLOT.height());
        close_icon.exempt_from_dim();
        let close_root = View::new(app)
            .row()
            .width(CLOSE_SLOT.width())
            .height(CLOSE_SLOT.height())
            .justify(Justify::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(close_icon.slot());
        let props_toggles = PropsToggles::new(app, proxy);
        header.add(&title);
        header.add(props_toggles.root());
        header.add(&close_root);
        let header_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let rows = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let action_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let action_bar = ActionBarView::new(app);
        panel.add(&header);
        panel.add(&header_gap);
        let editor = CommandEditorView::new(app, proxy);
        editor.set_visible(false);
        let bulk = BulkView::new(app, proxy);
        bulk.set_visible(false);
        panel.add(&editor.root);
        panel.add(&bulk.root);
        let picker = ChoiceBody::new(app, proxy, "Filter");
        picker.set_visible(false);
        panel.add(picker.root());
        let properties = PropertiesBody::new(app);
        properties.set_visible(false);
        panel.add(properties.root());
        panel.add(&rows);
        panel.add(&action_gap);
        panel.add(action_bar.root());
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
            editor,
            bulk,
            choice: picker,
            properties,
            props_toggles,
            rows,
            action_gap,
            action_bar,
            signature: Vec::new(),
            ui_style: UiStyle::Solid,
            surface: OpenColor::TRANSPARENT,
            close_hover_surface: std::rc::Rc::new(std::cell::Cell::new(OpenColor::TRANSPARENT)),
            close_resting_surface: std::rc::Rc::new(std::cell::Cell::new(OpenColor::TRANSPARENT)),
            close_registered: false,
            panel_rect: (0, 0, 0, 0),
        };
        view.apply_ui_style(UiStyle::Solid);
        view
    }

    /// Applies the live interface style.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        let border = dialog_border_sides(ui_style);
        // A floating dialog keeps its fill in Outline mode; only the border
        // changes. Workspace chrome is what goes transparent. The surface is
        // the last live theme value, never a hardcoded color.
        let surface = self.surface;
        self.panel.border_sides(border).bg(surface);
        self.header.bg(surface);
        self.header_gap.bg(surface);
        self.action_gap.bg(surface);
        self.bulk.root.bg(surface);
        self.choice.root().bg(surface);
        self.properties.root().bg(surface);
        self.rows.bg(surface);
        self.action_bar.bg(surface);
        self.close_root.bg(surface);
    }

    pub(crate) fn hide(&mut self) {
        self.scrim.visible(false);
        self.panel.visible(false);
        self.editor.set_visible(false);
        self.bulk.set_visible(false);
        self.choice.set_visible(false);
        self.choice.reset_filter();
        self.properties.set_visible(false);
    }

    /// Repaint the scrim fill without changing its mount or hit target.
    pub(crate) fn set_scrim(&self, color: OpenColor) {
        self.scrim.bg(color);
    }

    /// The close icon's mounted presentation.
    #[cfg(test)]
    pub(super) fn close_icon_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.close_icon.presentation()
    }

    /// The selected text in the focused editor input.
    pub(crate) fn editor_selection(&self, field: EditorField) -> Option<String> {
        let text = match field {
            EditorField::Label => self.editor.label.selected_text(),
            EditorField::Command => self.editor.command.selected_text(),
            EditorField::Icon => self.editor.icon.selected_text(),
            _ => String::new(),
        };
        (!text.is_empty()).then_some(text)
    }

    /// The selected text in the bulk field.
    pub(crate) fn bulk_selection(&self) -> Option<String> {
        self.bulk_visible().then(|| self.bulk.input.selected_text()).filter(|text| !text.is_empty())
    }

    /// Whether the bulk field is the live body.
    pub(crate) fn bulk_visible(&self) -> bool {
        self.bulk.root.is_visible()
    }

    /// Paints the dialog.
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "one dialog paint carries its kind, theme, size, and sink"
    )]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        dialog: &Dialog,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
        viewport: (u16, u16),
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
        gate: &DialogGate,
    ) {
        self.scrim.visible(true);
        self.panel.visible(true);
        let rows = body_rows(dialog);
        let editor = dialog.editor();
        let bulk = dialog.is_bulk();
        let chooser = choice_model(dialog);
        let properties = dialog.properties();
        if let Some(properties) = properties {
            self.props_toggles.sync(
                properties,
                resolved,
                icons,
                icon_settings,
                super::theme_adapter::to_open_color(resolved.surface_raised),
            );
        } else {
            self.props_toggles.hide();
        }
        self.editor.set_visible(editor.is_some());
        self.bulk.set_visible(bulk);
        self.choice.set_visible(chooser.is_some());
        self.properties.set_visible(properties.is_some());
        self.panel.focusable(!bulk && chooser.is_none() && properties.is_none());
        self.rows.visible(editor.is_none() && !bulk && chooser.is_none() && properties.is_none());
        gate.set_text(editor.is_some_and(|editor| editor.focus.is_text()) || bulk || chooser.is_some());
        gate.set_bulk(bulk);
        let action_rows = dialog.action_rows();
        let preferred = if bulk {
            BULK_WIDTH
        } else if chooser.is_some() {
            PICKER_WIDTH
        } else if properties.is_some() {
            PROPS_WIDTH
        } else if editor.is_some() {
            EDITOR_WIDTH
        } else {
            WIDTH
        };
        let available = layout::available(viewport, preferred, self.ui_style);
        let mut choice_budget = crate::shell::choice::CHOICE_ROWS;
        let body = if let Some(editor) = editor {
            CommandEditorView::rows(editor)
        } else if let Some(model) = &chooser {
            let body_width = layout::width(viewport, preferred).saturating_sub(layout::border(self.ui_style));
            // A chooser has no action row, so its chrome is the border, the
            // header and its gap, and the vertical padding.
            let budget_height = viewport.1.saturating_sub(layout::border(self.ui_style)).saturating_sub(4);
            let mut measured = choice::height(app, model, choice_budget, body_width);
            if measured > budget_height {
                let overflow = usize::from(measured - budget_height);
                choice_budget = choice_budget.saturating_sub(overflow).max(1);
                measured = choice::height(app, model, choice_budget, body_width);
            }
            measured
        } else if let Some(properties) = properties {
            properties::body_height(properties)
        } else if bulk {
            let cap = u16::try_from(bulk_preview_cap(viewport.1, self.ui_style)).unwrap_or(1);
            u16::try_from(bulk_rows(dialog).min(15)).unwrap_or(1).min(cap).saturating_add(5)
        } else {
            body_height(app, &rows, available).max(1)
        };
        let solved = layout::solve(
            viewport,
            &layout::DialogSpec {
                preferred_width: preferred,
                body_rows: body,
                action_rows: &action_rows,
                ui_style: self.ui_style,
            },
        );
        let has_actions = solved.has_actions;
        self.action_gap.visible(has_actions);
        self.action_bar.set_visible(has_actions);
        let width = solved.width;
        let height = solved.height;
        let left = solved.left;
        let top = solved.top;
        let action_layout = solved.action;
        self.panel_rect = (left, top, width, height);
        let surface = resolved.surface_raised;
        self.surface = super::theme_adapter::to_open_color(surface);
        self.panel
            .position(Edge::Left, u32::from(left))
            .position(Edge::Top, u32::from(top))
            .width(width.min(viewport.0))
            .height(height.min(viewport.1))
            .bg(super::theme_adapter::to_open_color(surface))
            .border_color(super::theme_adapter::to_open_color(resolved.border_strong))
            .border_sides(dialog_border_sides(self.ui_style));
        self.header.bg(super::theme_adapter::to_open_color(surface));
        self.header_gap.bg(super::theme_adapter::to_open_color(surface));
        self.action_gap.bg(super::theme_adapter::to_open_color(surface));
        self.bulk.root.bg(super::theme_adapter::to_open_color(surface));
        self.choice.root().bg(super::theme_adapter::to_open_color(surface));
        self.rows.bg(super::theme_adapter::to_open_color(surface));
        self.properties.root().bg(super::theme_adapter::to_open_color(surface));
        self.action_bar.bg(super::theme_adapter::to_open_color(surface));
        self.title.set_text(dialog.title());
        self.title.fg(super::theme_adapter::to_open_color(resolved.accent));
        self.close_root.bg(super::theme_adapter::to_open_color(surface));
        let _ = icons.present_semantic(
            &mut self.close_icon,
            IconSemanticRequest::new(CLOSE_ROLE, CLOSE_SLOT, icon_settings, resolved.text_muted, surface, true),
        );
        let hover_surface = super::theme_adapter::to_open_color(resolved.surface_high);
        let resting_surface = super::theme_adapter::to_open_color(surface);
        self.close_hover_surface.set(hover_surface);
        self.close_resting_surface.set(resting_surface);
        if !self.close_registered {
            self.close_registered = true;
            let close_proxy = proxy.clone();
            self.close_root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = close_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
            });
            let hover_close = self.close_root.clone();
            let hover_cell = std::rc::Rc::clone(&self.close_hover_surface);
            let resting_cell = std::rc::Rc::clone(&self.close_resting_surface);
            self.close_root.on_hover(move |_, hovered| {
                hover_close.bg(if hovered { hover_cell.get() } else { resting_cell.get() });
            });
        }
        if let Some(editor) = editor {
            let text_focused =
                self.editor.sync(editor, resolved, super::theme_adapter::to_open_color(surface), icons, icon_settings);
            if !text_focused {
                self.panel.focus();
            }
        } else if let Some(model) = &chooser {
            let picker_surface = super::theme_adapter::to_open_color(surface);
            self.choice.color(resolved, picker_surface);
            let body_width = width.saturating_sub(layout::border(self.ui_style));
            self.choice.sync(
                app,
                model,
                resolved,
                picker_surface,
                proxy,
                choice_budget,
                body_width,
                icons,
                icon_settings,
            );
        } else if let Some(properties) = properties {
            let props_surface = super::theme_adapter::to_open_color(surface);
            self.properties.color(resolved, props_surface);
            self.properties.sync(
                app,
                properties,
                resolved,
                props_surface,
                proxy,
                icons,
                icon_settings,
                width,
                self.ui_style,
            );
        } else if bulk {
            self.sync_bulk(app, dialog, resolved, surface, available);
        } else {
            self.panel.focus();
        }
        let mut signature: Vec<String> =
            rows.iter().map(|row| format!("{:?}:{:?}:{}", row.role, row.flow, row.text)).collect();
        signature.push(format!("selected:{}", dialog.selected()));
        if let Some(editor) = editor {
            signature.push(format!("existing:{}", editor.existing));
        }
        if signature != self.signature {
            self.signature = signature;
            if editor.is_none() && !bulk {
                self.rows.clear();
                for body in &rows {
                    let height = body.height(app, available).max(1);
                    let text = Text::new(app, body.text.clone()).height(height).selectable(false);
                    let text = match body.flow {
                        RowFlow::Line => text.truncate(true),
                        RowFlow::Prose => text.wrap(WrapMode::Word).truncate(false),
                    };
                    let text = text.fg(super::theme_adapter::to_open_color(match body.role {
                        RowRole::Error => resolved.feedback_error,
                        RowRole::Muted => resolved.text_muted,
                        RowRole::Normal => resolved.text_base,
                    }));
                    let row =
                        View::new(app).row().width(Length::Percent(100.0)).height(height).padding_x(1).child(&text);
                    self.rows.add(&row);
                }
            }
        }
        if has_actions {
            self.action_bar.sync(
                app,
                &action_layout,
                dialog.selected(),
                dialog.apply_enabled(),
                resolved,
                super::theme_adapter::to_open_color(surface),
                proxy,
            );
        }
    }
}

impl DialogView {
    fn sync_bulk(
        &self,
        app: &App,
        dialog: &Dialog,
        resolved: &ResolvedTheme,
        surface: crate::theme::Color,
        available: u16,
    ) {
        let stem = dialog.bulk_stem().unwrap_or_default();
        let style = dialog.bulk_style().unwrap_or(NumberStyle::Plain);
        // Same ownership rule: the focused field is authoritative, and the
        // dialog's stem trails it by one runtime event.
        if !self.bulk.input.is_focused() && self.bulk.input.value() != stem {
            self.bulk.input.set_value(stem);
        }
        self.bulk.color(resolved, surface, style);
        self.bulk.input.focus();
        self.bulk.preview.clear();
        let muted = super::theme_adapter::to_open_color(resolved.text_muted);
        let accent = super::theme_adapter::to_open_color(resolved.accent);
        let cap = bulk_preview_cap(app.size().1, self.ui_style);
        let paths = dialog.bulk_paths().unwrap_or_default();
        let name_width = usize::from(available.saturating_sub(11)) / 2;
        let mut error = None;
        let shown = if stem.trim().is_empty() {
            if dialog.bulk_attempted() {
                error = dialog.preview().and_then(|preview| preview.as_ref().err()).map(ToString::to_string);
            }
            paths.len().min(crate::fs::bulk_rename::PREVIEW_LIMIT).min(cap)
        } else {
            match dialog.preview() {
                Some(Ok(plan)) => {
                    for pair in plan.preview().iter().take(cap) {
                        let old =
                            pair.from.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                        let new = pair.to.to_string_lossy();
                        let changed = new != old;
                        let row = View::new(app).row().height(1).padding_x(1).gap(1);
                        row.add(&Text::new(app, truncate(&old, name_width)).height(1).fg(muted).selectable(false));
                        row.add(&Text::new(app, "→").height(1).fg(muted).selectable(false));
                        row.add(
                            &Text::new(app, truncate(&new, name_width))
                                .height(1)
                                .fg(if changed { accent } else { muted })
                                .selectable(false),
                        );
                        self.bulk.preview.add(&row);
                    }
                    plan.preview().len()
                }
                Some(Err(reason)) => {
                    error = Some(reason.to_string());
                    for pair in preview_names(stem.trim(), style, paths)
                        .iter()
                        .take(cap.min(crate::fs::bulk_rename::PREVIEW_LIMIT))
                    {
                        let old =
                            pair.from.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                        let new = pair.to.to_string_lossy();
                        let row = View::new(app).row().height(1).padding_x(1).gap(1);
                        row.add(&Text::new(app, truncate(&old, name_width)).height(1).fg(muted).selectable(false));
                        row.add(&Text::new(app, "→").height(1).fg(muted).selectable(false));
                        row.add(&Text::new(app, truncate(&new, name_width)).height(1).fg(accent).selectable(false));
                        self.bulk.preview.add(&row);
                    }
                    paths.len().min(crate::fs::bulk_rename::PREVIEW_LIMIT).min(cap)
                }
                None => 0,
            }
        };
        if stem.trim().is_empty() {
            for path in paths.iter().take(cap.min(crate::fs::bulk_rename::PREVIEW_LIMIT)) {
                let old = path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                let row = View::new(app).row().height(1).padding_x(1);
                row.add(
                    &Text::new(app, truncate(&old, name_width.saturating_mul(2).saturating_add(3)))
                        .height(1)
                        .fg(muted)
                        .selectable(false),
                );
                self.bulk.preview.add(&row);
            }
        }
        if paths.len() > shown {
            let row = View::new(app).row().height(1).padding_x(1);
            row.add(&Text::new(app, format!("… {} more", paths.len() - shown)).height(1).fg(muted).selectable(false));
            self.bulk.preview.add(&row);
        }
        let showing = error.is_some() && (!stem.trim().is_empty() || dialog.bulk_attempted());
        self.bulk.error.set_text(error.unwrap_or_default());
        self.bulk.error.visible(showing);
    }
}

fn bulk_preview_cap(viewport_height: u16, ui_style: UiStyle) -> usize {
    let border = match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    };
    usize::from(viewport_height.saturating_sub(border + 6 + 5))
}

fn bulk_rows(dialog: &Dialog) -> usize {
    let count = if dialog.bulk_stem().is_some_and(|stem| stem.trim().is_empty()) {
        dialog.bulk_len().unwrap_or(0).min(crate::fs::bulk_rename::PREVIEW_LIMIT)
    } else {
        match dialog.preview() {
            Some(Ok(plan)) => plan.preview().len(),
            Some(Err(_)) => dialog.bulk_len().unwrap_or(0).min(crate::fs::bulk_rename::PREVIEW_LIMIT),
            None => 0,
        }
    };
    let path_count = dialog.bulk_len().unwrap_or(0);
    count + usize::from(path_count > count)
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() > width {
        format!("{}…", text.chars().take(width.saturating_sub(1)).collect::<String>())
    } else {
        text.to_owned()
    }
}

/// One row's text color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowRole {
    /// Ordinary text.
    Normal,
    /// Muted secondary text.
    Muted,
    /// An error or destructive warning.
    Error,
}

/// Whether a row is one line or wrapped prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowFlow {
    /// One truncated line.
    Line,
    /// Wrapped prose whose height is measured.
    Prose,
}

/// One fallback-body row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BodyRow {
    text: String,
    role: RowRole,
    flow: RowFlow,
}

impl BodyRow {
    fn line(text: impl Into<String>, role: RowRole) -> Self {
        Self { text: text.into(), role, flow: RowFlow::Line }
    }

    fn prose(text: impl Into<String>, role: RowRole) -> Self {
        Self { text: text.into(), role, flow: RowFlow::Prose }
    }

    /// The measured height at one text width.
    fn height(&self, app: &App, width: u16) -> u16 {
        match self.flow {
            RowFlow::Line => 1,
            RowFlow::Prose => prose_rows(app, &self.text, width),
        }
    }
}

/// The fallback bodies' rows. The mounted command, bulk, choice, and
/// properties bodies are the only renderers for their kinds.
fn body_rows(dialog: &Dialog) -> Vec<BodyRow> {
    let mut rows = Vec::new();
    match dialog.kind() {
        DialogKind::Confirm { body, consequence, .. } => {
            rows.push(BodyRow::prose(body.clone(), RowRole::Normal));
            if let Some(warning) = consequence.warning() {
                rows.push(BodyRow::line(String::new(), RowRole::Muted));
                rows.push(BodyRow::prose(warning.to_owned(), RowRole::Error));
            }
        }
        DialogKind::Conflict { name, .. } => {
            rows.push(BodyRow::prose(name.clone(), RowRole::Muted));
        }
        DialogKind::BulkRename { .. }
        | DialogKind::ArchiveFormat(_)
        | DialogKind::Picker(_)
        | DialogKind::Palette(_)
        | DialogKind::Properties(_)
        | DialogKind::Command(_) => {}
    }
    rows
}

/// The fallback body height at one text width.
fn body_height(app: &App, rows: &[BodyRow], width: u16) -> u16 {
    rows.iter().map(|row| row.height(app, width)).sum()
}

fn on_off(value: bool) -> &'static str {
    if value { "On" } else { "Off" }
}

/// The measured row count of one wrapped line of prose.
pub(super) fn prose_rows(app: &App, text: &str, width: u16) -> u16 {
    let width = usize::from(width);
    if width == 0 {
        return 0;
    }
    let measure = |candidate: &str| {
        app.session()
            .context()
            .measure_edit_text(candidate, app.width_method(), 0)
            .unwrap_or_else(|_| u32::try_from(candidate.chars().count()).unwrap_or(u32::MAX))
    };
    u16::try_from(crate::text::wrap(text, width, &measure).len()).unwrap_or(u16::MAX)
}

/// The shared choice model for whichever chooser is open.
fn choice_model(dialog: &Dialog) -> Option<ChoiceModel> {
    if let Some(palette) = dialog.palette() {
        return Some(palette_model(palette));
    }
    match dialog.kind() {
        DialogKind::Picker(picker) => Some(picker_model(picker)),
        DialogKind::ArchiveFormat(picker) => Some(format_model(picker)),
        _ => None,
    }
}

fn ready_status(count: usize) -> ChoiceStatus {
    if count == 0 { ChoiceStatus::Message("No matches".to_owned()) } else { ChoiceStatus::Message(String::new()) }
}

fn palette_model(palette: &Palette) -> ChoiceModel {
    let rows: Vec<ChoiceRow> = palette
        .visible()
        .map(|item| ChoiceRow {
            label: item.label().to_owned(),
            hint: item.hint().to_owned(),
            description: Some(format!("{} · {}", item.command(), item.help())),
        })
        .collect();
    ChoiceModel {
        filter: palette.filter().to_owned(),
        status: ready_status(palette.visible_len()),
        rows,
        selected: palette.selected_visible(),
        retry: false,
    }
}

fn picker_model(picker: &crate::shell::picker::Picker) -> ChoiceModel {
    use crate::shell::picker::PickerPhase;
    let (status, retry) = match picker.phase() {
        PickerPhase::Searching => (ChoiceStatus::Message("Searching…".to_owned()), false),
        PickerPhase::Empty => (ChoiceStatus::Message("No apps found".to_owned()), false),
        PickerPhase::Failed(reason) => (ChoiceStatus::Error(format!("Couldn't list apps · {reason}")), true),
        PickerPhase::Ready => (ready_status(picker.choices().len()), false),
    };
    let rows = picker
        .choices()
        .into_iter()
        .map(|choice| ChoiceRow { label: choice.name.clone(), hint: choice.id.stem().to_owned(), description: None })
        .collect();
    ChoiceModel { filter: picker.filter().to_owned(), status, rows, selected: picker.selected_visible(), retry }
}

fn format_model(picker: &crate::shell::picker::FormatPicker) -> ChoiceModel {
    let rows: Vec<ChoiceRow> = picker
        .choices()
        .map(|choice| ChoiceRow {
            label: choice.label().to_owned(),
            hint: format!(".{}", choice.extension()),
            description: Some(choice.tradeoff().to_owned()),
        })
        .collect();
    let status = ready_status(rows.len());
    ChoiceModel { filter: picker.filter().to_owned(), status, rows, selected: picker.selected_visible(), retry: false }
}

fn load_input(input: &Input, value: &str) {
    // A focused Input owns its text and undo history; the editor's copy trails
    // it by one runtime event. Rewriting it between keystrokes would clear undo.
    if !input.is_focused() && input.value() != value {
        input.set_value(value);
    }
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
    use super::{DialogGate, DialogView, bulk_preview_cap, dialog_border_sides};
    use crate::config::UiStyle;
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::shell::dialog::{Dialog, EditorField};
    use crate::shell::runtime::RuntimeEvent;
    use opentui::prelude::{Sides, Theme};
    use opentui::testing::TestApp;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a_solid_dialog_has_no_sides_and_an_outline_dialog_has_all_four() {
        assert_eq!(dialog_border_sides(UiStyle::Solid), Sides::NONE);
        assert_eq!(dialog_border_sides(UiStyle::Outline), Sides::ALL);
    }

    #[test]
    fn a_short_viewport_leaves_the_bulk_fixed_rows_room_first() {
        assert_eq!(bulk_preview_cap(11, UiStyle::Solid), 0, "the fixed rows fill an 11-row viewport");
        assert_eq!(bulk_preview_cap(15, UiStyle::Solid), 4);
    }

    #[test]
    fn the_conflict_action_labels_stay_inside_the_panel() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        for (vw, vh) in [(100_u16, 30_u16), (40, 12)] {
            let app = TestApp::new(vw, vh);
            let proxy = app.proxy();
            let mut view = DialogView::new(&app, &proxy, &Theme::dark());
            let dialog = Dialog::conflict("a.txt", true);
            let mut icons = IconRuntime::new();
            let gate = DialogGate::new();
            view.sync(&app, &dialog, &resolved, &proxy, (vw, vh), &mut icons, IconSettings::default(), &gate);
            let frame = app.render();
            let text = frame.text();
            let (panel_left, _panel_top, panel_width, _panel_height) = view.panel_rect;
            let width = usize::from(panel_width);
            let left = usize::from(panel_left);
            assert!(
                text.contains("This item") && text.contains("All remaining"),
                "both conflict row labels paint at {vw}x{vh}:\n{text}"
            );
            for label in ["Replace", "Keep Both", "Skip"] {
                let mut seen = 0;
                for line in text.lines().filter(|line| !line.contains("this item")) {
                    let mut from = 0;
                    while let Some(found) = line[from..].find(label) {
                        let column = from + found;
                        let cells = line[..column].chars().count();
                        assert!(
                            cells >= left && cells + label.chars().count() <= left + width,
                            "{label} at {cells} is outside {left}..{} at {vw}x{vh}",
                            left + width
                        );
                        seen += 1;
                        from = column + label.len();
                    }
                }
                assert_eq!(seen, 2, "{label} appears once per conflict row at {vw}x{vh}");
            }
        }
    }

    #[test]
    fn action_buttons_use_the_lit_text_palette() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::confirm("Delete", "Permanent?", crate::shell::dialog::Consequence::Reversible, "Confirm");
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        let frame = app.render();
        let text = frame.text();
        let locate = |needle: &str| {
            let line = text.lines().position(|line| line.contains(needle)).expect(needle);
            let source = text.lines().nth(line).expect(needle);
            let column = source[..source.find(needle).expect(needle)].chars().count();
            (u32::try_from(column).expect("column"), u32::try_from(line).expect("row"))
        };
        let cancel = locate("Cancel");
        let confirm = locate("Confirm");
        let cell = |(x, y): (u32, u32)| frame.cell(x, y).expect("cell").clone();
        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        assert_eq!(cell(cancel).fg, base, "the selected button is lit text");
        assert_eq!(cell(cancel).bg, surface, "a lit action paints no background box");
        assert_eq!(cell(confirm).fg, muted, "a resting button is muted");
        assert_eq!(cell(confirm).bg, surface, "a resting button keeps the panel surface");
    }

    #[test]
    fn hovering_an_action_button_sends_its_index() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::confirm("Delete", "Permanent?", crate::shell::dialog::Consequence::Reversible, "Confirm");
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);

        let captured = Rc::new(Cell::new(None));
        let sink = Rc::clone(&captured);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::State(crate::shell::state::ShellEvent::ActionHover(index)) = event {
                sink.set(Some(*index));
            }
        });
        let frame = app.render();
        let text = frame.text();
        let line = text.lines().position(|line| line.contains("Confirm")).expect("the action row");
        let source = text.lines().nth(line).expect("Confirm");
        let column = source[..source.find("Confirm").expect("Confirm")].chars().count();
        app.hover(u16::try_from(column).expect("column"), u16::try_from(line).expect("row"));
        assert_eq!(captured.get(), Some(1), "the second action reports its flat index");
    }

    #[test]
    fn a_disabled_action_is_dim_and_never_clickable() {
        use opentui::prelude::Attributes;
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        // An empty stem makes the bulk plan invalid, so Rename is disabled.
        let dialog = Dialog::bulk(vec![std::path::PathBuf::from("/tmp/a.txt")]);
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        let frame = app.render();
        let text = frame.text();
        let line =
            text.lines().position(|line| line.contains("Cancel") && line.contains("Rename")).expect("the action row");
        let source = text.lines().nth(line).expect("Rename");
        let column = source[..source.find("Rename").expect("Rename")].chars().count();
        let cell = frame.cell(u32::try_from(column).expect("column"), u32::try_from(line).expect("row")).expect("cell");
        assert!(cell.attributes.contains(Attributes::DIM), "a disabled action is dim");
        assert_eq!(
            cell.fg,
            crate::shell::theme_adapter::to_open_color(resolved.text_muted),
            "a disabled action is muted"
        );
    }

    #[test]
    fn the_format_model_shows_the_extension_hint_and_a_cursor_following_description() {
        use crate::fs::archive::write::CompressChoice;
        let mut picker = crate::shell::picker::FormatPicker::new(Vec::new(), CompressChoice::default_choice());
        let first = super::format_model(&picker);
        assert!(first.rows.iter().all(|row| row.hint.starts_with('.')), "the hint is the extension");
        let first_description = first.rows.get(first.selected.expect("cursor")).and_then(|row| row.description.clone());
        assert!(first_description.is_some(), "Compress describes its choice");
        picker.move_cursor(true);
        let second = super::format_model(&picker);
        let second_description =
            second.rows.get(second.selected.expect("cursor")).and_then(|row| row.description.clone());
        assert_ne!(first_description, second_description, "the footer follows the cursor");
    }

    #[test]
    fn the_picker_model_has_no_description_footer_and_its_filter_narrows_rows() {
        use crate::desktop::apps::{AppChoice, AppId};
        let mut picker = crate::shell::picker::Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 1);
        picker.settle(
            1,
            crate::shell::picker::PickerOutcome::Apps(vec![
                AppChoice {
                    id: AppId::new("firefox.desktop"),
                    name: "Firefox".to_owned(),
                    file: std::path::PathBuf::from("/apps/firefox.desktop"),
                    default: true,
                },
                AppChoice {
                    id: AppId::new("files.desktop"),
                    name: "Files".to_owned(),
                    file: std::path::PathBuf::from("/apps/files.desktop"),
                    default: false,
                },
            ]),
        );
        let model = super::picker_model(&picker);
        assert!(model.rows.iter().all(|row| row.description.is_none()), "Open With keeps its height");
        picker.set_filter("fire".to_owned());
        let filtered = super::picker_model(&picker);
        assert_eq!(filtered.rows.len(), 1);
        assert_eq!(filtered.rows[0].label, "Firefox");
    }

    #[test]
    fn a_long_confirm_body_wraps_and_the_warning_is_destructive_only() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let body = "a long confirm body that keeps going and going so it cannot fit on one line at all";
        let render = |consequence| {
            let app = TestApp::new(60, 20);
            let proxy = app.proxy();
            let mut view = DialogView::new(&app, &proxy, &Theme::dark());
            let mut icons = IconRuntime::new();
            let gate = DialogGate::new();
            let dialog = Dialog::confirm("Delete", body, consequence, "Delete");
            view.sync(&app, &dialog, &resolved, &proxy, (60, 20), &mut icons, IconSettings::default(), &gate);
            app.render().text()
        };
        let destructive = render(crate::shell::dialog::Consequence::Destructive);
        for word in body.split_whitespace() {
            assert!(destructive.contains(word), "{word} is truncated: {destructive}");
        }
        assert!(destructive.contains("can't be undone"));
        let reversible = render(crate::shell::dialog::Consequence::Reversible);
        assert!(!reversible.contains("can't be undone"), "a reversible action carries no warning");
    }

    #[test]
    fn the_dialog_gate_resolves_a_remapped_navigation_stroke() {
        use crate::keys::action::Action;
        let gate = DialogGate::new();
        gate.set_nav(vec![("ctrl+n".to_owned(), Action::MoveDown)]);
        assert_eq!(gate.action("ctrl+n"), Some(Action::MoveDown));
        assert_eq!(gate.action("down"), None, "only the live table answers");
    }

    #[test]
    fn every_dialog_kind_paints_inside_its_panel_at_40x12() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(40, 12);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let path = std::path::PathBuf::from("/tmp/a.txt");
        let dialogs = vec![
            Dialog::confirm("Delete", "Permanent?", crate::shell::dialog::Consequence::Destructive, "Delete"),
            Dialog::conflict("a.txt", true),
            Dialog::bulk(vec![path.clone()]),
            Dialog::command(crate::shell::command_editor::CommandEditor::new()),
            Dialog::with_picker(crate::shell::picker::Picker::new(path.clone(), 1)),
            Dialog::with_properties(crate::shell::properties::Properties::single(path.clone(), 1, false, false)),
            Dialog::archive_format(vec![path], crate::fs::archive::write::CompressChoice::default_choice()),
        ];
        for dialog in dialogs {
            view.sync(&app, &dialog, &resolved, &proxy, (40, 12), &mut icons, IconSettings::default(), &gate);
            let frame = app.render();
            let (left, top, width, height) = view.panel_rect;
            for (index, cell) in frame.cells.iter().enumerate() {
                if cell.symbol.trim().is_empty() {
                    continue;
                }
                let width_u32 = frame.width;
                let x = u32::try_from(index).unwrap_or(0) % width_u32;
                let y = u32::try_from(index).unwrap_or(0) / width_u32;
                assert!(
                    x >= u32::from(left)
                        && x < u32::from(left) + u32::from(width)
                        && y >= u32::from(top)
                        && y < u32::from(top) + u32::from(height),
                    "{} at ({x},{y}) is outside the panel ({left},{top},{width},{height}) for {dialog:?}",
                    cell.symbol
                );
            }
        }
    }

    #[test]
    fn the_picker_hint_is_muted_in_both_selected_and_resting_rows() {
        use crate::desktop::apps::{AppChoice, AppId};
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut picker = crate::shell::picker::Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 1);
        picker.settle(
            1,
            crate::shell::picker::PickerOutcome::Apps(vec![
                AppChoice {
                    id: AppId::new("firefox.desktop"),
                    name: "Firefox".to_owned(),
                    file: std::path::PathBuf::from("/apps/firefox.desktop"),
                    default: true,
                },
                AppChoice {
                    id: AppId::new("files.desktop"),
                    name: "Files".to_owned(),
                    file: std::path::PathBuf::from("/apps/files.desktop"),
                    default: false,
                },
            ]),
        );
        let dialog = Dialog::with_picker(picker);
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        let frame = app.render();
        let text = frame.text();
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        for hint in ["firefox", "files"] {
            let line_index = text.lines().position(|line| line.contains(hint)).expect(hint);
            let line = text.lines().nth(line_index).expect(hint);
            let column = line[..line.find(hint).expect(hint)].chars().count();
            let cell = frame
                .cell(u32::try_from(column).expect("column"), u32::try_from(line_index).expect("row"))
                .expect("cell");
            assert_eq!(cell.fg, muted, "the {hint} hint is muted");
        }
    }

    #[test]
    fn the_focused_command_field_uses_the_selected_surface() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut dialog = Dialog::command(crate::shell::command_editor::CommandEditor::new());
        dialog.editor_mut().expect("editor").focus = EditorField::Timeout;
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        let frame = app.render();
        let text = frame.text();
        let cell_at = |line_index: usize, needle: &str| {
            let line = text.lines().nth(line_index).expect(needle);
            let column = line[..line.find(needle).expect(needle)].chars().count();
            frame
                .cell(u32::try_from(column).expect("column"), u32::try_from(line_index).expect("row"))
                .expect("cell")
                .clone()
        };
        let timeout_line = text
            .lines()
            .position(|line| line.contains("60000 ms"))
            .unwrap_or_else(|| panic!("the timeout row:\n{text}"));
        let focused = cell_at(timeout_line, "60000 ms");
        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        assert_eq!(focused.bg, selected);
        assert_eq!(focused.fg, base);
        let focused_label = cell_at(timeout_line, "Timeout");
        assert_eq!(focused_label.bg, selected, "the field label follows the value");
        assert_eq!(focused_label.fg, base);

        let shell_line = text.lines().position(|line| line.contains("Shell")).expect("the shell row");
        let resting = cell_at(shell_line, "Off");
        assert_eq!(resting.bg, surface);
        assert_eq!(resting.fg, muted);
        let resting_label = cell_at(shell_line, "Shell");
        assert_eq!(resting_label.bg, surface, "a resting label stays on the panel surface");
        assert_eq!(resting_label.fg, muted);
    }

    #[test]
    fn a_non_text_editor_field_releases_the_text_input() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut dialog = Dialog::command(crate::shell::command_editor::CommandEditor::new());
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        assert!(view.editor.label_focused(), "the first field is the Label input");
        dialog.editor_mut().expect("editor").focus = EditorField::Shell;
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        assert!(!view.editor.label_focused(), "a non-text field hands the keyboard to the panel");
    }

    #[test]
    fn the_command_editor_mounts_surface_check_icons() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::command(crate::shell::command_editor::CommandEditor::new());
        view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        let checks = view.editor.surface_checks();
        assert_eq!(checks.len(), 4, "every surface has a checkbox");
        for (field, role, slot, presentation) in checks {
            assert_eq!(role, crate::icons::catalog::CHECK_ROLE, "{field:?}");
            assert_eq!((slot.width(), slot.height()), (2, 1), "{field:?} uses a 2x1 slot");
            assert!(
                !matches!(presentation, crate::icons::view::IconSlotPresentation::Empty),
                "{field:?} mounts the catalog glyph: {presentation:?}"
            );
        }
    }

    #[test]
    fn the_editor_height_counts_only_visible_rows() {
        let editor = crate::shell::command_editor::CommandEditor::new();
        let base = super::CommandEditorView::rows(&editor);
        let mut with_error = editor.clone();
        with_error.error = Some("bad".to_owned());
        assert_eq!(super::CommandEditorView::rows(&with_error), base + 1);
        let mut with_both = with_error;
        with_both.test = Some("ok".to_owned());
        assert_eq!(super::CommandEditorView::rows(&with_both), base + 2);
    }

    #[test]
    fn many_paints_register_one_close_click() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let dialog = Dialog::confirm("Confirm", "Body", crate::shell::dialog::Consequence::Reversible, "Confirm");
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let count = Rc::new(Cell::new(0_usize));
        let counter = Rc::clone(&count);
        app.on_message(move |_, event: &RuntimeEvent| {
            if matches!(event, RuntimeEvent::State(crate::shell::state::ShellEvent::CloseDialog)) {
                counter.set(counter.get().saturating_add(1));
            }
        });
        let settings = IconSettings::default();
        for _ in 0..50 {
            view.sync(&app, &dialog, &resolved, &proxy, (100, 30), &mut icons, settings, &gate);
        }
        let frame = app.render();
        let header = frame
            .text()
            .lines()
            .position(|line| line.contains("Confirm"))
            .and_then(|line| u16::try_from(line).ok())
            .expect("the title row");
        let left = (100 - super::WIDTH) / 2;
        app.click(left.saturating_add(60), header);
        app.advance(std::time::Duration::from_millis(40));
        assert_eq!(count.get(), 1, "one close event per click");
    }

    #[test]
    fn the_palette_model_carries_label_hint_and_command_help() {
        let palette = crate::shell::palette::Palette::new(&crate::keys::presets::BindingTable::defaults());
        let model = super::palette_model(&palette);
        assert_eq!(model.rows.len(), palette.visible_len());
        let first = model.rows.first().expect("a palette row");
        assert_eq!(first.label, "Quit", "the first action paints its label");
        assert!(!first.hint.is_empty(), "a bound action paints its shortcut");
        let description = first.description.as_deref().expect("a palette description");
        assert!(description.starts_with("app.quit · "), "the description names the command: {description}");
        assert_eq!(model.status, super::ChoiceStatus::Message(String::new()), "matches paint no status");
        assert_eq!(model.selected, Some(0), "the palette opens on the first row");
    }

    #[test]
    fn the_palette_status_is_no_matches_only_at_zero() {
        let mut palette = crate::shell::palette::Palette::new(&crate::keys::presets::BindingTable::defaults());
        palette.set_filter("zzzz-no-such-command".to_owned());
        let model = super::palette_model(&palette);
        assert_eq!(model.rows.len(), 0);
        assert_eq!(model.status, super::ChoiceStatus::Message("No matches".to_owned()));
    }

    #[test]
    fn an_old_picker_filter_does_not_leak_into_a_new_palette() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();

        let mut picker =
            Dialog::archive_format(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        picker.choice_filter("zip".to_owned());
        view.sync(&app, &picker, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        assert_eq!(view.choice.filter_value(), "zip", "the picker filter reaches the shared field");

        view.hide();
        let palette =
            Dialog::with_palette(crate::shell::palette::Palette::new(&crate::keys::presets::BindingTable::defaults()));
        view.sync(&app, &palette, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        assert_eq!(view.choice.filter_value(), "", "the new palette starts from an empty filter");
    }

    #[test]
    fn a_reset_clears_the_focused_filter() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut picker =
            Dialog::archive_format(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        picker.choice_filter("zip".to_owned());
        view.sync(&app, &picker, &resolved, &proxy, (100, 30), &mut icons, IconSettings::default(), &gate);
        assert!(view.choice.filter_focused(), "the shared field owns typing");
        assert_eq!(view.choice.filter_value(), "zip");

        view.choice.reset_filter();

        assert_eq!(view.choice.filter_value(), "", "a reset clears even a focused field");
    }
}

/// Framework gate so input knows a dialog is open and which keys navigate it.
#[derive(Debug, Clone)]
pub(crate) struct DialogGate {
    open: std::rc::Rc<std::cell::Cell<bool>>,
    text: std::rc::Rc<std::cell::Cell<bool>>,
    bulk: std::rc::Rc<std::cell::Cell<bool>>,
    nav: std::rc::Rc<std::cell::RefCell<Vec<(String, crate::keys::action::Action)>>>,
}

impl DialogGate {
    pub(crate) fn new() -> Self {
        Self {
            open: std::rc::Rc::new(std::cell::Cell::new(false)),
            text: std::rc::Rc::new(std::cell::Cell::new(false)),
            bulk: std::rc::Rc::new(std::cell::Cell::new(false)),
            nav: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
        }
    }

    pub(crate) fn set(&self, open: bool) {
        self.open.set(open);
        if !open {
            self.text.set(false);
            self.bulk.set(false);
        }
    }

    pub(crate) fn set_bulk(&self, bulk: bool) {
        self.bulk.set(bulk);
    }

    pub(crate) fn bulk(&self) -> bool {
        self.bulk.get()
    }

    pub(crate) fn open(&self) -> bool {
        self.open.get()
    }

    pub(crate) fn set_text(&self, text: bool) {
        self.text.set(text);
    }

    pub(crate) fn text(&self) -> bool {
        self.text.get()
    }

    /// Replaces the live navigation bindings.
    pub(crate) fn set_nav(&self, nav: Vec<(String, crate::keys::action::Action)>) {
        self.nav.replace(nav);
    }

    /// The action one canonical stroke owns, when it is a dialog key.
    pub(crate) fn action(&self, stroke: &str) -> Option<crate::keys::action::Action> {
        self.nav.borrow().iter().find(|(candidate, _)| candidate == stroke).map(|(_, action)| *action)
    }
}
