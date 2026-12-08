//! Crumb hit-testing for a drop, kept beside the top bar it belongs to.
//!
//! A drop resolves an ancestor crumb before the file rows, so the hit test has
//! to name both the crumb index a hover paints and, for a real directory, its
//! destination. Virtual crumbs have no destination and are not droppable.

use super::{CrumbEmphasis, TopBarView, layout};
use crate::fs::location::Location;
use opentui::prelude::{Color as OpenColor, Theme as OpenTheme, Widget};
use std::path::PathBuf;

/// The label color for one crumb emphasis under the live theme.
pub(super) fn crumb_label_color(emphasis: CrumbEmphasis, theme: &OpenTheme) -> OpenColor {
    match emphasis {
        CrumbEmphasis::Current => theme.foreground,
        CrumbEmphasis::Parent => theme.muted,
    }
}

impl TopBarView {
    /// The visible crumb at one cell, with its index and target location.
    pub(crate) fn crumb_at(&self, column: u16, row: u16) -> Option<(usize, Location)> {
        self.crumbs.iter().enumerate().find_map(|(index, crumb)| {
            (crumb.root.is_visible() && layout::point_inside(crumb.root.rect(), column, row))
                .then(|| (index, crumb.target.clone()))
        })
    }

    /// The crumb index and directory at one cell, when the crumb is droppable.
    ///
    /// A virtual crumb has no real destination, so it is not returned.
    pub(crate) fn droppable_crumb(&self, column: u16, row: u16) -> Option<(usize, PathBuf)> {
        let (index, location) = self.crumb_at(column, row)?;
        let Location::Directory(path) = location else {
            return None;
        };
        Some((index, path))
    }

    /// Record the crumb a drop hovers, or clear it.
    pub(crate) fn set_drop_crumb(&mut self, index: Option<usize>) {
        self.drop_crumb = index;
    }
}
