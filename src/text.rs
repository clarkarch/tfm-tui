//! Shared text helpers: byte sizes, plural counts, hex digits, measurement,
//! truncation, and greedy word wrap.
//!
//! The measuring helpers take a `measure` callback so the caller decides
//! whether a width is a character count or the terminal's native cell width.

use crate::config::SizeUnits;

/// The compact binary suffixes, from bytes to exbibytes.
const COMPACT_SUFFIXES: [&str; 7] = ["B", "K", "M", "G", "T", "P", "E"];
/// The IEC binary suffixes, from bytes to exbibytes.
const BINARY_SUFFIXES: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
/// The decimal SI suffixes, from bytes to exabytes.
const DECIMAL_SUFFIXES: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];

/// The character count as a width, for callers without a native measure.
#[must_use]
pub fn char_width(text: &str) -> u32 {
    u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
}

/// Build one width measure from a native measure that may decline.
///
/// A declined measure falls back to the character count, so every caller has
/// one closure type and one fallback policy.
pub fn measure_with<'a>(native: impl Fn(&str) -> Option<u32> + 'a) -> impl Fn(&str) -> u32 + 'a {
    move |text| native(text).unwrap_or_else(|| char_width(text))
}

/// The value of one hexadecimal digit, upper or lower case.
#[must_use]
pub fn hex_nibble(character: char) -> Option<u8> {
    let byte = u8::try_from(character).ok()?;
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `count word`, with a trailing `s` unless the count is one.
#[must_use]
pub fn plural(count: usize, word: &str) -> String {
    if count == 1 { format!("{count} {word}") } else { format!("{count} {word}s") }
}

/// One byte count in the chosen display format.
///
/// Compact, binary, and decimal share one scaling and one-decimal rule; only
/// the base and suffix table differ. Zero and values below the first unit stay
/// as `N B`, and the exact-byte format never scales.
#[must_use]
pub fn format_size(bytes: u64, units: SizeUnits) -> String {
    let (base, suffixes) = match units {
        SizeUnits::Bytes => return format!("{bytes} B"),
        SizeUnits::Compact => (1024_u64, &COMPACT_SUFFIXES),
        SizeUnits::Binary => (1024_u64, &BINARY_SUFFIXES),
        SizeUnits::Decimal => (1000_u64, &DECIMAL_SUFFIXES),
    };
    let mut scaled = bytes;
    let mut unit = 0;
    while scaled >= base && unit + 1 < suffixes.len() {
        scaled /= base;
        unit += 1;
    }
    if unit == 0 {
        return format!("{scaled} B");
    }
    let place = base.pow(u32::try_from(unit).unwrap_or(0));
    let remainder = u128::from(bytes % place);
    let tenths = remainder.saturating_mul(10) / u128::from(place);
    let separator = if matches!(units, SizeUnits::Compact) { "" } else { " " };
    format!("{scaled}.{tenths}{separator}{}", suffixes.get(unit).copied().unwrap_or("B"))
}

/// The longest prefix of `text` whose measured width fits `budget`.
#[must_use]
pub fn prefix_within<'a>(text: &'a str, budget: u32, measure: &dyn Fn(&str) -> u32) -> &'a str {
    let boundaries = char_boundaries(text);
    let mut lo = 0;
    let mut hi = boundaries.len().saturating_sub(1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let end = boundaries.get(mid).copied().unwrap_or(text.len());
        if measure(text.get(..end).unwrap_or(text)) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    text.get(..boundaries.get(lo).copied().unwrap_or(text.len())).unwrap_or(text)
}

/// The longest suffix of `text` whose measured width fits `budget`.
#[must_use]
pub fn suffix_within<'a>(text: &'a str, budget: u32, measure: &dyn Fn(&str) -> u32) -> &'a str {
    let boundaries = char_boundaries(text);
    let last = boundaries.len().saturating_sub(1);
    let mut lo = 0;
    let mut hi = last;
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let start = boundaries.get(last.saturating_sub(mid)).copied().unwrap_or(0);
        if measure(text.get(start..).unwrap_or(text)) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    text.get(boundaries.get(last.saturating_sub(lo)).copied().unwrap_or(0)..).unwrap_or(text)
}

/// Every character boundary, ending with the text length.
fn char_boundaries(text: &str) -> Vec<usize> {
    let mut boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
    boundaries.push(text.len());
    boundaries
}

/// Truncates one line to a width budget, ending with an ellipsis when cut.
#[must_use]
pub fn truncate(text: &str, width: usize, measure: &dyn Fn(&str) -> u32) -> String {
    if width == 0 {
        return String::new();
    }
    let max = u32::try_from(width).unwrap_or(u32::MAX);
    if measure(text) <= max {
        return text.to_owned();
    }
    format!("{}…", prefix_within(text, max.saturating_sub(1), measure))
}

/// Truncates one line to a character budget, ending with an ellipsis when cut.
#[must_use]
pub fn truncate_chars(text: &str, width: usize) -> String {
    truncate(text, width, &char_width)
}

/// Truncates one line to a cell budget, always ending with an ellipsis.
#[must_use]
pub fn ellipsize(text: &str, budget: usize, measure: &dyn Fn(&str) -> u32) -> String {
    if budget == 0 {
        return String::new();
    }
    let room = u32::try_from(budget.saturating_sub(1)).unwrap_or(u32::MAX);
    let mut kept = prefix_within(text, room, measure).to_owned();
    kept.push('…');
    kept
}

/// Greedy word wrap with hard cuts for space-less runs.
#[must_use]
pub fn wrap(text: &str, budget: usize, measure: &dyn Fn(&str) -> u32) -> Vec<String> {
    if text.trim().is_empty() {
        return vec![String::new()];
    }
    if budget == 0 {
        return Vec::new();
    }
    let max = u32::try_from(budget).unwrap_or(u32::MAX);
    let mut chunks: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let mut rest = word;
        while !rest.is_empty() {
            let taken = prefix_within(rest, max, measure);
            if taken.is_empty() {
                // A single character wider than the budget still advances.
                let end = rest.char_indices().nth(1).map_or(rest.len(), |(index, _)| index);
                chunks.push(rest.get(..end).unwrap_or(rest).to_owned());
                rest = rest.get(end..).unwrap_or_default();
            } else {
                chunks.push(taken.to_owned());
                rest = rest.get(taken.len()..).unwrap_or_default();
            }
        }
    }
    if chunks.is_empty() {
        return vec![String::new()];
    }
    let space = measure(" ");
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_width = 0_u32;
    for chunk in chunks {
        let chunk_width = measure(&chunk);
        if current.is_empty() {
            current = chunk;
            current_width = chunk_width;
        } else if current_width.saturating_add(space).saturating_add(chunk_width) <= max {
            current.push(' ');
            current.push_str(&chunk);
            current_width = current_width.saturating_add(space).saturating_add(chunk_width);
        } else {
            lines.push(std::mem::take(&mut current));
            current = chunk;
            current_width = chunk_width;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{
        ellipsize, format_size, hex_nibble, plural, prefix_within, suffix_within, truncate, truncate_chars, wrap,
    };
    use crate::config::SizeUnits;

    fn width(text: &str) -> u32 {
        u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
    }

    #[test]
    fn wrap_counts_the_rows_a_panel_reserves() {
        let lines = wrap("the quick brown fox jumps over the lazy dog", 12, &width);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| width(line) <= 12), "{lines:?}");
        assert_eq!(lines.join(" "), "the quick brown fox jumps over the lazy dog");
    }

    #[test]
    fn a_spaceless_run_is_cut_hard() {
        let lines = wrap("abcdefghij", 4, &width);
        assert_eq!(lines, vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn empty_text_is_one_line_at_every_budget() {
        assert_eq!(wrap("", 10, &width), vec![String::new()]);
        assert_eq!(wrap("", 0, &width), vec![String::new()]);
        assert_eq!(wrap("   ", 0, &width), vec![String::new()], "whitespace-only text matches empty text");
        assert!(wrap("abc", 0, &width).is_empty(), "no room means no lines for real text");
    }

    #[test]
    fn ellipsize_stays_inside_the_budget() {
        let text = ellipsize("abcdefghij", 5, &width);
        assert_eq!(text, "abcd…");
        assert!(width(&text) <= 5);
    }

    #[test]
    fn prefixes_and_suffixes_land_on_character_boundaries() {
        assert_eq!(prefix_within("café", 3, &width), "caf");
        assert_eq!(suffix_within("café", 3, &width), "afé");
        assert_eq!(prefix_within("abc", 0, &width), "");
        assert_eq!(suffix_within("abc", 0, &width), "");
    }

    #[test]
    fn truncation_keeps_short_text_and_cuts_long_text() {
        assert_eq!(truncate_chars("short", 10), "short");
        assert_eq!(truncate_chars("abcdefghij", 5), "abcd…");
        assert_eq!(truncate_chars("abcdefghij", 0), "");
        assert_eq!(truncate_chars("abcdefghij", 1), "…");
        assert_eq!(truncate("abcdefghij", 5, &width), "abcd…");
    }

    #[test]
    fn hex_digits_decode_in_both_cases() {
        for (character, value) in [('0', 0), ('9', 9), ('a', 10), ('f', 15), ('A', 10), ('F', 15)] {
            assert_eq!(hex_nibble(character), Some(value), "{character}");
        }
        assert_eq!(hex_nibble('g'), None);
        assert_eq!(hex_nibble('✓'), None);
    }

    #[test]
    fn counts_singular_and_plural() {
        assert_eq!(plural(0, "item"), "0 items");
        assert_eq!(plural(1, "item"), "1 item");
        assert_eq!(plural(2, "item"), "2 items");
    }

    #[test]
    fn compact_sizes_use_one_letter_binary_units() {
        assert_eq!(format_size(0, SizeUnits::Compact), "0 B");
        assert_eq!(format_size(999, SizeUnits::Compact), "999 B");
        assert_eq!(format_size(1024, SizeUnits::Compact), "1.0K");
        assert_eq!(format_size(1536, SizeUnits::Compact), "1.5K");
        assert_eq!(format_size(1024 * 1024, SizeUnits::Compact), "1.0M");
        assert_eq!(format_size(43 * 1024_u64.pow(3), SizeUnits::Compact), "43.0G");
        assert_eq!(format_size(46_413_340_672, SizeUnits::Compact), "43.2G");
    }

    #[test]
    fn binary_sizes_use_iec_suffixes() {
        assert_eq!(format_size(0, SizeUnits::Binary), "0 B");
        assert_eq!(format_size(999, SizeUnits::Binary), "999 B");
        assert_eq!(format_size(1024, SizeUnits::Binary), "1.0 KiB");
        assert_eq!(format_size(1536, SizeUnits::Binary), "1.5 KiB");
        assert_eq!(format_size(1024 * 1024, SizeUnits::Binary), "1.0 MiB");
        assert_eq!(format_size(46_413_340_672, SizeUnits::Binary), "43.2 GiB");
    }

    #[test]
    fn decimal_sizes_use_si_suffixes_and_base_1000() {
        assert_eq!(format_size(0, SizeUnits::Decimal), "0 B");
        assert_eq!(format_size(999, SizeUnits::Decimal), "999 B");
        assert_eq!(format_size(1000, SizeUnits::Decimal), "1.0 KB");
        assert_eq!(format_size(1536, SizeUnits::Decimal), "1.5 KB");
        assert_eq!(format_size(1_000_000, SizeUnits::Decimal), "1.0 MB");
        assert_eq!(format_size(43_200_000_000, SizeUnits::Decimal), "43.2 GB");
    }

    #[test]
    fn the_exact_byte_format_never_scales() {
        assert_eq!(format_size(0, SizeUnits::Bytes), "0 B");
        assert_eq!(format_size(1536, SizeUnits::Bytes), "1536 B");
        assert_eq!(format_size(46_413_340_672, SizeUnits::Bytes), "46413340672 B");
    }

    #[test]
    fn large_sizes_reach_exa_units_without_overflow() {
        let pebibyte = 1024_u64.pow(5);
        assert_eq!(format_size(pebibyte, SizeUnits::Binary), "1.0 PiB");
        assert_eq!(format_size(pebibyte + pebibyte / 2, SizeUnits::Binary), "1.5 PiB");
        assert_eq!(format_size(1024_u64.pow(6), SizeUnits::Binary), "1.0 EiB");
        assert_eq!(format_size(u64::MAX, SizeUnits::Binary), "15.9 EiB");
        assert_eq!(format_size(u64::MAX, SizeUnits::Compact), "15.9E");
        assert_eq!(format_size(u64::MAX, SizeUnits::Decimal), "18.4 EB");
        assert_eq!(format_size(u64::MAX, SizeUnits::Bytes), "18446744073709551615 B");
    }
}
