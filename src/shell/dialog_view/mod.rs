//! The modal dialog view.
//!
//! A full-screen scrim and one centered panel. Destructive rows carry the error
//! tint; the command editor mounts native `Input` fields and a live preview.

mod picker;
mod properties;
mod props_toggles;

use super::dialog::{Dialog, DialogKind, EditorField};
use super::runtime::RuntimeEvent;
use super::state::ShellEvent;
use crate::config::UiStyle;
use crate::fs::bulk_rename::{NumberStyle, preview_names};
use crate::icons::IconSettings;
use crate::icons::catalog::CLOSE_ROLE;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Input, Justify, Length, MouseButton,
    MouseEventKind, MousePointer, Sides, Text, Theme, View, Widget,
};
use picker::PickerBody;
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
    picker: PickerBody,
    properties: PropertiesBody,
    props_toggles: PropsToggles,
    rows: View,
    action_gap: View,
    buttons: View,
    signature: Vec<String>,
    ui_style: UiStyle,
    close_hover_surface: std::rc::Rc<std::cell::Cell<OpenColor>>,
    close_resting_surface: std::rc::Rc<std::cell::Cell<OpenColor>>,
    close_registered: bool,
}

/// The persistent command editor fields.
struct CommandEditorView {
    root: View,
    label: Input,
    command: Input,
    meta: Text,
    surfaces: Text,
    icon: Input,
    timeout: Text,
    preview: Text,
    error: Text,
    test: Text,
}

impl CommandEditorView {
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
        let meta = Text::new(app, "").height(1).padding_x(1).selectable(false);
        let surfaces = Text::new(app, "").height(1).padding_x(1).selectable(false);
        let timeout = Text::new(app, "").height(1).selectable(false);
        let preview = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        let error = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        let test = Text::new(app, "").height(1).padding_x(1).truncate(true).selectable(false);
        root.add(&field_row(app, "Label", &label));
        root.add(&field_row(app, "Command", &command));
        root.add(&meta);
        root.add(&surfaces);
        let icon_row = View::new(app).row().height(1).padding_x(1).gap(1);
        icon_row.add(&Text::new(app, "Icon").width(8).selectable(false));
        icon_row.add(&icon);
        icon_row.add(&timeout);
        root.add(&icon_row);
        root.add(&preview);
        root.add(&error);
        root.add(&test);
        Self { root, label, command, meta, surfaces, icon, timeout, preview, error, test }
    }

    fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    fn color(&self, resolved: &ResolvedTheme, surface: OpenColor) {
        let text = super::theme_adapter::to_open_color(resolved.text_base);
        let selected = super::theme_adapter::to_open_color(resolved.surface_selected);
        let text_selection = super::theme_adapter::text_selection_colors(resolved);
        for input in [&self.label, &self.command, &self.icon] {
            input.colors(text, surface).focused_colors(text, selected).selection_colors(text_selection);
        }
        let muted = super::theme_adapter::to_open_color(resolved.text_muted);
        for text_widget in [&self.meta, &self.surfaces, &self.timeout, &self.preview, &self.test] {
            text_widget.fg(muted);
        }
        self.error.fg(super::theme_adapter::to_open_color(resolved.feedback_error));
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
            chip.fg(super::theme_adapter::to_open_color(if active { resolved.accent } else { resolved.text_muted }))
                .bg(if active { selected } else { surface });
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
            .bg(super::surfaces::modal_scrim())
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
        let props_toggles = PropsToggles::new(app, proxy);
        header.add(&title);
        header.add(props_toggles.root());
        header.add(&View::new(app).grow(1.0));
        header.add(&close_root);
        let header_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let rows = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let action_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let buttons = View::new(app).row().width(Length::Percent(100.0)).justify(Justify::End).gap(2).padding_x(1);
        panel.add(&header);
        panel.add(&header_gap);
        let editor = CommandEditorView::new(app, proxy);
        editor.set_visible(false);
        let bulk = BulkView::new(app, proxy);
        bulk.set_visible(false);
        panel.add(&editor.root);
        panel.add(&bulk.root);
        let picker = PickerBody::new(app, proxy);
        picker.set_visible(false);
        panel.add(picker.root());
        let properties = PropertiesBody::new(app);
        properties.set_visible(false);
        panel.add(properties.root());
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
            editor,
            bulk,
            picker,
            properties,
            props_toggles,
            rows,
            action_gap,
            buttons,
            signature: Vec::new(),
            ui_style: UiStyle::Solid,
            close_hover_surface: std::rc::Rc::new(std::cell::Cell::new(OpenColor::TRANSPARENT)),
            close_resting_surface: std::rc::Rc::new(std::cell::Cell::new(OpenColor::TRANSPARENT)),
            close_registered: false,
        };
        view.apply_ui_style(UiStyle::Solid);
        view
    }

    /// Applies the live interface style.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        let border = dialog_border_sides(ui_style);
        // A floating dialog keeps its fill in Outline mode; only the border
        // changes. Workspace chrome is what goes transparent.
        let surface = OpenColor::rgb(0x18, 0x18, 0x18);
        self.panel.border_sides(border).bg(surface);
        self.header.bg(surface);
        self.header_gap.bg(surface);
        self.action_gap.bg(surface);
        self.bulk.root.bg(surface);
        self.picker.root().bg(surface);
        self.properties.root().bg(surface);
        self.rows.bg(surface);
        self.buttons.bg(surface);
        self.close_root.bg(surface);
    }

    pub(crate) fn hide(&mut self) {
        self.scrim.visible(false);
        self.panel.visible(false);
        self.editor.set_visible(false);
        self.bulk.set_visible(false);
        self.picker.set_visible(false);
        self.properties.set_visible(false);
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
        let picker = dialog.picker();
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
        self.picker.set_visible(picker.is_some());
        self.properties.set_visible(properties.is_some());
        self.panel.focusable(!bulk && picker.is_none() && properties.is_none());
        self.rows.visible(editor.is_none() && !bulk && picker.is_none() && properties.is_none());
        self.action_gap.visible(picker.is_none() && properties.is_none());
        self.buttons.visible(picker.is_none() && properties.is_none());
        gate.set_text(editor.is_some_and(|editor| editor.focus.is_text()) || bulk || picker.is_some());
        gate.set_bulk(bulk);
        let border = match self.ui_style {
            UiStyle::Solid => 0,
            UiStyle::Outline => 2,
        };
        // The picker and properties bodies hide the gap and button rows, so
        // their chrome is only the vertical padding, the header, and its gap.
        let chrome = border + if picker.is_some() || properties.is_some() { 4 } else { 6 };
        let content = if editor.is_some() {
            8
        } else if let Some(picker) = picker {
            picker::body_height(picker)
        } else if let Some(properties) = properties {
            properties::body_height(properties)
        } else if bulk {
            let cap = u16::try_from(bulk_preview_cap(viewport.1, self.ui_style)).unwrap_or(1);
            u16::try_from(bulk_rows(dialog).min(15)).unwrap_or(1).min(cap).saturating_add(5)
        } else {
            u16::try_from(rows.len()).unwrap_or(1)
        };
        let height = content.saturating_add(chrome);
        let width = if bulk {
            BULK_WIDTH
        } else if picker.is_some() {
            PICKER_WIDTH
        } else if properties.is_some() {
            PROPS_WIDTH
        } else {
            WIDTH
        };
        let left = viewport.0.saturating_sub(width) / 2;
        let top = viewport.1.saturating_sub(height) / 2;
        let surface = resolved.surface_raised;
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
        self.picker.root().bg(super::theme_adapter::to_open_color(surface));
        self.rows.bg(super::theme_adapter::to_open_color(surface));
        self.properties.root().bg(super::theme_adapter::to_open_color(surface));
        self.buttons.bg(super::theme_adapter::to_open_color(surface));
        self.title.set_text(format!("  {}", dialog.title()));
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
        self.editor.color(resolved, super::theme_adapter::to_open_color(surface));
        if let Some(editor) = editor {
            self.sync_editor(editor);
        } else if let Some(picker) = picker {
            let picker_surface = super::theme_adapter::to_open_color(surface);
            self.picker.color(resolved, picker_surface);
            self.picker.sync(app, picker, resolved, picker_surface, proxy);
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
            self.sync_bulk(app, dialog, resolved, surface);
        } else {
            self.panel.focus();
        }
        let mut signature: Vec<String> = rows.iter().map(|(text, _)| text.clone()).collect();
        signature.push(format!("selected:{}", dialog.selected()));
        if let Some(editor) = editor {
            signature.push(format!("existing:{}", editor.existing));
        }
        signature.extend(dialog.actions().iter().map(|action| format!("action:{action}")));
        if signature != self.signature {
            self.signature = signature;
            if editor.is_none() && !bulk {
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
            }
            self.buttons.clear();
            if picker.is_some() || properties.is_some() {
                return;
            }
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

    fn sync_editor(&self, editor: &super::dialog::CommandEditor) {
        load_input(&self.editor.label, &editor.command.label);
        load_input(&self.editor.command, &editor.command.run);
        load_input(&self.editor.icon, &editor.command.icon);
        self.editor.meta.set_text(format!(
            "Shell {} · Targets {} · Folder {} · Mode {}",
            on_off(editor.command.shell),
            editor.command.targets.as_str(),
            editor.command.folder.as_str(),
            editor.command.mode.as_str()
        ));
        self.editor.surfaces.set_text(format!(
            "Surfaces {} · Confirm {} · Refresh {}",
            editor.command.surface_tokens().join(", "),
            on_off(editor.command.confirm),
            on_off(editor.command.refresh)
        ));
        self.editor.timeout.set_text(format!("{} ms", editor.command.timeout_ms));
        self.editor.preview.set_text(format!("Preview   {}", editor.preview()));
        self.editor.error.set_text(editor.error.clone().unwrap_or_default());
        self.editor.error.visible(editor.error.is_some());
        self.editor.test.set_text(editor.test.clone().unwrap_or_default());
        self.editor.test.visible(editor.test.is_some());
        match editor.focus {
            EditorField::Label => self.editor.label.focus(),
            EditorField::Command => self.editor.command.focus(),
            EditorField::Icon => self.editor.icon.focus(),
            _ => self.panel.focus(),
        }
    }
}

impl DialogView {
    fn sync_bulk(&self, app: &App, dialog: &Dialog, resolved: &ResolvedTheme, surface: crate::theme::Color) {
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
        let name_width = usize::from(BULK_WIDTH.saturating_sub(11)) / 2;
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
        DialogKind::ArchiveFormat(picker) => {
            for format in picker.choices() {
                let marker = if Some(*format) == picker.selected_choice() { "▶" } else { " " };
                rows.push((format!("{marker} {}", format.label()), if marker == "▶" { 2 } else { 0 }));
            }
            rows.push((String::new(), 2));
            rows.push(("The archive lands beside the selection.".to_owned(), 1));
        }
        DialogKind::Picker(_) | DialogKind::Properties(_) => {}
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
    use crate::shell::dialog::Dialog;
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
    fn many_paints_register_one_close_click() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let dialog = Dialog::confirm("Confirm", "Body");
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
        let left = (100 - super::WIDTH) / 2;
        let top: u16 = (30 - 9) / 2;
        app.render();
        app.click(left.saturating_add(60), top.saturating_add(1));
        app.advance(std::time::Duration::from_millis(40));
        assert_eq!(count.get(), 1, "one close event per click");
    }
}

/// Framework gate so input knows a dialog is open.
#[derive(Debug, Clone)]
pub(crate) struct DialogGate(
    std::rc::Rc<std::cell::Cell<bool>>,
    std::rc::Rc<std::cell::Cell<bool>>,
    std::rc::Rc<std::cell::Cell<bool>>,
);

impl DialogGate {
    pub(crate) fn new() -> Self {
        Self(
            std::rc::Rc::new(std::cell::Cell::new(false)),
            std::rc::Rc::new(std::cell::Cell::new(false)),
            std::rc::Rc::new(std::cell::Cell::new(false)),
        )
    }

    pub(crate) fn set(&self, open: bool) {
        self.0.set(open);
        if !open {
            self.1.set(false);
            self.2.set(false);
        }
    }

    pub(crate) fn set_bulk(&self, bulk: bool) {
        self.2.set(bulk);
    }

    pub(crate) fn bulk(&self) -> bool {
        self.2.get()
    }

    pub(crate) fn open(&self) -> bool {
        self.0.get()
    }

    pub(crate) fn set_text(&self, text: bool) {
        self.1.set(text);
    }

    pub(crate) fn text(&self) -> bool {
        self.1.get()
    }
}
