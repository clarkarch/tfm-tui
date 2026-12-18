//! Validated notification settings from the `[notifications]` section.
//!
//! ## States
//!
//! - `DesktopNoticePolicy::Auto` sends only while the terminal is unfocused.
//! - `DesktopNoticePolicy::Always` sends whenever the outcome is not a cancel.
//! - `DesktopNoticePolicy::Off` never sends a desktop notice.
//! - `NotificationVerbosity` picks which plain-toast levels are shown.
//! - `ToastPosition` anchors the stack in one corner.
//! - `BarStyle` picks the progress bar glyph pair.
//!
//! ## Invariants
//!
//! - A duration always lands inside `1000..=10000` milliseconds.
//! - A desktop policy, verbosity, position, and bar style round-trip through
//!   their config spellings.
//! - Errors cannot be hidden by verbosity.

/// The default toast duration in milliseconds.
pub const NOTIFICATION_DURATION_DEFAULT: u16 = 3000;
/// The inclusive toast duration range.
pub const NOTIFICATION_DURATION_RANGE: (u16, u16) = (1000, 10000);
/// The default desktop-notice policy.
pub const DESKTOP_NOTICE_DEFAULT: DesktopNoticePolicy = DesktopNoticePolicy::Auto;
/// The default for toast animation.
pub const NOTIFICATION_ANIMATION_DEFAULT: bool = true;
/// The default plain-toast verbosity.
pub const NOTIFICATION_VERBOSITY_DEFAULT: NotificationVerbosity = NotificationVerbosity::All;
/// The default toast stack corner.
pub const TOAST_POSITION_DEFAULT: ToastPosition = ToastPosition::TopRight;
/// The default progress bar glyph pair.
pub const BAR_STYLE_DEFAULT: BarStyle = BarStyle::Blocks;
/// The default for the level icon column.
pub const SHOW_ICONS_DEFAULT: bool = false;

/// Which plain-toast levels are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationVerbosity {
    /// Every level.
    #[default]
    All,
    /// Success and error, hiding info.
    Results,
    /// Error only.
    Errors,
}

impl NotificationVerbosity {
    /// Parse a verbosity name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "all" => Some(Self::All),
            "results" => Some(Self::Results),
            "errors" => Some(Self::Errors),
            _ => None,
        }
    }

    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Results => "results",
            Self::Errors => "errors",
        }
    }

    /// The Settings row label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Results => "Results",
            Self::Errors => "Errors",
        }
    }
}

/// The corner the toast stack is anchored to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastPosition {
    /// The top right corner.
    #[default]
    TopRight,
    /// The top left corner.
    TopLeft,
    /// The bottom right corner.
    BottomRight,
    /// The bottom left corner.
    BottomLeft,
}

impl ToastPosition {
    /// Parse a position name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "top-right" => Some(Self::TopRight),
            "top-left" => Some(Self::TopLeft),
            "bottom-right" => Some(Self::BottomRight),
            "bottom-left" => Some(Self::BottomLeft),
            _ => None,
        }
    }

    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TopRight => "top-right",
            Self::TopLeft => "top-left",
            Self::BottomRight => "bottom-right",
            Self::BottomLeft => "bottom-left",
        }
    }

    /// The Settings row label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::TopRight => "Top right",
            Self::TopLeft => "Top left",
            Self::BottomRight => "Bottom right",
            Self::BottomLeft => "Bottom left",
        }
    }

    /// Whether the stack is anchored to the left edge.
    #[must_use]
    pub const fn is_left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }

    /// Whether the stack is anchored to the bottom edge.
    #[must_use]
    pub const fn is_bottom(self) -> bool {
        matches!(self, Self::BottomRight | Self::BottomLeft)
    }
}

/// The glyph pair one progress bar is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarStyle {
    /// Solid blocks.
    #[default]
    Blocks,
    /// Hash marks inside brackets.
    Brackets,
    /// Pipes inside brackets.
    Pipes,
    /// Diamonds.
    Diamonds,
    /// Chevrons inside brackets.
    Chevrons,
}

impl BarStyle {
    /// Parse a bar style name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "blocks" => Some(Self::Blocks),
            "brackets" => Some(Self::Brackets),
            "pipes" => Some(Self::Pipes),
            "diamonds" => Some(Self::Diamonds),
            "chevrons" => Some(Self::Chevrons),
            _ => None,
        }
    }

    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::Brackets => "brackets",
            Self::Pipes => "pipes",
            Self::Diamonds => "diamonds",
            Self::Chevrons => "chevrons",
        }
    }

    /// The Settings row label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Blocks => "Blocks",
            Self::Brackets => "Brackets",
            Self::Pipes => "Pipes",
            Self::Diamonds => "Diamonds",
            Self::Chevrons => "Chevrons",
        }
    }
}

/// When a desktop notice is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DesktopNoticePolicy {
    /// Send only while the terminal is unfocused.
    #[default]
    Auto,
    /// Send even while the terminal is focused.
    Always,
    /// Never send.
    Off,
}

impl DesktopNoticePolicy {
    /// Parse a policy name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "always" => Some(Self::Always),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Off => "off",
        }
    }

    /// The Settings row label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Always => "Always",
            Self::Off => "Off",
        }
    }
}

/// One clamped toast duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NotificationDuration(u16);

impl Default for NotificationDuration {
    fn default() -> Self {
        Self(NOTIFICATION_DURATION_DEFAULT)
    }
}

impl NotificationDuration {
    /// Build a duration, clamping it into the accepted range.
    #[must_use]
    pub const fn new(value: u16) -> Self {
        Self(if value < NOTIFICATION_DURATION_RANGE.0 {
            NOTIFICATION_DURATION_RANGE.0
        } else if value > NOTIFICATION_DURATION_RANGE.1 {
            NOTIFICATION_DURATION_RANGE.1
        } else {
            value
        })
    }

    /// The duration in milliseconds.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The duration as `std` time.
    #[must_use]
    pub fn as_duration(self) -> std::time::Duration {
        std::time::Duration::from_millis(u64::from(self.0))
    }
}

/// The validated notification settings.
#[allow(clippy::struct_excessive_bools, reason = "animation and icon visibility are independent settings")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationSettings {
    duration: NotificationDuration,
    desktop: DesktopNoticePolicy,
    animation: bool,
    verbosity: NotificationVerbosity,
    position: ToastPosition,
    bar_style: BarStyle,
    show_icons: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            duration: NotificationDuration::default(),
            desktop: DESKTOP_NOTICE_DEFAULT,
            animation: NOTIFICATION_ANIMATION_DEFAULT,
            verbosity: NOTIFICATION_VERBOSITY_DEFAULT,
            position: TOAST_POSITION_DEFAULT,
            bar_style: BAR_STYLE_DEFAULT,
            show_icons: SHOW_ICONS_DEFAULT,
        }
    }
}

impl NotificationSettings {
    /// Build one validated snapshot, clamping the duration.
    ///
    /// The presentation fields keep their defaults; a caller that has them
    /// chains [`NotificationSettings::with_presentation`].
    #[must_use]
    pub const fn new(duration_ms: u16, desktop: DesktopNoticePolicy, animation: bool) -> Self {
        Self {
            duration: NotificationDuration::new(duration_ms),
            desktop,
            animation,
            verbosity: NOTIFICATION_VERBOSITY_DEFAULT,
            position: TOAST_POSITION_DEFAULT,
            bar_style: BAR_STYLE_DEFAULT,
            show_icons: SHOW_ICONS_DEFAULT,
        }
    }

    /// Replace the presentation fields.
    #[must_use]
    pub const fn with_presentation(
        mut self,
        verbosity: NotificationVerbosity,
        position: ToastPosition,
        bar_style: BarStyle,
        show_icons: bool,
    ) -> Self {
        self.verbosity = verbosity;
        self.position = position;
        self.bar_style = bar_style;
        self.show_icons = show_icons;
        self
    }

    /// The toast duration.
    #[must_use]
    pub const fn duration(self) -> NotificationDuration {
        self.duration
    }

    /// The desktop-notice policy.
    #[must_use]
    pub const fn desktop(self) -> DesktopNoticePolicy {
        self.desktop
    }

    /// Whether toast motion is enabled.
    #[must_use]
    pub const fn animation(self) -> bool {
        self.animation
    }

    /// Which plain-toast levels are shown.
    #[must_use]
    pub const fn verbosity(self) -> NotificationVerbosity {
        self.verbosity
    }

    /// The toast stack corner.
    #[must_use]
    pub const fn position(self) -> ToastPosition {
        self.position
    }

    /// The progress bar glyph pair.
    #[must_use]
    pub const fn bar_style(self) -> BarStyle {
        self.bar_style
    }

    /// Whether the level icon column is shown.
    #[must_use]
    pub const fn show_icons(self) -> bool {
        self.show_icons
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BAR_STYLE_DEFAULT, BarStyle, DESKTOP_NOTICE_DEFAULT, DesktopNoticePolicy, NOTIFICATION_ANIMATION_DEFAULT,
        NOTIFICATION_DURATION_DEFAULT, NOTIFICATION_DURATION_RANGE, NOTIFICATION_VERBOSITY_DEFAULT,
        NotificationDuration, NotificationSettings, NotificationVerbosity, SHOW_ICONS_DEFAULT, TOAST_POSITION_DEFAULT,
        ToastPosition,
    };

    #[test]
    fn defaults_match_the_spec() {
        let settings = NotificationSettings::default();
        assert_eq!(settings.duration().get(), 3000);
        assert_eq!(settings.duration().get(), NOTIFICATION_DURATION_DEFAULT);
        assert_eq!(settings.desktop(), DesktopNoticePolicy::Auto);
        assert_eq!(settings.desktop(), DESKTOP_NOTICE_DEFAULT);
        assert!(settings.animation());
        const { assert!(NOTIFICATION_ANIMATION_DEFAULT) };
        assert_eq!(settings.verbosity(), NotificationVerbosity::All);
        assert_eq!(settings.verbosity(), NOTIFICATION_VERBOSITY_DEFAULT);
        assert_eq!(settings.position(), ToastPosition::TopRight);
        assert_eq!(settings.position(), TOAST_POSITION_DEFAULT);
        assert_eq!(settings.bar_style(), BarStyle::Blocks);
        assert_eq!(settings.bar_style(), BAR_STYLE_DEFAULT);
        assert!(!settings.show_icons());
        const { assert!(!SHOW_ICONS_DEFAULT) };
    }

    #[test]
    fn durations_clamp_into_range() {
        assert_eq!(NotificationDuration::new(0).get(), NOTIFICATION_DURATION_RANGE.0);
        assert_eq!(NotificationDuration::new(999).get(), 1000);
        assert_eq!(NotificationDuration::new(10_001).get(), 10_000);
        assert_eq!(NotificationDuration::new(5000).get(), 5000);
        assert_eq!(NotificationSettings::new(1, DesktopNoticePolicy::Off, false).duration().get(), 1000);
    }

    #[test]
    fn policies_round_trip() {
        for policy in [DesktopNoticePolicy::Auto, DesktopNoticePolicy::Always, DesktopNoticePolicy::Off] {
            assert_eq!(DesktopNoticePolicy::parse(policy.as_str()), Some(policy));
        }
        assert_eq!(DesktopNoticePolicy::parse("sometimes"), None);
        assert_eq!(DesktopNoticePolicy::Off.label(), "Off");
    }

    #[test]
    fn verbosity_round_trips() {
        for verbosity in [NotificationVerbosity::All, NotificationVerbosity::Results, NotificationVerbosity::Errors] {
            assert_eq!(NotificationVerbosity::parse(verbosity.as_str()), Some(verbosity));
        }
        assert_eq!(NotificationVerbosity::parse("quiet"), None);
        assert_eq!(NotificationVerbosity::Results.label(), "Results");
    }

    #[test]
    fn position_round_trips_and_names_its_corner() {
        for position in
            [ToastPosition::TopRight, ToastPosition::TopLeft, ToastPosition::BottomRight, ToastPosition::BottomLeft]
        {
            assert_eq!(ToastPosition::parse(position.as_str()), Some(position));
        }
        assert_eq!(ToastPosition::parse("middle"), None);
        assert!(ToastPosition::TopLeft.is_left());
        assert!(ToastPosition::BottomLeft.is_left());
        assert!(!ToastPosition::TopRight.is_left());
        assert!(ToastPosition::BottomRight.is_bottom());
        assert!(!ToastPosition::TopLeft.is_bottom());
        assert_eq!(ToastPosition::BottomLeft.label(), "Bottom left");
    }

    #[test]
    fn bar_style_round_trips() {
        for style in [BarStyle::Blocks, BarStyle::Brackets, BarStyle::Pipes, BarStyle::Diamonds, BarStyle::Chevrons] {
            assert_eq!(BarStyle::parse(style.as_str()), Some(style));
        }
        assert_eq!(BarStyle::parse("dots"), None);
        assert_eq!(BarStyle::Chevrons.label(), "Chevrons");
    }

    #[test]
    fn presentation_fields_replace_together() {
        let settings = NotificationSettings::new(2000, DesktopNoticePolicy::Always, false).with_presentation(
            NotificationVerbosity::Errors,
            ToastPosition::BottomLeft,
            BarStyle::Pipes,
            true,
        );
        assert_eq!(settings.duration().get(), 2000);
        assert_eq!(settings.desktop(), DesktopNoticePolicy::Always);
        assert!(!settings.animation());
        assert_eq!(settings.verbosity(), NotificationVerbosity::Errors);
        assert_eq!(settings.position(), ToastPosition::BottomLeft);
        assert_eq!(settings.bar_style(), BarStyle::Pipes);
        assert!(settings.show_icons());
    }
}
