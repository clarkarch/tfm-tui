//! The bundled icon font and glyph lookup.

use super::catalog::Catalog;
use fontdue::{Font, FontSettings};
use std::error::Error;
use std::fmt;
use std::sync::{Arc, OnceLock};

/// The generated subset of the pinned bundled font bytes.
pub const BUNDLED_FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/tfm-icons-subset.ttf");

/// The exact source font release.
pub const BUNDLED_FONT_VERSION: &str = "Nerd Fonts v3.5.1, Meslo LG 1.21";

/// The SHA-256 digest of the full source font the subset is generated from.
pub const SOURCE_FONT_SHA256: &str = "d14fdc035e41392917b9d665f91af5570b717191b63875532b5bb1b5d5aafcf8";

/// The cache identity of the bundled subset: source version plus glyph count.
///
/// A regenerated subset changes the count, so stale raster pixels cannot
/// survive it.
pub const BUNDLED_FONT_CACHE_SALT: &str = "Nerd Fonts v3.5.1, Meslo LG 1.21/226";

/// The SHA-256 digest of the bundled subset file.
pub const BUNDLED_FONT_SHA256: &str = "6a0d5120668cfaf4741b4f9062587feb2c53e68b00e6a115509b40352940ccce";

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
    use super::{
        BUNDLED_FONT_BYTES, BUNDLED_FONT_CACHE_SALT, BUNDLED_FONT_SHA256, BUNDLED_FONT_VERSION, BundledFont,
        SOURCE_FONT_SHA256,
    };
    use crate::icons::catalog::Catalog;
    use crate::icons::raster::procedural_badge_text;
    use std::collections::BTreeSet;

    const BADGE_ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789?";

    fn bundled_font() -> BundledFont {
        BundledFont::load().expect("the bundled font should load")
    }

    #[test]
    fn the_bundled_font_loads_and_validates_the_catalog() {
        let font = bundled_font();
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        assert!(font.has_glyph('\u{f024b}'));
        assert!(font.validate_catalog(&catalog).is_ok());
    }

    #[test]
    fn subset_covers_every_catalog_codepoint() {
        let font = bundled_font();
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        for role in catalog.roles() {
            let definition = catalog.glyph(role).expect("every role should have a glyph");
            assert!(font.has_glyph(definition.filled()), "{} is missing its filled glyph", role.as_str());
            if let Some(outline) = definition.outline() {
                assert!(font.has_glyph(outline), "{} is missing its outline glyph", role.as_str());
            }
        }
    }

    #[test]
    fn the_subset_draws_every_unknown_extension_badge() {
        let font = bundled_font();

        for extension in ["xyz", "?", "a1b2", ""] {
            let text = procedural_badge_text(extension);
            assert!(!text.is_empty(), "{extension:?} should produce badge text");
            for character in text.chars() {
                let bitmap = font.rasterize(character, 32.0).expect("the badge glyph should rasterize");
                assert!(bitmap.coverage().iter().any(|alpha| *alpha != 0), "{character:?} should paint pixels");
            }
        }
    }

    #[test]
    fn the_cache_salt_tracks_the_subset() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let mut codepoints = BTreeSet::new();

        for role in catalog.roles() {
            let definition = catalog.glyph(role).expect("every role should have a glyph");
            codepoints.insert(definition.filled());
            if let Some(outline) = definition.outline() {
                codepoints.insert(outline);
            }
        }
        codepoints.extend(BADGE_ALPHABET.chars());
        let suffix = format!("/{}", codepoints.len());

        assert!(BUNDLED_FONT_CACHE_SALT.ends_with(&suffix), "the salt should end with {suffix}");
        assert!(BUNDLED_FONT_CACHE_SALT.starts_with(BUNDLED_FONT_VERSION), "the salt should carry the source version");
        assert_ne!(BUNDLED_FONT_CACHE_SALT, BUNDLED_FONT_VERSION);
    }

    #[test]
    fn the_bundled_font_digest_matches_the_manifest() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        assert_eq!(catalog.font_source().sha256(), BUNDLED_FONT_SHA256);
        assert_eq!(catalog.font_source().source_sha256(), SOURCE_FONT_SHA256);
    }

    #[test]
    fn the_subset_is_small() {
        assert!(BUNDLED_FONT_BYTES.len() < 128 * 1024, "the bundled font should stay a subset");
    }

    #[test]
    fn a_missing_glyph_is_an_error() {
        let font = bundled_font();

        assert!(font.rasterize('\u{10fffe}', 32.0).is_err());
    }
}
