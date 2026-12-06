//! Progress formatting shared by the model and the view.
//!
//! ## Invariants
//!
//! - A count carries one unit: bytes and members never mix.
//! - An unknown total renders an indeterminate bar.
//! - Percentages stay in `0..=100`.

use super::model::{ProgressControl, ProgressUnit};
use std::sync::atomic::{AtomicBool, Ordering};

/// The inputs of one progress toast start.
pub struct ProgressStart<'a> {
    /// The toast title verb.
    pub verb: String,
    /// The progress unit.
    pub unit: ProgressUnit,
    /// The expected total, when known.
    pub total: Option<u64>,
    /// The operation control handle.
    pub control: std::sync::Arc<dyn ProgressControl>,
    /// The viewport width for wrapping.
    pub width: u16,
    /// The viewport height for wrapping.
    pub height: u16,
    /// Measures one rendered line.
    pub measure: &'a dyn Fn(&str) -> u32,
}

impl std::fmt::Debug for ProgressStart<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProgressStart")
            .field("verb", &self.verb)
            .field("unit", &self.unit)
            .field("total", &self.total)
            .field("control", &self.control)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// One progress snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressSnapshot {
    /// Completed units.
    pub done: u64,
    /// The total, when known.
    pub total: Option<u64>,
    /// What is counted.
    pub unit: ProgressUnit,
}

impl ProgressSnapshot {
    /// The completed fraction in whole percent.
    #[must_use]
    pub fn percent(self) -> Option<u8> {
        let total = self.total.filter(|total| *total > 0)?;
        let percent = self.done.saturating_mul(100) / total;
        Some(u8::try_from(percent.min(100)).unwrap_or(100))
    }

    /// The count line, such as `1.2 MB / 3.4 MB` or `3 / 10 items`.
    #[must_use]
    pub fn count_line(self) -> String {
        let done = match self.unit {
            ProgressUnit::Bytes => format_bytes(self.done),
            ProgressUnit::Members => members(self.done),
        };
        match self.total {
            Some(total) => {
                let total = match self.unit {
                    ProgressUnit::Bytes => format_bytes(total),
                    ProgressUnit::Members => members(total),
                };
                format!("{done} / {total}")
            }
            None => done,
        }
    }
}

fn members(count: u64) -> String {
    if count == 1 { "1 item".to_owned() } else { format!("{count} items") }
}

/// A standalone progress control that only records its state.
#[derive(Debug, Default)]
pub struct SimpleControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl SimpleControl {
    /// Whether the control was cancelled.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl ProgressControl for SimpleControl {
    fn pause(&self) {
        self.paused.store(true, Ordering::Release);
    }

    fn resume(&self) {
        self.paused.store(false, Ordering::Release);
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
}

/// A compact block bar of `width` cells.
#[must_use]
pub fn bar(done: u64, total: Option<u64>, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let filled = match total.filter(|total| *total > 0) {
        Some(total) => usize::try_from(done.saturating_mul(u64::try_from(width).unwrap_or(u64::MAX)) / total)
            .unwrap_or(width)
            .min(width),
        None => width / 3,
    };
    let mut line = String::with_capacity(width * 3);
    for index in 0..width {
        line.push(if index < filled { '█' } else { '░' });
    }
    line
}

/// Format one byte count with binary units.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes;
    let mut unit = 0;
    while value >= 1024 && unit + 1 < UNITS.len() {
        value /= 1024;
        unit += 1;
    }
    match UNITS.get(unit) {
        Some(name) => format!("{value} {name}"),
        None => format!("{bytes} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::{ProgressSnapshot, bar, format_bytes};
    use crate::notify::model::ProgressUnit;

    #[test]
    fn counters_and_bars_follow_the_known_total() {
        let snapshot = ProgressSnapshot { done: 25, total: Some(100), unit: ProgressUnit::Members };
        assert_eq!(snapshot.percent(), Some(25));
        assert_eq!(snapshot.count_line(), "25 items / 100 items");
        assert_eq!(bar(25, Some(100), 8), "██░░░░░░");
        assert_eq!(bar(50, None, 6), "██░░░░", "an unknown total is indeterminate");
        assert_eq!(bar(200, Some(100), 4), "████", "a count past the total clamps");
    }

    #[test]
    fn bytes_use_binary_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1536), "1 KiB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3 MiB");
    }
}
