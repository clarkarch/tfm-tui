//! Pure tile geometry for the grid view.
//!
//! One zoom level drives tile width, tile height, and the icon slot together.
//! The icon slot is two cells wide per cell tall, which is a physically square
//! box at the nominal 1:2 terminal cell aspect. The rasterizer aspect-fits the
//! artwork into the exact physical box, so the artwork stays square even when
//! reported cells deviate from 1:2.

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

/// The sizes that move together when the grid zooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileMetrics {
    width: u16,
    height: u16,
    icon_width: u16,
    icon_height: u16,
}

impl TileMetrics {
    /// The tile width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// The tile height in cells.
    #[must_use]
    pub const fn height(self) -> u16 {
        self.height
    }

    /// The icon slot width in cells.
    #[must_use]
    pub const fn icon_width(self) -> u16 {
        self.icon_width
    }

    /// The icon slot height in cells.
    #[must_use]
    pub const fn icon_height(self) -> u16 {
        self.icon_height
    }

    /// The label width in cells, with one cell of side padding.
    #[must_use]
    pub const fn label_width(self) -> u16 {
        self.width.saturating_sub(2)
    }

    /// The label height in rows: the tile minus the icon and one spacer row.
    #[must_use]
    pub const fn label_height(self) -> u16 {
        self.height.saturating_sub(self.icon_height).saturating_sub(1)
    }
}

const MIN_ZOOM: i8 = -2;
const MAX_ZOOM: i8 = 4;

/// Derive tile width, tile height, and the icon slot from one zoom level.
///
/// All values scale together, so a zoom step keeps the tile shape coherent.
/// The level is clamped to the supported zoom range. The icon slot keeps a 2:1
/// cell ratio so its physical pixel box is square at nominal cell geometry.
#[must_use]
pub fn tile_metrics(zoom: i8) -> TileMetrics {
    let level = i32::from(zoom.clamp(MIN_ZOOM, MAX_ZOOM));
    let icon_height = (2 + level).clamp(1, 6);
    TileMetrics {
        width: bounded(12 + level * 2, 8, 22),
        height: bounded(icon_height + 3, 4, 10),
        icon_width: bounded(icon_height * 2, 2, 12),
        icon_height: bounded(icon_height, 1, 6),
    }
}

fn bounded(value: i32, minimum: u16, maximum: u16) -> u16 {
    let clamped = value.clamp(i32::from(minimum), i32::from(maximum));
    // The clamp keeps the value inside u16 bounds; the fallback is the maximum
    // valid size, not a sentinel.
    u16::try_from(clamped).unwrap_or(maximum)
}

/// The number of columns and rows that fit in a content area, gap included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridGeometry {
    columns: u16,
    rows: u16,
}

impl GridGeometry {
    /// Build a geometry from content and tile dimensions with a cell gap.
    ///
    /// A zero tile dimension produces a zero count instead of dividing by
    /// zero, so a narrow or short terminal stays safe.
    #[must_use]
    pub fn new(content_width: u16, content_height: u16, tile_width: u16, tile_height: u16, gap: u16) -> Self {
        Self { columns: fit_count(content_width, tile_width, gap), rows: fit_count(content_height, tile_height, gap) }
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

    /// The number of entries on one full page.
    #[must_use]
    pub fn page(self) -> usize {
        usize::from(self.columns) * usize::from(self.rows)
    }
}

fn fit_count(content: u16, tile: u16, gap: u16) -> u16 {
    if tile == 0 {
        return 0;
    }
    let stride = u32::from(tile) + u32::from(gap);
    let span = u32::from(content) + u32::from(gap);
    u16::try_from(span / stride).unwrap_or(u16::MAX)
}

/// The display text of one entry name.
///
/// Non-UTF-8 bytes become replacement characters here; the domain keeps the
/// original bytes. A distinct safe display policy is tracked as TD-005.
#[must_use]
pub fn display_name(name: &OsStr) -> String {
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::{GridGeometry, WrapMode, tile_metrics};

    #[test]
    fn zoom_scales_all_tile_dimensions_together() {
        let base = tile_metrics(0);
        let up = tile_metrics(1);

        assert!(up.width() > base.width());
        assert!(up.height() > base.height());
        assert!(up.icon_width() > base.icon_width());
        assert!(up.icon_height() > base.icon_height());
    }

    #[test]
    fn the_icon_slot_is_two_cells_wide_per_cell_tall() {
        for level in -2i8..=4 {
            let metrics = tile_metrics(level);
            assert_eq!(metrics.icon_width(), metrics.icon_height() * 2, "level {level}");
            assert!(metrics.width() >= metrics.icon_width() + 2, "level {level} keeps label padding");
            assert!(metrics.label_height() >= 1, "level {level} keeps one label row");
        }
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
    fn geometry_counts_the_gap_between_tiles() {
        // 62 content cells fit four 12-cell tiles with three 1-cell gaps.
        let geometry = GridGeometry::new(62, 22, 12, 5, 1);
        assert_eq!(geometry.columns(), 4);
        assert_eq!(geometry.rows(), 3);
        assert_eq!(geometry.page(), 12);
        // One cell short of a fifth tile.
        assert_eq!(GridGeometry::new(63, 22, 12, 5, 1).columns(), 4);
        assert_eq!(GridGeometry::new(64, 22, 12, 5, 1).columns(), 5);
    }

    #[test]
    fn geometry_handles_empty_and_partial_content() {
        assert_eq!(GridGeometry::new(0, 100, 12, 5, 1).columns(), 0);
        assert_eq!(GridGeometry::new(100, 0, 12, 5, 1).rows(), 0);
        assert_eq!(GridGeometry::new(100, 100, 0, 5, 1).columns(), 0);
        assert_eq!(GridGeometry::new(100, 100, 12, 0, 1).rows(), 0);
        assert_eq!(GridGeometry::new(11, 22, 12, 5, 1).columns(), 0);
    }

    #[test]
    fn wrap_modes_round_trip_their_config_names() {
        for mode in [WrapMode::Truncate, WrapMode::Char, WrapMode::Word] {
            assert_eq!(WrapMode::parse(mode.as_str()), Some(mode));
        }
        assert!(WrapMode::parse("flow").is_none());
    }
}
