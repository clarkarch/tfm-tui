//! Terminal graphics capability and icon presentation outcomes.

use super::super::raster::PixelBox;
use opentui::native::{Capabilities, CapabilityFlags, ImageProtocol};

/// Whether the current terminal can display raster images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsSupport {
    /// The terminal can display `OpenTUI` images.
    RasterCapable {
        /// The native graphics flags reported by `OpenTUI`.
        capabilities: CapabilityFlags,
        /// The explicit protocol for a channel `OpenTUI` cannot select itself.
        protocol: ImageProtocol,
    },
    /// The terminal needs ordinary terminal text.
    TextOnly,
}

impl Default for GraphicsSupport {
    fn default() -> Self {
        Self::raster(CapabilityFlags::default())
    }
}

impl GraphicsSupport {
    /// Raster-capable support that keeps `OpenTUI`'s automatic protocol choice.
    #[must_use]
    pub const fn raster(capabilities: CapabilityFlags) -> Self {
        Self::RasterCapable { capabilities, protocol: ImageProtocol::Auto }
    }

    /// The image protocol the runtime passes to each mounted raster.
    #[must_use]
    pub const fn image_protocol(self) -> ImageProtocol {
        match self {
            Self::RasterCapable { protocol, .. } => protocol,
            Self::TextOnly => ImageProtocol::Auto,
        }
    }

    /// Select an explicit image protocol for a channel `OpenTUI` cannot
    /// detect itself, such as Kitty graphics passed through tmux.
    #[must_use]
    pub fn with_protocol(self, protocol: ImageProtocol) -> Self {
        let Self::RasterCapable { capabilities, .. } = self else {
            return self;
        };
        Self::RasterCapable { capabilities, protocol }
    }

    /// Whether the terminal has Kitty graphics support, reported or explicit.
    #[must_use]
    pub const fn supports_kitty_graphics(self) -> bool {
        match self {
            Self::RasterCapable { capabilities, protocol } => {
                capabilities.contains(CapabilityFlags::KITTY_GRAPHICS) || matches!(protocol, ImageProtocol::Kitty)
            }
            Self::TextOnly => false,
        }
    }

    /// Whether the terminal has Sixel support, reported or explicit.
    #[must_use]
    pub const fn supports_sixel(self) -> bool {
        match self {
            Self::RasterCapable { capabilities, protocol } => {
                capabilities.contains(CapabilityFlags::SIXEL) || matches!(protocol, ImageProtocol::Sixel)
            }
            Self::TextOnly => false,
        }
    }

    /// Whether `OpenTUI` reported SGR pixel support.
    #[must_use]
    pub const fn supports_sgr_pixels(self) -> bool {
        match self {
            Self::RasterCapable { capabilities, .. } => capabilities.contains(CapabilityFlags::SGR_PIXELS),
            Self::TextOnly => false,
        }
    }

    /// Whether the terminal composites image alpha, so a straight-alpha icon
    /// keeps transparent margins instead of a painted square.
    ///
    /// Kitty transmits RGBA and Sixel drops fully transparent pixels, so both
    /// show the artwork over the backdrop. The half-block fallback samples
    /// pixels by RGB only and cannot represent alpha, so it is excluded.
    #[must_use]
    pub const fn supports_alpha_images(self) -> bool {
        self.supports_kitty_graphics() || self.supports_sixel()
    }
}

/// Detect terminals that cannot present terminal images.
///
/// A non-empty `OpenTUI` reported terminal name is authoritative over `TERM`.
/// The process `TERM` is only consulted when the session reports no terminal
/// name. Dumb terminals and the Linux console use ordinary text in tfm. Other
/// terminals keep `OpenTUI`'s automatic image protocol selection. A missing
/// Kitty, Sixel, or SGR pixel capability is not a text-only result because
/// `OpenTUI` can fall back to half-block images.
#[must_use]
pub fn graphics_support_for_session(term: Option<&str>, capabilities: Option<&Capabilities>) -> GraphicsSupport {
    let reported_name =
        capabilities.map(|capabilities| capabilities.terminal_name.trim()).filter(|name| !name.is_empty());
    let text_only = match reported_name {
        Some(name) => is_text_only_terminal(name),
        None => term.is_some_and(is_text_only_terminal),
    };
    if text_only {
        GraphicsSupport::TextOnly
    } else {
        GraphicsSupport::raster(capabilities.map_or_else(CapabilityFlags::default, |capabilities| capabilities.flags))
    }
}

fn is_text_only_terminal(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "dumb" | "linux")
}

/// Why the runtime selected a terminal glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphFallbackReason {
    /// Forced-glyph mode was selected by the user.
    ForcedMode,
    /// The terminal cannot display raster images.
    UnsupportedTerminal,
    /// The bundled icon resources could not be loaded.
    BundledResourceUnavailable,
    /// `OpenTUI` rejected the raster image.
    GraphicsFailure,
}

/// Whether the terminal has answered the image capability query.
///
/// The runtime starts `Pending` so no raster is mounted while `OpenTUI`'s
/// `Auto` protocol would still resolve to the half-block fallback. A `Pending`
/// presentation still caches its pixels; settlement turns them into a mount
/// without invalidating anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProtocolSettlement {
    /// The protocol is not known yet; cached pixels stay unmounted.
    #[default]
    Pending,
    /// The protocol is known; cached pixels mount in the same pass.
    Settled,
}

/// The presentation mounted for one icon request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconPresentation {
    /// A raster image was mounted.
    Raster {
        /// The accepted cache generation.
        generation: u64,
        /// The exact physical pixel canvas.
        pixel_box: PixelBox,
        /// Whether a failed glyph recipe used the procedural fallback.
        procedural_fallback: bool,
    },
    /// A raster replacement is queued or the protocol has not settled; the
    /// slot keeps its reserved state.
    Pending {
        /// The request generation.
        generation: u64,
    },
    /// A terminal glyph was mounted.
    Glyph {
        /// The accepted cache generation.
        generation: u64,
        /// The terminal character.
        glyph: char,
        /// Why the glyph was selected.
        reason: GlyphFallbackReason,
    },
}
