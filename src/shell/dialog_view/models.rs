//! Choice models shared by the palette and the picker bodies.

use super::{ChoiceModel, ChoiceRow, ChoiceStatus, Dialog, DialogKind, Palette};

/// The shared choice model for whichever chooser is open.
pub(super) fn choice_model(dialog: &Dialog) -> Option<ChoiceModel> {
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

pub(super) fn palette_model(palette: &Palette) -> ChoiceModel {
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

pub(super) fn picker_model(picker: &crate::shell::picker::Picker) -> ChoiceModel {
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
        .map(|choice| ChoiceRow {
            label: choice.name.clone(),
            hint: if choice.default { format!("default · {}", choice.id.stem()) } else { choice.id.stem().to_owned() },
            description: None,
        })
        .collect();
    ChoiceModel { filter: picker.filter().to_owned(), status, rows, selected: picker.selected_visible(), retry }
}

pub(super) fn format_model(picker: &crate::shell::picker::FormatPicker) -> ChoiceModel {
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
