//! Pure tile geometry and label wrapping for the grid view.

use std::ffi::OsStr;

/// How a tile label is wrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WrapMode {
    /// Truncate with an ellipsis.
    #[default]
    Truncate,
    /// Wrap at any character.
    Char,
    /// Wrap at word boundaries.
    Word,
}

impl WrapMode {
    /// Parse a wrap mode name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "truncate" => Some(Self::Truncate),
            "char" => Some(Self::Char),
            "word" => Some(Self::Word),
            _ => None,
        }
    }

    /// The config name of this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Truncate => "truncate",
            Self::Char => "char",
            Self::Word => "word",
        }
    }
}

/// The three sizes that move together when the grid zooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileMetrics {
    /// Tile width in cells.
    pub width: u16,
    /// Tile height in cells.
    pub height: u16,
    /// Icon cell size.
    pub icon_size: u16,
}

const BASE_WIDTH: u16 = 12;
const BASE_HEIGHT: u16 = 7;
const BASE_ICON: u16 = 3;
const MIN_ZOOM: i8 = -2;
const MAX_ZOOM: i8 = 4;

/// Derive tile width, height, and icon size from one zoom level.
///
/// All three values scale together, so a zoom step keeps the tile shape
/// coherent. The level is clamped to the supported zoom range.
#[must_use]
pub fn tile_metrics(zoom: i8) -> TileMetrics {
    let level = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let step = i32::from(level);
    TileMetrics {
        width: widen(i32::from(BASE_WIDTH) + step * 2, 1, 64),
        height: widen(i32::from(BASE_HEIGHT) + step, 3, 32),
        icon_size: widen(i32::from(BASE_ICON) + step, 1, 16),
    }
}

fn widen(value: i32, minimum: u16, maximum: u16) -> u16 {
    match u16::try_from(value.clamp(i32::from(minimum), i32::from(maximum))) {
        Ok(value) => value,
        Err(_) => maximum,
    }
}

/// The number of columns and rows that fit in a content area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridGeometry {
    columns: u16,
    rows: u16,
}

impl GridGeometry {
    /// Build a geometry from content and tile dimensions.
    ///
    /// A zero tile dimension produces a zero count instead of dividing by
    /// zero, so a narrow or short terminal stays safe.
    #[must_use]
    pub fn new(content_width: u16, content_height: u16, tile_width: u16, tile_height: u16) -> Self {
        Self {
            columns: u16::checked_div(content_width, tile_width).unwrap_or(0),
            rows: u16::checked_div(content_height, tile_height).unwrap_or(0),
        }
    }

    /// The number of columns that fit.
    #[must_use]
    pub const fn columns(self) -> u16 {
        self.columns
    }

    /// The number of rows that fit.
    #[must_use]
    pub const fn rows(self) -> u16 {
        self.rows
    }

    /// The total number of visible slots.
    #[must_use]
    pub fn slots(self) -> u32 {
        u32::from(self.columns) * u32::from(self.rows)
    }
}

/// Wrap one label into display lines.
#[must_use]
pub fn wrap_label(name: &OsStr, label_width: usize, mode: WrapMode) -> Vec<String> {
    let text = name.to_string_lossy();
    let width = label_width.max(1);
    match mode {
        WrapMode::Truncate => truncate(&text, width),
        WrapMode::Char => wrap_chars(&text, width),
        WrapMode::Word => wrap_words(&text, width),
    }
}

fn truncate(text: &str, width: usize) -> Vec<String> {
    let mut characters = text.chars();
    let head: String = characters.by_ref().take(width.saturating_sub(1)).collect();
    if characters.next().is_some() { vec![format!("{head}…")] } else { vec![head] }
}

fn wrap_chars(text: &str, width: usize) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    if characters.is_empty() {
        return vec![String::new()];
    }
    characters.chunks(width).map(|chunk| chunk.iter().collect()).collect()
}

fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if word.chars().count() > width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let characters: Vec<char> = word.chars().collect();
            for chunk in characters.chunks(width) {
                lines.push(chunk.iter().collect());
            }
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{GridGeometry, WrapMode, tile_metrics, wrap_label};
    use std::ffi::OsStr;

    #[test]
    fn zoom_scales_all_three_tile_dimensions_together() {
        let base = tile_metrics(0);
        let up = tile_metrics(1);

        assert!(up.width > base.width);
        assert!(up.height > base.height);
        assert!(up.icon_size > base.icon_size);
    }

    #[test]
    fn zoom_in_then_out_is_exact_inside_the_range() {
        for level in -2i8..4 {
            let up = (level + 1).clamp(-2, 4);
            let back = (up - 1).clamp(-2, 4);
            assert_eq!(tile_metrics(back), tile_metrics(level));
        }
        assert_eq!(tile_metrics(5), tile_metrics(4));
        assert_eq!(tile_metrics(-3), tile_metrics(-2));
    }

    #[test]
    fn geometry_handles_empty_and_partial_content() {
        assert_eq!(GridGeometry::new(0, 100, 12, 7).columns(), 0);
        assert_eq!(GridGeometry::new(100, 0, 12, 7).rows(), 0);
        assert_eq!(GridGeometry::new(100, 100, 0, 7).columns(), 0);
        assert_eq!(GridGeometry::new(25, 15, 12, 7).columns(), 2);
        assert_eq!(GridGeometry::new(25, 15, 12, 7).rows(), 2);
        assert_eq!(GridGeometry::new(25, 15, 12, 7).slots(), 4);
    }

    #[test]
    fn truncate_appends_an_ellipsis() {
        assert_eq!(wrap_label(OsStr::new("abcdef"), 4, WrapMode::Truncate), vec!["abc…"]);
        assert_eq!(wrap_label(OsStr::new("abc"), 4, WrapMode::Truncate), vec!["abc"]);
    }

    #[test]
    fn character_wrapping_breaks_at_any_character() {
        assert_eq!(wrap_label(OsStr::new("abcdef"), 2, WrapMode::Char), vec!["ab", "cd", "ef"]);
    }

    #[test]
    fn word_wrapping_never_splits_a_word() {
        assert_eq!(wrap_label(OsStr::new("one two three"), 7, WrapMode::Word), vec!["one two", "three"]);
    }

    #[test]
    fn word_wrapping_breaks_an_unbroken_word() {
        assert_eq!(wrap_label(OsStr::new("abcdefgh"), 3, WrapMode::Word), vec!["abc", "def", "gh"]);
    }
}
