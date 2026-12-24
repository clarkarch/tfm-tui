//! Icon color adaptation while a post-processing effect is active.
//!
//! A post-processing filter changes cell colors after native code paints the
//! frame, so raster pixels never see it. The icon runtime applies the same
//! color matrix to its tint and flattened background before rasterizing, and
//! switches alpha-capable icons to straight alpha so their empty pixels show
//! the filtered cell background instead of an unfiltered square.

use crate::theme::Color;
use opentui::post::ColorMatrix;
use opentui::prelude::Color as OpenColor;

/// One active effect's color adaption for icon pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostTint {
    matrix: ColorMatrix,
    /// The canvas base and overlay alpha of a transparent-mode backing tint.
    backdrop: Option<(Color, u8)>,
}

impl PostTint {
    /// Build the transform from the effect's cell matrix and transparent backing.
    #[must_use]
    pub(crate) const fn new(matrix: ColorMatrix, backdrop: Option<(Color, u8)>) -> Self {
        Self { matrix, backdrop }
    }

    /// Transform one icon tint.
    pub(super) fn foreground(self, source: Color) -> Color {
        self.transform(source)
    }

    /// Transform the flattened background for one placement.
    ///
    /// A transparent-bg workspace cell sits on the post layer's translucent
    /// backing tint, so its pre-filter alpha is the backing alpha rather than
    /// opaque. Using that alpha keeps matrices with an alpha column equal to
    /// the filtered cell background instead of only close to it.
    pub(super) fn background(self, source: Color, requested: Color, force_translucent: bool) -> Color {
        let alpha = match self.backdrop {
            Some((base, alpha)) if force_translucent && same_rgb(requested, base) => alpha,
            _ => source.alpha(),
        };
        let adjusted = Color::from_rgba(source.red(), source.green(), source.blue(), alpha);
        let transformed = self.transform(adjusted);
        Color::from_rgba(transformed.red(), transformed.green(), transformed.blue(), source.alpha())
    }

    fn transform(self, source: Color) -> Color {
        let input = OpenColor::rgba(source.red(), source.green(), source.blue(), source.alpha());
        let output = self.matrix.apply(input);
        Color::from_rgba(output.r, output.g, output.b, output.a)
    }
}

const fn same_rgb(left: Color, right: Color) -> bool {
    left.red() == right.red() && left.green() == right.green() && left.blue() == right.blue()
}
