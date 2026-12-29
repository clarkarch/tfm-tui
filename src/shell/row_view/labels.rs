//! Label cache and cell planning for the mounted-row adapter.
//!
//! The cache covers the window plus one viewport of overscan, so a slide can
//! label every entered row in the same frame. `plan_cells` is the second style
//! branch site: it picks the grid's one label or the list's name, size, and
//! modified cells.

use super::super::list::{format_modified, format_size};
use super::super::surfaces::{self, Emphasis};
use super::{CellPlan, Rows, SlotLabels};
use crate::browser::Browser;
use crate::browser::geometry::BrowserLayout;
use crate::fs::listing::Entry;
use crate::icons::IconSettings;
use opentui::prelude::Color as OpenColor;
use std::path::PathBuf;
use std::time::SystemTime;

impl Rows {
    /// Apply the folder-icon toggle, clearing cached roles when it changed.
    pub(super) fn set_folder_icons(&mut self, enabled: bool) {
        if self.folder_icons == enabled {
            return;
        }
        self.folder_icons = enabled;
        self.cache.clear();
    }

    /// Whether every entry of one band has a cached label.
    pub(super) fn covers(&self, band: &std::ops::Range<u32>) -> bool {
        self.row_entries(band.clone()).into_iter().all(|index| self.labels.contains_key(&index))
    }

    /// Build the label cells for the window plus one viewport of overscan.
    #[allow(clippy::too_many_arguments, reason = "one call site, and every argument describes the same pass")]
    pub(super) fn build_labels(
        &mut self,
        browser: &Browser,
        entries: &[&Entry],
        layout: BrowserLayout,
        focused: Option<&PathBuf>,
        hovered: Option<u32>,
        now: SystemTime,
        hidden_muted: bool,
        settings: IconSettings,
    ) {
        self.labels.clear();
        let Some(rows) = self.window.rows() else { return };
        let columns = self.geometry.columns();
        let start_row = rows.start.saturating_sub(self.viewport_rows);
        let end_row = rows.end.saturating_add(self.viewport_rows);
        let start = start_row.saturating_mul(columns);
        let end = end_row.saturating_mul(columns).min(self.entry_count);
        let selection = browser.selection();
        for index in start..end {
            let Some(entry) = entries.get(usize::try_from(index).unwrap_or(usize::MAX)) else { continue };
            let emphasis = if selection.contains(&entry.path) {
                Emphasis::Selected
            } else if focused == Some(&entry.path) {
                Emphasis::Focused
            } else if hovered == Some(index) {
                Emphasis::Hovered
            } else {
                Emphasis::Resting
            };
            let paint = surfaces::surfaces(
                emphasis,
                &self.resolved,
                self.resting_base,
                self.selected_surface,
                self.selected_text,
            );
            let muted = hidden_muted && entry.is_hidden() && emphasis != Emphasis::Selected;
            let (_, label) = self.cache.get(
                &self.app,
                entry,
                self.geometry.label_width(),
                layout,
                &self.folder_hints,
                self.catalog.as_ref(),
                self.folder_icons,
                settings,
            );
            let cell_plan = self.plan_cells(entry, label, paint.text_fg, &paint, &[], muted, now, self.size_units);
            self.labels.insert(
                index,
                SlotLabels { cells: cell_plan.cells, fgs: cell_plan.fgs, background: cell_plan.background },
            );
        }
    }

    /// The cells and colors one entry should present.
    #[allow(clippy::too_many_arguments, reason = "one entry plan, and every argument describes the same row")]
    pub(super) fn plan_cells(
        &self,
        entry: &Entry,
        label: String,
        text_fg: OpenColor,
        paint: &surfaces::Surfaces,
        ranges: &[std::ops::Range<usize>],
        muted: bool,
        now: SystemTime,
        size_units: crate::config::SizeUnits,
    ) -> CellPlan {
        let signature: Vec<(usize, usize)> = ranges.iter().map(|range| (range.start, range.end)).collect();
        let primary =
            if muted { crate::shell::theme_adapter::to_open_color(self.resolved.text_muted) } else { text_fg };
        match self.style {
            super::RowStyle::Grid => grid_cells(label, primary, paint.background, signature),
            super::RowStyle::List => list_cells(
                &self.app,
                entry,
                label,
                primary,
                paint.meta_fg,
                paint.background,
                now,
                signature,
                size_units,
            ),
        }
    }
}

/// The cells of one grid row.
fn grid_cells(label: String, fg: OpenColor, background: OpenColor, match_ranges: Vec<(usize, usize)>) -> CellPlan {
    CellPlan { cells: vec![label], fgs: vec![fg], background, match_ranges }
}

/// The cells of one list row: name and the modified-and-size metadata.
#[allow(clippy::too_many_arguments, reason = "one list row plan, and every argument describes the same row")]
fn list_cells(
    app: &opentui::prelude::App,
    entry: &Entry,
    label: String,
    name_fg: OpenColor,
    meta_fg: OpenColor,
    background: OpenColor,
    now: SystemTime,
    match_ranges: Vec<(usize, usize)>,
    size_units: crate::config::SizeUnits,
) -> CellPlan {
    let age = format_modified(entry.modified, now);
    let size = format_size(entry, size_units);
    let meta = match (age.is_empty(), size.is_empty()) {
        (true, true) => String::new(),
        (true, false) => crate::shell::label::truncate_right(app, &size, super::META_WIDTH),
        (false, true) => crate::shell::label::truncate_right(app, &age, super::META_WIDTH),
        (false, false) => {
            let full = format!("{age} · {size}");
            if crate::shell::label::width_of(app, &full) <= u32::from(super::META_WIDTH) {
                full
            } else {
                let size = crate::shell::label::truncate_right(app, &size, super::META_WIDTH);
                let size_width = u16::try_from(crate::shell::label::width_of(app, &size)).unwrap_or(u16::MAX);
                let budget = super::META_WIDTH.saturating_sub(size_width).saturating_sub(3);
                if budget == 0 {
                    size
                } else {
                    let age = crate::shell::label::truncate_right(app, &age, budget);
                    format!("{age} · {size}")
                }
            }
        }
    };
    CellPlan { cells: vec![label, meta], fgs: vec![name_fg, meta_fg], background, match_ranges }
}
