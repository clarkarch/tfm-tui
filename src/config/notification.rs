//! Validated notification settings from the `[notifications]` section.
//!
//! ## States
//!
//! - `DesktopNoticePolicy::Auto` sends only while the terminal is unfocused.
//! - `DesktopNoticePolicy::Always` sends whenever the outcome is not a cancel.
//! - `DesktopNoticePolicy::Off` never sends a desktop notice.
//!
//! ## Invariants
//!
//! - A duration always lands inside `1000..=10000` milliseconds.
//! - A desktop policy round-trips through its config spelling.

/// The default toast duration in milliseconds.
pub const NOTIFICATION_DURATION_DEFAULT: u16 = 3000;
/// The inclusive toast duration range.
pub const NOTIFICATION_DURATION_RANGE: (u16, u16) = (1000, 10000);
/// The default desktop-notice policy.
pub const DESKTOP_NOTICE_DEFAULT: DesktopNoticePolicy = DesktopNoticePolicy::Auto;
/// The default for toast animation.
pub const NOTIFICATION_ANIMATION_DEFAULT: bool = true;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationSettings {
    duration: NotificationDuration,
    desktop: DesktopNoticePolicy,
    animation: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            duration: NotificationDuration::default(),
            desktop: DESKTOP_NOTICE_DEFAULT,
            animation: NOTIFICATION_ANIMATION_DEFAULT,
        }
    }
}

impl NotificationSettings {
    /// Build one validated snapshot, clamping the duration.
    #[must_use]
    pub const fn new(duration_ms: u16, desktop: DesktopNoticePolicy, animation: bool) -> Self {
        Self { duration: NotificationDuration::new(duration_ms), desktop, animation }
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
}

#[cfg(test)]
mod tests {
    use super::{
        DESKTOP_NOTICE_DEFAULT, DesktopNoticePolicy, NOTIFICATION_ANIMATION_DEFAULT, NOTIFICATION_DURATION_DEFAULT,
        NOTIFICATION_DURATION_RANGE, NotificationDuration, NotificationSettings,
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
}
