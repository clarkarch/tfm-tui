//! The `OpenTUI` adapter for the file grid.
//!
//! The grid is one [`RowView`] with grid geometry and one label cell per tile.
//! Everything shared with the list lives in [`super::row_view`].

pub(crate) use super::row_view::{RowPaint as GridPaint, attach_wheel_instant, row_view_sync, row_view_wrapper};

row_view_wrapper!(GridView, Grid);

impl GridView {
    row_view_sync!();
}
