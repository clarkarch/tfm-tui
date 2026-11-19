//! Validated interaction thresholds from the `[behavior]` config section.

/// The default double-click window in milliseconds.
pub const DOUBLE_CLICK_MS_DEFAULT: u16 = 300;
/// The inclusive double-click window range.
pub const DOUBLE_CLICK_MS_RANGE: (u16, u16) = (100, 2000);
/// The default wheel step in rows per notch.
pub const WHEEL_STEP_DEFAULT: u16 = 1;
/// The inclusive wheel step range.
pub const WHEEL_STEP_RANGE: (u16, u16) = (1, 5);

/// The validated cross-surface interaction thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BehaviorSettings {
    double_click_ms: u16,
    wheel_step: u16,
}

impl Default for BehaviorSettings {
    fn default() -> Self {
        Self { double_click_ms: DOUBLE_CLICK_MS_DEFAULT, wheel_step: WHEEL_STEP_DEFAULT }
    }
}

impl BehaviorSettings {
    /// Build one validated behavior snapshot, clamping into range.
    #[must_use]
    pub fn new(double_click_ms: u16, wheel_step: u16) -> Self {
        Self {
            double_click_ms: double_click_ms.clamp(DOUBLE_CLICK_MS_RANGE.0, DOUBLE_CLICK_MS_RANGE.1),
            wheel_step: wheel_step.clamp(WHEEL_STEP_RANGE.0, WHEEL_STEP_RANGE.1),
        }
    }

    /// The double-click window in milliseconds.
    #[must_use]
    pub const fn double_click_ms(self) -> u16 {
        self.double_click_ms
    }

    /// The wheel step in rows per notch.
    #[must_use]
    pub const fn wheel_step(self) -> u16 {
        self.wheel_step
    }
}

#[cfg(test)]
mod tests {
    use super::{BehaviorSettings, DOUBLE_CLICK_MS_DEFAULT, WHEEL_STEP_DEFAULT, WHEEL_STEP_RANGE};

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = BehaviorSettings::default();
        assert_eq!(settings.double_click_ms(), DOUBLE_CLICK_MS_DEFAULT);
        assert_eq!(settings.double_click_ms(), 300);
        assert_eq!(settings.wheel_step(), WHEEL_STEP_DEFAULT);
    }

    #[test]
    fn sizes_clamp_into_range() {
        let settings = BehaviorSettings::new(50, 9);
        assert_eq!(settings.double_click_ms(), 100);
        assert_eq!(settings.wheel_step(), WHEEL_STEP_RANGE.1);
    }
}
