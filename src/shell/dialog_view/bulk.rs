//! The bulk-rename body: stem field, numbering chips, and the live preview.

use super::{
    App, AppProxy, Container, Dialog, DialogView, Input, Length, MousePointer, NumberStyle, ResolvedTheme,
    RuntimeEvent, Text, UiStyle, View, Widget, preview_names, truncate,
};

/// The bulk-rename fields: stem input, numbering chips, and live preview.
pub(super) struct BulkView {
    pub(super) root: View,
    pub(super) input: Input,
    chips: [Text; 3],
    labels: [Text; 3],
    preview: View,
    error: Text,
}

impl BulkView {
    pub(super) fn new(app: &App, proxy: &AppProxy) -> Self {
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

    pub(super) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    fn color(&self, resolved: &ResolvedTheme, surface: crate::theme::Color, style: NumberStyle) {
        let surface = crate::shell::theme_adapter::to_open_color(surface);
        let text = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        self.input
            .colors(text, surface)
            .focused_colors(text, selected)
            .selection_colors(crate::shell::theme_adapter::text_selection_colors(resolved));
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        for label in &self.labels {
            label.fg(muted);
        }
        for chip in &self.chips {
            let active = chip.text() == style.label();
            let paint = crate::shell::option::paint(
                if active {
                    crate::shell::option::OptionState::Selected
                } else {
                    crate::shell::option::OptionState::Resting
                },
                resolved,
                surface,
            );
            // The active numbering chip keeps the accent as its text color.
            chip.fg(if active {
                crate::shell::theme_adapter::to_open_color(resolved.accent)
            } else {
                paint.foreground
            })
            .bg(paint.background)
            .mouse_pointer(paint.pointer);
        }
        self.error.fg(crate::shell::theme_adapter::to_open_color(resolved.feedback_error));
    }
}

impl DialogView {
    pub(super) fn sync_bulk(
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
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let accent = crate::shell::theme_adapter::to_open_color(resolved.accent);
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

pub(super) fn bulk_preview_cap(viewport_height: u16, ui_style: UiStyle) -> usize {
    let border = match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    };
    usize::from(viewport_height.saturating_sub(border + 6 + 5))
}

pub(super) fn bulk_rows(dialog: &Dialog) -> usize {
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

/// The bulk name column label width.
const BULK_LABEL_W: u16 = 9;
