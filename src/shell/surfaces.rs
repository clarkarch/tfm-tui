//! Shared tile and row emphasis surfaces and scroll geometry.
//!
//! The grid and the list paint the same four emphasis states and scroll
//! whole rows into view, so both live here instead of being copy-pasted.

use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{Color as OpenColor, ScrollBox};

/// The visual emphasis of one tile or row. Selection wins over focus, focus
/// over hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emphasis {
    Resting,
    Hovered,
    Focused,
    Selected,
}

/// The colors one emphasis state paints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Surfaces {
    /// The tile or row background.
    pub(crate) background: OpenColor,
    /// The surface icons flatten onto.
    pub(crate) flatten: Color,
    /// The icon tint.
    pub(crate) tint: Color,
    /// The name text color.
    pub(crate) text_fg: OpenColor,
    /// The secondary text color.
    pub(crate) meta_fg: OpenColor,
}

/// Derive the five colors for one emphasis state.
#[must_use]
pub(crate) fn surfaces(
    emphasis: Emphasis,
    resolved: &ResolvedTheme,
    selected_surface: Color,
    selected_text: Color,
) -> Surfaces {
    let (surface, tint) = match emphasis {
        Emphasis::Selected => (selected_surface, selected_text),
        Emphasis::Focused => (resolved.surface_high, resolved.text_base),
        Emphasis::Hovered => (resolved.surface_selected, resolved.text_base),
        Emphasis::Resting => (resolved.surface_base, resolved.text_base),
    };
    let background = if emphasis == Emphasis::Resting {
        OpenColor::TRANSPARENT
    } else {
        crate::shell::theme_adapter::to_open_color(surface)
    };
    let text = if emphasis == Emphasis::Selected { selected_text } else { resolved.text_base };
    let meta = if emphasis == Emphasis::Selected { selected_text } else { resolved.text_muted };
    Surfaces {
        background,
        flatten: surface,
        tint,
        text_fg: crate::shell::theme_adapter::to_open_color(text),
        meta_fg: crate::shell::theme_adapter::to_open_color(meta),
    }
}

/// Scroll the least distance that keeps one row fully in view.
pub(crate) fn scroll_row_into_view(scroll: &ScrollBox, index: usize, stride: u16, viewport: u16) {
    let stride = f64::from(stride);
    let top = f64::from(u16::try_from(index).unwrap_or(u16::MAX)) * stride;
    let bottom = top + stride;
    let viewport = f64::from(viewport);
    let current = scroll.scroll_position().1;
    let target = if top < current {
        top
    } else if bottom > current + viewport {
        bottom - viewport
    } else {
        current
    };
    scroll.scroll_to(0.0, target.max(0.0));
}
