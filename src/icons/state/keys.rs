//! Content-keyed raster identities and the requests they describe.

use super::super::effect::{ArtFrame, IconEffectLook};
use super::super::glyph::BUNDLED_FONT_CACHE_SALT;
use super::super::raster::PixelBox;
use super::super::{IconRecipe, RasterTransparency, RecipeIdentity};
use crate::theme::Color;

/// The identity of normalized glyph coverage.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RasterKey {
    recipe: RecipeIdentity,
    pixel_box: PixelBox,
    frame: ArtFrame,
    font_version: String,
    renderer_version: u32,
}

impl RasterKey {
    /// Create a coverage cache key.
    #[must_use]
    pub fn new(
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        frame: ArtFrame,
        font_version: &str,
        renderer_version: u32,
    ) -> Self {
        Self { recipe: recipe.identity(), pixel_box, frame, font_version: font_version.to_owned(), renderer_version }
    }

    /// The recipe identity.
    #[must_use]
    pub fn recipe(&self) -> &RecipeIdentity {
        &self.recipe
    }

    /// The physical pixel box.
    #[must_use]
    pub fn pixel_box(&self) -> PixelBox {
        self.pixel_box
    }

    /// The raster art frame.
    #[must_use]
    pub fn frame(&self) -> ArtFrame {
        self.frame
    }

    /// The bundled font version.
    #[must_use]
    pub fn font_version(&self) -> &str {
        &self.font_version
    }

    /// The rasterizer version.
    #[must_use]
    pub fn renderer_version(&self) -> u32 {
        self.renderer_version
    }

    /// The stable disk hash for this coverage key.
    ///
    /// Every key field feeds the shared hash core in a fixed order after the
    /// first byte of an `ICON_DISK_LAYOUT` marker, so a stored
    /// alpha run can never answer for a different recipe, box, font, or
    /// renderer.
    #[must_use]
    pub fn disk_hash(&self) -> u64 {
        use crate::cache::disk::HashFold;
        let mut hash = HashFold::new();
        hash.feed(super::super::disk::ICON_DISK_LAYOUT);
        self.recipe.feed_hash(&mut hash);
        hash.feed(self.pixel_box.width().to_le_bytes().as_slice());
        hash.feed(self.pixel_box.height().to_le_bytes().as_slice());
        hash.feed(self.frame.as_str().as_bytes());
        hash.feed(self.font_version.as_bytes());
        hash.feed(self.renderer_version.to_le_bytes().as_slice());
        hash.feed(BUNDLED_FONT_CACHE_SALT.as_bytes());
        hash.finish()
    }
}

/// The identity of final RGBA pixels.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FinalRasterKey {
    coverage: RasterKey,
    tint: Color,
    accent: Color,
    background: Option<Color>,
    transparency: RasterTransparency,
    look: IconEffectLook,
    renderer_version: u32,
}

impl FinalRasterKey {
    /// Create a final-pixel cache key.
    ///
    /// The background is omitted in alpha modes because it cannot affect the
    /// output pixels.
    #[must_use]
    pub fn new(
        coverage: RasterKey,
        tint: Color,
        accent: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
        renderer_version: u32,
    ) -> Self {
        let background = match transparency {
            RasterTransparency::Flatten => Some(background),
            RasterTransparency::Alpha => None,
        };
        Self { coverage, tint, accent, background, transparency, look, renderer_version }
    }

    /// The coverage key.
    #[must_use]
    pub fn coverage(&self) -> &RasterKey {
        &self.coverage
    }

    /// The canonical effect look.
    #[must_use]
    pub fn look(&self) -> IconEffectLook {
        self.look
    }

    /// The requested tint.
    pub fn tint(&self) -> Color {
        self.tint
    }

    /// The resolved theme accent used by effect colors.
    pub fn accent(&self) -> Color {
        self.accent
    }

    /// The background, or `None` in an alpha mode.
    #[must_use]
    pub fn background(&self) -> Option<Color> {
        self.background
    }

    /// The transparency mode.
    #[must_use]
    pub fn transparency(&self) -> RasterTransparency {
        self.transparency
    }

    /// The rasterizer version.
    #[must_use]
    pub fn renderer_version(&self) -> u32 {
        self.renderer_version
    }
}

/// One queued render request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterRequest {
    pub(super) key: RasterKey,
    pub(super) recipe: IconRecipe,
    pub(super) pixel_box: PixelBox,
    pub(super) tint: Color,
    pub(super) accent: Color,
    pub(super) background: Color,
    pub(super) transparency: RasterTransparency,
    pub(super) look: IconEffectLook,
    pub(super) generation: u64,
    pub(super) request_id: u64,
}

impl RasterRequest {
    /// The coverage cache key.
    #[must_use]
    pub fn key(&self) -> &RasterKey {
        &self.key
    }

    /// The complete icon recipe.
    #[must_use]
    pub fn recipe(&self) -> &IconRecipe {
        &self.recipe
    }

    /// The physical pixel box.
    #[must_use]
    pub fn pixel_box(&self) -> PixelBox {
        self.pixel_box
    }

    /// The requested tint.
    pub fn tint(&self) -> Color {
        self.tint
    }

    /// The resolved theme accent.
    pub fn accent(&self) -> Color {
        self.accent
    }

    /// The requested background.
    pub fn background(&self) -> Color {
        self.background
    }

    /// The requested transparency mode.
    #[must_use]
    pub fn transparency(&self) -> RasterTransparency {
        self.transparency
    }

    /// The canonical effect look.
    #[must_use]
    pub fn look(&self) -> IconEffectLook {
        self.look
    }

    /// The request generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The unique request identity.
    #[must_use]
    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    pub(super) fn final_key(&self) -> FinalRasterKey {
        FinalRasterKey::new(
            self.key.clone(),
            self.tint,
            self.accent,
            self.background,
            self.transparency,
            self.look,
            self.key.renderer_version(),
        )
    }
}
