//! Boundary map from the config easing name to the framework easing.
//!
//! [`Entrance`](super::entrance::Entrance) stays pure and takes an easing
//! closure. A surface adapter composes [`milli`] with the framework's
//! [`Easing`], so this module is the one place that knows both vocabularies.

use crate::config::animation::Ease;
use opentui::prelude::Easing;

/// The framework easing for one config name.
#[must_use]
pub const fn framework(ease: Ease) -> Easing {
    match ease {
        Ease::Linear => Easing::Linear,
        Ease::InQuad => Easing::InQuad,
        Ease::OutQuad => Easing::OutQuad,
        Ease::InOutQuad => Easing::InOutQuad,
        Ease::InExpo => Easing::InExpo,
        Ease::OutExpo => Easing::OutExpo,
        Ease::InOutSine => Easing::InOutSine,
        Ease::InBounce => Easing::InBounce,
        Ease::OutBounce => Easing::OutBounce,
        Ease::OutElastic => Easing::OutElastic,
        Ease::InCirc => Easing::InCirc,
        Ease::OutCirc => Easing::OutCirc,
        Ease::InOutCirc => Easing::InOutCirc,
        Ease::InBack => Easing::InBack,
        Ease::OutBack => Easing::OutBack,
        Ease::InOutBack => Easing::InOutBack,
    }
}

/// Ease one thousandths progress into thousandths, clamped to `0..=1000`.
///
/// This is the closure an adapter hands to `Entrance::frame`.
#[must_use]
pub fn milli(ease: Ease, progress: u32) -> u32 {
    let share = f64::from(progress.min(1000)) / 1000.0;
    to_milli(framework(ease).apply(share))
}

/// Convert one eased share to thousandths.
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "one clamped, finite share in 0..=1 converts to thousandths"
)]
fn to_milli(share: f64) -> u32 {
    let clamped = share.clamp(0.0, 1.0);
    (clamped * 1000.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::{framework, milli};
    use crate::config::animation::Ease;

    #[test]
    fn every_easing_is_exact_at_both_ends_and_sane_at_the_middle() {
        for ease in Ease::ALL {
            let easing = framework(ease);
            assert_eq!(easing.apply(0.0), 0.0, "{ease:?} starts at 0");
            assert_eq!(easing.apply(1.0), 1.0, "{ease:?} ends at 1");
            assert_eq!(milli(ease, 0), 0, "{ease:?} maps 0");
            assert_eq!(milli(ease, 1000), 1000, "{ease:?} maps 1");
            let middle = milli(ease, 500);
            assert!(middle <= 1000, "{ease:?} midpoint {middle} is in range");
        }
    }

    #[test]
    fn out_of_range_progress_is_clamped() {
        for ease in Ease::ALL {
            assert_eq!(milli(ease, u32::MAX), 1000);
        }
    }
}
