//! Shared tile and row emphasis surfaces and scroll geometry.
//!
//! The grid, list, Places sidebar, and Settings category column share the
//! selected color derivation. The grid and list also paint the same four
//! emphasis states and scroll whole rows into view.

use crate::config::UiStyle;
use crate::config::status_bar::StatusSurface;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{Color as OpenColor, ScrollBox};

/// The fixed opacity of every modal scrim, the old app's 35% shade.
pub(crate) const MODAL_SCRIM_ALPHA: u8 = 89;

/// The one modal scrim fill shared by the floating menu and every dialog.
///
/// The icon runtime also needs [`MODAL_SCRIM_ALPHA`] so raster placements under
/// the scrim dim with the cells instead of staying bright.
pub(crate) fn modal_scrim() -> OpenColor {
    OpenColor::rgba(0, 0, 0, MODAL_SCRIM_ALPHA)
}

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
    /// The matched-character color, contrast-repaired against the surface.
    ///
    /// Every emphasis shares the warm warning tint, so a match never changes
    /// color between rows and never collides with the accent selection text.
    pub(crate) match_fg: OpenColor,
}

/// The base color behind an accent-derived selected surface.
///
/// The Places sidebar and Settings category column share this base. Solid
/// mode starts from the raised panel color, while Outline mode starts from
/// the workspace color behind the transparent surface.
pub(crate) fn selection_base(resolved: &ResolvedTheme, ui_style: UiStyle) -> Color {
    match ui_style {
        UiStyle::Solid => resolved.surface_raised,
        UiStyle::Outline => resolved.surface_base,
    }
}

/// Derive the selected surface and text from one base color.
///
/// Every selected workspace row and Settings category uses this accent blend
/// so selection does not drift into the weaker hover surface.
pub(crate) fn selected_colors(resolved: &ResolvedTheme, base: Color) -> (Color, Color) {
    let surface = base.blend(resolved.accent, 30);
    let text = resolved.accent.readable_on(surface);
    (surface, text)
}

/// Derive the five colors for one emphasis state.
///
/// `base` is the surface behind resting rows: the file canvas for tiles and
/// list rows, the sidebar chrome for place rows. Resting rows stay
/// transparent and their icons flatten onto that base.
#[must_use]
pub(crate) fn surfaces(
    emphasis: Emphasis,
    resolved: &ResolvedTheme,
    base: Color,
    selected_surface: Color,
    selected_text: Color,
) -> Surfaces {
    let (surface, tint) = match emphasis {
        Emphasis::Selected => (selected_surface, selected_text),
        Emphasis::Focused => (resolved.surface_high, resolved.text_base),
        Emphasis::Hovered => (resolved.surface_selected, resolved.text_base),
        Emphasis::Resting => (base, resolved.text_base),
    };
    let background = if emphasis == Emphasis::Resting {
        OpenColor::TRANSPARENT
    } else {
        crate::shell::theme_adapter::to_open_color(surface)
    };
    let text = if emphasis == Emphasis::Selected { selected_text } else { resolved.text_base };
    let meta = if emphasis == Emphasis::Selected { selected_text } else { resolved.text_muted };
    let matched = resolved.feedback_warning.readable_on(surface);
    Surfaces {
        background,
        flatten: surface,
        tint,
        text_fg: crate::shell::theme_adapter::to_open_color(text),
        meta_fg: crate::shell::theme_adapter::to_open_color(meta),
        match_fg: crate::shell::theme_adapter::to_open_color(matched),
    }
}

/// The status bar fill, text, and muted text for one surface choice.
///
/// The text colors are contrast-repaired against the status background, the
/// same repair every resting label uses. A transparent or file fill keeps the
/// estimate as the repair base so the line stays readable either way.
pub(crate) fn status_colors(
    surface: StatusSurface,
    resolved: &ResolvedTheme,
    file_surface: OpenColor,
) -> (OpenColor, OpenColor, OpenColor) {
    let (background, base) = match surface {
        StatusSurface::File if file_surface == OpenColor::TRANSPARENT => {
            (OpenColor::TRANSPARENT, resolved.status_background)
        }
        StatusSurface::File => {
            (crate::shell::theme_adapter::to_open_color(resolved.status_background), resolved.status_background)
        }
        StatusSurface::Raised => {
            (crate::shell::theme_adapter::to_open_color(resolved.surface_raised), resolved.surface_raised)
        }
        StatusSurface::Transparent => (OpenColor::TRANSPARENT, resolved.surface_base),
    };
    let text = resolved.status_foreground.readable_on(base);
    let muted = resolved.status_foreground_muted.readable_on(base);
    (background, crate::shell::theme_adapter::to_open_color(text), crate::shell::theme_adapter::to_open_color(muted))
}

/// Scroll the least distance that keeps one row fully in view.
///
/// Rows are entry indices, which outrun `u16` in a large listing, so the offset
/// is computed in `f64` from a saturating `u32`.
pub(crate) fn scroll_row_into_view(scroll: &ScrollBox, index: usize, stride: u16, viewport: u16) {
    let stride = f64::from(stride);
    let top = f64::from(u32::try_from(index).unwrap_or(u32::MAX)) * stride;
    scroll_range_into_view(scroll, top, stride, viewport);
}

/// The target cell that reveals one row, or `None` when it is already visible.
///
/// The viewport and row are whole cells: `top` and `height` describe the row,
/// `current` is the cell at the viewport top, and `viewport` is its height.
pub(crate) fn scroll_target(current: u32, top: u32, height: u32, viewport: u32) -> Option<u32> {
    let bottom = top.saturating_add(height);
    let visible_bottom = current.saturating_add(viewport.max(1));
    if top >= current && bottom <= visible_bottom {
        return None;
    }
    if top < current { Some(top) } else { Some(bottom.saturating_sub(viewport.max(1))) }
}

/// Scroll the least distance that keeps one arbitrary range fully in view.
///
/// The sidebar mixes one-cell place rows with two-cell titles, so it scrolls
/// by measured offsets instead of a uniform stride.
pub(crate) fn scroll_range_into_view(scroll: &ScrollBox, top: f64, height: f64, viewport: u16) {
    let bottom = top + height;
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

#[cfg(test)]
mod tests {
    use super::{scroll_target, selected_colors, status_colors};
    use crate::config::status_bar::StatusSurface;
    use crate::theme::{Color, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::Color as OpenColor;

    fn resolved() -> crate::theme::ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        *resolution.theme()
    }

    #[test]
    fn a_fully_transparent_surface_still_matches_transparent() {
        let transparent = crate::shell::theme_adapter::to_open_color(Color::from_rgba(0, 0, 0, 0));
        assert_eq!(transparent, OpenColor::TRANSPARENT);
        let theme = resolved();
        let (background, _, _) = status_colors(StatusSurface::File, &theme, transparent);
        assert_eq!(background, OpenColor::TRANSPARENT, "the transparent file surface still wins");
    }

    #[test]
    fn a_visible_row_needs_no_target() {
        assert_eq!(scroll_target(10, 12, 1, 10), None);
        assert_eq!(scroll_target(10, 10, 1, 10), None);
    }

    #[test]
    fn a_row_above_targets_its_top_and_a_row_below_targets_the_bottom() {
        assert_eq!(scroll_target(10, 7, 1, 10), Some(7));
        assert_eq!(scroll_target(10, 20, 1, 10), Some(11));
        assert_eq!(scroll_target(10, 20, 2, 10), Some(12));
    }

    #[test]
    fn a_tall_row_scrolls_its_bottom_into_view() {
        assert_eq!(scroll_target(0, 5, 20, 10), Some(15));
    }

    #[test]
    fn selection_derivation_keeps_alpha() {
        let mut theme = resolved();
        theme.accent = Color::from_rgba(0x7a, 0xa2, 0xf7, 128);
        let base = Color::from_rgba(0x16, 0x16, 0x1e, 100);
        let (surface, text) = selected_colors(&theme, base);
        assert!(!surface.is_opaque(), "the base alpha survives the blend");
        assert_eq!(surface.alpha(), 108, "alpha blends by the same 30 percent");
        assert!(!text.is_opaque(), "the accent alpha survives the repair");
    }
}
