//! The loaded icon backend and its generic fallback glyphs.

use super::super::IconStyle;
use super::super::catalog::Catalog;
use super::super::glyph::BundledFont;
use super::super::state::IconEngine;
use super::errors::RuntimeUnavailable;

#[derive(Clone, Copy, Debug)]
pub(super) struct GenericGlyphs {
    pub(super) filled: char,
    pub(super) outline: char,
}

impl GenericGlyphs {
    pub(super) fn codepoint(self, style: IconStyle) -> char {
        match style {
            IconStyle::Filled => self.filled,
            IconStyle::Outline => self.outline,
        }
    }
}

pub(super) fn load_runtime_backend(capacity: usize) -> Result<RuntimeBackend, RuntimeUnavailable> {
    let catalog = Catalog::embedded().map_err(RuntimeUnavailable::Catalog)?;
    let font = BundledFont::load().map_err(RuntimeUnavailable::Font)?;
    font.validate_catalog(&catalog).map_err(RuntimeUnavailable::Font)?;
    let role = catalog.role("generic-file").map_err(RuntimeUnavailable::Catalog)?;
    let definition = catalog.glyph(role).map_err(RuntimeUnavailable::Catalog)?;
    let generic_glyphs =
        GenericGlyphs { filled: definition.filled(), outline: definition.outline().unwrap_or(definition.filled()) };
    let engine = IconEngine::new(capacity).map_err(RuntimeUnavailable::Font)?;
    Ok(RuntimeBackend::Ready { engine: Box::new(engine), generic_glyphs, catalog })
}

#[derive(Debug)]
pub(super) enum RuntimeBackend {
    Ready { engine: Box<IconEngine>, generic_glyphs: GenericGlyphs, catalog: Catalog },
    Unavailable(RuntimeUnavailable),
}
