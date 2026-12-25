//! The local pointer gesture transitions behind `Dnd::transition`.
//!
//! `Local` itself and the shared readers stay in `state.rs`; this module owns
//! the press, trip, hover, band, and release bodies. Exactly one of `Pressed`
//! and `Band` can exist, and only `Pressed` can trip.

use super::state::{Dnd, DndEffect, DropSource, Local, Point, Target, count, past};
use std::path::PathBuf;

impl Dnd {
    /// Store a hover target that is not itself armed.
    pub(super) fn hovered(&mut self, target: Option<Target>) -> Vec<DndEffect> {
        let Local::Tripped { payload, hover, .. } = &mut self.local else {
            return Vec::new();
        };
        let target = target.filter(|target| target.path().is_none_or(|path| !payload.contains(path)));
        if *hover == target {
            return Vec::new();
        }
        hover.clone_from(&target);
        vec![DndEffect::Hover(target)]
    }
    /// Handle pointer motion for the two geometric states.
    pub(super) fn moved(&mut self, at: Point, threshold: u16) -> Vec<DndEffect> {
        match &mut self.local {
            Local::Pressed { payload, origin, ctrl, .. } => {
                if !past(*origin, at, threshold) {
                    return Vec::new();
                }
                let payload = payload.clone();
                let ctrl = *ctrl;
                let origin = *origin;
                let count = count(&payload);
                self.local = Local::Tripped { payload: payload.clone(), ctrl, origin, hover: None };
                vec![DndEffect::StatusDrag(count), DndEffect::Freeze(true), DndEffect::Ghost(Some((at, count)))]
            }
            Local::Tripped { payload, .. } => vec![DndEffect::Ghost(Some((at, count(payload))))],
            Local::Idle => Vec::new(),
            Local::Band { origin, current, tripped, .. } => {
                let origin = *origin;
                *current = at;
                if !*tripped && past(origin, at, threshold) {
                    *tripped = true;
                }
                Vec::new()
            }
        }
    }
    /// End a band: select the covered paths, or report the empty click.
    pub(super) fn end_press(&mut self) -> Vec<DndEffect> {
        if matches!(self.local, Local::Idle) {
            return Vec::new();
        }
        let mut effects = self.end_effects();
        if let Local::Pressed { pending, collapse, .. } = &self.local {
            self.committed = pending.clone();
            // A press that kept a multi-selection collapses to the entry it
            // landed on once it is a click rather than a drag.
            if let Some(path) = collapse {
                effects.push(DndEffect::Collapse(path.clone()));
            }
        }
        self.local = Local::Idle;
        effects
    }
    pub(super) fn end_band(&mut self, moved: bool, hits: &[PathBuf]) -> Vec<DndEffect> {
        let mut effects = self.end_effects();
        if moved {
            effects.push(DndEffect::Select(hits.to_vec()));
        } else {
            effects.push(DndEffect::EmptyClick);
        }
        self.local = Local::Idle;
        effects
    }
    /// End a press or a trip: commit the pending toggle, if the press still
    /// carried one, and return to `Idle`.
    /// End a gesture whose button-up never arrived.
    pub(super) fn lost_up(&mut self) -> Vec<DndEffect> {
        if let Local::Band { tripped, hits, .. } = &self.local {
            let (moved, hits) = (*tripped, hits.clone());
            return self.end_band(moved, &hits);
        }
        self.end_press()
    }
    /// End the gesture on a release, with the release cell as the last move.
    ///
    /// A tripped release carries its resolved target, payload, and copy flag as
    /// one self-drop effect, so a terminal without OSC 72 and a ctrl+drag that
    /// declined the offer both land through the same runtime route.
    pub(super) fn released(&mut self, at: Point, threshold: u16) -> Vec<DndEffect> {
        if let Local::Band { origin, current, tripped, hits } = &mut self.local {
            let moved = *tripped || past(*origin, at, threshold);
            *current = at;
            let hits = hits.clone();
            return self.end_band(moved, &hits);
        }
        if let Local::Tripped { payload, hover, .. } = &self.local {
            let payload = payload.clone();
            let target = hover.clone();
            let copy = self.press_alt();
            let mut effects = self.end_effects();
            self.local = Local::Idle;
            if let Some(target) = target {
                effects.push(DndEffect::SelfDrop { source: DropSource::Local, target: Some(target), payload, copy });
            }
            return effects;
        }
        // A release past the threshold is a drag even when no move arrived:
        // it never clicks, toggles, or collapses.
        if let Local::Pressed { origin, .. } = &self.local
            && past(*origin, at, threshold)
        {
            let effects = self.end_effects();
            self.local = Local::Idle;
            return effects;
        }
        self.end_press()
    }
}
