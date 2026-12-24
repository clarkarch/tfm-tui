//! Validated interaction thresholds from the `[behavior]` config section.

/// The default double-click window in milliseconds.
pub const DOUBLE_CLICK_MS_DEFAULT: u16 = 300;
/// The inclusive double-click window range.
pub const DOUBLE_CLICK_MS_RANGE: (u16, u16) = (100, 2000);
/// The default delay before the loading placeholder paints.
pub const LOADING_DELAY_MS_DEFAULT: u16 = 150;
/// The inclusive loading delay range.
pub const LOADING_DELAY_MS_RANGE: (u16, u16) = (0, 5000);
/// The default drag threshold in cells.
pub const DRAG_THRESHOLD_CELLS_DEFAULT: u16 = 1;
/// The inclusive drag threshold range.
pub const DRAG_THRESHOLD_CELLS_RANGE: (u16, u16) = (1, 5);
/// The default wheel step per notch.
pub const WHEEL_STEP_DEFAULT: u16 = 1;
/// The inclusive wheel step range.
pub const WHEEL_STEP_RANGE: (u16, u16) = (1, 20);
/// The default for `smooth-scrolling`.
pub const SMOOTH_SCROLLING_DEFAULT: bool = false;
/// The default for `smooth-scroll-ms`.
pub const SMOOTH_SCROLL_MS_DEFAULT: u16 = 160;
/// The inclusive `smooth-scroll-ms` range.
pub const SMOOTH_SCROLL_MS_RANGE: (u16, u16) = (0, 800);
/// The default for `restore-session`.
pub const RESTORE_SESSION_DEFAULT: bool = false;
/// The default for `resize-edges`.
pub const RESIZE_EDGES_DEFAULT: bool = true;
/// The default for `persist-undo`.
pub const PERSIST_UNDO_DEFAULT: bool = false;

/// The validated cross-surface interaction thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent behavior setting")]
pub struct BehaviorSettings {
    double_click_ms: u16,
    drag_threshold_cells: u16,
    loading_delay_ms: u16,
    wheel_step: u16,
    smooth_scrolling: bool,
    smooth_scroll_ms: u16,
    restore_session: bool,
    resize_edges: bool,
    persist_undo: bool,
}

impl Default for BehaviorSettings {
    fn default() -> Self {
        Self {
            double_click_ms: DOUBLE_CLICK_MS_DEFAULT,
            drag_threshold_cells: DRAG_THRESHOLD_CELLS_DEFAULT,
            loading_delay_ms: LOADING_DELAY_MS_DEFAULT,
            wheel_step: WHEEL_STEP_DEFAULT,
            smooth_scrolling: SMOOTH_SCROLLING_DEFAULT,
            smooth_scroll_ms: SMOOTH_SCROLL_MS_DEFAULT,
            restore_session: RESTORE_SESSION_DEFAULT,
            resize_edges: RESIZE_EDGES_DEFAULT,
            persist_undo: PERSIST_UNDO_DEFAULT,
        }
    }
}

impl BehaviorSettings {
    /// Build one validated behavior snapshot, clamping into range.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent settings")]
    #[allow(clippy::too_many_arguments, reason = "one constructor keeps every behavior setting explicit")]
    pub fn new(
        double_click_ms: u16,
        drag_threshold_cells: u16,
        loading_delay_ms: u16,
        wheel_step: u16,
        smooth_scrolling: bool,
        smooth_scroll_ms: u16,
        restore_session: bool,
        resize_edges: bool,
        persist_undo: bool,
    ) -> Self {
        Self {
            double_click_ms: double_click_ms.clamp(DOUBLE_CLICK_MS_RANGE.0, DOUBLE_CLICK_MS_RANGE.1),
            drag_threshold_cells: drag_threshold_cells
                .clamp(DRAG_THRESHOLD_CELLS_RANGE.0, DRAG_THRESHOLD_CELLS_RANGE.1),
            loading_delay_ms: loading_delay_ms.clamp(LOADING_DELAY_MS_RANGE.0, LOADING_DELAY_MS_RANGE.1),
            wheel_step: wheel_step.clamp(WHEEL_STEP_RANGE.0, WHEEL_STEP_RANGE.1),
            smooth_scrolling,
            smooth_scroll_ms: Self::clamp_smooth_ms(smooth_scroll_ms),
            restore_session,
            resize_edges,
            persist_undo,
        }
    }

    /// The double-click window in milliseconds.
    #[must_use]
    pub const fn double_click_ms(self) -> u16 {
        self.double_click_ms
    }

    /// The movement in cells before a press becomes a drag.
    #[must_use]
    pub const fn drag_threshold_cells(self) -> u16 {
        self.drag_threshold_cells
    }

    /// The delay before the loading placeholder paints.
    #[must_use]
    pub const fn loading_delay_ms(self) -> u16 {
        self.loading_delay_ms
    }

    /// The wheel step per notch.
    #[must_use]
    pub const fn wheel_step(self) -> u16 {
        self.wheel_step
    }

    /// Whether wheel and focus scrolls glide.
    #[must_use]
    pub const fn smooth_scrolling(self) -> bool {
        self.smooth_scrolling
    }

    /// The drain budget for one scroll burst in milliseconds.
    #[must_use]
    pub const fn smooth_scroll_ms(self) -> u16 {
        self.smooth_scroll_ms
    }

    /// Whether the last session is restored on startup.
    #[must_use]
    pub const fn restore_session(self) -> bool {
        self.restore_session
    }

    /// Whether the region edges show their drag handles.
    #[must_use]
    pub const fn resize_edges(self) -> bool {
        self.resize_edges
    }

    /// Whether undo and redo survive a restart.
    #[must_use]
    pub const fn persist_undo(self) -> bool {
        self.persist_undo
    }

    /// Apply one writer change, keeping every other field.
    #[must_use]
    pub fn apply(&self, change: &crate::config::writer::ConfigChange) -> Self {
        let mut next = *self;
        match change {
            crate::config::writer::ConfigChange::ResizeEdges(enabled) => next.resize_edges = *enabled,
            crate::config::writer::ConfigChange::PersistUndo(enabled) => next.persist_undo = *enabled,
            _ => {}
        }
        next
    }

    /// Clamp one smooth-scroll budget into the accepted range.
    #[must_use]
    pub const fn clamp_smooth_ms(value: u16) -> u16 {
        if value > SMOOTH_SCROLL_MS_RANGE.1 { SMOOTH_SCROLL_MS_RANGE.1 } else { value }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BehaviorSettings, DOUBLE_CLICK_MS_DEFAULT, DRAG_THRESHOLD_CELLS_DEFAULT, DRAG_THRESHOLD_CELLS_RANGE,
        LOADING_DELAY_MS_DEFAULT, LOADING_DELAY_MS_RANGE, PERSIST_UNDO_DEFAULT, SMOOTH_SCROLL_MS_DEFAULT,
        SMOOTH_SCROLL_MS_RANGE, WHEEL_STEP_DEFAULT, WHEEL_STEP_RANGE,
    };

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = BehaviorSettings::default();
        assert_eq!(settings.double_click_ms(), DOUBLE_CLICK_MS_DEFAULT);
        assert_eq!(settings.double_click_ms(), 300);
        assert_eq!(settings.drag_threshold_cells(), DRAG_THRESHOLD_CELLS_DEFAULT);
        assert_eq!(settings.drag_threshold_cells(), 1);
        assert_eq!(settings.loading_delay_ms(), LOADING_DELAY_MS_DEFAULT);
        assert_eq!(settings.loading_delay_ms(), 150);
        assert_eq!(settings.wheel_step(), WHEEL_STEP_DEFAULT);
        assert!(!settings.smooth_scrolling());
        assert_eq!(settings.smooth_scroll_ms(), SMOOTH_SCROLL_MS_DEFAULT);
        assert_eq!(SMOOTH_SCROLL_MS_DEFAULT, 160);
        assert_eq!(settings.persist_undo(), PERSIST_UNDO_DEFAULT);
        assert!(!settings.persist_undo());
    }

    #[test]
    fn sizes_clamp_into_range() {
        let settings = BehaviorSettings::new(50, 99, 9_000, 99, false, 1_000, true, false, true);
        assert_eq!(settings.double_click_ms(), 100);
        assert_eq!(settings.drag_threshold_cells(), DRAG_THRESHOLD_CELLS_RANGE.1);
        assert_eq!(settings.loading_delay_ms(), LOADING_DELAY_MS_RANGE.1);
        assert_eq!(settings.wheel_step(), WHEEL_STEP_RANGE.1);
        assert!(!settings.smooth_scrolling());
        assert_eq!(settings.smooth_scroll_ms(), SMOOTH_SCROLL_MS_RANGE.1);
        assert!(settings.restore_session());
        assert!(settings.persist_undo());
    }

    #[test]
    fn applying_the_resize_edges_change_keeps_every_other_field() {
        let before = BehaviorSettings::default();
        let after = before.apply(&crate::config::writer::ConfigChange::ResizeEdges(false));
        assert!(!after.resize_edges());
        assert_eq!(after.double_click_ms(), before.double_click_ms());
        assert_eq!(after.drag_threshold_cells(), before.drag_threshold_cells());
        assert_eq!(after.loading_delay_ms(), before.loading_delay_ms());
        assert_eq!(after.wheel_step(), before.wheel_step());
        assert_eq!(after.smooth_scrolling(), before.smooth_scrolling());
        assert_eq!(after.smooth_scroll_ms(), before.smooth_scroll_ms());
        assert_eq!(after.restore_session(), before.restore_session());
        assert_eq!(after.persist_undo(), before.persist_undo());
        let after = before.apply(&crate::config::writer::ConfigChange::PersistUndo(true));
        assert!(after.persist_undo());
        assert_eq!(after.resize_edges(), before.resize_edges());
    }
}
