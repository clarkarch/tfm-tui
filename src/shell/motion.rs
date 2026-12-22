//! The one direction-to-offset mapping shared by every animation adapter.
//!
//! `slide-dir` names the direction the item travels. An entering item starts
//! on the opposite side and moves toward its cell, and a leaving item travels
//! back out the same side, so both halves use the same sign; only the paint
//! magnitude changes. `Auto` is resolved by each adapter before it gets here.
//!
//! ## Invariants
//!
//! - Right starts left of the cell, Left starts right of it, Up starts below,
//!   and Down starts above.
//! - The entering and leaving offsets for one direction are equal.

use crate::config::animation::SlideDir;

/// Which half of a transition is being painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Half {
    /// The new document moving in.
    Entering,
    /// The old document moving out.
    Leaving,
}

/// The signed cell offset for one direction, half, and travel magnitude.
#[must_use]
pub(crate) fn travel_offset(direction: SlideDir, magnitude: f64, half: Half) -> (f64, f64) {
    let (x, y) = match direction {
        SlideDir::Auto | SlideDir::Right => (-1.0, 0.0),
        SlideDir::Left => (1.0, 0.0),
        SlideDir::Up => (0.0, 1.0),
        SlideDir::Down => (0.0, -1.0),
    };
    // The half does not flip the side: an exit retraces the entrance.
    let _ = half;
    (x * magnitude, y * magnitude)
}

#[cfg(test)]
mod tests {
    use super::{Half, travel_offset};
    use crate::config::animation::SlideDir;

    #[test]
    fn the_four_directions_keep_their_side_for_both_halves() {
        let expected = [
            (SlideDir::Right, (-2.0, 0.0)),
            (SlideDir::Left, (2.0, 0.0)),
            (SlideDir::Up, (0.0, 2.0)),
            (SlideDir::Down, (0.0, -2.0)),
        ];
        for (direction, offset) in expected {
            for half in [Half::Entering, Half::Leaving] {
                assert_eq!(travel_offset(direction, 2.0, half), offset, "{direction:?} {half:?}");
            }
        }
        // Auto is Right until an adapter resolves it.
        assert_eq!(travel_offset(SlideDir::Auto, 2.0, Half::Entering), (-2.0, 0.0));
    }
}
