//! Scroll window effects, glide, and wheel handling for the mounted-row adapter.
//!
//! `follow` reconciles the mounted window against the live scroll position and
//! applies the resulting [`WindowEffect`]. Glide writes land immediately and
//! keep one animation ticker while they drain, so a moved row paints in the
//! frame that moved it. Wheel notches move whole terminal cells.

use super::super::probe;
use super::super::runtime::RuntimeEvent;
use super::super::scroll_glide::GlideStep;
use super::super::view_window::WindowEffect;
use super::{RowStyle, Rows};
use crate::browser::ViewMode;
use opentui::prelude::{MouseEventKind, ScrollBox};
use opentui::widget::Widget;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

impl Rows {
    /// The live whole-cell scroll position.
    pub(super) fn current_cells(&self) -> u32 {
        cell_at(self.scroll.scroll_position().1)
    }

    /// Write one cell and read the clamped landing back.
    fn write_cell(&mut self, cell: u32) {
        self.scroll.scroll_to(0.0, f64::from(cell));
        let landed = self.current_cells();
        let _ = self.glide.written(cell, landed);
    }

    /// Apply one glide transition, reconcile the ticker, and follow a write
    /// now rather than waiting for the frame's queued scroll report.
    fn apply_step(&mut self, step: GlideStep) {
        if let Some(cell) = step.write {
            self.write_cell(cell);
        }
        self.sync_ticker();
        if step.write.is_some() {
            self.follow(self.style.view_mode());
        }
    }

    /// Keep exactly one ticker while the glide or the entrance is armed.
    pub(super) fn sync_ticker(&mut self) {
        let running = self.glide.is_gliding() || self.entrance_running();
        if !running {
            self.ticker = None;
            match self.style {
                RowStyle::Grid => probe::set_grid_ticker(false),
                RowStyle::List => probe::set_list_ticker(false),
            }
            return;
        }
        if self.ticker.is_some() {
            return;
        }
        let weak = self.weak.clone();
        let ticker = self.app.on_animation_tick(60.0, move |_, _tick| {
            if let Some(rows) = weak.upgrade()
                && let Ok(mut rows) = rows.try_borrow_mut()
            {
                rows.tick();
            }
        });
        self.ticker = Some(ticker);
        match self.style {
            RowStyle::Grid => probe::set_grid_ticker(true),
            RowStyle::List => probe::set_list_ticker(true),
        }
    }

    /// One 60 Hz tick against the live position and the running spans.
    fn tick(&mut self) {
        let now = self.app.now();
        let current = self.current_cells();
        let step = self.glide.advance(current, now);
        self.apply_step(step);
        self.advance_entrance(now);
    }

    /// Handle one wheel notch.
    ///
    /// The wheel waits while a document transition runs, like every other file
    /// input: scrolling under leaving rows would move the window the exit is
    /// painting against.
    pub(super) fn push_wheel(&mut self, delta: i32) {
        if self.entrance_running() {
            return;
        }
        let current = self.current_cells();
        if !self.smooth_scrolling || self.smooth_scroll_ms == 0 {
            let _ = self.glide.stop();
            self.sync_ticker();
            let target = (f64::from(current) + f64::from(delta)).max(0.0);
            self.scroll.scroll_to(0.0, target);
            return;
        }
        let budget = Duration::from_millis(u64::from(self.smooth_scroll_ms));
        let step = self.glide.push(current, delta, self.app.now(), budget);
        self.apply_step(step);
    }

    /// Aim at a keyboard reveal target.
    pub(super) fn aim_scroll(&mut self, target: u32) {
        if self.entrance_running() {
            return;
        }
        let current = self.current_cells();
        let budget = Duration::from_millis(u64::from(self.smooth_scroll_ms));
        let step = self.glide.aim(current, target, self.app.now(), budget);
        self.apply_step(step);
    }

    /// Snap one keyboard reveal without a glide.
    ///
    /// The caller's target wins over a running glide's older target.
    pub(super) fn snap_scroll(&mut self, target: u32) {
        let _ = self.glide.snap();
        self.sync_ticker();
        self.scroll.scroll_to(0.0, f64::from(target));
    }

    /// Stop any glide and drop its ticker.
    pub(super) fn stop_glide(&mut self) {
        let _ = self.glide.stop();
        self.sync_ticker();
    }

    /// Rescale the scroll offset so the top row survives a stride change.
    ///
    /// Zoom, row height, and gap all change the stride. Keeping the raw cell
    /// offset would move the top row, so read the row at the old stride and
    /// restore it at the new one.
    pub(super) fn rescale_for_stride(&mut self, stride: u32) {
        if stride == self.stride {
            return;
        }
        let top = current_top(&self.scroll, self.stride);
        self.stride = stride;
        self.scroll.scroll_to(0.0, f64::from(top.saturating_mul(stride)));
    }

    /// The rows the viewport currently touches, by style.
    pub(super) fn visible_range(&self) -> Range<u32> {
        match self.style {
            RowStyle::Grid => visible_rows(&self.scroll, self.stride, self.viewport_height, self.total_rows),
            RowStyle::List => {
                let top = current_top(&self.scroll, self.stride);
                top..top.saturating_add(self.viewport_rows)
            }
        }
    }

    /// Follow one scroll move synchronously.
    pub(super) fn follow(&mut self, view: ViewMode) {
        let top = current_top(&self.scroll, self.stride);
        // Keep the visible range current on every scroll, not just on the next
        // sync: reveal and hover both read it from the pointer path.
        self.visible_rows = self.visible_range();
        let observed = self.current_cells();
        let _ = self.glide.observe(observed);
        self.sync_ticker();
        let previous = self.hovered;
        let effect = self.window.follow(top, self.viewport_rows, self.total_rows);
        let changed = !matches!(effect, WindowEffect::Unchanged);
        if changed {
            match &effect {
                WindowEffect::Unchanged => {}
                WindowEffect::Slide { entered_top, entered_bottom } => {
                    if self.covers(entered_top) && self.covers(entered_bottom) {
                        self.apply(&effect);
                    } else {
                        self.apply(&WindowEffect::Rebuild);
                    }
                }
                WindowEffect::Rebuild => self.apply(&effect),
            }
        }
        // A hover only survives while its entry stays inside the viewport. The
        // window keeps overscan rows mounted, so the visible range is the test.
        if let Some(index) = previous {
            let outside = index >= self.entry_count || !self.visible_rows.contains(&self.geometry.row_of(index));
            if outside {
                self.hovered = None;
                let _ = self.proxy.send(RuntimeEvent::FileHover { side: self.side.get(), index: None });
            }
        }
        if changed {
            probe::note_scroll_report();
            let _ = self.proxy.send(RuntimeEvent::FileViewScrolled { side: self.side.get(), view });
            self.write_probe();
        }
    }

    /// Apply one window effect to the pool.
    pub(super) fn apply(&mut self, effect: &WindowEffect) {
        match effect {
            WindowEffect::Unchanged => {}
            WindowEffect::Rebuild => {
                if self.entrance_running() {
                    // Leaving rows keep their widgets for the exit span.
                    self.unmount_all_mounted();
                } else {
                    self.unmount_all();
                }
                self.resize_pool();
                self.mount_rows();
            }
            WindowEffect::Slide { entered_top, entered_bottom } => {
                let rows = self.window.rows().unwrap_or(0..0);
                self.unmount_outside(&rows);
                self.resize_pool();
                self.mount_bands(entered_top.clone(), entered_bottom.clone());
            }
        }
    }
}

/// Translate wheel events into vertical scroll steps of one terminal cell.
///
/// The adapter owns wheel handling so every scroll surface behaves the same,
/// independent of how the framework routes wheel hits through wrapped rows.
/// The step is in cells, so a caller with multi-cell rows decides whether a
/// notch moves a whole row or a single cell. The push closure receives the
/// signed cell delta, and the wheel stops propagating either way.
pub(crate) fn attach_wheel(scroll: &ScrollBox, cells: Rc<Cell<u16>>, push: impl Fn(i32) + 'static) {
    scroll.on_mouse(move |cx, event| {
        let direction = match event.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => return,
        };
        cx.stop_propagation();
        push(direction * i32::from(cells.get().max(1)));
    });
}

/// Attach a wheel handler that writes each notch instantly.
///
/// The sidebar and Settings scrollers keep the pre-glide behavior.
pub(crate) fn attach_wheel_instant(scroll: &ScrollBox, cells: Rc<Cell<u16>>) {
    let owned = scroll.clone();
    attach_wheel(scroll, cells, move |delta| {
        owned.scroll_by(0.0, f64::from(delta));
    });
}

/// The row the scroll position names.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the row count is far below f64's exact range"
)]
pub(super) fn current_top(scroll: &ScrollBox, stride: u32) -> u32 {
    row_at(scroll.scroll_position().1, stride)
}

/// The rows the viewport touches at the current cell offset.
///
/// A wheel notch moves whole cells, so the first and last grid rows can be
/// partially visible. The window's overscan covers the extra row.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the row count is far below f64's exact range"
)]
pub(super) fn visible_rows(scroll: &ScrollBox, stride: u32, viewport: u16, total_rows: u32) -> Range<u32> {
    if total_rows == 0 {
        return 0..0;
    }
    let position = scroll.scroll_position().1.max(0.0);
    let first = row_at(position, stride);
    let last_cell = position + f64::from(viewport.saturating_sub(1));
    let last = row_at(last_cell, stride).min(total_rows.saturating_sub(1));
    first.min(last)..last.saturating_add(1)
}

/// The row a cell offset names.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the row count is far below f64's exact range"
)]
fn row_at(position: f64, stride: u32) -> u32 {
    let row = (position.max(0.0) / f64::from(stride.max(1))).floor();
    u32::try_from(row as u64).unwrap_or(u32::MAX)
}

/// The whole cell a raw scroll offset names.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the scroll position is clamped non-negative and the cell count is far below f64's exact range"
)]
fn cell_at(position: f64) -> u32 {
    u32::try_from(position.max(0.0).floor() as u64).unwrap_or(u32::MAX)
}

/// Keep the strongest of two effects.
pub(super) fn merge_effect(current: WindowEffect, next: WindowEffect) -> WindowEffect {
    match (&current, &next) {
        (WindowEffect::Rebuild, _) | (_, WindowEffect::Rebuild) => WindowEffect::Rebuild,
        (WindowEffect::Slide { .. }, _) => current,
        (_, WindowEffect::Slide { .. }) => next,
        _ => WindowEffect::Unchanged,
    }
}
