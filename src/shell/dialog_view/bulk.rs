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
        cap: usize,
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
        let preview = bulk_preview(dialog, cap);
        let paths = dialog.bulk_paths().unwrap_or_default();
        let name_width = usize::from(available.saturating_sub(11)) / 2;
        let mut error = None;
        if stem.trim().is_empty() {
            if dialog.bulk_attempted() {
                error = dialog.preview().and_then(|preview| preview.as_ref().err()).map(ToString::to_string);
            }
        } else {
            match dialog.preview() {
                Some(Ok(plan)) => {
                    for pair in plan.preview().iter().take(preview.names) {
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
                }
                Some(Err(reason)) => {
                    error = Some(reason.to_string());
                    for pair in preview_names(stem.trim(), style, paths).iter().take(preview.names) {
                        let old =
                            pair.from.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                        let new = pair.to.to_string_lossy();
                        let row = View::new(app).row().height(1).padding_x(1).gap(1);
                        row.add(&Text::new(app, truncate(&old, name_width)).height(1).fg(muted).selectable(false));
                        row.add(&Text::new(app, "→").height(1).fg(muted).selectable(false));
                        row.add(&Text::new(app, truncate(&new, name_width)).height(1).fg(accent).selectable(false));
                        self.bulk.preview.add(&row);
                    }
                }
                None => {}
            }
        }
        if stem.trim().is_empty() {
            for path in paths.iter().take(preview.names) {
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
        if preview.overflow {
            let more = dialog.bulk_len().unwrap_or(0).saturating_sub(preview.names);
            let row = View::new(app).row().height(1).padding_x(1);
            row.add(&Text::new(app, format!("… {more} more")).height(1).fg(muted).selectable(false));
            self.bulk.preview.add(&row);
        }
        let showing = error.is_some() && (!stem.trim().is_empty() || dialog.bulk_attempted());
        self.bulk.error.set_text(error.unwrap_or_default());
        self.bulk.error.visible(showing);
    }
}

/// The most preview rows a bulk dialog paints, overflow row included.
const BULK_PREVIEW_MAX: usize = 15;

/// The preview rows one bulk dialog paints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BulkPreview {
    /// The name rows painted.
    pub(super) names: usize,
    /// Whether an overflow row accounts for the rest.
    pub(super) overflow: bool,
}

impl BulkPreview {
    /// Every painted preview row.
    pub(super) fn rows(self) -> usize {
        self.names.saturating_add(usize::from(self.overflow))
    }
}

/// The preview name rows the dialog could paint, before the viewport cap.
fn bulk_name_count(dialog: &Dialog) -> usize {
    if dialog.bulk_stem().is_some_and(|stem| stem.trim().is_empty()) {
        dialog.bulk_len().unwrap_or(0).min(crate::fs::bulk_rename::PREVIEW_LIMIT)
    } else {
        match dialog.preview() {
            Some(Ok(plan)) => plan.preview().len(),
            Some(Err(_)) => dialog.bulk_len().unwrap_or(0).min(crate::fs::bulk_rename::PREVIEW_LIMIT),
            None => 0,
        }
    }
}

/// The one owner of the preview row window: capped names and the overflow row.
///
/// The overflow row is taken from `cap`, never added past it, so the height
/// solved from this plan always fits the rows painted from it.
pub(super) fn bulk_preview(dialog: &Dialog, cap: usize) -> BulkPreview {
    let total = dialog.bulk_len().unwrap_or(0);
    let mut names = bulk_name_count(dialog).min(cap);
    let overflow = total > names && cap > 0;
    if overflow && names == cap {
        names = names.saturating_sub(1);
    }
    BulkPreview { names, overflow }
}

/// The preview row cap for one viewport, viewport and panel maximum combined.
pub(super) fn bulk_preview_cap(viewport_height: u16, ui_style: UiStyle) -> usize {
    let border = match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    };
    usize::from(viewport_height.saturating_sub(border + 6 + 5)).min(BULK_PREVIEW_MAX)
}

/// The bulk name column label width.
const BULK_LABEL_W: u16 = 9;

#[cfg(test)]
mod tests {
    use super::{BulkPreview, bulk_preview, bulk_preview_cap};
    use crate::config::UiStyle;
    use crate::shell::dialog::Dialog;
    use std::path::PathBuf;

    fn paths(count: usize) -> Vec<PathBuf> {
        (0..count).map(|index| PathBuf::from(format!("/tmp/tfm-bulk-{index}.txt"))).collect()
    }

    fn planned(count: usize) -> Dialog {
        let mut dialog = Dialog::bulk(paths(count));
        dialog.set_bulk_stem("renamed".to_owned());
        dialog
    }

    #[test]
    fn the_cap_never_exceeds_the_panel_maximum() {
        assert_eq!(bulk_preview_cap(100, UiStyle::Solid), 15, "a tall viewport stops at the panel maximum");
        assert_eq!(bulk_preview_cap(15, UiStyle::Solid), 4);
        assert_eq!(bulk_preview_cap(11, UiStyle::Solid), 0, "the fixed rows fill an 11-row viewport");
    }

    #[test]
    fn a_plan_longer_than_the_cap_keeps_an_overflow_row() {
        let dialog = planned(9);
        let preview = bulk_preview(&dialog, 4);
        assert_eq!(preview, BulkPreview { names: 3, overflow: true }, "the indicator takes the last capped row");
        assert_eq!(preview.rows(), 4, "the paint never exceeds the cap");
    }

    #[test]
    fn a_plan_that_fits_paints_every_name_without_overflow() {
        let dialog = planned(3);
        assert_eq!(bulk_preview(&dialog, 4), BulkPreview { names: 3, overflow: false });
    }

    #[test]
    fn a_zero_cap_paints_nothing() {
        assert_eq!(bulk_preview(&planned(9), 0), BulkPreview { names: 0, overflow: false });
    }

    #[test]
    fn the_overflow_count_is_the_unpainted_remainder() {
        // Ten names, a cap of five: four names plus the indicator, six hidden.
        let preview = bulk_preview(&planned(10), 5);
        assert_eq!(preview, BulkPreview { names: 4, overflow: true });
        assert_eq!(10 - preview.names, 6, "the indicator counts every unpainted name");
    }
}
