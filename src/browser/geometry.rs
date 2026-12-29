//! Pure tile geometry and label settings for the file views.
//!
//! One zoom level scales the configured tile and icon sizes together. The
//! icon slot is two cells wide per cell tall, which is a physically square
//! box at the nominal 1:2 terminal cell aspect. The default tile is twice as
//! wide as it is tall in physical pixels, a horizontal chip.

use std::ffi::OsStr;

/// How a file name is wrapped inside its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WrapMode {
    /// One line, truncated with an ellipsis at the configured position.
    #[default]
    None,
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
            "none" => Some(Self::None),
            "char" => Some(Self::Char),
            "word" => Some(Self::Word),
            _ => None,
        }
    }

    /// The config name of this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Char => "char",
            Self::Word => "word",
        }
    }

    /// The label shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Char => "Character",
            Self::Word => "Word",
        }
    }
}

/// Where the ellipsis sits when a name is truncated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TruncatePosition {
    /// Keep the tail: `…name.ext`.
    Left,
    /// Keep the head and tail: `na….ext`.
    Middle,
    /// Keep the head: `name….ext` style, `name…`.
    #[default]
    Right,
}

impl TruncatePosition {
    /// Parse a truncate position name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "left" => Some(Self::Left),
            "middle" => Some(Self::Middle),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    /// The config name of this position.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    /// The label shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Middle => "Middle",
            Self::Right => "Right",
        }
    }
}

/// The configured file-view layout, before zoom.
///
/// Sizes are terminal cells. The icon size is the slot height; the slot width
/// is always twice the height so the physical pixel box stays square.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserLayout {
    tile_width: u16,
    tile_height: u16,
    gap: u16,
    icon_size: u16,
    list_row_height: u16,
    wrap: WrapMode,
    truncate: TruncatePosition,
}

/// The inclusive range for each configurable size.
pub const TILE_WIDTH_RANGE: (u16, u16) = (8, 32);
/// The inclusive tile height range.
pub const TILE_HEIGHT_RANGE: (u16, u16) = (3, 16);
/// The inclusive icon slot height range.
pub const ICON_SIZE_RANGE: (u16, u16) = (1, 8);
/// The inclusive list row height range.
pub const LIST_ROW_HEIGHT_RANGE: (u16, u16) = (1, 4);
/// The inclusive gap between grid tiles, in cells.
pub const TILE_GAP_RANGE: (u16, u16) = (0, 4);

impl Default for BrowserLayout {
    fn default() -> Self {
        Self {
            tile_width: 20,
            tile_height: 5,
            gap: 0,
            icon_size: 3,
            list_row_height: 1,
            wrap: WrapMode::None,
            truncate: TruncatePosition::Right,
        }
    }
}

impl BrowserLayout {
    /// Build a layout, clamping every size into its supported range.
    #[must_use]
    pub fn new(
        tile_width: u16,
        tile_height: u16,
        gap: u16,
        icon_size: u16,
        list_row_height: u16,
        wrap: WrapMode,
        truncate: TruncatePosition,
    ) -> Self {
        Self {
            tile_width: tile_width.clamp(TILE_WIDTH_RANGE.0, TILE_WIDTH_RANGE.1),
            tile_height: tile_height.clamp(TILE_HEIGHT_RANGE.0, TILE_HEIGHT_RANGE.1),
            gap: gap.clamp(TILE_GAP_RANGE.0, TILE_GAP_RANGE.1),
            icon_size: icon_size.clamp(ICON_SIZE_RANGE.0, ICON_SIZE_RANGE.1),
            list_row_height: list_row_height.clamp(LIST_ROW_HEIGHT_RANGE.0, LIST_ROW_HEIGHT_RANGE.1),
            wrap,
            truncate,
        }
    }

    /// The configured tile width in cells.
    #[must_use]
    pub const fn tile_width(self) -> u16 {
        self.tile_width
    }

    /// The configured tile height in cells.
    #[must_use]
    pub const fn tile_height(self) -> u16 {
        self.tile_height
    }

    /// The configured gap between grid tiles in cells.
    #[must_use]
    pub const fn gap(self) -> u16 {
        self.gap
    }

    /// The configured icon slot height in cells.
    #[must_use]
    pub const fn icon_size(self) -> u16 {
        self.icon_size
    }

    /// The configured list row height in cells.
    #[must_use]
    pub const fn list_row_height(self) -> u16 {
        self.list_row_height
    }

    /// The configured label wrap mode.
    #[must_use]
    pub const fn wrap(self) -> WrapMode {
        self.wrap
    }

    /// The configured ellipsis position.
    #[must_use]
    pub const fn truncate(self) -> TruncatePosition {
        self.truncate
    }

    /// A copy with one size or mode replaced, clamped into range.
    #[must_use]
    pub fn apply(self, change: LayoutChange) -> Self {
        match change {
            LayoutChange::TileWidth(value) => Self::new(
                value,
                self.tile_height,
                self.gap,
                self.icon_size,
                self.list_row_height,
                self.wrap,
                self.truncate,
            ),
            LayoutChange::TileHeight(value) => Self::new(
                self.tile_width,
                value,
                self.gap,
                self.icon_size,
                self.list_row_height,
                self.wrap,
                self.truncate,
            ),
            LayoutChange::Gap(value) => Self::new(
                self.tile_width,
                self.tile_height,
                value,
                self.icon_size,
                self.list_row_height,
                self.wrap,
                self.truncate,
            ),
            LayoutChange::IconSize(value) => Self::new(
                self.tile_width,
                self.tile_height,
                self.gap,
                value,
                self.list_row_height,
                self.wrap,
                self.truncate,
            ),
            LayoutChange::ListRowHeight(value) => {
                Self::new(self.tile_width, self.tile_height, self.gap, self.icon_size, value, self.wrap, self.truncate)
            }
            LayoutChange::Wrap(value) => Self::new(
                self.tile_width,
                self.tile_height,
                self.gap,
                self.icon_size,
                self.list_row_height,
                value,
                self.truncate,
            ),
            LayoutChange::Truncate(value) => Self::new(
                self.tile_width,
                self.tile_height,
                self.gap,
                self.icon_size,
                self.list_row_height,
                self.wrap,
                value,
            ),
        }
    }
}

/// One validated layout adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutChange {
    /// Replace the tile width.
    TileWidth(u16),
    /// Replace the tile height.
    TileHeight(u16),
    /// Replace the gap between grid tiles.
    Gap(u16),
    /// Replace the icon slot height.
    IconSize(u16),
    /// Replace the list row height.
    ListRowHeight(u16),
    /// Replace the wrap mode.
    Wrap(WrapMode),
    /// Replace the ellipsis position.
    Truncate(TruncatePosition),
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

    /// The label height in rows: everything below the icon, at least one.
    ///
    /// Truncated labels use a single row of this space; wrapped labels use
    /// all of it.
    #[must_use]
    pub const fn label_height(self) -> u16 {
        let rows = self.height.saturating_sub(self.icon_height());
        if rows == 0 { 1 } else { rows }
    }
}

/// The smallest grid zoom level.
pub const ZOOM_MIN: i8 = -2;
/// The largest grid zoom level.
pub const ZOOM_MAX: i8 = 4;

/// Derive tile and icon sizes from the configured layout and one zoom level.
///
/// All values scale together, so a zoom step keeps the tile shape coherent.
/// The icon always fits: at most the tile height minus one label row and one
/// spacer row, and at most the tile width minus one cell of side padding on
/// each side. The icon slot keeps a 2:1 cell ratio so its physical pixel box
/// is square at nominal cell geometry.
#[must_use]
pub fn tile_metrics(layout: BrowserLayout, zoom: i8) -> TileMetrics {
    let level = i32::from(zoom.clamp(ZOOM_MIN, ZOOM_MAX));
    let width = bounded(i32::from(layout.tile_width()) + level * 2, 8, 40);
    let height = bounded(i32::from(layout.tile_height()) + level, 3, 20);
    let fit_height = i32::from(height).saturating_sub(2).max(1);
    let fit_width = (i32::from(width).saturating_sub(2) / 2).max(1);
    let fit = fit_height.min(fit_width);
    let icon_height = bounded((i32::from(layout.icon_size()) + level).min(fit), 1, 10);
    TileMetrics { width, height, icon_width: icon_height * 2, icon_height }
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
/// The shared safe path policy keeps non-UTF-8 bytes distinct and reversible
/// instead of collapsing them onto replacement characters. The domain keeps
/// the original bytes.
#[must_use]
pub fn display_name(name: &OsStr) -> String {
    crate::fs::path_display::encode(name)
}

#[cfg(test)]
mod tests {
    use super::{
        BrowserLayout, GridGeometry, LayoutChange, TILE_WIDTH_RANGE, TileMetrics, TruncatePosition, WrapMode,
        tile_metrics,
    };

    #[test]
    fn the_default_tile_is_physically_two_to_one() {
        let metrics = tile_metrics(BrowserLayout::default(), 0);
        // Nominal cells are 8x16 pixels: physical width is twice the height.
        assert_eq!(u32::from(metrics.width()) * 8, 2 * u32::from(metrics.height()) * 16);
        assert_eq!(metrics.width(), 20);
        assert_eq!(metrics.height(), 5);
    }

    #[test]
    fn zoom_scales_all_tile_dimensions_together() {
        let layout = BrowserLayout::default();
        let base = tile_metrics(layout, 0);
        let up = tile_metrics(layout, 1);

        assert!(up.width() > base.width());
        assert!(up.height() > base.height());
        assert!(up.icon_width() > base.icon_width());
        assert!(up.icon_height() > base.icon_height());
    }

    #[test]
    fn the_icon_slot_is_two_cells_wide_per_cell_tall() {
        let layout = BrowserLayout::default();
        for level in -2i8..=4 {
            let metrics = tile_metrics(layout, level);
            assert_eq!(metrics.icon_width(), metrics.icon_height() * 2, "level {level}");
            assert!(metrics.width() >= metrics.icon_width() + 2, "level {level} keeps label padding");
            assert!(metrics.label_height() >= 1, "level {level} keeps one label row");
        }
    }

    #[test]
    fn the_icon_always_fits_inside_the_tile() {
        // A tall icon configured into a short tile still leaves a label row.
        let layout = BrowserLayout::new(16, 3, 1, 8, 1, WrapMode::None, TruncatePosition::Right);
        let metrics = tile_metrics(layout, 0);
        assert!(metrics.icon_height() + metrics.label_height() <= metrics.height());
    }

    #[test]
    fn a_wide_icon_fits_a_narrow_tall_tile_at_max_zoom() {
        let layout = BrowserLayout::new(8, 20, 0, 8, 1, WrapMode::None, TruncatePosition::Right);
        for level in -2i8..=4 {
            let metrics = tile_metrics(layout, level);
            assert!(
                metrics.icon_width() + 2 <= metrics.width(),
                "level {level}: icon {} overflows tile {}",
                metrics.icon_width(),
                metrics.width()
            );
            assert!(
                metrics.icon_height() + metrics.label_height() <= metrics.height(),
                "level {level}: icon leaves no label row"
            );
        }
    }

    #[test]
    fn zoom_in_then_out_is_exact_inside_the_range() {
        let layout = BrowserLayout::default();
        for level in -2i8..4 {
            let up = (level + 1).clamp(-2, 4);
            let back = (up - 1).clamp(-2, 4);
            assert_eq!(tile_metrics(layout, back), tile_metrics(layout, level));
        }
        assert_eq!(tile_metrics(layout, 5), tile_metrics(layout, 4));
        assert_eq!(tile_metrics(layout, -3), tile_metrics(layout, -2));
    }

    #[test]
    fn configured_sizes_drive_the_metrics() {
        let layout = BrowserLayout::new(20, 6, 1, 3, 2, WrapMode::Word, TruncatePosition::Left);
        let metrics = tile_metrics(layout, 0);
        assert_eq!(metrics.width(), 20);
        assert_eq!(metrics.height(), 6);
        assert_eq!(metrics.icon_height(), 3);
        assert_eq!(metrics.label_width(), 18);
    }

    #[test]
    fn layout_changes_clamp_into_the_supported_ranges() {
        let layout = BrowserLayout::default().apply(LayoutChange::TileWidth(999));
        assert_eq!(layout.tile_width(), TILE_WIDTH_RANGE.1);
        let layout = layout.apply(LayoutChange::IconSize(0));
        assert_eq!(layout.icon_size(), 1);
        let layout = layout.apply(LayoutChange::Wrap(WrapMode::Char));
        assert_eq!(layout.wrap(), WrapMode::Char);
        let layout = layout.apply(LayoutChange::Truncate(TruncatePosition::Middle));
        assert_eq!(layout.truncate(), TruncatePosition::Middle);
        let layout = layout.apply(LayoutChange::ListRowHeight(3));
        assert_eq!(layout.list_row_height(), 3);
        let layout = layout.apply(LayoutChange::TileHeight(7));
        assert_eq!(layout.tile_height(), 7);
    }

    #[test]
    fn the_tile_gap_clamps_and_defaults_to_zero() {
        assert_eq!(BrowserLayout::default().gap(), 0);
        let layout = BrowserLayout::new(16, 4, 9, 2, 1, WrapMode::None, TruncatePosition::Right);
        assert_eq!(layout.gap(), super::TILE_GAP_RANGE.1);
        assert_eq!(layout.apply(LayoutChange::Gap(0)).gap(), 0);
        assert_eq!(layout.apply(LayoutChange::Gap(2)).tile_width(), layout.tile_width());
    }

    #[test]
    fn geometry_counts_the_gap_between_tiles() {
        let geometry = GridGeometry::new(62, 22, 16, 4, 1);
        assert_eq!(geometry.columns(), 3);
        assert_eq!(geometry.rows(), 4);
        assert_eq!(geometry.page(), 12);
        assert_eq!(GridGeometry::new(64, 22, 16, 4, 1).columns(), 3);
        assert_eq!(GridGeometry::new(67, 22, 16, 4, 1).columns(), 4);
    }

    #[test]
    fn geometry_handles_empty_and_partial_content() {
        assert_eq!(GridGeometry::new(0, 100, 16, 4, 1).columns(), 0);
        assert_eq!(GridGeometry::new(100, 0, 16, 4, 1).rows(), 0);
        assert_eq!(GridGeometry::new(100, 100, 0, 4, 1).columns(), 0);
        assert_eq!(GridGeometry::new(100, 100, 16, 0, 1).rows(), 0);
        assert_eq!(GridGeometry::new(15, 22, 16, 4, 1).columns(), 0);
    }

    #[test]
    fn wrap_and_truncate_names_round_trip() {
        for mode in [WrapMode::None, WrapMode::Char, WrapMode::Word] {
            assert_eq!(WrapMode::parse(mode.as_str()), Some(mode));
        }
        assert!(WrapMode::parse("truncate").is_none());
        for position in [TruncatePosition::Left, TruncatePosition::Middle, TruncatePosition::Right] {
            assert_eq!(TruncatePosition::parse(position.as_str()), Some(position));
        }
        assert!(TruncatePosition::parse("center").is_none());
    }

    #[test]
    fn metrics_label_height_never_collapses() {
        let metrics = TileMetrics { width: 8, height: 3, icon_width: 2, icon_height: 2 };
        assert_eq!(metrics.label_height(), 1);
    }
}
