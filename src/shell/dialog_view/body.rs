//! The fallback dialog body rows and the shared prose measurement.

use super::{App, Dialog, DialogKind};

/// One row's text color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowRole {
    /// Ordinary text.
    Normal,
    /// Muted secondary text.
    Muted,
    /// An error or destructive warning.
    Error,
}

/// Whether a row is one line or wrapped prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowFlow {
    /// One truncated line.
    Line,
    /// Wrapped prose whose height is measured.
    Prose,
}

/// One fallback-body row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BodyRow {
    pub(super) text: String,
    pub(super) role: RowRole,
    pub(super) flow: RowFlow,
}

impl BodyRow {
    fn line(text: impl Into<String>, role: RowRole) -> Self {
        Self { text: text.into(), role, flow: RowFlow::Line }
    }

    fn prose(text: impl Into<String>, role: RowRole) -> Self {
        Self { text: text.into(), role, flow: RowFlow::Prose }
    }

    /// The measured height at one text width.
    pub(super) fn height(&self, app: &App, width: u16) -> u16 {
        match self.flow {
            RowFlow::Line => 1,
            RowFlow::Prose => prose_rows(app, &self.text, width),
        }
    }
}

/// The fallback bodies' rows. The mounted command, bulk, choice, and
/// properties bodies are the only renderers for their kinds.
pub(super) fn body_rows(dialog: &Dialog) -> Vec<BodyRow> {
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
pub(super) fn body_height(app: &App, rows: &[BodyRow], width: u16) -> u16 {
    rows.iter().map(|row| row.height(app, width)).sum()
}

/// The measured row count of one wrapped line of prose.
pub(super) fn prose_rows(app: &App, text: &str, width: u16) -> u16 {
    let width = usize::from(width);
    if width == 0 {
        return 0;
    }
    let measure = crate::text::measure_with(|candidate| {
        app.session().context().measure_edit_text(candidate, app.width_method(), 0).ok()
    });
    u16::try_from(crate::text::wrap(text, width, &measure).len()).unwrap_or(u16::MAX)
}
