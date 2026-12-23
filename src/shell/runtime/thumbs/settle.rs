//! The thumbnail settle path: accept one worker result into its owner.
//!
//! ## States
//!
//! [`ThumbnailSettle`] is what one accepted result asks the runtime to do:
//! mount a file slot, repaint its icon, mount the preview, or fail the preview.
//!
//! ## Invariants
//!
//! - A result paints only while its owner is still `Pending` with the same
//!   token, a live guard, and the same path, box, kind, and plan.
//! - A `Ready` owner keeps its pixels only while the cache mode is not `Off`.
//! - A rejected result changes no owner.

use super::{Failed, Owner, Ready, ThumbnailState};
use crate::browser::ViewMode;
use crate::panes::layout::PaneSide;
use crate::thumbs::pool::{ThumbnailOutcome, ThumbnailResult};
use crate::thumbs::{CacheMode, ThumbnailKey, ThumbnailPixels, ThumbnailPlan, ThumbnailSlot};
use std::sync::Arc;

/// What one accepted settle tells the adapter to do.
pub(in crate::shell::runtime) enum ThumbnailSettle {
    /// Mount into the matching slot.
    Ready {
        /// The pane that owns the slot.
        side: PaneSide,
        /// The view that owns the slot.
        view: ViewMode,
        /// The slot index.
        index: u32,
        /// The final cache key.
        key: ThumbnailKey,
        /// The slot's key intent.
        plan: ThumbnailPlan,
        /// The pixels.
        pixels: Arc<ThumbnailPixels>,
        /// The generation.
        generation: u64,
    },
    /// Repaint the icon in the matching slot.
    Failed {
        /// The pane that owns the slot.
        side: PaneSide,
        /// The view that owns the slot.
        view: ViewMode,
        /// The slot index.
        index: u32,
    },
    /// Mount pixels into the preview pane.
    Preview {
        /// The final cache key.
        key: ThumbnailKey,
        /// The pixels.
        pixels: Arc<ThumbnailPixels>,
        /// The generation.
        generation: u64,
    },
    /// The preview decode failed, so its icon stays.
    PreviewFailed,
}

impl ThumbnailState {
    /// Accept one worker result while its owner still matches.
    pub(in crate::shell::runtime) fn settle(&mut self, result: &ThumbnailResult) -> Option<ThumbnailSettle> {
        let slot = result.slot;
        let target = match self.owners.get(&slot) {
            Some(Owner::Pending(pending))
                if pending.token == result.token
                    && !pending.cancel.is_cancelled()
                    && pending.target.path == result.path
                    && pending.target.box_pixels == result.box_pixels
                    && pending.target.kind == result.kind
                    && pending.target.plan == result.plan =>
            {
                pending.target.clone()
            }
            _ => return None,
        };
        let generation = target.generation;
        match (&slot, &result.outcome) {
            (ThumbnailSlot::File { side, view, index }, ThumbnailOutcome::Ready { key: final_key, pixels }) => {
                // A cache that is off holds no pixels beyond the paint, so the
                // owner keeps none and the next decide re-requests them.
                let held = (self.cache_mode != CacheMode::Off).then(|| Arc::clone(pixels));
                self.owners
                    .insert(slot, Owner::Ready(Ready { target: target.clone(), key: final_key.clone(), pixels: held }));
                Some(ThumbnailSettle::Ready {
                    side: *side,
                    view: *view,
                    index: *index,
                    key: final_key.clone(),
                    plan: target.plan,
                    pixels: Arc::clone(pixels),
                    generation,
                })
            }
            (ThumbnailSlot::File { side, view, index }, ThumbnailOutcome::Failed { sentinel }) => {
                self.owners.insert(slot, Owner::Failed(Failed { target, sentinel: sentinel.clone() }));
                Some(ThumbnailSettle::Failed { side: *side, view: *view, index: *index })
            }
            (ThumbnailSlot::Preview, ThumbnailOutcome::Ready { key: final_key, pixels }) => {
                let held = (self.cache_mode != CacheMode::Off).then(|| Arc::clone(pixels));
                self.owners
                    .insert(slot, Owner::Ready(Ready { target: target.clone(), key: final_key.clone(), pixels: held }));
                Some(ThumbnailSettle::Preview { key: final_key.clone(), pixels: Arc::clone(pixels), generation })
            }
            (ThumbnailSlot::Preview, ThumbnailOutcome::Failed { sentinel }) => {
                self.owners.insert(slot, Owner::Failed(Failed { target, sentinel: sentinel.clone() }));
                Some(ThumbnailSettle::PreviewFailed)
            }
        }
    }
}
