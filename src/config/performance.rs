//! Validated performance settings from the `[performance]` config section.
//!
//! ## Invariants
//!
//! - The windowed renderer is on by default.
//! - The flag only decides how many rows are mounted. It never changes the
//!   layout path, so every cell keeps its absolute position either way.

/// The default for `windowed-rendering`.
pub const WINDOWED_RENDERING_DEFAULT: bool = true;

/// The validated performance settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerformanceSettings {
    windowed_rendering: bool,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self::new(WINDOWED_RENDERING_DEFAULT)
    }
}

impl PerformanceSettings {
    /// Build one validated snapshot.
    #[must_use]
    pub const fn new(windowed_rendering: bool) -> Self {
        Self { windowed_rendering }
    }

    /// Whether only the visible rows plus overscan are mounted.
    #[must_use]
    pub const fn windowed_rendering(self) -> bool {
        self.windowed_rendering
    }
}
