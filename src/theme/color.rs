//! RGB colors with an optional alpha channel and the color helpers used by the
//! theme domain.

use std::fmt;
use std::str::FromStr;

/// An RGB color with an optional alpha channel.
///
/// Alpha enters only through [`Color::from_rgba`] or an explicit `#rgba` or
/// `#rrggbbaa` string. Colors built with [`Color::from_rgb`] stay opaque, so
/// every existing palette is unchanged. Alpha is ordered after the RGB
/// channels: equality and ordering compare all four bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[must_use]
pub struct Color {
    red: u8,
    green: u8,
    blue: u8,
    alpha: u8,
}

impl Color {
    /// Create an opaque color from its red, green, and blue channels.
    pub const fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue, alpha: 255 }
    }

    /// Create a color from all four channels.
    ///
    /// The alpha is a straight coverage value: `0` is fully transparent and
    /// `255` is fully opaque. The renderer composites the color over whatever
    /// lies beneath it.
    pub const fn from_rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Self {
        Self { red, green, blue, alpha }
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

    /// The alpha channel, where `255` is fully opaque.
    #[must_use]
    pub const fn alpha(self) -> u8 {
        self.alpha
    }

    /// Whether the color is fully opaque.
    #[must_use]
    pub const fn is_opaque(self) -> bool {
        self.alpha == 255
    }

    /// Parse `#rgb`, `#rgba`, `#rrggbb`, or `#rrggbbaa`.
    ///
    /// The leading `#` is optional. Shorthand forms expand each digit by
    /// doubling it, so `#abc` is `#aabbcc` and `#abc8` is `#aabbcc88`. The
    /// alpha is the last byte, so a six-digit color stays opaque.
    ///
    /// # Errors
    ///
    /// Return [`ColorParseError`] when the value is not a supported color.
    pub fn parse(value: &str) -> Result<Self, ColorParseError> {
        let digits = value.strip_prefix('#').unwrap_or(value);
        if !matches!(digits.len(), 3 | 4 | 6 | 8) {
            return Err(ColorParseError::new(value));
        }
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ColorParseError::new(value));
        }
        let expanded = if digits.len() <= 4 {
            let mut expanded = String::with_capacity(digits.len() * 2);
            for digit in digits.chars() {
                expanded.push(digit);
                expanded.push(digit);
            }
            expanded
        } else {
            digits.to_owned()
        };
        let number = u32::from_str_radix(&expanded, 16).map_err(|_| ColorParseError::new(value))?;
        let (red, green, blue, alpha) = if expanded.len() == 8 {
            (channel(number, 24), channel(number, 16), channel(number, 8), channel(number, 0))
        } else {
            (channel(number, 16), channel(number, 8), channel(number, 0), 255)
        };
        Ok(Self::from_rgba(red, green, blue, alpha))
    }

    /// Format the color as `#rrggbb`, or `#rrggbbaa` when it is not opaque.
    #[must_use]
    pub fn to_hex(self) -> String {
        if self.is_opaque() {
            format!("#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.red, self.green, self.blue, self.alpha)
        }
    }

    /// Multiply every channel by `remaining / 255`.
    ///
    /// Used to bake a translucent overlay's darkening into icon pixels, so a
    /// raster dims by the same factor as the cells behind it instead of
    /// alpha-fading over a different backdrop. The alpha channel is kept.
    ///
    /// A black overlay at alpha `a` leaves `remaining = 255 - a`, and
    /// `channel * remaining / 255` is exactly that channel composited under
    /// black at `a`. The baked shade and the live overlay therefore agree on
    /// opaque pixels; keeping this identity in one place stops the two paths
    /// from drifting.
    pub fn shaded(self, remaining: u8) -> Self {
        let channel = |value: u8| u8::try_from((u16::from(value) * u16::from(remaining) + 127) / 255).unwrap_or(255);
        Self::from_rgba(channel(self.red), channel(self.green), channel(self.blue), self.alpha)
    }

    /// Nudge the color one step away from the pure value it sits on.
    ///
    /// The whole `0xRRGGBB` value gains one, so a blue channel at `255`
    /// carries into green. Pure white cannot gain, so it loses one instead: a
    /// white surface must still differ from the raw white it composites
    /// against. Kitty's `background_opacity` composites any cell whose
    /// background byte-equals the terminal default, which turns an
    /// intended-opaque UI see-through. Publishing the canvas base one step
    /// above the raw theme background keeps it opaque. The nudge is
    /// runtime-only: config and the resolved theme keep raw colors. The alpha
    /// channel is kept, so only the caller decides whether a color may be
    /// nudged.
    pub fn bumped(self) -> Self {
        let number = (u32::from(self.red) << 16) | (u32::from(self.green) << 8) | u32::from(self.blue);
        let nudged =
            if number == 0xff_ffff { number.saturating_sub(1) } else { number.saturating_add(1).min(0xff_ffff) };
        Self::from_rgba(
            u8::try_from((nudged >> 16) & 0xff).unwrap_or_default(),
            u8::try_from((nudged >> 8) & 0xff).unwrap_or_default(),
            u8::try_from(nudged & 0xff).unwrap_or_default(),
            self.alpha,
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
    ///
    /// The ratio uses the stored channels and ignores alpha. Composite a
    /// translucent color over its backdrop first when the alpha matters.
    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let first = self.relative_luminance();
        let second = other.relative_luminance();
        let lighter = first.max(second);
        let darker = first.min(second);
        (lighter + 0.05) / (darker + 0.05)
    }

    /// Composite this color over `background` by its alpha.
    ///
    /// The result is opaque: it is what a cell painted with this color shows
    /// when the background sits behind it.
    fn over(self, background: Self) -> Self {
        let alpha = u16::from(self.alpha);
        let remaining = 255 - alpha;
        let mix = |front: u8, back: u8| {
            let value = (u16::from(front) * alpha + u16::from(back) * remaining + 127) / 255;
            u8::try_from(value).unwrap_or(255)
        };
        Self::from_rgb(
            mix(self.red, background.red),
            mix(self.green, background.green),
            mix(self.blue, background.blue),
        )
    }

    /// Blend this color toward another one.
    ///
    /// The amount is a percentage from `0` to `100`. An amount of `0` keeps
    /// this color. An amount of `100` returns the other color. Values outside
    /// that range are clamped. Alpha interpolates with the same amount as the
    /// channels, so a translucent color stays translucent until the blend
    /// reaches a fully opaque target.
    pub fn blend(self, other: Self, amount: u8) -> Self {
        let amount = amount.min(100);
        let mix = |start: u8, end: u8| {
            let start = i16::from(start);
            let end = i16::from(end);
            let difference = end - start;
            let mixed = start + difference * i16::from(amount) / 100;
            u8::try_from(mixed.clamp(0, 255)).unwrap_or_default()
        };
        Self::from_rgba(
            mix(self.red, other.red),
            mix(self.green, other.green),
            mix(self.blue, other.blue),
            mix(self.alpha, other.alpha),
        )
    }

    /// Repair this color until it has readable contrast on a background.
    ///
    /// The color is moved toward whichever of black or white contrasts more
    /// with the background, so a mid-luminance background gets the closer
    /// target instead of one picked from a luminance threshold. Contrast is
    /// measured after this color is composited over the background by its
    /// alpha, so a translucent color is judged by what the cell actually
    /// shows. The original color is kept when that composited contrast is
    /// already at least `4.5`. Alpha blends toward opaque with the same amount
    /// as the channels, so a translucent color stays translucent until the
    /// final 100 percent fallback, which makes it opaque.
    pub fn readable_on(self, background: Self) -> Self {
        let contrast = |color: Self| color.over(background).contrast_ratio(background);
        if contrast(self) >= 4.5 {
            return self;
        }

        let black = Self::from_rgb(0, 0, 0);
        let white = Self::from_rgb(255, 255, 255);
        let target = if contrast(black) >= contrast(white) { black } else { white };
        for step in 1..=20_u8 {
            let amount = step.saturating_mul(5);
            let candidate = self.blend(target, amount);
            if contrast(candidate) >= 4.5 {
                return candidate;
            }
        }
        if contrast(black) >= contrast(white) { black } else { white }
    }

    /// Choose black or white text for a background.
    ///
    /// The result is always fully opaque and ignores this color's alpha; the
    /// choice depends on the background's luminance only.
    pub fn readable_text_on(self, background: Self) -> Self {
        let black = Self::from_rgb(0, 0, 0);
        let white = Self::from_rgb(255, 255, 255);
        if black.contrast_ratio(background) >= white.contrast_ratio(background) { black } else { white }
    }
}

/// Extract one byte of a parsed `0xAARRGGBB`-style number.
fn channel(number: u32, shift: u32) -> u8 {
    u8::try_from((number >> shift) & 0xff).unwrap_or_default()
}

impl fmt::Display for Color {
    /// Formats the color as [`Color::to_hex`] does: eight digits when translucent.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl FromStr for Color {
    type Err = ColorParseError;

    /// Parses `#rgb`, `#rgba`, `#rrggbb`, or `#rrggbbaa` as [`Color::parse`] does.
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
        write!(formatter, "expected a color as #rgb, #rgba, #rrggbb, or #rrggbbaa, got {:?}", self.value)
    }
}

impl std::error::Error for ColorParseError {}

#[cfg(test)]
mod tests {
    use super::Color;

    #[test]
    fn parses_every_supported_length_and_expands_shorthand() {
        assert_eq!(Color::parse("#abc").expect("short color should parse"), Color::from_rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(
            Color::parse("#abc8").expect("short alpha color should parse"),
            Color::from_rgba(0xaa, 0xbb, 0xcc, 0x88)
        );
        assert_eq!(Color::parse("AABBCC").expect("long color should parse"), Color::from_rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(
            Color::parse("#aabbccdd").expect("long alpha color should parse"),
            Color::from_rgba(0xaa, 0xbb, 0xcc, 0xdd)
        );
    }

    #[test]
    fn six_digit_colors_stay_opaque() {
        let color = Color::parse("#aabbcc").expect("opaque color should parse");
        assert!(color.is_opaque());
        assert_eq!(color.alpha(), 255);
        assert_eq!(color.to_hex(), "#aabbcc");
    }

    #[test]
    fn translucent_hex_round_trips_through_display() {
        let color = Color::from_rgba(0x01, 0x02, 0x03, 0x04);
        assert_eq!(color.to_hex(), "#01020304");
        assert_eq!(color.to_string(), "#01020304");
        assert_eq!(Color::parse(&color.to_hex()).expect("our own hex should parse"), color);
    }

    #[test]
    fn rejects_five_digits_and_invalid_hex() {
        assert!(Color::parse("#12345").is_err());
        assert!(Color::parse("#1234567").is_err());
        assert!(Color::parse("#gg0011").is_err());
        assert!(Color::parse("#abcz").is_err());
        assert!(Color::parse("#").is_err());
        let error = Color::parse("#12345").expect_err("five digits should fail");
        assert_eq!(error.to_string(), "expected a color as #rgb, #rgba, #rrggbb, or #rrggbbaa, got \"#12345\"");
    }

    #[test]
    fn shading_scales_every_channel_and_keeps_the_extremes() {
        let color = Color::from_rgb(200, 100, 50);
        assert_eq!(color.shaded(255), color);
        assert_eq!(color.shaded(0), Color::from_rgb(0, 0, 0));
        assert_eq!(color.shaded(128), Color::from_rgb(100, 50, 25));
    }

    #[test]
    fn shading_and_bumping_keep_alpha() {
        let translucent = Color::from_rgba(200, 100, 50, 64);
        assert_eq!(translucent.shaded(128).alpha(), 64);
        assert_eq!(translucent.bumped().alpha(), 64);
        assert_eq!(translucent.bumped().to_hex(), "#c8643340");
    }

    #[test]
    fn shading_by_the_remaining_factor_matches_compositing_black() {
        let color = Color::from_rgb(200, 100, 50);
        for alpha in 0..=255_u8 {
            let remaining = 255 - alpha;
            let channel = |value: u8| {
                u8::try_from((u16::from(value) * u16::from(remaining) + 127) / 255)
                    .expect("a channel product fits a byte")
            };
            let over_black = Color::from_rgb(channel(color.red()), channel(color.green()), channel(color.blue()));
            assert_eq!(color.shaded(remaining), over_black, "black at alpha {alpha}");
        }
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
    fn repair_keeps_a_translucent_text_translucent_until_the_full_blend() {
        let background = Color::from_rgb(250, 250, 250);
        let poor = Color::from_rgba(245, 245, 245, 100);
        let repaired = poor.readable_on(background);
        assert!(!repaired.is_opaque(), "a partial repair keeps alpha below opaque");
        assert!(repaired.alpha() > poor.alpha(), "the alpha still blends toward opaque");

        let mid = Color::from_rgb(115, 115, 115);
        let unreachable = Color::from_rgba(0, 0, 0, 0);
        assert!(unreachable.readable_on(mid).is_opaque(), "the 100 percent fallback is opaque");
    }

    #[test]
    fn repair_picks_the_better_target_on_a_mid_luminance_background() {
        let background = Color::parse("#808080").expect("the mid background should parse");
        let text = Color::parse("#808080").expect("the mid text should parse");
        let black = Color::from_rgb(0, 0, 0);
        let white = Color::from_rgb(255, 255, 255);
        assert!(
            black.contrast_ratio(background) > white.contrast_ratio(background),
            "black is the closer target here even though the background is below 0.5 luminance"
        );

        let repaired = text.readable_on(background);

        assert!(repaired.contrast_ratio(background) >= 4.5, "got {}", repaired.contrast_ratio(background));
        assert!(repaired.relative_luminance() < text.relative_luminance(), "it moves toward black");
    }

    #[test]
    fn repair_measures_a_translucent_text_over_its_background() {
        let background = Color::from_rgb(255, 255, 255);
        let invisible = Color::from_rgba(0, 0, 0, 0);

        let repaired = invisible.readable_on(background);

        assert!(
            repaired.alpha() > invisible.alpha(),
            "the repair raises coverage instead of trusting the raw channels"
        );
        assert!(
            repaired.over(background).contrast_ratio(background) >= 4.5,
            "the composited text is readable, got {}",
            repaired.over(background).contrast_ratio(background)
        );
    }

    #[test]
    fn blending_clamps_its_amount() {
        let first = Color::from_rgb(0, 0, 0);
        let second = Color::from_rgb(100, 200, 255);
        assert_eq!(first.blend(second, 200), second);
        assert_eq!(first.blend(second, 50), Color::from_rgb(50, 100, 127));
    }

    #[test]
    fn blending_interpolates_alpha() {
        let first = Color::from_rgba(0, 0, 0, 0);
        let second = Color::from_rgba(100, 200, 255, 255);
        assert_eq!(first.blend(second, 50), Color::from_rgba(50, 100, 127, 127));
        assert_eq!(first.blend(second, 0).alpha(), 0);
        assert_eq!(first.blend(second, 100).alpha(), 255);
    }

    #[test]
    fn bumping_nudges_the_blue_channel_and_steps_down_from_white() {
        let tokyo = Color::parse("#1a1b26").expect("the preset background should parse");
        assert_eq!(tokyo.bumped(), Color::parse("#1a1b27").expect("the nudged color should parse"));
        assert_eq!(
            Color::from_rgb(255, 255, 255).bumped(),
            Color::from_rgb(255, 255, 254),
            "a white surface must still differ from the raw white it composites against"
        );
        assert_eq!(
            Color::from_rgb(0x1a, 0x1b, 0xff).bumped(),
            Color::from_rgb(0x1a, 0x1c, 0x00),
            "the carry propagates"
        );
        assert_ne!(tokyo.bumped(), tokyo, "the nudge never byte-equals the raw color");
    }
}
