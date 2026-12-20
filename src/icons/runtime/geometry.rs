//! Physical icon geometry: terminal metrics and slot sizes.

/// The nominal physical cell size used before the terminal reports its size.
pub const NOMINAL_CELL_WIDTH: u32 = 8;
/// The nominal physical cell height used before the terminal reports its size.
pub const NOMINAL_CELL_HEIGHT: u32 = 16;

/// The physical size of one terminal cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellPixelSize {
    width: u32,
    height: u32,
}

impl CellPixelSize {
    /// Create a cell size.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width: if width == 0 { 1 } else { width }, height: if height == 0 { 1 } else { height } }
    }

    /// The physical cell width.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// The physical cell height.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }
}

/// The terminal geometry used to turn icon cells into physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalMetrics {
    columns: u16,
    rows: u16,
    cell: CellPixelSize,
    physical_resolution: bool,
}

impl TerminalMetrics {
    /// Create terminal metrics from the cell count and an optional physical size.
    #[must_use]
    pub fn new(columns: u16, rows: u16, physical_size: Option<(u32, u32)>) -> Self {
        let physical_cell = physical_size.filter(|(width, height)| *width > 0 && *height > 0).map(|(width, height)| {
            CellPixelSize::new(width / u32::from(columns.max(1)), height / u32::from(rows.max(1)))
        });
        let cell = physical_cell.unwrap_or(CellPixelSize::new(NOMINAL_CELL_WIDTH, NOMINAL_CELL_HEIGHT));
        Self { columns, rows, cell, physical_resolution: physical_cell.is_some() }
    }

    /// Create terminal metrics that keep an already-known cell size.
    #[must_use]
    pub const fn from_cell(columns: u16, rows: u16, cell: CellPixelSize, physical_resolution: bool) -> Self {
        Self { columns, rows, cell, physical_resolution }
    }

    /// The terminal width in cells.
    #[must_use]
    pub const fn columns(self) -> u16 {
        self.columns
    }

    /// The terminal height in cells.
    #[must_use]
    pub const fn rows(self) -> u16 {
        self.rows
    }

    /// The physical size of one cell.
    #[must_use]
    pub const fn cell(self) -> CellPixelSize {
        self.cell
    }

    /// Whether the cell size came from a reported physical resolution.
    #[must_use]
    pub const fn has_physical_resolution(self) -> bool {
        self.physical_resolution
    }
}

/// The icon slot size in terminal cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconSlotSize {
    width: u16,
    height: u16,
}

impl IconSlotSize {
    /// Create an icon slot size.
    #[must_use]
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }

    /// The slot width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// The slot height in cells.
    #[must_use]
    pub const fn height(self) -> u16 {
        self.height
    }
}
