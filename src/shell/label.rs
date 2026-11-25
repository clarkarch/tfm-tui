//! File-name label rendering for the grid and list.
//!
//! Wrap modes use the native text wrapping, which measures wide characters
//! the way the terminal does. The no-wrap mode truncates with an ellipsis at
//! the configured position, using native measurement to pick the cut point.

use crate::browser::geometry::{BrowserLayout, TruncatePosition, WrapMode, display_name};
use opentui::prelude::{App, Color, Content, Span, Style};
use std::ffi::OsStr;
use std::ops::Range;

/// Render one entry name for a label of the given cell width.
///
/// Wrap modes keep the full name for the native wrapper. The no-wrap mode
/// returns the name truncated with an ellipsis at the configured position.
pub(crate) fn render(app: &App, name: &OsStr, width: u16, layout: BrowserLayout) -> String {
    let text = display_name(name);
    match layout.wrap() {
        WrapMode::Char | WrapMode::Word => text,
        WrapMode::None => truncate(app, &text, usize::from(width), layout.truncate()),
    }
}

/// Truncate one line to a cell width with a right ellipsis.
///
/// Sidebar labels always truncate right; the file-view wrap settings do not
/// apply to them.
pub(crate) fn truncate_right(app: &App, text: &str, width: u16) -> String {
    truncate(app, text, usize::from(width), TruncatePosition::Right)
}

/// Render one entry name as styled content with the matched bytes tinted.
///
/// Truncation keeps the existing measured cut points and carries the match
/// mask with each character, so a tinted range survives left, middle, and
/// right truncation and wrapping.
pub(crate) fn render_content(
    app: &App,
    name: &OsStr,
    width: u16,
    layout: BrowserLayout,
    ranges: &[Range<usize>],
    match_fg: Color,
) -> Content {
    let text = display_name(name);
    let mut flagged: Vec<(char, bool)> = Vec::with_capacity(text.chars().count());
    for (offset, character) in text.char_indices() {
        let matched = ranges.iter().any(|range| range.contains(&offset));
        flagged.push((character, matched));
    }
    let kept = match layout.wrap() {
        WrapMode::Char | WrapMode::Word => flagged,
        WrapMode::None => truncate_flagged(app, &flagged, usize::from(width), layout.truncate()),
    };
    content_from_flagged(&kept, match_fg)
}

/// Merge one flagged character run into spans.
fn content_from_flagged(chars: &[(char, bool)], match_fg: Color) -> Content {
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_matched = false;
    for (character, matched) in chars {
        if !run.is_empty() && *matched != run_matched {
            spans.push(span(run.clone(), run_matched, match_fg));
            run.clear();
        }
        run_matched = *matched;
        run.push(*character);
    }
    if !run.is_empty() {
        spans.push(span(run, run_matched, match_fg));
    }
    Content(spans)
}

fn span(text: String, matched: bool, match_fg: Color) -> Span<'static> {
    if matched { Span::styled(text, Style::new().fg(match_fg).bold()) } else { Span::raw(text) }
}

/// Render plain text with the matched byte ranges tinted.
pub(crate) fn styled_content(text: &str, ranges: &[Range<usize>], match_fg: Color) -> Content {
    let flagged: Vec<(char, bool)> = text
        .char_indices()
        .map(|(offset, character)| (character, ranges.iter().any(|range| range.contains(&offset))))
        .collect();
    content_from_flagged(&flagged, match_fg)
}

/// Truncate flagged characters to a cell width, keeping the ellipsis position.
fn truncate_flagged(app: &App, chars: &[(char, bool)], width: usize, position: TruncatePosition) -> Vec<(char, bool)> {
    if width == 0 {
        return Vec::new();
    }
    let width = u32::try_from(width).unwrap_or(u32::MAX);
    if flagged_width(app, chars) <= width {
        return chars.to_vec();
    }
    let budget = width.saturating_sub(1);
    if budget == 0 {
        return vec![('…', false)];
    }
    match position {
        TruncatePosition::Right => {
            let mut kept = longest_flagged_prefix(app, chars, budget);
            kept.push(('…', false));
            kept
        }
        TruncatePosition::Left => {
            let mut kept = vec![('…', false)];
            kept.extend(longest_flagged_suffix(app, chars, budget));
            kept
        }
        TruncatePosition::Middle => {
            let head_budget = budget.div_ceil(2);
            let tail_budget = budget / 2;
            let mut kept = longest_flagged_prefix(app, chars, head_budget);
            kept.push(('…', false));
            let tail = longest_flagged_suffix(app, chars, tail_budget);
            let overlap = (kept.len().saturating_sub(1) + tail.len()).saturating_sub(chars.len());
            kept.extend(tail.into_iter().skip(overlap));
            kept
        }
    }
}

fn flagged_text(chars: &[(char, bool)]) -> String {
    chars.iter().map(|(character, _)| *character).collect()
}

fn flagged_width(app: &App, chars: &[(char, bool)]) -> u32 {
    width_of(app, &flagged_text(chars))
}

/// The longest flagged prefix whose display width fits the budget.
fn longest_flagged_prefix(app: &App, chars: &[(char, bool)], budget: u32) -> Vec<(char, bool)> {
    let mut lo = 0;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate = chars.get(..mid).unwrap_or_default();
        if flagged_width(app, candidate) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars.get(..lo).unwrap_or_default().to_vec()
}

/// The longest flagged suffix whose display width fits the budget.
fn longest_flagged_suffix(app: &App, chars: &[(char, bool)], budget: u32) -> Vec<(char, bool)> {
    let mut lo = 0;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate = chars.get(chars.len() - mid..).unwrap_or_default();
        if flagged_width(app, candidate) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars.get(chars.len() - lo..).unwrap_or_default().to_vec()
}

/// The display width of one line, measured the way the terminal measures it.
///
/// Labels are single-line and keep the buffer's default tab width.
fn measure(app: &App, text: &str) -> Option<u32> {
    app.session().context().measure_edit_text(text, app.width_method(), 0).ok()
}

/// The char count, used only when native measurement is unavailable.
fn char_width(text: &str) -> u32 {
    u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
}

/// The display width of one line, for callers outside label rendering.
pub(crate) fn width_of(app: &App, text: &str) -> u32 {
    measure(app, text).unwrap_or_else(|| char_width(text))
}

/// Truncate one line to a cell width, keeping the ellipsis position.
fn truncate(app: &App, text: &str, width: usize, position: TruncatePosition) -> String {
    if width == 0 {
        return String::new();
    }
    let width = u32::try_from(width).unwrap_or(u32::MAX);
    if width_of(app, text) <= width {
        return text.to_owned();
    }
    let budget = width.saturating_sub(1);
    if budget == 0 {
        return "…".to_owned();
    }
    match position {
        TruncatePosition::Right => format!("{}…", longest_prefix(app, text, budget)),
        TruncatePosition::Left => format!("…{}", longest_suffix(app, text, budget)),
        TruncatePosition::Middle => {
            let head_budget = budget.div_ceil(2);
            let tail_budget = budget / 2;
            let head = longest_prefix(app, text, head_budget);
            let tail = longest_suffix(app, text, tail_budget);
            // The head and tail must not overlap in the source text.
            let overlap = (head.chars().count() + tail.chars().count()).saturating_sub(text.chars().count());
            let tail: String = tail.chars().skip(overlap).collect();
            format!("{head}…{tail}")
        }
    }
}

/// The longest prefix whose display width fits the budget.
fn longest_prefix(app: &App, text: &str, budget: u32) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars.iter().take(mid).collect();
        if width_of(app, &candidate) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars.iter().take(lo).collect()
}

/// The longest suffix whose display width fits the budget.
fn longest_suffix(app: &App, text: &str, budget: u32) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars.iter().skip(chars.len() - mid).collect();
        if width_of(app, &candidate) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars.iter().skip(chars.len() - lo).collect()
}

#[cfg(test)]
mod tests {
    use super::{render, truncate};
    use crate::browser::geometry::{BrowserLayout, TruncatePosition, WrapMode};
    use opentui::prelude::Color;
    use opentui::testing::TestApp;
    use std::ffi::OsStr;

    #[test]
    fn short_names_stay_whole() {
        let app = TestApp::new(20, 5);
        assert_eq!(truncate(&app, "name.txt", 10, TruncatePosition::Right), "name.txt");
    }

    #[test]
    fn right_truncation_keeps_the_head() {
        let app = TestApp::new(20, 5);
        assert_eq!(truncate(&app, "abcdefghij", 5, TruncatePosition::Right), "abcd…");
    }

    #[test]
    fn left_truncation_keeps_the_tail() {
        let app = TestApp::new(20, 5);
        assert_eq!(truncate(&app, "abcdefghij", 5, TruncatePosition::Left), "…ghij");
    }

    #[test]
    fn middle_truncation_keeps_both_ends() {
        let app = TestApp::new(20, 5);
        assert_eq!(truncate(&app, "abcdefghij", 5, TruncatePosition::Middle), "ab…ij");
    }

    #[test]
    fn wide_characters_count_their_display_cells() {
        let app = TestApp::new(20, 5);
        // Each CJK character is two cells: four characters fill eight cells.
        assert_eq!(truncate(&app, "中文测试名字", 8, TruncatePosition::Right), "中文测…");
        assert_eq!(truncate(&app, "中文测试名字", 8, TruncatePosition::Left), "…试名字");
        assert_eq!(truncate(&app, "中文测试名字", 5, TruncatePosition::Right), "中文…");
    }

    #[test]
    fn emoji_names_truncate_by_their_display_cells() {
        let app = TestApp::new(20, 5);
        // Each emoji fills two cells, so a four-cell width keeps only one.
        assert_eq!(truncate(&app, "😀😀😀😀😀", 4, TruncatePosition::Right), "😀…");
        assert_eq!(truncate(&app, "😀😀😀😀😀", 4, TruncatePosition::Left), "…😀");
    }

    #[test]
    fn a_long_label_measures_past_the_old_four_thousand_cell_cap() {
        let app = TestApp::new(20, 5);
        let label = "a".repeat(5000);
        assert_eq!(super::width_of(&app, &label), 5000);
    }

    #[test]
    fn tiny_widths_degrade_to_the_ellipsis() {
        let app = TestApp::new(20, 5);
        assert_eq!(truncate(&app, "abcdef", 1, TruncatePosition::Right), "…");
        assert_eq!(truncate(&app, "abcdef", 0, TruncatePosition::Right), "");
    }

    #[test]
    fn wrap_modes_keep_the_full_name_for_the_native_wrapper() {
        let app = TestApp::new(20, 5);
        let layout = BrowserLayout::default().apply(crate::browser::geometry::LayoutChange::Wrap(WrapMode::Word));
        assert_eq!(render(&app, OsStr::new("some long name.txt"), 10, layout), "some long name.txt");

        let layout = BrowserLayout::default();
        assert_eq!(render(&app, OsStr::new("abcdefghij"), 5, layout), "abcd…");
    }

    fn matched_text(content: &opentui::prelude::Content) -> String {
        content.plain_text()
    }

    fn tinted(content: &opentui::prelude::Content) -> Vec<(char, bool)> {
        content
            .0
            .iter()
            .flat_map(|span| span.content.chars().map(move |character| (character, span.style.fg.is_some())))
            .collect()
    }

    #[test]
    fn highlight_ranges_survive_every_truncation_position() {
        let app = TestApp::new(20, 5);
        let layout = BrowserLayout::default();

        let right = layout.apply(crate::browser::geometry::LayoutChange::Truncate(TruncatePosition::Right));
        let content = super::render_content(
            &app,
            OsStr::new("abcdefghij"),
            6,
            right,
            &(std::iter::once(2..5).collect::<Vec<_>>()),
            Color::GREEN,
        );
        assert_eq!(matched_text(&content), "abcde…");
        assert_eq!(tinted(&content).iter().filter(|(_, matched)| *matched).count(), 3);

        let left = layout.apply(crate::browser::geometry::LayoutChange::Truncate(TruncatePosition::Left));
        let content = super::render_content(
            &app,
            OsStr::new("abcdefghij"),
            6,
            left,
            &(std::iter::once(7..9).collect::<Vec<_>>()),
            Color::GREEN,
        );
        assert_eq!(matched_text(&content), "…fghij");
        let flags = tinted(&content);
        assert_eq!(flags.iter().filter(|(_, matched)| *matched).count(), 2);
        assert!(flags.iter().filter(|(_, matched)| *matched).all(|(character, _)| matches!(character, 'h' | 'i')));

        let middle = layout.apply(crate::browser::geometry::LayoutChange::Truncate(TruncatePosition::Middle));
        let content = super::render_content(
            &app,
            OsStr::new("abcdefghij"),
            6,
            middle,
            &(std::iter::once(0..2).collect::<Vec<_>>()),
            Color::GREEN,
        );
        assert_eq!(matched_text(&content), "abc…ij");
        assert_eq!(tinted(&content).iter().filter(|(_, matched)| *matched).count(), 2);
    }

    #[test]
    fn a_middle_truncation_never_loses_a_tint_on_a_kept_character() {
        let app = TestApp::new(20, 5);
        let layout =
            BrowserLayout::default().apply(crate::browser::geometry::LayoutChange::Truncate(TruncatePosition::Middle));
        let content = super::render_content(
            &app,
            OsStr::new("abcdefghij"),
            7,
            layout,
            &(std::iter::once(0..2).collect::<Vec<_>>()),
            Color::GREEN,
        );
        let flags = tinted(&content);
        assert_eq!(matched_text(&content), "abc…hij");
        assert_eq!(flags.iter().filter(|(_, matched)| *matched).count(), 2);
    }

    #[test]
    fn a_cut_tint_leaves_only_the_kept_part_tinted() {
        let app = TestApp::new(20, 5);
        let layout =
            BrowserLayout::default().apply(crate::browser::geometry::LayoutChange::Truncate(TruncatePosition::Middle));
        let content = super::render_content(
            &app,
            OsStr::new("abcdefghij"),
            6,
            layout,
            &(std::iter::once(3..6).collect::<Vec<_>>()),
            Color::GREEN,
        );
        assert_eq!(matched_text(&content), "abc…ij");
        assert_eq!(tinted(&content).iter().filter(|(_, matched)| *matched).count(), 0);
    }

    #[test]
    fn wrapping_keeps_the_full_text_and_its_tints() {
        let app = TestApp::new(20, 5);
        let layout = BrowserLayout::default().apply(crate::browser::geometry::LayoutChange::Wrap(WrapMode::Word));
        let content = super::render_content(
            &app,
            OsStr::new("cat dog"),
            4,
            layout,
            &(std::iter::once(0..3).collect::<Vec<_>>()),
            Color::GREEN,
        );
        assert_eq!(matched_text(&content), "cat dog");
        assert!(content.0[0].style.fg.is_some());
    }
}
