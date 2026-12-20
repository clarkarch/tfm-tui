//! Terminal geometry and presentation-setting updates for the runtime.

use super::super::state::ColorChange;
use super::IconRuntime;
use super::backend::RuntimeBackend;
use super::geometry::TerminalMetrics;

impl IconRuntime {
    /// Update the terminal geometry.
    ///
    /// The cache generation advances when the physical cell size changes.
    /// Returns whether mounted rasters need to be replaced.
    pub fn set_terminal_metrics(&mut self, columns: u16, rows: u16, physical_size: Option<(u32, u32)>) -> bool {
        let metrics = TerminalMetrics::new(columns, rows, physical_size);
        self.apply_metrics(metrics)
    }

    /// Update the cell count while keeping the last known physical cell size.
    ///
    /// A resize forgets the terminal's pixel resolution, but the cell size it
    /// described is still the best estimate until the next report. Dropping to
    /// nominal cells here would re-raster every icon at the wrong size.
    pub fn set_terminal_cells(&mut self, columns: u16, rows: u16) {
        let metrics =
            TerminalMetrics::from_cell(columns, rows, self.metrics.cell(), self.metrics.has_physical_resolution());
        self.apply_metrics(metrics);
    }

    fn apply_metrics(&mut self, metrics: TerminalMetrics) -> bool {
        let changed = metrics.cell() != self.metrics.cell();
        self.metrics = metrics;
        if changed {
            self.cancel_pending();
            if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
                engine.pixel_size_changed();
            }
        }
        changed
    }

    /// Advance the generation after an icon-slot size change.
    pub fn icon_size_changed(&mut self) {
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.icon_size_changed();
        }
    }

    /// Advance the generation and discard final pixels after a presentation setting changes.
    pub fn invalidate(&mut self) {
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.invalidate();
        }
    }

    /// Keep coverage and invalidate only final pixels changed by a theme.
    pub fn theme_changed(&mut self, changed_colors: &[ColorChange]) {
        self.cancel_pending();
        if let RuntimeBackend::Ready { engine, .. } = &mut self.backend {
            engine.theme_changed(changed_colors);
        }
    }
}
