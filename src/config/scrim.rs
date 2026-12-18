//! Validated modal-scrim settings and the pure plan they derive.
//!
//! ## States
//!
//! [`ScrimStyle`] is the whole state: `Fill` paints a translucent layer over
//! the workspace, `Dim` fades the workspace content itself, and `None` leaves
//! it clear. [`ScrimSettings`] pairs that state with one strength.
//!
//! ## Invariants
//!
//! - A strength is always in `0..=80`. The constructor clamps, so an invalid
//!   value is unrepresentable.
//! - A [`ScrimShade`] factor is a *remaining* factor on the same scale as
//!   [`crate::theme::Color::shaded`]: 255 leaves a channel unshaded.
//! - `fill` and `dim` share one strength meaning "how much the backdrop
//!   darkens", so the number never leaks the technique.

use std::fmt;

/// The default scrim strength in percent.
pub const SCRIM_STRENGTH_DEFAULT: u8 = 50;

/// The inclusive strength range in percent.
pub const SCRIM_STRENGTH_RANGE: (u16, u16) = (0, 80);

/// The largest accepted strength.
const SCRIM_STRENGTH_MAX: u8 = 80;

/// How a modal backdrop darkens the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrimStyle {
    /// Paint a translucent black layer under the modal.
    #[default]
    Fill,
    /// Fade the workspace content itself.
    Dim,
    /// Leave the workspace untouched.
    None,
}

impl ScrimStyle {
    /// Parse a stable scrim-style name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownScrimStyle`] when the value is not `fill`, `dim`, or
    /// `none`.
    pub fn parse(value: &str) -> Result<Self, UnknownScrimStyle> {
        match value {
            "fill" => Ok(Self::Fill),
            "dim" => Ok(Self::Dim),
            "none" => Ok(Self::None),
            _ => Err(UnknownScrimStyle { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Dim => "dim",
            Self::None => "none",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Dim => "Dim",
            Self::None => "None",
        }
    }
}

/// The validated modal-scrim settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrimSettings {
    style: ScrimStyle,
    strength: u8,
}

impl Default for ScrimSettings {
    fn default() -> Self {
        Self { style: ScrimStyle::default(), strength: SCRIM_STRENGTH_DEFAULT }
    }
}

impl ScrimSettings {
    /// Create scrim settings, clamping the strength into its supported range.
    #[must_use]
    pub const fn new(style: ScrimStyle, strength: u8) -> Self {
        Self { style, strength: if strength > SCRIM_STRENGTH_MAX { SCRIM_STRENGTH_MAX } else { strength } }
    }

    /// The selected style.
    #[must_use]
    pub const fn style(self) -> ScrimStyle {
        self.style
    }

    /// The strength in percent, always `0..=80`.
    #[must_use]
    pub const fn strength(self) -> u8 {
        self.strength
    }

    /// Return these settings with one style.
    #[must_use]
    pub const fn with_style(self, style: ScrimStyle) -> Self {
        Self { style, ..self }
    }

    /// Return these settings with one clamped strength.
    #[must_use]
    pub const fn with_strength(self, strength: u8) -> Self {
        Self::new(self.style, strength)
    }

    /// The pure presentation decision for these settings.
    #[must_use]
    pub const fn plan(self) -> ScrimPlan {
        ScrimPlan { style: self.style, strength: self.strength }
    }
}

/// How one raster placement darkens under the scrim.
///
/// Both factors use the remaining scale: 255 keeps a channel unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrimShade {
    /// The remaining factor for the icon foreground.
    pub foreground: u8,
    /// The remaining factor for the flattened background.
    pub background: u8,
}

impl ScrimShade {
    /// One shade with separate foreground and background factors.
    #[must_use]
    pub const fn new(foreground: u8, background: u8) -> Self {
        Self { foreground, background }
    }

    /// One shade applied to both the foreground and the background.
    #[must_use]
    pub const fn uniform(remaining: u8) -> Self {
        Self::new(remaining, remaining)
    }
}

/// The pure presentation decision for one scrim state.
///
/// The plan owns every derived number: the fill alpha, the content opacity,
/// and the raster shade. Callers paint it; they never recompute it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrimPlan {
    style: ScrimStyle,
    strength: u8,
}

impl ScrimPlan {
    /// The no-modal plan: no fill, full opacity, no raster shade.
    #[must_use]
    pub const fn identity() -> Self {
        Self { style: ScrimStyle::None, strength: 0 }
    }

    /// The style this plan was derived from.
    #[must_use]
    pub const fn style(self) -> ScrimStyle {
        self.style
    }

    /// The strength in percent.
    #[must_use]
    pub const fn strength(self) -> u8 {
        self.strength
    }

    /// The alpha of the scrim fill, or `None` when no fill paints.
    #[must_use]
    pub fn fill_alpha(self) -> Option<u8> {
        match self.style {
            ScrimStyle::Fill => Some(alpha(self.strength)),
            ScrimStyle::Dim | ScrimStyle::None => None,
        }
    }

    /// The opacity of the workspace content.
    #[must_use]
    pub fn content_opacity(self) -> f32 {
        match self.style {
            ScrimStyle::Dim => 1.0 - f32::from(self.strength) / 100.0,
            ScrimStyle::Fill | ScrimStyle::None => 1.0,
        }
    }

    /// The raster shade, or `None` when rasters stay untouched.
    #[must_use]
    pub fn shade(self) -> Option<ScrimShade> {
        match self.style {
            ScrimStyle::None => None,
            ScrimStyle::Fill => {
                let remaining = 255 - alpha(self.strength);
                Some(ScrimShade::uniform(remaining))
            }
            // The fill does not darken under `dim` (background over
            // background), so only the foreground is shaded.
            ScrimStyle::Dim => Some(ScrimShade::new(255 - alpha(self.strength), 255)),
        }
    }
}

/// The rounded alpha for one strength: `round(strength * 255 / 100)`.
fn alpha(strength: u8) -> u8 {
    let scaled = (u16::from(strength) * 255 + 50) / 100;
    u8::try_from(scaled).unwrap_or(255)
}

/// Explain why a scrim-style name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownScrimStyle {
    value: String,
}

impl UnknownScrimStyle {
    /// The invalid scrim-style value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownScrimStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown scrim style {:?}", self.value)
    }
}

impl std::error::Error for UnknownScrimStyle {}

#[cfg(test)]
mod tests {
    use super::{SCRIM_STRENGTH_DEFAULT, SCRIM_STRENGTH_RANGE, ScrimSettings, ScrimShade, ScrimStyle};

    #[test]
    fn the_default_is_fill_at_the_current_look() {
        let settings = ScrimSettings::default();
        assert_eq!(settings.style(), ScrimStyle::Fill);
        assert_eq!(settings.strength(), SCRIM_STRENGTH_DEFAULT);
        let plan = settings.plan();
        assert_eq!(plan.fill_alpha(), Some(128), "50 percent halves the backdrop");
        assert_eq!(plan.shade(), Some(ScrimShade::uniform(127)));
        assert_eq!(plan.content_opacity(), 1.0);
    }

    #[test]
    fn dim_fades_content_and_shades_only_the_foreground() {
        let plan = ScrimSettings::new(ScrimStyle::Dim, 35).plan();
        assert_eq!(plan.fill_alpha(), None, "dim paints no overlay");
        assert!((plan.content_opacity() - 0.65).abs() < f32::EPSILON);
        assert_eq!(plan.shade(), Some(ScrimShade::new(166, 255)));
    }

    #[test]
    fn none_leaves_everything_unshaded() {
        let plan = ScrimSettings::new(ScrimStyle::None, 80).plan();
        assert_eq!(plan.fill_alpha(), None);
        assert_eq!(plan.content_opacity(), 1.0);
        assert_eq!(plan.shade(), None);
        assert_eq!(plan.style(), super::ScrimPlan::identity().style());
    }

    #[test]
    fn the_range_edges_round_and_stay_shaded() {
        assert_eq!(
            u8::try_from(SCRIM_STRENGTH_RANGE.1).expect("the top of the range fits in a byte"),
            super::SCRIM_STRENGTH_MAX,
            "the clamp and the declared range share one maximum"
        );
        let clear = ScrimSettings::new(ScrimStyle::Fill, 0).plan();
        assert_eq!(clear.fill_alpha(), Some(0));
        assert_eq!(clear.shade(), Some(ScrimShade::uniform(255)), "zero strength keeps rasters unchanged");

        let darkest = ScrimSettings::new(
            ScrimStyle::Fill,
            u8::try_from(SCRIM_STRENGTH_RANGE.1).expect("the max strength fits in a byte"),
        )
        .plan();
        assert_eq!(darkest.fill_alpha(), Some(204), "80 percent never goes fully black");
        assert_eq!(darkest.shade(), Some(ScrimShade::uniform(51)));
    }

    #[test]
    fn a_strength_over_the_maximum_clamps() {
        let settings = ScrimSettings::new(ScrimStyle::Dim, 200);
        assert_eq!(settings.strength(), 80);
        assert_eq!(settings.with_strength(90).strength(), 80);
    }

    #[test]
    fn every_style_name_round_trips_and_an_unknown_one_errors() {
        for style in [ScrimStyle::Fill, ScrimStyle::Dim, ScrimStyle::None] {
            assert_eq!(ScrimStyle::parse(style.as_str()), Ok(style));
        }
        let error = ScrimStyle::parse("blur").expect_err("blur is not a style");
        assert_eq!(error.value(), "blur");
        assert!(error.to_string().contains("blur"));
    }

    #[test]
    fn one_strength_means_the_same_darkening_for_fill_and_dim() {
        let fill = ScrimSettings::new(ScrimStyle::Fill, 40).plan();
        let dim = ScrimSettings::new(ScrimStyle::Dim, 40).plan();
        assert_eq!(fill.shade().map(|shade| shade.foreground), dim.shade().map(|shade| shade.foreground));
    }
}
