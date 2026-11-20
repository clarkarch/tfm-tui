//! File-name label rendering for the grid and list.
//!
//! Wrap modes use the native text wrapping, which measures wide characters
//! the way the terminal does. The no-wrap mode truncates with an ellipsis at
//! the configured position, using native measurement to pick the cut point.

use crate::browser::geometry::{BrowserLayout, TruncatePosition, WrapMode, display_name};
use opentui::native::{TextBuffer, TextView};
use opentui::prelude::App;
use std::ffi::OsStr;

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

/// A wrap width far beyond any file name, so measurement stays on one line.
const MEASURE_WIDTH: u32 = 4096;

/// The display width of one line, measured the way the terminal measures it.
fn measure(app: &App, text: &str) -> Option<u32> {
    let buffer = TextBuffer::new(app.session().context(), app.width_method()).ok()?;
    buffer.set_text(text).ok()?;
    let view = TextView::new(&buffer).ok()?;
    Some(view.measure(MEASURE_WIDTH).ok()?.width_max)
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
}
