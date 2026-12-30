//! Runtime icon recipes, rasterization, caching, and the `OpenTUI` adapter.
//!
//! The icon domain owns semantic roles, file recipes, normalized glyph coverage,
//! final pixels, and cache transitions. It never owns a directory listing.
//!
//! ## States
//!
//! - A cache key is `Queued`, `Rendering`, `Ready`, or `Failed`.
//! - `Queued` owns the exact render request.
//! - `Rendering` owns the generation that must match a completion.
//! - `Ready` owns the final pixels.
//! - `Failed` owns the typed raster error.
//!
//! ## Events
//!
//! - A request queues a render for one key and generation.
//! - A coverage result stores normalized alpha for one recipe and size.
//! - A render start moves a queued request into rendering.
//! - A render finish accepts matching pixels for a rendering key.
//! - A render failure accepts a matching error for a rendering key.
//! - A theme change invalidates affected final pixels but keeps coverage.
//! - An icon effect change advances the generation while keeping coverage and
//!   settled final variants.
//! - A pixel-size, icon-size, or explicit invalidation event advances the
//!   generation and discards work from older generations.
//!
//! ## Invariants
//!
//! - Every cache key has exactly one lifecycle record.
//! - A key cannot be queued and ready at the same time.
//! - A failed render never becomes successful without a new request.
//! - A result from an older generation is discarded.
//! - A theme change keeps reusable glyph coverage.
//! - An icon effect change keeps reusable coverage and settled final variants.
//! - A size change creates size-specific cache keys.
//! - Every cache key names every input that can change its pixels.
//! - A failed raster never claims that pixels were painted.
//! - The domain never stores an `OpenTUI` `Image` or `ImageView`.
//! - A procedural fallback always exists for a file recipe.

pub mod catalog;
pub mod disk;
pub mod effect;
pub mod folder;
pub mod glyph;
pub mod raster;
pub mod runtime;
pub mod state;
pub mod view;

pub use catalog::SemanticIcon;
pub use folder::{FolderKind, folder_role, role_for_kind};

use self::effect::{IconEffectChange, IconEffectSettings};
use std::fmt;

/// The selected artwork variant for a semantic icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IconStyle {
    /// Use the filled artwork.
    #[default]
    Filled,
    /// Use outline artwork when the catalog provides it, otherwise filled artwork.
    Outline,
}

impl IconStyle {
    /// Parse a stable icon-style name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "filled" => Some(Self::Filled),
            "outline" => Some(Self::Outline),
            _ => None,
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Filled => "filled",
            Self::Outline => "outline",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Filled => "Filled",
            Self::Outline => "Outline",
        }
    }
}

/// How an icon's alpha reaches the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IconTransparency {
    /// Composite the icon onto an opaque background.
    #[default]
    Flatten,
    /// Keep straight alpha.
    Alpha,
    /// Keep straight alpha outside floating layers and flatten inside them.
    AlphaExceptFloating,
}

impl IconTransparency {
    /// Resolve the effective pixel treatment for one placement.
    #[must_use]
    pub const fn resolve(self, in_floating_layer: bool) -> RasterTransparency {
        match self {
            Self::Flatten => RasterTransparency::Flatten,
            Self::AlphaExceptFloating if in_floating_layer => RasterTransparency::Flatten,
            Self::Alpha | Self::AlphaExceptFloating => RasterTransparency::Alpha,
        }
    }
}

/// The effective alpha treatment used for one rendered icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RasterTransparency {
    /// Composite the icon onto an opaque background.
    #[default]
    Flatten,
    /// Keep straight alpha.
    Alpha,
}

impl RasterTransparency {
    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Flatten => "flatten",
            Self::Alpha => "alpha",
        }
    }
}

/// How an icon is presented to the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IconMode {
    /// Mount a raster with `OpenTUI`'s live protocol selection.
    #[default]
    Raster,
    /// Mount a raster with the explicit half-block protocol and always flatten.
    Blocks,
    /// Mount a terminal font character as an explicit compatibility fallback.
    Glyph,
}

impl IconMode {
    /// Parse a stable icon-mode name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "raster" => Some(Self::Raster),
            "blocks" => Some(Self::Blocks),
            "glyph" => Some(Self::Glyph),
            _ => None,
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Raster => "raster",
            Self::Blocks => "blocks",
            Self::Glyph => "glyph",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Raster => "Raster",
            Self::Blocks => "Blocks",
            Self::Glyph => "Glyph",
        }
    }
}

/// The validated icon presentation and effect settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IconSettings {
    style: IconStyle,
    transparency: IconTransparency,
    mode: IconMode,
    effect: IconEffectSettings,
}

impl IconSettings {
    /// Create icon settings from one validated value for each setting.
    #[must_use]
    pub fn new(style: IconStyle, transparency: IconTransparency, mode: IconMode) -> Self {
        Self { style, transparency, mode, effect: IconEffectSettings::default() }
    }

    /// The selected artwork variant.
    #[must_use]
    pub const fn style(self) -> IconStyle {
        self.style
    }

    /// Return these settings with one artwork variant.
    #[must_use]
    pub const fn with_style(self, style: IconStyle) -> Self {
        Self { style, ..self }
    }

    /// The selected transparency behavior.
    #[must_use]
    pub const fn transparency(self) -> IconTransparency {
        self.transparency
    }

    /// The selected presentation mode.
    #[must_use]
    pub const fn mode(self) -> IconMode {
        self.mode
    }

    /// Return these settings with one presentation mode.
    #[must_use]
    pub const fn with_mode(self, mode: IconMode) -> Self {
        Self { mode, ..self }
    }

    /// The validated icon effect settings.
    #[must_use]
    pub const fn effect(self) -> IconEffectSettings {
        self.effect
    }

    /// Return these settings with one validated icon effect snapshot.
    #[must_use]
    pub const fn with_effect(self, effect: IconEffectSettings) -> Self {
        Self { effect, ..self }
    }

    /// Apply one validated icon effect change.
    pub fn apply_effect(&mut self, change: IconEffectChange) {
        self.effect.apply(change);
    }

    /// Whether the compatibility glyph mode is enabled.
    #[must_use]
    pub const fn uses_glyphs(self) -> bool {
        matches!(self.mode, IconMode::Glyph)
    }
}

/// A broad file category used by classification and procedural badges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileCategory {
    /// A file with no known semantic category.
    Generic,
    /// Source code or structured code-like data.
    Code,
    /// A document or text document.
    Document,
    /// A portable document.
    Pdf,
    /// An image.
    Image,
    /// A video.
    Video,
    /// Audio.
    Audio,
    /// A compressed archive.
    Archive,
    /// A font resource.
    Font,
    /// An executable or binary program.
    Executable,
    /// An operating-system package.
    Package,
    /// A disk or container image.
    Disk,
    /// A database.
    Database,
    /// A cryptographic certificate or key.
    Certificate,
    /// A configuration file.
    Config,
    /// An electronic book.
    EBook,
    /// A three-dimensional model or design file.
    Model,
    /// An email message.
    Email,
    /// A torrent file.
    Torrent,
}

/// One complete icon rendering recipe.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconRecipe {
    /// Rasterize one catalog glyph.
    Glyph {
        /// The stable semantic role.
        role: SemanticIcon,
        /// The resolved font codepoint.
        codepoint: char,
        /// The selected artwork variant.
        style: IconStyle,
    },
    /// Draw a procedural document and optional extension badge.
    ProceduralFile {
        /// The lowercase extension without its dot, or an empty string.
        extension: String,
        /// The category that controls the badge treatment.
        category: FileCategory,
    },
}

impl IconRecipe {
    /// The semantic role that names this recipe, for mounted-row bookkeeping.
    ///
    /// A procedural file has no catalog role, so it reports the reserved
    /// `procedural-file` identity instead.
    #[must_use]
    pub fn role_id(&self) -> &str {
        match self {
            Self::Glyph { role, .. } => role.as_str(),
            Self::ProceduralFile { .. } => "procedural-file",
        }
    }

    /// The stable identity used by the coverage cache.
    #[must_use]
    pub fn identity(&self) -> RecipeIdentity {
        match self {
            Self::Glyph { role, codepoint, style, .. } => {
                RecipeIdentity::Glyph { role: role.clone(), codepoint: *codepoint, style: *style }
            }
            Self::ProceduralFile { extension, category } => {
                RecipeIdentity::Procedural { extension: extension.clone(), category: *category }
            }
        }
    }

    /// The terminal character used by forced-glyph mode.
    ///
    /// Procedural recipes do not have one semantic character and return `None`.
    #[must_use]
    pub fn terminal_glyph(&self) -> Option<char> {
        match self {
            Self::Glyph { codepoint, .. } => Some(*codepoint),
            Self::ProceduralFile { .. } => None,
        }
    }
}

/// The cache identity of an icon recipe.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecipeIdentity {
    /// One semantic glyph and style.
    Glyph {
        /// The semantic role.
        role: SemanticIcon,
        /// The rendered codepoint.
        codepoint: char,
        /// The artwork style.
        style: IconStyle,
    },
    /// One procedural file recipe.
    Procedural {
        /// The lowercase extension.
        extension: String,
        /// The file category.
        category: FileCategory,
    },
}

impl RecipeIdentity {
    /// Fold every identity field into a stable hash, length-prefixed so two
    /// different recipes can never encode to the same bytes.
    pub(crate) fn feed_hash(&self, hash: &mut crate::cache::disk::HashFold) {
        match self {
            Self::Glyph { role, codepoint, style } => {
                hash.feed(b"glyph");
                feed_bytes(hash, role.as_str().as_bytes());
                hash.feed(u32::from(*codepoint).to_le_bytes().as_slice());
                feed_bytes(hash, style.as_str().as_bytes());
            }
            Self::Procedural { extension, category } => {
                hash.feed(b"procedural");
                feed_bytes(hash, extension.as_bytes());
                feed_bytes(hash, format!("{category:?}").as_bytes());
            }
        }
    }
}

fn feed_bytes(hash: &mut crate::cache::disk::HashFold, bytes: &[u8]) {
    hash.feed(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes().as_slice());
    hash.feed(bytes);
}

impl fmt::Display for RecipeIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Glyph { role, codepoint, style } => {
                write!(formatter, "{}:{:x}:{}", role.as_str(), u32::from(*codepoint), style.as_str())
            }
            Self::Procedural { extension, category } => write!(formatter, "procedural:{extension}:{category:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileCategory, IconMode, IconRecipe, IconSettings, IconStyle, IconTransparency, RasterTransparency};
    use crate::icons::catalog::Catalog;

    #[test]
    fn a_recipe_reports_its_semantic_role() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist").clone();
        let glyph = IconRecipe::Glyph { role, codepoint: '\u{e7a8}', style: IconStyle::Filled };
        assert_eq!(glyph.role_id(), "language-rust");

        let procedural =
            IconRecipe::ProceduralFile { extension: "weirdext".to_owned(), category: FileCategory::Generic };
        assert_eq!(procedural.role_id(), "procedural-file");
    }

    #[test]
    fn alpha_except_floating_flattens_only_inside_floating_layers() {
        assert_eq!(IconTransparency::AlphaExceptFloating.resolve(false), RasterTransparency::Alpha);
        assert_eq!(IconTransparency::AlphaExceptFloating.resolve(true), RasterTransparency::Flatten);
    }

    #[test]
    fn flatten_and_alpha_keep_the_same_treatment_in_every_layer() {
        assert_eq!(IconTransparency::Flatten.resolve(false), RasterTransparency::Flatten);
        assert_eq!(IconTransparency::Flatten.resolve(true), RasterTransparency::Flatten);
        assert_eq!(IconTransparency::Alpha.resolve(false), RasterTransparency::Alpha);
        assert_eq!(IconTransparency::Alpha.resolve(true), RasterTransparency::Alpha);
    }

    #[test]
    fn icon_mode_parses_its_stable_names_and_labels() {
        assert_eq!(IconMode::parse("raster"), Some(IconMode::Raster));
        assert_eq!(IconMode::parse("blocks"), Some(IconMode::Blocks));
        assert_eq!(IconMode::parse("glyph"), Some(IconMode::Glyph));
        assert_eq!(IconMode::parse("forced-glyphs"), None, "the retired key value is not a mode name");
        for mode in [IconMode::Raster, IconMode::Blocks, IconMode::Glyph] {
            assert_eq!(IconMode::parse(mode.as_str()), Some(mode), "as_str round-trips");
            assert!(!mode.label().is_empty(), "every mode has a label");
        }
    }

    #[test]
    fn icon_mode_defaults_to_raster() {
        assert_eq!(IconMode::default(), IconMode::Raster);
        assert_eq!(IconSettings::default().mode(), IconMode::Raster);
    }

    #[test]
    fn uses_glyphs_is_true_only_for_glyph_mode() {
        let settings = |mode| IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, mode);

        assert!(!settings(IconMode::Raster).uses_glyphs());
        assert!(!settings(IconMode::Blocks).uses_glyphs());
        assert!(settings(IconMode::Glyph).uses_glyphs());
    }
}
