//! Progress formatting shared by the model and the view.
//!
//! ## Invariants
//!
//! - A count carries one unit: bytes and members never mix.
//! - An unknown total renders an indeterminate bar and no percent.
//! - Percentages stay in `0..=100`.
//! - The sentence is the only progress grammar; the model and the view never
//!   assemble it themselves.
//! - A bar measures exactly the requested width, and every glyph is one cell.

use super::model::{ProgressControl, ProgressStatus, ProgressUnit};
use super::text::items;
use crate::config::SizeUnits;
use crate::config::notification::BarStyle;

use std::sync::atomic::{AtomicBool, Ordering};

/// The inputs of one progress toast start.
pub struct ProgressStart<'a> {
    /// The toast title verb.
    pub verb: String,
    /// The progress unit.
    pub unit: ProgressUnit,
    /// The global byte-size display units.
    pub size_units: SizeUnits,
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
            .field("size_units", &self.size_units)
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
    /// The global byte-size display units.
    pub size_units: SizeUnits,
}

impl ProgressSnapshot {
    /// The completed fraction in whole percent.
    #[must_use]
    pub fn percent(self) -> Option<u8> {
        percent_of(self.done, self.total)
    }

    /// The count line, such as `1.2M / 3.4M` or `3 / 10 items`.
    #[must_use]
    pub fn count_line(self) -> String {
        let done = self.amount(self.done);
        match self.total {
            Some(total) => format!("{done} / {}", self.amount(total)),
            None => done,
        }
    }

    /// The one sentence a progress card shows.
    ///
    /// The verb arrives as the operation's gerund (`Copying`), so the settled
    /// forms read from a small table of the closed operation set.
    #[must_use]
    pub fn sentence(self, verb: &str, status: ProgressStatus) -> String {
        let count = self.count_phrase();
        match status {
            ProgressStatus::Running => format!("{verb} {count}."),
            ProgressStatus::Paused => format!("{verb} {count}, paused."),
            ProgressStatus::Done => format!("{} {}.", past(verb), self.amount(self.done)),
            ProgressStatus::Failed => format!("Couldn't {} {count}.", imperative(verb)),
            ProgressStatus::Cancelled => format!("Cancelled {} {count}.", verb.to_lowercase()),
        }
    }

    fn count_phrase(self) -> String {
        match self.unit {
            ProgressUnit::Bytes => match self.total {
                Some(total) => format!("{} of {}", self.bytes(self.done), self.bytes(total)),
                None => self.bytes(self.done),
            },
            ProgressUnit::Members => match self.total {
                Some(total) => format!("{} of {}", self.done, members(total)),
                None => members(self.done),
            },
        }
    }

    fn amount(self, value: u64) -> String {
        match self.unit {
            ProgressUnit::Bytes => self.bytes(value),
            ProgressUnit::Members => members(value),
        }
    }

    fn bytes(self, value: u64) -> String {
        crate::text::format_size(value, self.size_units)
    }
}

/// The past and imperative forms of one progress verb.
///
/// The verbs are the closed set of operation names the runtime starts, so the
/// few stems that drop or change a letter live here instead of in every call
/// site. An unknown verb keeps its gerund in both slots.
fn forms(verb: &str) -> (&str, &str) {
    match verb {
        "Copying" => ("Copied", "copy"),
        "Moving" => ("Moved", "move"),
        "Deleting" => ("Deleted", "delete"),
        "Emptying" => ("Emptied", "empty"),
        "Restoring" => ("Restored", "restore"),
        "Extracting" => ("Extracted", "extract"),
        "Compressing" => ("Compressed", "compress"),
        other => (other, other),
    }
}

fn past(verb: &str) -> &str {
    forms(verb).0
}

fn imperative(verb: &str) -> &str {
    forms(verb).1
}

fn members(count: u64) -> String {
    items(usize::try_from(count).unwrap_or(usize::MAX))
}

fn percent_of(done: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|total| *total > 0)?;
    let percent = u128::from(done).saturating_mul(100) / u128::from(total);
    Some(u8::try_from(percent.min(100)).unwrap_or(100))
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

/// The bar width left after the percent text, at least one cell.
///
/// The bar takes every cell the percent leaves, so a wide card never ends in
/// empty space beside the bar.
#[must_use]
pub fn bar_width(budget: usize, percent: Option<u8>) -> usize {
    let percent_cells = percent.map_or(0, |percent| format!(" {percent}%").chars().count());
    budget.saturating_sub(percent_cells).max(1)
}

/// The bar and its percent, ready for the bar row.
///
/// The percent is always on when the total is known and absent otherwise.
#[must_use]
pub fn progress_bar(style: BarStyle, done: u64, total: Option<u64>, budget: usize) -> String {
    let Some(percent) = percent_of(done, total) else {
        return bar(style, done, total, budget);
    };
    let label = format!("{percent}%");
    if budget <= label.len() {
        return label.chars().take(budget).collect();
    }
    let available = budget - label.len();
    let with_gap = available >= 2;
    let bar_cells = if with_gap { available - 1 } else { 1 };
    let mut line = bar(style, done, total, bar_cells);
    if with_gap {
        line.push(' ');
    }
    line.push_str(&label);
    line
}

/// A progress bar of exactly `width` cells in the chosen glyph pair.
///
/// An unknown total fills one third, the indeterminate shape.
#[must_use]
pub fn bar(style: BarStyle, done: u64, total: Option<u64>, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let glyphs = style.glyphs();
    let bracketed = !glyphs.open.is_empty();
    // A bracket style keeps both bracket cells inside the requested width.
    let inner = if bracketed { width.saturating_sub(2) } else { width };
    if bracketed && inner == 0 {
        return format!("{}{}", glyphs.open, glyphs.close).chars().take(width).collect();
    }
    let filled = match total.filter(|total| *total > 0) {
        Some(total) => {
            let scaled =
                u128::from(done).saturating_mul(u128::try_from(inner).unwrap_or(u128::MAX)) / u128::from(total);
            usize::try_from(scaled).unwrap_or(inner).min(inner)
        }
        None => inner / 3,
    };
    let mut line = String::with_capacity(width * 3);
    line.push_str(glyphs.open);
    for index in 0..inner {
        line.push(if index < filled { glyphs.filled } else { glyphs.empty });
    }
    line.push_str(glyphs.close);
    line
}

/// The cells one bar style draws with.
#[derive(Debug, Clone, Copy)]
struct BarGlyphs {
    filled: char,
    empty: char,
    open: &'static str,
    close: &'static str,
}

impl BarStyle {
    const fn glyphs(self) -> BarGlyphs {
        match self {
            Self::Blocks => BarGlyphs { filled: '█', empty: '░', open: "", close: "" },
            Self::Brackets => BarGlyphs { filled: '#', empty: '-', open: "[", close: "]" },
            Self::Pipes => BarGlyphs { filled: '|', empty: '.', open: "[", close: "]" },
            Self::Diamonds => BarGlyphs { filled: '▰', empty: '▱', open: "", close: "" },
            Self::Chevrons => BarGlyphs { filled: '❯', empty: ' ', open: "[", close: "]" },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ProgressSnapshot, bar, bar_width, progress_bar};
    use crate::config::SizeUnits;
    use crate::config::notification::BarStyle;
    use crate::notify::model::{ProgressStatus, ProgressUnit, plain_width};

    const STYLES: [BarStyle; 5] =
        [BarStyle::Blocks, BarStyle::Brackets, BarStyle::Pipes, BarStyle::Diamonds, BarStyle::Chevrons];

    #[test]
    fn counters_and_bars_follow_the_known_total() {
        let snapshot = ProgressSnapshot {
            done: 25,
            total: Some(100),
            unit: ProgressUnit::Members,
            size_units: SizeUnits::Compact,
        };
        assert_eq!(snapshot.percent(), Some(25));
        assert_eq!(snapshot.count_line(), "25 items / 100 items");
        assert_eq!(bar(BarStyle::Blocks, 25, Some(100), 8), "██░░░░░░");
        assert_eq!(bar(BarStyle::Blocks, 50, None, 6), "██░░░░", "an unknown total is indeterminate");
        assert_eq!(bar(BarStyle::Blocks, 200, Some(100), 4), "████", "a count past the total clamps");
    }

    #[test]
    fn every_style_measures_exactly_the_requested_width() {
        for style in STYLES {
            for width in [1, 2, 3, 7, 18] {
                for done in [0, 1, 50, 100] {
                    let line = bar(style, done, Some(100), width);
                    assert_eq!(plain_width(&line), u32::try_from(width).unwrap(), "{style:?} at {done}% width {width}");
                }
                let unknown = bar(style, 5, None, width);
                assert_eq!(plain_width(&unknown), u32::try_from(width).unwrap(), "{style:?} unknown width {width}");
            }
        }
    }

    #[test]
    fn every_bar_glyph_is_one_cell() {
        for style in STYLES {
            let glyphs = style.glyphs();
            for character in [glyphs.filled, glyphs.empty] {
                assert_eq!(plain_width(&character.to_string()), 1, "{style:?} glyph {character:?}");
            }
            for bracket in [glyphs.open, glyphs.close] {
                for character in bracket.chars() {
                    assert_eq!(plain_width(&character.to_string()), 1, "{style:?} bracket {character:?}");
                }
            }
        }
    }

    #[test]
    fn the_shapes_match_the_style_table() {
        assert_eq!(bar(BarStyle::Blocks, 50, Some(100), 18), "█████████░░░░░░░░░");
        assert_eq!(bar(BarStyle::Brackets, 50, Some(100), 18), "[########--------]");
        assert_eq!(bar(BarStyle::Pipes, 50, Some(100), 18), "[||||||||........]");
        assert_eq!(bar(BarStyle::Diamonds, 50, Some(100), 18), "▰▰▰▰▰▰▰▰▰▱▱▱▱▱▱▱▱▱");
        assert_eq!(bar(BarStyle::Chevrons, 50, Some(100), 18), "[❯❯❯❯❯❯❯❯        ]");
    }

    #[test]
    fn the_percent_shows_only_with_a_known_total_and_fits_the_budget() {
        assert_eq!(progress_bar(BarStyle::Blocks, 50, Some(100), 18), "███████░░░░░░░ 50%");
        let unknown = progress_bar(BarStyle::Blocks, 50, None, 18);
        assert_eq!(unknown, "██████░░░░░░░░░░░░", "an unknown total keeps the indeterminate bar and no percent");
        assert_eq!(bar_width(18, Some(50)), 14, "the percent text is taken from the budget");
        assert_eq!(bar_width(4, Some(100)), 1, "the bar never collapses below one cell");
        assert_eq!(bar_width(80, Some(100)), 75, "the bar takes every cell the percent leaves");
        assert_eq!(bar_width(80, None), 80);
    }

    #[test]
    fn sentences_follow_the_grammar() {
        let compact = SizeUnits::Compact;
        let members = ProgressSnapshot { done: 2, total: Some(5), unit: ProgressUnit::Members, size_units: compact };
        assert_eq!(members.sentence("Copying", ProgressStatus::Running), "Copying 2 of 5 items.");
        assert_eq!(members.sentence("Copying", ProgressStatus::Paused), "Copying 2 of 5 items, paused.");
        assert_eq!(members.sentence("Copying", ProgressStatus::Done), "Copied 2 items.");
        assert_eq!(members.sentence("Copying", ProgressStatus::Failed), "Couldn't copy 2 of 5 items.");
        assert_eq!(members.sentence("Copying", ProgressStatus::Cancelled), "Cancelled copying 2 of 5 items.");
        let unknown = ProgressSnapshot { done: 5, total: None, unit: ProgressUnit::Members, size_units: compact };
        assert_eq!(unknown.sentence("Moving", ProgressStatus::Running), "Moving 5 items.");
        let bytes = ProgressSnapshot {
            done: 1024,
            total: Some(3 * 1024 * 1024),
            unit: ProgressUnit::Bytes,
            size_units: compact,
        };
        assert_eq!(bytes.sentence("Copying", ProgressStatus::Running), "Copying 1.0K of 3.0M.");
    }

    #[test]
    fn huge_counts_do_not_overflow_the_percent_and_bars_fit_the_budget() {
        assert_eq!(percent_of_for_test(u64::MAX, Some(u64::MAX)), Some(100));
        assert_eq!(percent_of_for_test(u64::MAX / 2, Some(u64::MAX - 1)), Some(50));
        for budget in 0..20 {
            let line = progress_bar(BarStyle::Brackets, 100, Some(100), budget);
            assert!(plain_width(&line) <= u32::try_from(budget).unwrap_or(u32::MAX), "budget {budget}: {line:?}");
        }
    }

    fn percent_of_for_test(done: u64, total: Option<u64>) -> Option<u8> {
        ProgressSnapshot { done, total, unit: ProgressUnit::Members, size_units: SizeUnits::Compact }.percent()
    }

    #[test]
    fn bytes_follow_the_global_size_units() {
        let bytes = |size_units| ProgressSnapshot {
            done: 1536,
            total: Some(3 * 1024 * 1024),
            unit: ProgressUnit::Bytes,
            size_units,
        };
        assert_eq!(
            bytes(SizeUnits::Binary).sentence("Copying", ProgressStatus::Running),
            "Copying 1.5 KiB of 3.0 MiB."
        );
        assert_eq!(bytes(SizeUnits::Decimal).sentence("Copying", ProgressStatus::Running), "Copying 1.5 KB of 3.1 MB.");
        assert_eq!(
            bytes(SizeUnits::Bytes).sentence("Copying", ProgressStatus::Running),
            "Copying 1536 B of 3145728 B."
        );
    }
}
