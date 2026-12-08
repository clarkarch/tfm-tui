//! The local pointer gesture: `Idle`, `Pressed`, `Tripped`, or `Band`.
//!
//! ## States
//!
//! - `Idle`: no gesture.
//! - `Pressed`: a press landed on an entry. The payload is armed and, for a
//!   modifier that can also start a drag, the toggle it would commit is held in
//!   `pending` until a release that never tripped.
//! - `Tripped`: the pointer moved more than the threshold. The window is frozen,
//!   the drag count is live, and a hover target may be set.
//! - `Band`: a background press. The marquee is hidden until the pointer moves
//!   more than the threshold and commits the covered entries on release.
//!
//! ## Events
//!
//! [`DndEvent`] is the whole input: a press, a move, a resolved hover, a
//! release, an accepted terminal offer, a lost button-up, or a cancel.
//!
//! ## Invariants
//!
//! - [`Dnd::transition`] is the only mutator; every field stays private.
//! - One press replaces the whole gesture, so a stale toggle cannot outlive it.
//! - Only `Pressed` carries a pending toggle, and it survives the release that
//!   commits it so the runtime can read it afterwards. Cancel drops it.
//! - Only the pointer passing the threshold trips a press or shows a band.
//! - A payload path is never its own hover target.
//! - A band exists only from a background press and commits only when tripped.
//! - An accepted offer clears the gesture: the terminal owns the pointer then.
//!
//! The band's covered paths are a projection the runtime refreshes with
//! [`Dnd::set_band_hits`] after each move, because only the runtime knows the
//! cell-to-entry mapping. That setter never changes the phase and emits no
//! effect.

use crate::places::model::PlaceKey;
use std::path::{Path, PathBuf};

/// One armed path of a gesture payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingItem {
    /// The absolute path.
    pub path: PathBuf,
    /// Whether the path is a directory.
    pub is_dir: bool,
}

/// The ordered paths one press arms.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Payload(Vec<PendingItem>);

impl Payload {
    /// Build a payload from its items.
    #[must_use]
    pub const fn new(items: Vec<PendingItem>) -> Self {
        Self(items)
    }

    /// The armed items.
    #[must_use]
    pub fn items(&self) -> &[PendingItem] {
        &self.0
    }

    /// The armed item count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the payload is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether one path is armed.
    #[must_use]
    pub fn contains(&self, path: &Path) -> bool {
        self.0.iter().any(|item| item.path == path)
    }

    /// The armed paths, in payload order.
    #[must_use]
    pub fn paths(&self) -> Vec<PathBuf> {
        self.0.iter().map(|item| item.path.clone()).collect()
    }
}

/// A toggle that waits for a release without movement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingToggle {
    /// The pressed path.
    pub path: PathBuf,
    /// Whether the release selects (`true`) or deselects (`false`) it.
    pub selected: bool,
}

/// One pointer cell.
pub type Point = (u16, u16);

/// An inclusive cell rectangle: two corners in any order.
pub type BandRect = (u16, u16, u16, u16);

/// A resolved drop target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A directory entry or the open directory itself.
    Folder {
        /// The destination directory.
        path: PathBuf,
        /// Whether the folder is a trash files directory.
        trash: bool,
    },
    /// A sidebar place, kept by identity so a rebuild cannot retarget it.
    Place {
        /// The stable place identity.
        key: PlaceKey,
        /// Whether the place is the Trash view.
        trash: bool,
    },
    /// The terminal drawer.
    Terminal,
}

impl Target {
    /// The destination path of a folder target.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Folder { path, .. } => Some(path),
            Self::Place { .. } | Self::Terminal => None,
        }
    }

    /// Whether the target is a trash destination.
    #[must_use]
    pub const fn is_trash(&self) -> bool {
        matches!(self, Self::Folder { trash: true, .. } | Self::Place { trash: true, .. })
    }
}

/// The modifiers held at a press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each modifier is an independent gesture input")]
pub struct PressMods {
    /// Control: arm a deferred toggle.
    pub ctrl: bool,
    /// Shift: extend the selection by range.
    pub shift: bool,
    /// Alt: extend the selection by range.
    pub alt: bool,
}

/// One event the runtime feeds the local gesture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DndEvent {
    /// A press landed on an entry with its already-resolved payload.
    PressEntry {
        /// The armed paths.
        payload: Payload,
        /// The toggle a release without movement commits.
        pending: Option<PendingToggle>,
        /// The press modifiers.
        mods: PressMods,
        /// The press cell.
        at: Point,
    },
    /// A press landed on the empty pane background.
    PressBackground(Point),
    /// The pointer moved.
    Move(Point),
    /// The pointer resolved a drop target, or none.
    Hover(Option<Target>),
    /// The left button came up.
    Release(Point),
    /// A terminal accepted the offer.
    OfferAccepted,
    /// The button-up was lost; the gesture still ends.
    LostUp,
    /// Escape or another mode cancelled the gesture.
    Cancel,
}

/// One effect the runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DndEffect {
    /// Show the drag count in the status bar.
    StatusDrag(u32),
    /// Return the status bar to its summary.
    StatusClear,
    /// Paint or clear the drop-hover target.
    Hover(Option<Target>),
    /// Freeze or unfreeze the file window.
    Freeze(bool),
    /// Replace the selection with the band's covered paths.
    Select(Vec<PathBuf>),
    /// A background release without movement: clear the selection.
    EmptyClick,
}

/// The gesture state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Local {
    /// No gesture.
    #[default]
    Idle,
    /// A press waits for movement or release.
    Pressed {
        /// The armed paths.
        payload: Payload,
        /// Whether control was held.
        ctrl: bool,
        /// The press cell.
        origin: Point,
        /// The toggle a plain release commits.
        pending: Option<PendingToggle>,
    },
    /// The press passed the threshold.
    Tripped {
        /// The armed paths.
        payload: Payload,
        /// Whether control was held.
        ctrl: bool,
        /// The press cell.
        origin: Point,
        /// The resolved hover target.
        hover: Option<Target>,
    },
    /// A background press draws a marquee.
    Band {
        /// The press cell.
        origin: Point,
        /// The current cell.
        current: Point,
        /// Whether the pointer passed the threshold.
        tripped: bool,
        /// The covered paths the runtime last projected.
        hits: Vec<PathBuf>,
    },
}

/// The one owner of the local gesture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dnd {
    local: Local,
    /// The toggle the last release owed, readable after the transition.
    committed: Option<PendingToggle>,
}

impl Dnd {
    /// A machine with no gesture.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether any gesture owns the pointer.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        !matches!(self.local, Local::Idle)
    }

    /// Whether the gesture passed the threshold.
    #[must_use]
    pub const fn is_tripped(&self) -> bool {
        matches!(self.local, Local::Tripped { .. })
    }

    /// The armed payload, when the gesture carries one.
    #[must_use]
    pub fn payload(&self) -> Option<&Payload> {
        match &self.local {
            Local::Pressed { payload, .. } | Local::Tripped { payload, .. } => Some(payload),
            Local::Idle | Local::Band { .. } => None,
        }
    }

    /// The hover target, when the gesture is tripped.
    #[must_use]
    pub fn hover(&self) -> Option<&Target> {
        match &self.local {
            Local::Tripped { hover, .. } => hover.as_ref(),
            Local::Idle | Local::Pressed { .. } | Local::Band { .. } => None,
        }
    }

    /// The cell the gesture started on.
    #[must_use]
    pub const fn origin(&self) -> Option<Point> {
        match &self.local {
            Local::Pressed { origin, .. } | Local::Tripped { origin, .. } | Local::Band { origin, .. } => Some(*origin),
            Local::Idle => None,
        }
    }

    /// The marquee rectangle, if the band is past the threshold.
    #[must_use]
    pub fn band_rect(&self) -> Option<BandRect> {
        match &self.local {
            Local::Band { origin, current, tripped: true, .. } => Some((
                origin.0.min(current.0),
                origin.1.min(current.1),
                origin.0.max(current.0),
                origin.1.max(current.1),
            )),
            Local::Idle | Local::Pressed { .. } | Local::Tripped { .. } | Local::Band { tripped: false, .. } => None,
        }
    }

    /// The toggle the last release owed.
    #[must_use]
    pub const fn pending(&self) -> Option<&PendingToggle> {
        self.committed.as_ref()
    }

    /// Replace the band's covered paths.
    pub fn set_band_hits(&mut self, paths: Vec<PathBuf>) {
        if let Local::Band { hits, .. } = &mut self.local {
            *hits = paths;
        }
    }

    /// Apply one event and return its effects.
    #[allow(clippy::too_many_lines, reason = "one exhaustive transition table over every state and event")]
    pub fn transition(&mut self, event: DndEvent, threshold: u16) -> Vec<DndEffect> {
        match event {
            DndEvent::PressEntry { payload, pending, mods, at } => {
                let mut effects = self.end_effects();
                self.committed = None;
                self.local = Local::Pressed { payload, ctrl: mods.ctrl, origin: at, pending };
                effects.push(DndEffect::Freeze(true));
                effects
            }
            DndEvent::PressBackground(at) => {
                let mut effects = self.end_effects();
                self.committed = None;
                self.local = Local::Band { origin: at, current: at, tripped: false, hits: Vec::new() };
                effects.push(DndEffect::Freeze(true));
                effects
            }
            DndEvent::Move(at) => self.moved(at, threshold),
            DndEvent::Hover(target) => self.hovered(target),
            DndEvent::Release(at) => self.released(at, threshold),
            DndEvent::OfferAccepted | DndEvent::Cancel => {
                let effects = self.end_effects();
                self.committed = None;
                self.local = Local::Idle;
                effects
            }
            DndEvent::LostUp => self.lost_up(),
        }
    }

    /// The effects that return everything a live gesture touched to rest.
    fn end_effects(&self) -> Vec<DndEffect> {
        let mut effects = Vec::new();
        if self.is_live() {
            effects.push(DndEffect::StatusClear);
        }
        if self.hover().is_some() {
            effects.push(DndEffect::Hover(None));
        }
        if self.is_live() {
            effects.push(DndEffect::Freeze(false));
        }
        effects
    }

    /// Handle pointer motion for the two geometric states.
    fn moved(&mut self, at: Point, threshold: u16) -> Vec<DndEffect> {
        match &mut self.local {
            Local::Pressed { payload, origin, ctrl, .. } => {
                if !past(*origin, at, threshold) {
                    return Vec::new();
                }
                let payload = payload.clone();
                let ctrl = *ctrl;
                let origin = *origin;
                self.local = Local::Tripped { payload: payload.clone(), ctrl, origin, hover: None };
                vec![DndEffect::StatusDrag(count(&payload)), DndEffect::Freeze(true)]
            }
            Local::Tripped { .. } | Local::Idle => Vec::new(),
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

    /// Store a hover target that is not itself armed.
    fn hovered(&mut self, target: Option<Target>) -> Vec<DndEffect> {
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

    /// End the gesture on a release, with the release cell as the last move.
    fn released(&mut self, at: Point, threshold: u16) -> Vec<DndEffect> {
        if let Local::Band { origin, current, tripped, hits } = &mut self.local {
            let moved = *tripped || past(*origin, at, threshold);
            *current = at;
            let hits = hits.clone();
            return self.end_band(moved, &hits);
        }
        self.end_press()
    }

    /// End a gesture whose button-up never arrived.
    fn lost_up(&mut self) -> Vec<DndEffect> {
        if let Local::Band { tripped, hits, .. } = &self.local {
            let (moved, hits) = (*tripped, hits.clone());
            return self.end_band(moved, &hits);
        }
        self.end_press()
    }

    /// End a press or a trip: commit the pending toggle, if the press still
    /// carried one, and return to `Idle`.
    fn end_press(&mut self) -> Vec<DndEffect> {
        if matches!(self.local, Local::Idle) {
            return Vec::new();
        }
        let effects = self.end_effects();
        if let Local::Pressed { pending, .. } = &self.local {
            self.committed = pending.clone();
        }
        self.local = Local::Idle;
        effects
    }

    /// End a band: select the covered paths, or report the empty click.
    fn end_band(&mut self, moved: bool, hits: &[PathBuf]) -> Vec<DndEffect> {
        let mut effects = self.end_effects();
        if moved {
            effects.push(DndEffect::Select(hits.to_vec()));
        } else {
            effects.push(DndEffect::EmptyClick);
        }
        self.local = Local::Idle;
        effects
    }
}

/// Whether a move from `origin` to `at` passes `threshold` cells.
const fn past(origin: Point, at: Point, threshold: u16) -> bool {
    origin.0.abs_diff(at.0) > threshold || origin.1.abs_diff(at.1) > threshold
}

/// The drag count of one payload.
fn count(payload: &Payload) -> u32 {
    u32::try_from(payload.len()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Dnd, DndEffect, DndEvent, Payload, PendingItem, PendingToggle, PressMods, Target};

    fn item(name: &str) -> PendingItem {
        PendingItem { path: format!("/t/{name}").into(), is_dir: false }
    }

    fn payload(names: &[&str]) -> Payload {
        Payload::new(names.iter().map(|name| item(name)).collect())
    }

    fn toggle(name: &str, selected: bool) -> PendingToggle {
        PendingToggle { path: format!("/t/{name}").into(), selected }
    }

    fn press(machine: &mut Dnd, names: &[&str], pending: Option<PendingToggle>) -> Vec<DndEffect> {
        machine.transition(
            DndEvent::PressEntry {
                payload: payload(names),
                pending,
                mods: PressMods { ctrl: true, shift: false, alt: false },
                at: (10, 10),
            },
            1,
        )
    }

    fn folder(name: &str) -> Target {
        Target::Folder { path: format!("/t/{name}").into(), trash: false }
    }

    #[test]
    fn a_press_replaces_the_previous_pending_toggle() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], Some(toggle("a", false)));
        let _ = press(&mut machine, &["b"], Some(toggle("b", true)));
        assert_eq!(machine.pending(), None, "the press clears the previous release");
        assert_eq!(machine.origin(), Some((10, 10)));
        let effects = machine.transition(DndEvent::Release((10, 10)), 1);
        assert!(effects.contains(&DndEffect::StatusClear));
        assert_eq!(machine.pending(), Some(&toggle("b", true)));
    }

    #[test]
    fn a_trip_drops_the_pending_toggle() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], Some(toggle("a", false)));
        let effects = machine.transition(DndEvent::Move((10, 12)), 1);
        assert!(effects.contains(&DndEffect::StatusDrag(1)));
        assert!(machine.is_tripped());
        let _ = machine.transition(DndEvent::Release((10, 12)), 1);
        assert_eq!(machine.pending(), None, "a tripped release never toggles");
    }

    #[test]
    fn a_release_past_the_threshold_does_not_click() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Move((10, 12)), 1);
        let effects = machine.transition(DndEvent::Release((10, 12)), 1);
        assert!(!effects.contains(&DndEffect::EmptyClick));
        assert!(effects.contains(&DndEffect::StatusClear));
        assert!(!machine.is_live());
    }

    #[test]
    fn a_band_commits_only_after_the_threshold() {
        let mut machine = Dnd::new();
        let _ = machine.transition(DndEvent::PressBackground((4, 4)), 1);
        let _ = machine.transition(DndEvent::Move((4, 5)), 1);
        assert!(machine.band_rect().is_none(), "one cell is not past a threshold of one");
        let _ = machine.transition(DndEvent::Move((4, 6)), 1);
        machine.set_band_hits(vec!["/t/a".into()]);
        let effects = machine.transition(DndEvent::Release((4, 6)), 1);
        assert_eq!(
            effects,
            vec![DndEffect::StatusClear, DndEffect::Freeze(false), DndEffect::Select(vec!["/t/a".into()])]
        );
    }

    #[test]
    fn a_band_release_without_movement_clears_the_selection() {
        let mut machine = Dnd::new();
        let _ = machine.transition(DndEvent::PressBackground((4, 4)), 1);
        let effects = machine.transition(DndEvent::Release((4, 4)), 1);
        assert!(effects.contains(&DndEffect::EmptyClick));
        assert!(!effects.iter().any(|effect| matches!(effect, DndEffect::Select(_))));
    }

    #[test]
    fn the_marquee_is_hidden_until_the_threshold_and_hides_after() {
        let mut machine = Dnd::new();
        let _ = machine.transition(DndEvent::PressBackground((9, 9)), 1);
        assert!(machine.band_rect().is_none(), "hidden at the press");
        let _ = machine.transition(DndEvent::Move((6, 4)), 1);
        assert_eq!(machine.band_rect(), Some((6, 4, 9, 9)), "visible with normalized corners");
        let _ = machine.transition(DndEvent::Release((6, 4)), 1);
        assert!(machine.band_rect().is_none(), "hidden after the release");
    }

    #[test]
    fn a_cancel_hides_the_marquee_too() {
        let mut machine = Dnd::new();
        let _ = machine.transition(DndEvent::PressBackground((9, 9)), 1);
        let _ = machine.transition(DndEvent::Move((1, 1)), 1);
        let _ = machine.transition(DndEvent::Cancel, 1);
        assert!(machine.band_rect().is_none());
        assert!(!machine.is_live());
    }

    #[test]
    fn only_a_directory_place_terminal_or_background_is_a_target() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Hover(Some(folder("dir"))), 1);
        assert_eq!(machine.hover(), None, "no hover is stored before the threshold");
        let _ = machine.transition(DndEvent::Move((10, 12)), 1);
        assert!(
            machine
                .transition(DndEvent::Hover(Some(folder("dir"))), 1)
                .contains(&DndEffect::Hover(Some(folder("dir"))))
        );
        assert_eq!(machine.hover(), Some(&folder("dir")));
        let _ = machine.transition(DndEvent::Hover(Some(Target::Terminal)), 1);
        assert_eq!(machine.hover(), Some(&Target::Terminal));
        let _ = machine.transition(DndEvent::Hover(None), 1);
        assert_eq!(machine.hover(), None);
    }

    #[test]
    fn a_payload_path_is_never_its_own_target() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a", "b"], None);
        let _ = machine.transition(DndEvent::Move((10, 12)), 1);
        let effects = machine.transition(DndEvent::Hover(Some(folder("a"))), 1);
        assert_eq!(effects, Vec::new(), "an armed folder is not its own target");
        assert_eq!(machine.hover(), None);
        let effects = machine.transition(DndEvent::Hover(Some(folder("c"))), 1);
        assert_eq!(effects, vec![DndEffect::Hover(Some(folder("c")))]);
    }

    #[test]
    fn an_accepted_offer_clears_the_gesture() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], Some(toggle("a", false)));
        let _ = machine.transition(DndEvent::Move((10, 12)), 1);
        let _ = machine.transition(DndEvent::Hover(Some(folder("dir"))), 1);
        let effects = machine.transition(DndEvent::OfferAccepted, 1);
        assert!(effects.contains(&DndEffect::Hover(None)));
        assert!(effects.contains(&DndEffect::Freeze(false)));
        assert!(!machine.is_live());
        assert_eq!(machine.payload(), None);
        assert_eq!(machine.pending(), None, "the terminal owns the pointer, so no toggle");
    }

    #[test]
    fn a_cancel_never_commits_the_toggle() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], Some(toggle("a", false)));
        let effects = machine.transition(DndEvent::Cancel, 1);
        assert!(effects.contains(&DndEffect::StatusClear));
        assert!(!machine.is_live());
        assert_eq!(machine.pending(), None);
    }

    #[test]
    fn a_lost_up_ends_the_press_and_still_commits_its_toggle() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], Some(toggle("a", false)));
        let effects = machine.transition(DndEvent::LostUp, 1);
        assert!(effects.contains(&DndEffect::StatusClear));
        assert_eq!(machine.pending(), Some(&toggle("a", false)));
        assert!(!machine.is_live());
    }

    #[test]
    fn a_press_freezes_the_window_and_the_end_unfreezes_it() {
        let mut machine = Dnd::new();
        assert!(press(&mut machine, &["a"], None).contains(&DndEffect::Freeze(true)));
        assert!(machine.transition(DndEvent::Release((10, 10)), 1).contains(&DndEffect::Freeze(false)));
        assert!(machine.transition(DndEvent::PressBackground((1, 1)), 1).contains(&DndEffect::Freeze(true)));
        assert!(machine.transition(DndEvent::Cancel, 1).contains(&DndEffect::Freeze(false)));
    }

    #[test]
    fn the_drag_count_is_the_payload_length() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a", "b", "c"], None);
        assert_eq!(
            machine.transition(DndEvent::Move((0, 40)), 1),
            vec![DndEffect::StatusDrag(3), DndEffect::Freeze(true)]
        );
    }

    #[test]
    fn an_idle_machine_ignores_every_ending() {
        let mut machine = Dnd::new();
        assert_eq!(machine.transition(DndEvent::Release((0, 0)), 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::Cancel, 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::LostUp, 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::OfferAccepted, 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::Move((1, 1)), 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::Hover(Some(Target::Terminal)), 1), Vec::new());
        assert!(machine.origin().is_none());
    }
}
