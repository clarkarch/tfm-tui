//! The pure icon effect model: choices, gated settings, canonical looks, and
//! the art frame they imply.
//!
//! ## States
//!
//! - [`IconEffect`]: one of the thirteen effect choices, `None` included.
//! - [`IconEffectSettings`]: one validated snapshot of every icon effect field.
//! - [`IconEffectChange`]: one validated typed change to one settings field.
//! - [`IconEffectLook`]: the resolved variant for one active effect, carrying
//!   only the parameters that effect consumes.
//! - [`ArtFrame`]: the raster layout frame, derived from whether the look is
//!   active.
//!
//! ## Events
//!
//! - Settings changes mutate an [`IconEffectSettings`] value through
//!   [`IconEffectSettings::apply`].
//! - [`IconEffectSettings::look`] is the only pairing of an effect and its
//!   parameters.
//!
//! ## Invariants
//!
//! - Every range is clamped by [`IconEffectSettings::new`].
//! - `None` and intensity `0` resolve to [`IconEffectLook::Off`]; `Rainbow`
//!   ignores intensity and always resolves to its full hue sweep.
//! - A look never carries a parameter its effect ignores.
//! - [`IconEffectLook::frame`] is `EffectInset` exactly while the look is
//!   active, and `Full` for `Off`.
//! - Every name round-trips through `parse` and `as_str`, and every gate slice
//!   lists the effects that actually consume that parameter.

/// The default overall icon effect strength, the reference look.
pub const ICON_EFFECT_INTENSITY_DEFAULT: u8 = 50;
/// The inclusive icon effect intensity range in percent.
pub const ICON_EFFECT_INTENSITY_RANGE: (u16, u16) = (0, 100);
/// The default effect reach, thickness, blur, or offset amount.
pub const ICON_EFFECT_SPREAD_DEFAULT: u8 = 5;
/// The inclusive icon effect spread range.
pub const ICON_EFFECT_SPREAD_RANGE: (u16, u16) = (0, 100);
/// The default pixelate block size in physical pixels.
pub const ICON_EFFECT_BLOCK_DEFAULT: u8 = 2;
/// The inclusive icon effect block range.
pub const ICON_EFFECT_BLOCK_RANGE: (u16, u16) = (1, 16);

/// The number of icon effect choices, including `None`.
pub const ICON_EFFECT_COUNT: usize = 13;

/// One icon effect choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum IconEffect {
    /// No effect.
    #[default]
    None,
    /// Offset and blurred darkened shadow under the icon.
    Shadow,
    /// Blurred and expanded accent halo under the icon.
    Glow,
    /// Solid readable accent ring around the icon.
    Outline,
    /// Light and dark edge bands derived from the tint.
    Bevel,
    /// Accent outline plus an offset shadow.
    Sticker,
    /// Lightened accent core with a wide accent halo.
    Neon,
    /// Tint-to-accent ramp across the direction.
    Gradient,
    /// Flipped, faded accent copy below the icon.
    Reflection,
    /// Darkened inside edge opposite the direction.
    InnerShadow,
    /// Block-quantized coverage and color.
    Pixelate,
    /// Split red and blue coverage fringes.
    Chromatic,
    /// Hue-swept tint across the pixel box.
    Rainbow,
}

const ACTIVE_NAMES: [&str; ICON_EFFECT_COUNT - 1] = [
    "shadow",
    "glow",
    "outline",
    "bevel",
    "sticker",
    "neon",
    "gradient",
    "reflection",
    "inner-shadow",
    "pixelate",
    "chromatic",
    "rainbow",
];

const INTENSITY_NAMES: [&str; 11] = [
    "shadow",
    "glow",
    "outline",
    "bevel",
    "sticker",
    "neon",
    "gradient",
    "reflection",
    "inner-shadow",
    "pixelate",
    "chromatic",
];

const DIRECTION_NAMES: [&str; 7] =
    ["shadow", "bevel", "sticker", "gradient", "reflection", "inner-shadow", "chromatic"];

const SPREAD_NAMES: [&str; 10] =
    ["shadow", "glow", "outline", "bevel", "sticker", "neon", "gradient", "reflection", "inner-shadow", "chromatic"];

const BLOCK_NAMES: [&str; 1] = ["pixelate"];

impl IconEffect {
    /// Every effect in presentation order, `None` first.
    pub const ALL: [Self; ICON_EFFECT_COUNT] = [
        Self::None,
        Self::Shadow,
        Self::Glow,
        Self::Outline,
        Self::Bevel,
        Self::Sticker,
        Self::Neon,
        Self::Gradient,
        Self::Reflection,
        Self::InnerShadow,
        Self::Pixelate,
        Self::Chromatic,
        Self::Rainbow,
    ];

    /// Every non-`None` effect name.
    #[must_use]
    pub const fn active_names() -> &'static [&'static str] {
        &ACTIVE_NAMES
    }

    /// The effects that consume the intensity parameter, for its gate.
    #[must_use]
    pub const fn intensity_names() -> &'static [&'static str] {
        &INTENSITY_NAMES
    }

    /// The effects that consume the direction parameter, for its gate.
    #[must_use]
    pub const fn direction_names() -> &'static [&'static str] {
        &DIRECTION_NAMES
    }

    /// The effects that consume the spread parameter, for its gate.
    #[must_use]
    pub const fn spread_names() -> &'static [&'static str] {
        &SPREAD_NAMES
    }

    /// The effects that consume the block parameter, for its gate.
    #[must_use]
    pub const fn block_names() -> &'static [&'static str] {
        &BLOCK_NAMES
    }

    /// The effect's config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Shadow => "shadow",
            Self::Glow => "glow",
            Self::Outline => "outline",
            Self::Bevel => "bevel",
            Self::Sticker => "sticker",
            Self::Neon => "neon",
            Self::Gradient => "gradient",
            Self::Reflection => "reflection",
            Self::InnerShadow => "inner-shadow",
            Self::Pixelate => "pixelate",
            Self::Chromatic => "chromatic",
            Self::Rainbow => "rainbow",
        }
    }

    /// The effect's human label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Shadow => "Shadow",
            Self::Glow => "Glow",
            Self::Outline => "Outline",
            Self::Bevel => "Bevel",
            Self::Sticker => "Sticker",
            Self::Neon => "Neon",
            Self::Gradient => "Gradient",
            Self::Reflection => "Reflection",
            Self::InnerShadow => "Inner shadow",
            Self::Pixelate => "Pixelate",
            Self::Chromatic => "Chromatic",
            Self::Rainbow => "Rainbow",
        }
    }

    /// Parse an effect name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|effect| effect.as_str() == text)
    }
}

/// One compass direction used for offsets, light, ramps, and fringes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum IconEffectDirection {
    /// Up.
    Up,
    /// Up and right.
    UpRight,
    /// Right.
    Right,
    /// Down and right.
    #[default]
    DownRight,
    /// Down.
    Down,
    /// Down and left.
    DownLeft,
    /// Left.
    Left,
    /// Up and left.
    UpLeft,
}

impl IconEffectDirection {
    /// Every direction in compass order.
    pub const ALL: [Self; 8] =
        [Self::Up, Self::UpRight, Self::Right, Self::DownRight, Self::Down, Self::DownLeft, Self::Left, Self::UpLeft];

    /// The direction's stable config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::UpRight => "up-right",
            Self::Right => "right",
            Self::DownRight => "down-right",
            Self::Down => "down",
            Self::DownLeft => "down-left",
            Self::Left => "left",
            Self::UpLeft => "up-left",
        }
    }

    /// The direction's human label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Up => "Up",
            Self::UpRight => "Up right",
            Self::Right => "Right",
            Self::DownRight => "Down right",
            Self::Down => "Down",
            Self::DownLeft => "Down left",
            Self::Left => "Left",
            Self::UpLeft => "Up left",
        }
    }

    /// Parse a compass direction.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|direction| direction.as_str() == text)
    }

    /// The signed pixel offset of this direction.
    #[must_use]
    pub const fn delta(self) -> (i32, i32) {
        match self {
            Self::Up => (0, -1),
            Self::UpRight => (1, -1),
            Self::Right => (1, 0),
            Self::DownRight => (1, 1),
            Self::Down => (0, 1),
            Self::DownLeft => (-1, 1),
            Self::Left => (-1, 0),
            Self::UpLeft => (-1, -1),
        }
    }
}

/// The raster frame the base artwork is drawn into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ArtFrame {
    /// The existing full art box, unchanged.
    #[default]
    Full,
    /// The inset box that reserves room for effect layers.
    EffectInset,
}

impl ArtFrame {
    /// The stable spelling used in cache hashes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::EffectInset => "effect-inset",
        }
    }

    /// Parse a stable frame spelling.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "full" => Some(Self::Full),
            "effect-inset" => Some(Self::EffectInset),
            _ => None,
        }
    }
}

/// The validated icon effect settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconEffectSettings {
    effect: IconEffect,
    intensity: u8,
    direction: IconEffectDirection,
    spread: u8,
    block: u8,
}

impl Default for IconEffectSettings {
    fn default() -> Self {
        Self {
            effect: IconEffect::None,
            intensity: ICON_EFFECT_INTENSITY_DEFAULT,
            direction: IconEffectDirection::default(),
            spread: ICON_EFFECT_SPREAD_DEFAULT,
            block: ICON_EFFECT_BLOCK_DEFAULT,
        }
    }
}

impl IconEffectSettings {
    /// Build settings, clamping every numeric field into its range.
    #[must_use]
    pub fn new(effect: IconEffect, intensity: u8, direction: IconEffectDirection, spread: u8, block: u8) -> Self {
        Self {
            effect,
            intensity: clamp(intensity, ICON_EFFECT_INTENSITY_RANGE),
            direction,
            spread: clamp(spread, ICON_EFFECT_SPREAD_RANGE),
            block: clamp(block, ICON_EFFECT_BLOCK_RANGE),
        }
    }

    /// The selected effect.
    #[must_use]
    pub const fn effect(self) -> IconEffect {
        self.effect
    }

    /// The overall strength.
    #[must_use]
    pub const fn intensity(self) -> u8 {
        self.intensity
    }

    /// The selected compass direction.
    #[must_use]
    pub const fn direction(self) -> IconEffectDirection {
        self.direction
    }

    /// The effect reach, thickness, blur, or offset amount.
    #[must_use]
    pub const fn spread(self) -> u8 {
        self.spread
    }

    /// The pixelate block size in physical pixels.
    #[must_use]
    pub const fn block(self) -> u8 {
        self.block
    }

    /// Return these settings with one selected effect.
    #[must_use]
    pub fn with_effect(self, effect: IconEffect) -> Self {
        Self { effect, ..self }
    }

    /// Return these settings with one clamped intensity.
    #[must_use]
    pub fn with_intensity(self, intensity: u8) -> Self {
        Self { intensity: clamp(intensity, ICON_EFFECT_INTENSITY_RANGE), ..self }
    }

    /// Return these settings with one direction.
    #[must_use]
    pub fn with_direction(self, direction: IconEffectDirection) -> Self {
        Self { direction, ..self }
    }

    /// Return these settings with one clamped spread.
    #[must_use]
    pub fn with_spread(self, spread: u8) -> Self {
        Self { spread: clamp(spread, ICON_EFFECT_SPREAD_RANGE), ..self }
    }

    /// Return these settings with one clamped block size.
    #[must_use]
    pub fn with_block(self, block: u8) -> Self {
        Self { block: clamp(block, ICON_EFFECT_BLOCK_RANGE), ..self }
    }

    /// Apply one validated change, clamping every numeric field.
    pub fn apply(&mut self, change: IconEffectChange) {
        *self = match change {
            IconEffectChange::Effect(effect) => self.with_effect(effect),
            IconEffectChange::Intensity(intensity) => self.with_intensity(intensity),
            IconEffectChange::Direction(direction) => self.with_direction(direction),
            IconEffectChange::Spread(spread) => self.with_spread(spread),
            IconEffectChange::Block(block) => self.with_block(block),
        };
    }

    /// The changes that turn `self` into `wanted`, one per differing field.
    pub fn diff(&self, wanted: &Self) -> impl Iterator<Item = IconEffectChange> + '_ {
        let mut changes = Vec::new();
        if self.effect != wanted.effect {
            changes.push(IconEffectChange::Effect(wanted.effect));
        }
        if self.intensity != wanted.intensity {
            changes.push(IconEffectChange::Intensity(wanted.intensity));
        }
        if self.direction != wanted.direction {
            changes.push(IconEffectChange::Direction(wanted.direction));
        }
        if self.spread != wanted.spread {
            changes.push(IconEffectChange::Spread(wanted.spread));
        }
        if self.block != wanted.block {
            changes.push(IconEffectChange::Block(wanted.block));
        }
        changes.into_iter()
    }

    /// The resolved look, the only place an effect pairs with its parameters.
    #[must_use]
    pub const fn look(self) -> IconEffectLook {
        if matches!(self.effect, IconEffect::None) {
            return IconEffectLook::Off;
        }
        if matches!(self.effect, IconEffect::Rainbow) {
            return IconEffectLook::Rainbow;
        }
        if self.intensity == 0 {
            return IconEffectLook::Off;
        }
        match self.effect {
            IconEffect::None => IconEffectLook::Off,
            IconEffect::Shadow => {
                IconEffectLook::Shadow { intensity: self.intensity, direction: self.direction, spread: self.spread }
            }
            IconEffect::Glow => IconEffectLook::Glow { intensity: self.intensity, spread: self.spread },
            IconEffect::Outline => IconEffectLook::Outline { intensity: self.intensity, spread: self.spread },
            IconEffect::Bevel => {
                IconEffectLook::Bevel { intensity: self.intensity, direction: self.direction, spread: self.spread }
            }
            IconEffect::Sticker => {
                IconEffectLook::Sticker { intensity: self.intensity, direction: self.direction, spread: self.spread }
            }
            IconEffect::Neon => IconEffectLook::Neon { intensity: self.intensity, spread: self.spread },
            IconEffect::Gradient => {
                IconEffectLook::Gradient { intensity: self.intensity, direction: self.direction, spread: self.spread }
            }
            IconEffect::Reflection => {
                IconEffectLook::Reflection { intensity: self.intensity, direction: self.direction, spread: self.spread }
            }
            IconEffect::InnerShadow => IconEffectLook::InnerShadow {
                intensity: self.intensity,
                direction: self.direction,
                spread: self.spread,
            },
            IconEffect::Pixelate => IconEffectLook::Pixelate { intensity: self.intensity, block: self.block },
            IconEffect::Chromatic => {
                IconEffectLook::Chromatic { intensity: self.intensity, direction: self.direction, spread: self.spread }
            }
            IconEffect::Rainbow => IconEffectLook::Rainbow,
        }
    }

    /// The raster art frame implied by the active look.
    #[must_use]
    pub const fn frame(self) -> ArtFrame {
        self.look().frame()
    }
}

/// One validated change to one icon effect field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconEffectChange {
    /// Change the selected effect.
    Effect(IconEffect),
    /// Change the overall strength in percent.
    Intensity(u8),
    /// Change the compass direction.
    Direction(IconEffectDirection),
    /// Change the effect reach, thickness, blur, or offset amount.
    Spread(u8),
    /// Change the pixelate block size in physical pixels.
    Block(u8),
}

/// The canonical resolved effect: only the parameters its variant consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IconEffectLook {
    /// No effect is active.
    Off,
    /// Offset darkened shadow.
    Shadow {
        /// Overall strength.
        intensity: u8,
        /// Offset direction.
        direction: IconEffectDirection,
        /// Reach and blur amount.
        spread: u8,
    },
    /// Accent glow halo.
    Glow {
        /// Overall strength.
        intensity: u8,
        /// Halo reach and blur amount.
        spread: u8,
    },
    /// Accent outline ring.
    Outline {
        /// Overall strength.
        intensity: u8,
        /// Ring thickness.
        spread: u8,
    },
    /// Beveled edge bands.
    Bevel {
        /// Overall strength.
        intensity: u8,
        /// Light direction.
        direction: IconEffectDirection,
        /// Band width.
        spread: u8,
    },
    /// Accent outline plus shadow.
    Sticker {
        /// Overall strength.
        intensity: u8,
        /// Shadow offset direction.
        direction: IconEffectDirection,
        /// Outline thickness and shadow reach.
        spread: u8,
    },
    /// Lightened core with a wide halo.
    Neon {
        /// Overall strength.
        intensity: u8,
        /// Halo reach and blur amount.
        spread: u8,
    },
    /// Directional tint-to-accent ramp.
    Gradient {
        /// Overall strength.
        intensity: u8,
        /// Ramp direction.
        direction: IconEffectDirection,
        /// Ramp fade amount.
        spread: u8,
    },
    /// Flipped faded accent copy.
    Reflection {
        /// Overall strength.
        intensity: u8,
        /// Reflection direction.
        direction: IconEffectDirection,
        /// Offset and fade amount.
        spread: u8,
    },
    /// Darkened inside edge.
    InnerShadow {
        /// Overall strength.
        intensity: u8,
        /// Shadow direction.
        direction: IconEffectDirection,
        /// Shift and edge width.
        spread: u8,
    },
    /// Quantized coverage and color.
    Pixelate {
        /// Overall strength.
        intensity: u8,
        /// Block size in physical pixels.
        block: u8,
    },
    /// Split red and blue fringes.
    Chromatic {
        /// Overall strength.
        intensity: u8,
        /// Fringe direction.
        direction: IconEffectDirection,
        /// Fringe offset.
        spread: u8,
    },
    /// Full hue-swept tint across the pixel box.
    Rainbow,
}

impl IconEffectLook {
    /// Whether no effect is active.
    #[must_use]
    pub const fn is_off(self) -> bool {
        matches!(self, Self::Off)
    }

    /// The raster art frame implied by this look.
    #[must_use]
    pub const fn frame(self) -> ArtFrame {
        match self {
            Self::Off => ArtFrame::Full,
            Self::Shadow { .. }
            | Self::Glow { .. }
            | Self::Outline { .. }
            | Self::Bevel { .. }
            | Self::Sticker { .. }
            | Self::Neon { .. }
            | Self::Gradient { .. }
            | Self::Reflection { .. }
            | Self::InnerShadow { .. }
            | Self::Pixelate { .. }
            | Self::Chromatic { .. }
            | Self::Rainbow => ArtFrame::EffectInset,
        }
    }
}

fn clamp(value: u8, range: (u16, u16)) -> u8 {
    let min = u8::try_from(range.0).unwrap_or(u8::MIN);
    let max = u8::try_from(range.1).unwrap_or(u8::MAX);
    value.clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::{
        ArtFrame, ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_BLOCK_RANGE, ICON_EFFECT_COUNT, ICON_EFFECT_INTENSITY_DEFAULT,
        ICON_EFFECT_INTENSITY_RANGE, ICON_EFFECT_SPREAD_DEFAULT, ICON_EFFECT_SPREAD_RANGE, IconEffect,
        IconEffectChange, IconEffectDirection, IconEffectLook, IconEffectSettings,
    };

    #[test]
    fn every_effect_name_round_trips_and_gate_lists_match_the_effects() {
        assert_eq!(IconEffect::ALL.len(), ICON_EFFECT_COUNT);
        let active: Vec<&str> =
            IconEffect::ALL.into_iter().filter(|effect| *effect != IconEffect::None).map(IconEffect::as_str).collect();
        assert_eq!(active, IconEffect::active_names());
        for effect in IconEffect::ALL {
            assert_eq!(IconEffect::parse(effect.as_str()), Some(effect));
            assert_ne!(effect.label(), "");
        }
        assert_eq!(IconEffect::parse("nope"), None);

        for effect in IconEffect::ALL {
            let settings = IconEffectSettings::default().with_effect(effect);
            let look = settings.look();
            let consumes_intensity = !matches!(look, IconEffectLook::Off | IconEffectLook::Rainbow);
            let consumes_direction = !matches!(
                look,
                IconEffectLook::Off
                    | IconEffectLook::Glow { .. }
                    | IconEffectLook::Outline { .. }
                    | IconEffectLook::Neon { .. }
                    | IconEffectLook::Pixelate { .. }
                    | IconEffectLook::Rainbow
            );
            let consumes_spread =
                !matches!(look, IconEffectLook::Off | IconEffectLook::Pixelate { .. } | IconEffectLook::Rainbow);
            let consumes_block = matches!(look, IconEffectLook::Pixelate { .. });
            assert_eq!(
                IconEffect::intensity_names().contains(&effect.as_str()),
                consumes_intensity && effect != IconEffect::None,
                "{effect:?}"
            );
            assert_eq!(
                IconEffect::direction_names().contains(&effect.as_str()),
                consumes_direction && effect != IconEffect::None,
                "{effect:?}"
            );
            assert_eq!(
                IconEffect::spread_names().contains(&effect.as_str()),
                consumes_spread && effect != IconEffect::None,
                "{effect:?}"
            );
            assert_eq!(
                IconEffect::block_names().contains(&effect.as_str()),
                consumes_block && effect != IconEffect::None,
                "{effect:?}"
            );
        }
    }

    #[test]
    fn gate_lists_hold_the_expected_names_in_order() {
        assert_eq!(
            IconEffect::intensity_names(),
            &[
                "shadow",
                "glow",
                "outline",
                "bevel",
                "sticker",
                "neon",
                "gradient",
                "reflection",
                "inner-shadow",
                "pixelate",
                "chromatic"
            ]
        );
        assert_eq!(
            IconEffect::direction_names(),
            &["shadow", "bevel", "sticker", "gradient", "reflection", "inner-shadow", "chromatic"]
        );
        assert_eq!(
            IconEffect::spread_names(),
            &[
                "shadow",
                "glow",
                "outline",
                "bevel",
                "sticker",
                "neon",
                "gradient",
                "reflection",
                "inner-shadow",
                "chromatic"
            ]
        );
        assert_eq!(IconEffect::block_names(), &["pixelate"]);
    }

    #[test]
    fn every_direction_name_round_trips_in_compass_order() {
        assert_eq!(IconEffectDirection::ALL.len(), 8);
        for direction in IconEffectDirection::ALL {
            assert_eq!(IconEffectDirection::parse(direction.as_str()), Some(direction));
            assert_ne!(direction.label(), "");
            assert_ne!(direction.delta(), (0, 0), "{direction:?} has an offset");
        }
        assert_eq!(IconEffectDirection::default(), IconEffectDirection::DownRight);
        assert_eq!(IconEffectDirection::parse("sideways"), None);
    }

    #[test]
    fn constructors_clamp_intensity_spread_and_block() {
        let high = IconEffectSettings::new(IconEffect::Pixelate, 200, IconEffectDirection::Left, 200, 200);
        assert_eq!(high.intensity(), u8::try_from(ICON_EFFECT_INTENSITY_RANGE.1).unwrap_or(u8::MAX));
        assert_eq!(high.spread(), u8::try_from(ICON_EFFECT_SPREAD_RANGE.1).unwrap_or(u8::MAX));
        assert_eq!(high.block(), u8::try_from(ICON_EFFECT_BLOCK_RANGE.1).unwrap_or(u8::MAX));

        let low = IconEffectSettings::new(IconEffect::Pixelate, 0, IconEffectDirection::Down, 0, 0);
        assert_eq!(low.intensity(), u8::try_from(ICON_EFFECT_INTENSITY_RANGE.0).unwrap_or(u8::MIN));
        assert_eq!(low.spread(), u8::try_from(ICON_EFFECT_SPREAD_RANGE.0).unwrap_or(u8::MIN));
        assert_eq!(low.block(), u8::try_from(ICON_EFFECT_BLOCK_RANGE.0).unwrap_or(u8::MIN));
        assert_eq!(low.with_block(99).block(), u8::try_from(ICON_EFFECT_BLOCK_RANGE.1).unwrap_or(u8::MAX));
        assert_eq!(low.with_intensity(200).intensity(), u8::try_from(ICON_EFFECT_INTENSITY_RANGE.1).unwrap_or(u8::MAX));
        assert_eq!(low.with_spread(200).spread(), u8::try_from(ICON_EFFECT_SPREAD_RANGE.1).unwrap_or(u8::MAX));

        let defaults = IconEffectSettings::default();
        assert_eq!(defaults.intensity(), ICON_EFFECT_INTENSITY_DEFAULT);
        assert_eq!(defaults.spread(), ICON_EFFECT_SPREAD_DEFAULT);
        assert_eq!(defaults.block(), ICON_EFFECT_BLOCK_DEFAULT);
    }

    #[test]
    fn look_maps_none_and_zero_intensity_to_off_and_never_pairs_unused_parameters() {
        assert_eq!(IconEffectSettings::default().look(), IconEffectLook::Off);
        for effect in IconEffect::ALL {
            if effect == IconEffect::Rainbow {
                continue;
            }
            let zero = IconEffectSettings::default().with_effect(effect).with_intensity(0);
            assert_eq!(zero.look(), IconEffectLook::Off, "{effect:?}");
        }
        for direction in IconEffectDirection::ALL {
            let settings = IconEffectSettings::default()
                .with_effect(IconEffect::Pixelate)
                .with_direction(direction)
                .with_spread(99)
                .with_block(7);
            assert_eq!(
                settings.look(),
                IconEffectLook::Pixelate { intensity: 50, block: 7 },
                "pixelate ignores direction and spread"
            );
        }
        let glow = IconEffectSettings::default().with_effect(IconEffect::Glow);
        assert_eq!(glow.look(), IconEffectLook::Glow { intensity: 50, spread: 5 });
        let shadow = IconEffectSettings::default().with_effect(IconEffect::Shadow);
        assert_eq!(
            shadow.look(),
            IconEffectLook::Shadow { intensity: 50, direction: IconEffectDirection::DownRight, spread: 5 }
        );
    }

    #[test]
    fn frame_selection_follows_active_state() {
        let none = IconEffectSettings::default();
        assert_eq!(none.frame(), ArtFrame::Full);
        assert_eq!(IconEffectLook::Off.frame(), ArtFrame::Full);
        for effect in IconEffect::ALL {
            let settings = IconEffectSettings::default().with_effect(effect);
            let expected = if effect == IconEffect::None { ArtFrame::Full } else { ArtFrame::EffectInset };
            assert_eq!(settings.frame(), expected, "{effect:?}");
            assert_eq!(settings.look().frame(), expected, "{effect:?}");
        }
        let zero = IconEffectSettings::default().with_effect(IconEffect::Shadow).with_intensity(0);
        assert_eq!(zero.frame(), ArtFrame::Full);
        assert_eq!(ArtFrame::parse(ArtFrame::EffectInset.as_str()), Some(ArtFrame::EffectInset));
        assert_eq!(ArtFrame::parse("other"), None);
    }

    #[test]
    fn rainbow_ignores_intensity_spread_and_direction() {
        let look = IconEffectSettings::default()
            .with_effect(IconEffect::Rainbow)
            .with_intensity(0)
            .with_spread(1)
            .with_direction(IconEffectDirection::Up)
            .look();
        assert_eq!(look, IconEffectLook::Rainbow);
        assert_eq!(look.frame(), ArtFrame::EffectInset);
    }

    #[test]
    fn changes_apply_in_schema_order_and_diff_reports_every_field() {
        let mut settings = IconEffectSettings::default();
        settings.apply(IconEffectChange::Intensity(200));
        settings.apply(IconEffectChange::Spread(200));
        settings.apply(IconEffectChange::Block(200));
        assert_eq!(settings.intensity(), 100);
        assert_eq!(settings.spread(), 100);
        assert_eq!(settings.block(), 16);

        let wanted = IconEffectSettings::new(IconEffect::Shadow, 70, IconEffectDirection::UpLeft, 45, 9);
        let changes: Vec<_> = IconEffectSettings::default().diff(&wanted).collect();
        assert_eq!(
            changes,
            vec![
                IconEffectChange::Effect(IconEffect::Shadow),
                IconEffectChange::Intensity(70),
                IconEffectChange::Direction(IconEffectDirection::UpLeft),
                IconEffectChange::Spread(45),
                IconEffectChange::Block(9),
            ]
        );
        let mut applied = IconEffectSettings::default();
        for change in changes {
            applied.apply(change);
        }
        assert_eq!(applied, wanted);
    }
}
