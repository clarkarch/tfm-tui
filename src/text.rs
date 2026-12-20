//! Shared text helpers: byte sizes, plural counts, hex digits, measurement,
//! truncation, and greedy word wrap.
//!
//! The measuring helpers take a `measure` callback so the caller decides
//! whether a width is a character count or the terminal's native cell width.

use crate::config::status_bar::SizeFormat;

/// The binary size units, from bytes to exbibytes.
const BINARY_UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];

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

/// One byte count in the chosen format.
#[must_use]
pub fn format_size(bytes: u64, format: SizeFormat) -> String {
    match format {
        SizeFormat::Bytes => format!("{bytes} B"),
        SizeFormat::Human => human_size(bytes),
    }
}

/// One byte count in compact binary units with one decimal place.
#[must_use]
pub fn human_size(bytes: u64) -> String {
    let mut scaled = bytes;
    let mut unit = 0;
    while scaled >= 1024 && unit + 1 < BINARY_UNITS.len() {
        scaled /= 1024;
        unit += 1;
    }
    if unit == 0 {
        return format!("{scaled} B");
    }
    let place = 1024_u64.pow(u32::try_from(unit).unwrap_or(0));
    let tenths = (bytes % place).saturating_mul(10) / place;
    format!("{scaled}.{tenths} {}", BINARY_UNITS.get(unit).copied().unwrap_or("B"))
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
        ellipsize, format_size, hex_nibble, human_size, plural, prefix_within, suffix_within, truncate, truncate_chars,
        wrap,
    };
    use crate::config::status_bar::SizeFormat;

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
    fn human_sizes_use_binary_units_with_one_decimal() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(1024 * 1024), "1.0 MiB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn human_sizes_reach_exbibytes_without_overflow() {
        let pebibyte = 1024_u64.pow(5);
        assert_eq!(human_size(pebibyte), "1.0 PiB");
        assert_eq!(human_size(pebibyte + pebibyte / 2), "1.5 PiB");
        assert_eq!(human_size(1024_u64.pow(6)), "1.0 EiB");
        assert_eq!(human_size(u64::MAX), "15.9 EiB");
    }

    #[test]
    fn the_exact_byte_format_never_scales() {
        assert_eq!(format_size(0, SizeFormat::Bytes), "0 B");
        assert_eq!(format_size(1536, SizeFormat::Bytes), "1536 B");
        assert_eq!(format_size(1536, SizeFormat::Human), "1.5 KiB");
    }
}
