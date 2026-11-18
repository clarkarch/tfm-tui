//! The bundled icon font and glyph lookup.

use super::catalog::Catalog;
use fontdue::{Font, FontSettings};
use std::error::Error;
use std::fmt;
use std::sync::{Arc, OnceLock};

/// The pinned bundled font bytes.
pub const BUNDLED_FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/MesloLGSNerdFontMono-Regular.ttf");

/// The exact bundled font release.
pub const BUNDLED_FONT_VERSION: &str = "Nerd Fonts v3.5.1, Meslo LG 1.21";

/// The SHA-256 digest of the bundled font file.
pub const BUNDLED_FONT_SHA256: &str = "d14fdc035e41392917b9d665f91af5570b717191b63875532b5bb1b5d5aafcf8";

/// One rasterized glyph's alpha bitmap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphBitmap {
    width: usize,
    height: usize,
    coverage: Vec<u8>,
}

impl GlyphBitmap {
    /// The bitmap width in pixels.
    #[must_use]
    pub fn width(&self) -> usize {
        self.width
    }

    /// The bitmap height in pixels.
    #[must_use]
    pub fn height(&self) -> usize {
        self.height
    }

    /// The row-major alpha coverage.
    #[must_use]
    pub fn coverage(&self) -> &[u8] {
        &self.coverage
    }
}

/// The immutable bundled icon font.
#[derive(Clone)]
pub struct BundledFont {
    font: Arc<Font>,
}

static BUNDLED_FONT: OnceLock<Result<Arc<Font>, FontError>> = OnceLock::new();

impl fmt::Debug for BundledFont {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BundledFont")
            .field("version", &BUNDLED_FONT_VERSION)
            .field("name", &self.font.name())
            .finish()
    }
}

impl BundledFont {
    /// Load the compiled-in font.
    ///
    /// # Errors
    ///
    /// Return [`FontError::Load`] when the bundled bytes are malformed.
    pub fn load() -> Result<Self, FontError> {
        let font = BUNDLED_FONT
            .get_or_init(|| {
                Font::from_bytes(BUNDLED_FONT_BYTES, FontSettings::default()).map(Arc::new).map_err(FontError::Load)
            })
            .clone()?;
        Ok(Self { font })
    }

    /// Return whether the font contains one codepoint.
    #[must_use]
    pub fn has_glyph(&self, codepoint: char) -> bool {
        self.font.has_glyph(codepoint)
    }

    /// Rasterize one codepoint into an alpha bitmap.
    ///
    /// # Errors
    ///
    /// Return [`FontError::MissingGlyph`] when the font has no glyph for the
    /// codepoint.
    pub fn rasterize(&self, codepoint: char, pixel_size: f32) -> Result<GlyphBitmap, FontError> {
        if !self.has_glyph(codepoint) {
            return Err(FontError::MissingGlyph { codepoint });
        }
        let (metrics, coverage) = self.font.rasterize(codepoint, pixel_size);
        Ok(GlyphBitmap { width: metrics.width, height: metrics.height, coverage })
    }

    /// Validate every catalog codepoint against this font.
    ///
    /// # Errors
    ///
    /// Return [`FontError::MissingGlyph`] when a catalog role points to a
    /// codepoint that the bundled font does not contain.
    pub fn validate_catalog(&self, catalog: &Catalog) -> Result<(), FontError> {
        for role in catalog.roles() {
            let definition = catalog.glyph(role).map_err(|_| FontError::MissingGlyph { codepoint: '\u{fffd}' })?;
            for codepoint in [Some(definition.filled()), definition.outline()].into_iter().flatten() {
                if !self.has_glyph(codepoint) {
                    return Err(FontError::CatalogGlyphMissing { role: role.as_str().to_owned(), codepoint });
                }
            }
        }
        Ok(())
    }
}

/// Explain why bundled-font work failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontError {
    /// The font bytes could not be parsed.
    Load(&'static str),
    /// The requested codepoint has no glyph.
    MissingGlyph {
        /// The missing codepoint.
        codepoint: char,
    },
    /// A catalog role points to a missing glyph.
    CatalogGlyphMissing {
        /// The semantic role.
        role: String,
        /// The missing codepoint.
        codepoint: char,
    },
}

impl fmt::Display for FontError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(message) => write!(formatter, "cannot load the bundled icon font: {message}"),
            Self::MissingGlyph { codepoint } => {
                write!(formatter, "the bundled icon font has no glyph for U+{:04X}", u32::from(*codepoint))
            }
            Self::CatalogGlyphMissing { role, codepoint } => {
                write!(formatter, "icon role {role} points to missing U+{:04X}", u32::from(*codepoint))
            }
        }
    }
}

impl Error for FontError {}

#[cfg(test)]
mod tests {
    use super::{BUNDLED_FONT_SHA256, BUNDLED_FONT_VERSION, BundledFont};
    use crate::icons::catalog::Catalog;

    #[test]
    fn the_bundled_font_loads_and_contains_manifest_glyphs() {
        let font = BundledFont::load().expect("the bundled font should load");
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        assert!(font.has_glyph('\u{f024b}'));
        assert!(font.validate_catalog(&catalog).is_ok());
        assert_eq!(catalog.font_source().sha256(), BUNDLED_FONT_SHA256);
        assert_eq!(catalog.font_source().version(), BUNDLED_FONT_VERSION);
    }

    #[test]
    fn a_missing_glyph_is_an_error() {
        let font = BundledFont::load().expect("the bundled font should load");

        assert!(font.rasterize('\u{10fffe}', 32.0).is_err());
    }
}
