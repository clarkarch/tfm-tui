//! Geometry for the mounted-row adapter.
//!
//! [`RowGeometry`] is the derived stride, row count, and entry positions for
//! one sync pass. `grid_geometry` and `list_geometry` are the only places the
//! two styles compute their layout, so the shared adapter never branches on
//! style for placement.

use super::{ICON_SLOT, IconSlotSize, NAME_CHROME, OpenColor, RowGeometry, RowStyle};
use crate::browser::geometry::{BrowserLayout, GridGeometry, tile_metrics};

impl RowGeometry {
    /// The initial geometry before the first sync.
    pub(super) fn initial(style: RowStyle) -> Self {
        match style {
            RowStyle::Grid => {
                Self::Grid { metrics: tile_metrics(BrowserLayout::default(), 0), gap: 0, columns: 1, usable_width: 1 }
            }
            RowStyle::List => Self::List { row_height: 1, name_width: 1, usable_width: 1 },
        }
    }

    /// The entries one row holds. The list always has one.
    pub(super) const fn columns(&self) -> u32 {
        match self {
            Self::Grid { columns, .. } => *columns,
            Self::List { .. } => 1,
        }
    }

    /// The row stride in terminal cells.
    pub(super) fn stride(&self) -> u32 {
        match self {
            Self::Grid { metrics, gap, .. } => u32::from(metrics.height().saturating_add(*gap).max(1)),
            Self::List { row_height, .. } => u32::from((*row_height).max(1)),
        }
    }

    /// The viewport height in rows.
    ///
    /// A grid's last row does not need its trailing gap to fit, so the gap is
    /// added back before dividing. Without that, a viewport exactly one gap
    /// short of a whole row reports one row too few.
    pub(super) fn viewport_rows(&self, content_height: u16) -> u32 {
        let height = match self {
            Self::Grid { gap, .. } => u32::from(content_height).saturating_add(u32::from(*gap)),
            Self::List { .. } => u32::from(content_height),
        };
        (height / self.stride()).max(1)
    }

    /// The total row count for an entry count.
    pub(super) fn total_rows(&self, entry_count: usize) -> u32 {
        match self {
            Self::Grid { columns, .. } => {
                u32::try_from(entry_count.div_ceil(usize::try_from((*columns).max(1)).unwrap_or(usize::MAX)))
                    .unwrap_or(u32::MAX)
            }
            Self::List { .. } => u32::try_from(entry_count).unwrap_or(u32::MAX),
        }
    }

    /// The row one entry sits on.
    pub(super) fn row_of(&self, index: u32) -> u32 {
        match self {
            Self::Grid { columns, .. } => index / (*columns).max(1),
            Self::List { .. } => index,
        }
    }

    /// The absolute cell position of one entry's row.
    pub(super) fn position(&self, index: u32) -> (u32, u32) {
        match self {
            Self::Grid { metrics, gap, columns, .. } => {
                let columns = (*columns).max(1);
                let row = index / columns;
                let column = index % columns;
                (
                    column.saturating_mul(u32::from(metrics.width()).saturating_add(u32::from(*gap))),
                    row.saturating_mul(self.stride()),
                )
            }
            Self::List { .. } => (0, index.saturating_mul(self.stride())),
        }
    }

    /// The primary label width in cells.
    pub(super) fn label_width(&self) -> u16 {
        match self {
            Self::Grid { metrics, .. } => metrics.label_width(),
            Self::List { name_width, .. } => *name_width,
        }
    }

    /// The usable content width in cells.
    pub(super) const fn usable_width(&self) -> u16 {
        match self {
            Self::Grid { usable_width, .. } | Self::List { usable_width, .. } => *usable_width,
        }
    }

    /// The canvas height for a row count.
    pub(super) fn content_height(&self, total_rows: u32, content_height: u16) -> u32 {
        match self {
            Self::Grid { gap, .. } => {
                total_rows.saturating_mul(self.stride()).saturating_sub(u32::from(*gap)).max(u32::from(content_height))
            }
            Self::List { .. } => total_rows.saturating_mul(self.stride()).max(u32::from(content_height)),
        }
    }

    /// The cells a wheel notch moves.
    pub(super) fn wheel_cells(&self, step: u16) -> u16 {
        match self {
            Self::Grid { .. } => step.max(1),
            Self::List { .. } => u16::try_from(self.stride().saturating_mul(u32::from(step))).unwrap_or(u16::MAX),
        }
    }

    /// The icon slot for this style.
    pub(super) fn icon_slot(&self) -> IconSlotSize {
        match self {
            Self::Grid { metrics, .. } => IconSlotSize::new(metrics.icon_width(), metrics.icon_height()),
            Self::List { .. } => ICON_SLOT,
        }
    }

    /// The thumbnail cell box for this style.
    pub(super) fn thumb_cells(&self) -> (u16, u16) {
        match self {
            Self::Grid { metrics, .. } => (metrics.width().saturating_sub(2).max(4), metrics.icon_height()),
            Self::List { row_height, .. } => {
                let height = (*row_height).max(1);
                (ICON_SLOT.width().saturating_mul(height).max(ICON_SLOT.width()), height)
            }
        }
    }

    /// The label cells one slot has.
    pub(super) const fn cell_count(&self) -> usize {
        match self {
            Self::Grid { .. } => 1,
            Self::List { .. } => 2,
        }
    }

    /// Blank label cells for a slot without a cached label.
    pub(super) fn blank_cells(&self) -> Vec<String> {
        vec![String::new(); self.cell_count()]
    }

    /// Blank label colors for a slot without a cached label.
    pub(super) fn blank_fgs(&self, text: OpenColor, meta: OpenColor) -> Vec<OpenColor> {
        match self {
            Self::Grid { .. } => vec![text],
            Self::List { .. } => vec![text, meta],
        }
    }
}

/// The grid geometry for one pass.
pub(super) fn grid_geometry(layout: BrowserLayout, area: (u16, u16), zoom: i8, entry_count: usize) -> RowGeometry {
    let (content_width, content_height) = area;
    let metrics = tile_metrics(layout, zoom);
    let stride = metrics.height().saturating_add(layout.gap()).max(1);
    let viewport_rows = (u32::from(content_height).saturating_add(u32::from(layout.gap())) / u32::from(stride)).max(1);
    let columns_full = usize::from(
        GridGeometry::new(content_width, content_height, metrics.width(), metrics.height(), layout.gap()).columns(),
    )
    .max(1);
    let reserve = entry_count > columns_full.saturating_mul(usize::try_from(viewport_rows).unwrap_or(usize::MAX));
    let usable_width = if reserve { content_width.saturating_sub(1) } else { content_width };
    let columns = usize::from(
        GridGeometry::new(usable_width, content_height, metrics.width(), metrics.height(), layout.gap()).columns(),
    )
    .max(1);
    RowGeometry::Grid { metrics, gap: layout.gap(), columns: u32::try_from(columns).unwrap_or(u32::MAX), usable_width }
}

/// The list geometry for one pass.
pub(super) fn list_geometry(
    layout: BrowserLayout,
    area: (u16, u16),
    entry_count: usize,
    thumbs_active: bool,
) -> RowGeometry {
    let (content_width, content_height) = area;
    let row_height = layout.list_row_height().max(1);
    let viewport_rows = (content_height / row_height).max(1);
    let reserve = entry_count > usize::from(viewport_rows);
    let usable_width = if reserve { content_width.saturating_sub(1) } else { content_width };
    let thumb_width = if thumbs_active {
        ICON_SLOT.width().saturating_mul(row_height).max(ICON_SLOT.width())
    } else {
        ICON_SLOT.width()
    };
    let thumb_extra = thumb_width.saturating_sub(ICON_SLOT.width());
    let name_width = usable_width.saturating_sub(NAME_CHROME.saturating_add(thumb_extra)).max(1);
    RowGeometry::List { row_height, name_width, usable_width }
}
