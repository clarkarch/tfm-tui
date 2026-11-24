//! Opaque RGB colors and the color helpers used by the theme domain.

use std::fmt;
use std::str::FromStr;

/// An opaque RGB color.
///
/// Theme colors never carry transparency. The shell paints solid surfaces, and
/// transparent palette entries are composited before they enter the domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[must_use]
pub struct Color {
    red: u8,
    green: u8,
    blue: u8,
}

impl Color {
    /// Create an opaque color from its red, green, and blue channels.
    pub const fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// The red channel.
    #[must_use]
    pub const fn red(self) -> u8 {
        self.red
    }

    /// The green channel.
    #[must_use]
    pub const fn green(self) -> u8 {
        self.green
    }

    /// The blue channel.
    #[must_use]
    pub const fn blue(self) -> u8 {
        self.blue
    }

    /// Parse `#rgb` or `#rrggbb`.
    ///
    /// The leading `#` is optional. Alpha colors are rejected because tfm's
    /// built-in surfaces are opaque.
    ///
    /// # Errors
    ///
    /// Return [`ColorParseError`] when the value is not a supported opaque
    /// color.
    pub fn parse(value: &str) -> Result<Self, ColorParseError> {
        let digits = value.strip_prefix('#').unwrap_or(value);
        let expanded = match digits.len() {
            3 => {
                let mut expanded = String::with_capacity(6);
                for digit in digits.chars() {
                    if !digit.is_ascii_hexdigit() {
                        return Err(ColorParseError::new(value));
                    }
                    expanded.push(digit);
                    expanded.push(digit);
                }
                expanded
            }
            6 => digits.to_owned(),
            _ => return Err(ColorParseError::new(value)),
        };

        if !expanded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ColorParseError::new(value));
        }
        let number = u32::from_str_radix(&expanded, 16).map_err(|_| ColorParseError::new(value))?;
        Ok(Self::from_rgb(
            u8::try_from((number >> 16) & 0xff).unwrap_or_default(),
            u8::try_from((number >> 8) & 0xff).unwrap_or_default(),
            u8::try_from(number & 0xff).unwrap_or_default(),
        ))
    }

    /// Format the color as `#rrggbb`.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }

    /// Multiply every channel by `remaining / 255`.
    ///
    /// Used to bake a translucent overlay's darkening into icon pixels, so a
    /// raster dims by the same factor as the cells behind it instead of
    /// alpha-fading over a different backdrop.
    pub fn shaded(self, remaining: u8) -> Self {
        let channel = |value: u8| u8::try_from((u16::from(value) * u16::from(remaining) + 127) / 255).unwrap_or(255);
        Self::from_rgb(channel(self.red), channel(self.green), channel(self.blue))
    }

    /// Nudge the color one step up, saturating at white.
    ///
    /// The whole `0xRRGGBB` value gains one, so a blue channel at `255`
    /// carries into green. Kitty's `background_opacity` composites any cell
    /// whose background byte-equals the terminal default, which turns an
    /// intended-opaque UI see-through. Publishing the canvas base one step
    /// above the raw theme background keeps it opaque. The nudge is
    /// runtime-only: config and the resolved theme keep raw colors.
    pub fn bumped(self) -> Self {
        let number = (u32::from(self.red) << 16) | (u32::from(self.green) << 8) | u32::from(self.blue);
        let nudged = number.saturating_add(1).min(0xff_ffff);
        Self::from_rgb(
            u8::try_from((nudged >> 16) & 0xff).unwrap_or_default(),
            u8::try_from((nudged >> 8) & 0xff).unwrap_or_default(),
            u8::try_from(nudged & 0xff).unwrap_or_default(),
        )
    }

    /// Calculate the WCAG relative luminance.
    #[must_use]
    pub fn relative_luminance(self) -> f32 {
        fn linear(channel: u8) -> f32 {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        }

        0.2126 * linear(self.red) + 0.7152 * linear(self.green) + 0.0722 * linear(self.blue)
    }

    /// Calculate the WCAG contrast ratio with another color.
    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let first = self.relative_luminance();
        let second = other.relative_luminance();
        let lighter = first.max(second);
        let darker = first.min(second);
        (lighter + 0.05) / (darker + 0.05)
    }

    /// Blend this color toward another one.
    ///
    /// The amount is a percentage from `0` to `100`. An amount of `0` keeps
    /// this color. An amount of `100` returns the other color. Values outside
    /// that range are clamped.
    pub fn blend(self, other: Self, amount: u8) -> Self {
        let amount = amount.min(100);
        let mix = |start: u8, end: u8| {
            let start = i16::from(start);
            let end = i16::from(end);
            let difference = end - start;
            let mixed = start + difference * i16::from(amount) / 100;
            u8::try_from(mixed.clamp(0, 255)).unwrap_or_default()
        };
        Self::from_rgb(mix(self.red, other.red), mix(self.green, other.green), mix(self.blue, other.blue))
    }

    /// Repair this color until it has readable contrast on a background.
    ///
    /// The color is moved toward black on light backgrounds and toward white
    /// on dark backgrounds. The original color is kept when it already has a
    /// contrast ratio of at least `4.5`.
    pub fn readable_on(self, background: Self) -> Self {
        if self.contrast_ratio(background) >= 4.5 {
            return self;
        }

        let target = if background.relative_luminance() >= 0.5 {
            Self::from_rgb(0, 0, 0)
        } else {
            Self::from_rgb(255, 255, 255)
        };
        for step in 1..=20_u8 {
            let amount = step.saturating_mul(5);
            let candidate = self.blend(target, amount);
            if candidate.contrast_ratio(background) >= 4.5 {
                return candidate;
            }
        }
        self.blend(target, 100)
    }

    /// Choose black or white text for a background.
    pub fn readable_text_on(self, background: Self) -> Self {
        let black = Self::from_rgb(0, 0, 0);
        let white = Self::from_rgb(255, 255, 255);
        if black.contrast_ratio(background) >= white.contrast_ratio(background) { black } else { white }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl FromStr for Color {
    type Err = ColorParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

/// Explain why a color string could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorParseError {
    value: String,
}

impl ColorParseError {
    fn new(value: &str) -> Self {
        Self { value: value.to_owned() }
    }

    /// The invalid color text.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for ColorParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "expected a color as #rgb or #rrggbb, got {:?}", self.value)
    }
}

impl std::error::Error for ColorParseError {}

#[cfg(test)]
mod tests {
    use super::Color;

    #[test]
    fn parses_short_and_long_hex_colors() {
        assert_eq!(Color::parse("#abc").expect("short color should parse"), Color::from_rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(Color::parse("AABBCC").expect("long color should parse"), Color::from_rgb(0xaa, 0xbb, 0xcc));
    }

    #[test]
    fn rejects_alpha_and_invalid_colors() {
        assert!(Color::parse("#aabbccdd").is_err());
        assert!(Color::parse("#gg0011").is_err());
        assert!(Color::parse("#12345").is_err());
    }

    #[test]
    fn shading_scales_every_channel_and_keeps_the_extremes() {
        let color = Color::from_rgb(200, 100, 50);
        assert_eq!(color.shaded(255), color);
        assert_eq!(color.shaded(0), Color::from_rgb(0, 0, 0));
        assert_eq!(color.shaded(128), Color::from_rgb(100, 50, 25));
    }

    #[test]
    fn contrast_and_repair_keep_text_readable() {
        let background = Color::from_rgb(250, 250, 250);
        let poor = Color::from_rgb(245, 245, 245);
        assert!(poor.contrast_ratio(background) < 4.5);

        let repaired = poor.readable_on(background);
        assert!(repaired.contrast_ratio(background) >= 4.5);
    }

    #[test]
    fn blending_clamps_its_amount() {
        let first = Color::from_rgb(0, 0, 0);
        let second = Color::from_rgb(100, 200, 255);
        assert_eq!(first.blend(second, 200), second);
        assert_eq!(first.blend(second, 50), Color::from_rgb(50, 100, 127));
    }

    #[test]
    fn bumping_nudges_the_blue_channel_and_saturates_at_white() {
        let tokyo = Color::parse("#1a1b26").expect("the preset background should parse");
        assert_eq!(tokyo.bumped(), Color::parse("#1a1b27").expect("the nudged color should parse"));
        assert_eq!(Color::from_rgb(255, 255, 255).bumped(), Color::from_rgb(255, 255, 255));
        assert_eq!(
            Color::from_rgb(0x1a, 0x1b, 0xff).bumped(),
            Color::from_rgb(0x1a, 0x1c, 0x00),
            "the carry propagates"
        );
        assert_ne!(tokyo.bumped(), tokyo, "the nudge never byte-equals the raw color");
    }
}
