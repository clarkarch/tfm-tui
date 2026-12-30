//! Post-processing settings from `[fun]`.
//!
//! ## States
//!
//! - [`PostEffect`]: the selected effect. `None` is off, and it is a variant,
//!   never a null.
//! - [`PostLook`]: the resolved pairing of an effect and a mode. It is `Off`,
//!   `Still(effect)`, or `Animated(effect)`, and the two payloads are never
//!   `None`.
//! - [`FunSettings`]: the post effect, its mode, and its intensity.
//! - [`FunChange`]: one key paired with one correctly typed value.
//!
//! ## Invariants
//!
//! - `intensity` is always in [`FUN_INTENSITY_RANGE`], enforced by
//!   [`FunSettings::apply`] and [`FunSettings::new`].
//! - [`FunSettings::look`] is the only `(effect, animated)` pairing. When the
//!   effect is `None` the mode is ignored and the result is `Off`.
//! - Every effect name round-trips through [`PostEffect::parse`] and
//!   [`PostEffect::as_str`], and [`PostEffect::active_names`] is exactly the
//!   non-`None` names.
//! - [`PostEffect::is_animated`] reports whether the underlying `OpenTUI` filter
//!   requests frames.

/// The default post-processing intensity, the reference look.
pub const FUN_INTENSITY_DEFAULT: u8 = 50;
/// The inclusive intensity range in percent.
pub const FUN_INTENSITY_RANGE: (u16, u16) = (0, 100);

/// The number of post-processing choices, including `None`.
pub const POST_EFFECT_COUNT: usize = 29;

/// One configurable field of `[fun]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FunKey {
    /// The selected post-processing effect.
    PostProcessing,
    /// Whether the selected effect is animated.
    AnimatedEffect,
    /// The strength mapped into the effect.
    Intensity,
}

impl FunKey {
    /// Every field in schema order.
    pub const ALL: [Self; 3] = [Self::PostProcessing, Self::AnimatedEffect, Self::Intensity];

    /// The field's TOML key.
    #[must_use]
    pub const fn toml_key(self) -> &'static str {
        match self {
            Self::PostProcessing => "post-processing",
            Self::AnimatedEffect => "animated-effect",
            Self::Intensity => "intensity",
        }
    }

    /// The field's human label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PostProcessing => "Post-processing",
            Self::AnimatedEffect => "Animated",
            Self::Intensity => "Intensity",
        }
    }

    /// The config spelling of the field, the same as its TOML key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.toml_key()
    }
}

/// One post-processing effect, mirroring every filter `opentui::post` offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PostEffect {
    /// No post-processing.
    #[default]
    None,
    /// Warm sepia tones.
    Sepia,
    /// Luminance gray.
    Grayscale,
    /// A photographic negative.
    Invert,
    /// Boosted reds and greens.
    Technicolor,
    /// A partial negative.
    Solarization,
    /// Retro neon colors.
    Synthwave,
    /// Monochrome green screen.
    Greenscale,
    /// Simulated red blindness.
    Protanopia,
    /// Simulated green blindness.
    Deuteranopia,
    /// Simulated blue blindness.
    Tritanopia,
    /// Simulated color blindness.
    Achromatopsia,
    /// Color compensation for red blindness.
    ProtanopiaAid,
    /// Color compensation for green blindness.
    DeuteranopiaAid,
    /// Color compensation for blue blindness.
    TritanopiaAid,
    /// Brightness shift.
    Brightness,
    /// Channel gain.
    Gain,
    /// Saturation change.
    Saturation,
    /// Darkened rows, like a CRT's.
    Scanlines,
    /// Random per-cell brightness.
    Noise,
    /// Red and blue fringes.
    ChromaticAberration,
    /// The frame redrawn as ASCII characters.
    AsciiArt,
    /// Bright cells lighting their neighbors.
    Bloom,
    /// Darker toward the corners.
    Vignette,
    /// Animated row glitches.
    Distortion,
    /// Animated cloud shadows.
    Clouds,
    /// Animated flames.
    Flames,
    /// An animated rolling CRT bar.
    CrtRollingBar,
    /// Animated rainbow on white text.
    RainbowText,
}

/// The non-`None` effect names, in [`PostEffect::ALL`] order, for a gate.
const ACTIVE_NAMES: [&str; POST_EFFECT_COUNT - 1] = [
    "sepia",
    "grayscale",
    "invert",
    "technicolor",
    "solarization",
    "synthwave",
    "greenscale",
    "protanopia",
    "deuteranopia",
    "tritanopia",
    "achromatopsia",
    "protanopia-aid",
    "deuteranopia-aid",
    "tritanopia-aid",
    "brightness",
    "gain",
    "saturation",
    "scanlines",
    "noise",
    "chromatic-aberration",
    "ascii-art",
    "bloom",
    "vignette",
    "distortion",
    "clouds",
    "flames",
    "crt-rolling-bar",
    "rainbow-text",
];

impl PostEffect {
    /// Every effect in presentation order, `None` first.
    pub const ALL: [Self; POST_EFFECT_COUNT] = [
        Self::None,
        Self::Sepia,
        Self::Grayscale,
        Self::Invert,
        Self::Technicolor,
        Self::Solarization,
        Self::Synthwave,
        Self::Greenscale,
        Self::Protanopia,
        Self::Deuteranopia,
        Self::Tritanopia,
        Self::Achromatopsia,
        Self::ProtanopiaAid,
        Self::DeuteranopiaAid,
        Self::TritanopiaAid,
        Self::Brightness,
        Self::Gain,
        Self::Saturation,
        Self::Scanlines,
        Self::Noise,
        Self::ChromaticAberration,
        Self::AsciiArt,
        Self::Bloom,
        Self::Vignette,
        Self::Distortion,
        Self::Clouds,
        Self::Flames,
        Self::CrtRollingBar,
        Self::RainbowText,
    ];

    /// Every non-`None` effect name, for the dependent-row gate.
    #[must_use]
    pub const fn active_names() -> &'static [&'static str] {
        &ACTIVE_NAMES
    }

    /// The effect's config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Sepia => "sepia",
            Self::Grayscale => "grayscale",
            Self::Invert => "invert",
            Self::Technicolor => "technicolor",
            Self::Solarization => "solarization",
            Self::Synthwave => "synthwave",
            Self::Greenscale => "greenscale",
            Self::Protanopia => "protanopia",
            Self::Deuteranopia => "deuteranopia",
            Self::Tritanopia => "tritanopia",
            Self::Achromatopsia => "achromatopsia",
            Self::ProtanopiaAid => "protanopia-aid",
            Self::DeuteranopiaAid => "deuteranopia-aid",
            Self::TritanopiaAid => "tritanopia-aid",
            Self::Brightness => "brightness",
            Self::Gain => "gain",
            Self::Saturation => "saturation",
            Self::Scanlines => "scanlines",
            Self::Noise => "noise",
            Self::ChromaticAberration => "chromatic-aberration",
            Self::AsciiArt => "ascii-art",
            Self::Bloom => "bloom",
            Self::Vignette => "vignette",
            Self::Distortion => "distortion",
            Self::Clouds => "clouds",
            Self::Flames => "flames",
            Self::CrtRollingBar => "crt-rolling-bar",
            Self::RainbowText => "rainbow-text",
        }
    }

    /// The effect's human label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Sepia => "Sepia",
            Self::Grayscale => "Grayscale",
            Self::Invert => "Invert",
            Self::Technicolor => "Technicolor",
            Self::Solarization => "Solarization",
            Self::Synthwave => "Synthwave",
            Self::Greenscale => "Greenscale",
            Self::Protanopia => "Protanopia",
            Self::Deuteranopia => "Deuteranopia",
            Self::Tritanopia => "Tritanopia",
            Self::Achromatopsia => "Achromatopsia",
            Self::ProtanopiaAid => "Protanopia aid",
            Self::DeuteranopiaAid => "Deuteranopia aid",
            Self::TritanopiaAid => "Tritanopia aid",
            Self::Brightness => "Brightness",
            Self::Gain => "Gain",
            Self::Saturation => "Saturation",
            Self::Scanlines => "Scanlines",
            Self::Noise => "Noise",
            Self::ChromaticAberration => "Chromatic aberration",
            Self::AsciiArt => "ASCII art",
            Self::Bloom => "Bloom",
            Self::Vignette => "Vignette",
            Self::Distortion => "Distortion",
            Self::Clouds => "Clouds",
            Self::Flames => "Flames",
            Self::CrtRollingBar => "CRT rolling bar",
            Self::RainbowText => "Rainbow text",
        }
    }

    /// Parse an effect name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|effect| effect.as_str() == text)
    }

    /// Whether the underlying `OpenTUI` filter requests frames.
    #[must_use]
    pub const fn is_animated(self) -> bool {
        matches!(self, Self::Distortion | Self::Clouds | Self::Flames | Self::CrtRollingBar | Self::RainbowText)
    }
}

/// The resolved effect and mode pair the runtime attaches.
///
/// `Still` and `Animated` never hold [`PostEffect::None`]: [`FunSettings::look`]
/// is their only constructor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostLook {
    /// No filter is attached.
    Off,
    /// The effect runs frozen at its first frame.
    Still(PostEffect),
    /// The effect runs, with a brightness wave for a still effect.
    Animated(PostEffect),
}

/// One validated change to one `[fun]` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunChange {
    /// Change the selected effect.
    PostProcessing(PostEffect),
    /// Change the mode of the selected effect.
    AnimatedEffect(bool),
    /// Change the intensity in percent.
    Intensity(u8),
}

impl FunChange {
    /// The field this change belongs to.
    #[must_use]
    pub const fn key(self) -> FunKey {
        match self {
            Self::PostProcessing(_) => FunKey::PostProcessing,
            Self::AnimatedEffect(_) => FunKey::AnimatedEffect,
            Self::Intensity(_) => FunKey::Intensity,
        }
    }
}

/// The validated post-processing settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FunSettings {
    effect: PostEffect,
    animated: bool,
    intensity: u8,
}

impl Default for FunSettings {
    fn default() -> Self {
        Self { effect: PostEffect::None, animated: false, intensity: FUN_INTENSITY_DEFAULT }
    }
}

impl FunSettings {
    /// Build post-processing settings.
    ///
    /// Clamps the intensity into its range.
    #[must_use]
    pub fn new(effect: PostEffect, animated: bool, intensity: u8) -> Self {
        Self { effect, animated, intensity: intensity.min(u8::try_from(FUN_INTENSITY_RANGE.1).unwrap_or(u8::MAX)) }
    }

    /// The selected effect.
    #[must_use]
    pub const fn effect(self) -> PostEffect {
        self.effect
    }

    /// Whether the selected effect is animated.
    #[must_use]
    pub const fn animated(self) -> bool {
        self.animated
    }

    /// The intensity in percent.
    #[must_use]
    pub const fn intensity(self) -> u8 {
        self.intensity
    }

    /// The resolved look. This is the only place the effect and mode pair.
    #[must_use]
    pub const fn look(self) -> PostLook {
        match (self.effect, self.animated) {
            (PostEffect::None, _) => PostLook::Off,
            (effect, false) => PostLook::Still(effect),
            (effect, true) => PostLook::Animated(effect),
        }
    }

    /// Apply one validated change, clamping every numeric field.
    pub fn apply(&mut self, change: FunChange) {
        match change {
            FunChange::PostProcessing(effect) => self.effect = effect,
            FunChange::AnimatedEffect(animated) => self.animated = animated,
            FunChange::Intensity(intensity) => {
                self.intensity = intensity.min(u8::try_from(FUN_INTENSITY_RANGE.1).unwrap_or(u8::MAX));
            }
        }
    }

    /// The changes that turn `self` into `wanted`, one per differing field.
    pub fn diff(&self, wanted: &Self) -> impl Iterator<Item = FunChange> + '_ {
        let mut changes = Vec::new();
        if self.effect != wanted.effect {
            changes.push(FunChange::PostProcessing(wanted.effect));
        }
        if self.animated != wanted.animated {
            changes.push(FunChange::AnimatedEffect(wanted.animated));
        }
        if self.intensity != wanted.intensity {
            changes.push(FunChange::Intensity(wanted.intensity));
        }
        changes.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{FUN_INTENSITY_DEFAULT, FunChange, FunKey, FunSettings, POST_EFFECT_COUNT, PostEffect, PostLook};

    #[test]
    fn defaults_are_off_at_the_reference_intensity() {
        let settings = FunSettings::default();
        assert_eq!(settings.effect(), PostEffect::None);
        assert!(!settings.animated());
        assert_eq!(settings.intensity(), FUN_INTENSITY_DEFAULT);
        assert_eq!(settings.look(), PostLook::Off);
    }

    #[test]
    fn every_effect_name_round_trips_and_the_active_names_are_the_rest() {
        assert_eq!(PostEffect::ALL.len(), POST_EFFECT_COUNT);
        let mut active = Vec::new();
        for effect in PostEffect::ALL {
            assert_eq!(PostEffect::parse(effect.as_str()), Some(effect), "{effect:?}");
            if effect != PostEffect::None {
                active.push(effect.as_str());
            }
        }
        assert_eq!(PostEffect::active_names(), active.as_slice());
        assert_eq!(PostEffect::parse("nope"), None);
    }

    #[test]
    fn only_the_animated_effects_request_frames() {
        let animated: Vec<_> =
            PostEffect::ALL.into_iter().filter(|effect| effect.is_animated()).map(PostEffect::as_str).collect();
        assert_eq!(
            animated,
            vec!["distortion", "clouds", "flames", "crt-rolling-bar", "rainbow-text"],
            "the OpenTUI animated set stays in one list"
        );
    }

    #[test]
    fn look_ignores_the_mode_without_an_effect_and_never_holds_none() {
        for animated in [false, true] {
            let settings = FunSettings::new(PostEffect::None, animated, 50);
            assert_eq!(settings.look(), PostLook::Off);
            for effect in PostEffect::ALL {
                if effect == PostEffect::None {
                    continue;
                }
                let look = FunSettings::new(effect, animated, 50).look();
                let held = match look {
                    PostLook::Still(held) | PostLook::Animated(held) => held,
                    PostLook::Off => panic!("{effect:?} must not resolve to Off"),
                };
                assert_eq!(held, effect);
                assert_eq!(matches!(look, PostLook::Animated(_)), animated, "{effect:?}");
            }
        }
    }

    #[test]
    fn apply_clamps_and_diff_reports_exactly_the_changed_fields() {
        let mut settings = FunSettings::default();
        settings.apply(FunChange::Intensity(200));
        assert_eq!(settings.intensity(), 100, "an out-of-range intensity clamps");

        let wanted = FunSettings::new(PostEffect::Sepia, true, 30);
        let changes: Vec<_> = settings.diff(&wanted).collect();
        assert_eq!(
            changes,
            vec![
                FunChange::PostProcessing(PostEffect::Sepia),
                FunChange::AnimatedEffect(true),
                FunChange::Intensity(30)
            ]
        );
        assert_eq!(changes.iter().map(|change| change.key()).collect::<Vec<_>>(), FunKey::ALL[..3].to_vec());
        assert_eq!(wanted.diff(&wanted).count(), 0);
    }

    #[test]
    fn apply_clamps_and_diff_keeps_schema_order_for_the_three_post_keys() {
        let mut settings = FunSettings::default();
        settings.apply(FunChange::Intensity(200));
        assert_eq!(settings.intensity(), 100);
        let wanted = FunSettings::new(PostEffect::Sepia, true, 30);
        let changes: Vec<_> = settings.diff(&wanted).collect();
        assert_eq!(
            changes,
            vec![
                FunChange::PostProcessing(PostEffect::Sepia),
                FunChange::AnimatedEffect(true),
                FunChange::Intensity(30),
            ]
        );
        assert_eq!(changes.iter().map(|change| change.key()).collect::<Vec<_>>(), FunKey::ALL.to_vec());
        let mut applied = FunSettings::default();
        for change in changes {
            applied.apply(change);
        }
        assert_eq!(applied, wanted);
    }

    #[test]
    fn the_key_spellings_match_the_toml() {
        for key in FunKey::ALL {
            assert_eq!(key.as_str(), key.toml_key());
        }
    }
}
