//! The local pointer gesture: `Idle`, `Pressed`, `Tripped`, or `Band`, and the
//! outgoing OSC session behind it.
//!
//! ## Local states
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
//! ## Session states
//!
//! - `Idle`: no outgoing drag session.
//! - `Negotiating`: the terminal offered a drag and this machine answered with
//!   the frames, waiting for the terminal's accept, op, or end frame.
//! - `Dragging`: the terminal started the drag. The op, the hover, serve
//!   requests, and the self-drop all live here.
//! - `Ending`: the drag is over and the 700 ms epilogue is armed. The payload is
//!   snapshotted so a move cleanup cannot read a newer session.
//!
//! ## Events
//!
//! [`DndEvent`] is the whole input: a press, a move, a resolved hover, a
//! release, an accepted terminal offer, a lost button-up, a cancel, and the
//! terminal's session frames (`Op`, `Landed`, `End`, `SendRequest`,
//! `TimerFired`, `Shutdown`, `SelfHover`, `SelfDrop`).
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
//! - Accepting an offer clears the local gesture: the terminal owns the pointer then.
//! - An offer is accepted only from `Pressed` or `Tripped` with `ctrl == false`
//!   and an armed payload. A live session, a held control, or no payload
//!   declines.
//! - Every session is stamped with a rising token. A frame or timer for another
//!   token changes nothing.
//! - `End` for the live token replaces its epilogue timer instead of stacking one.
//! - A canceled end is immediate and never runs the epilogue.
//! - Only the epilogue reads the snapshot, and only it trashes a move or reports
//!   the sent count.
//! - `Shutdown` cancels the epilogue, clears the session, and is idempotent.
//!
//! The band's covered paths are a projection the runtime refreshes with
//! [`Dnd::set_band_hits`] after each move, because only the runtime knows the
//! cell-to-entry mapping. That setter never changes the phase and emits no
//! effect.

use crate::notify::Level;
use crate::places::model::PlaceKey;
use std::path::{Path, PathBuf};

/// The epilogue delay that lets a self-drop answer a canceled terminal end.
pub(super) const END_EPILOGUE_MS: u64 = 700;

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

/// The operation the terminal announced for the live drag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Op {
    /// No op frame arrived. The sources must survive.
    #[default]
    Unannounced,
    /// The terminal copies.
    Copy,
    /// The terminal moves, so the source cleanup trashes the payload.
    Move,
}

/// One event the runtime feeds the local gesture or the session.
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
    /// The terminal offered a drag at the pointer.
    Offer,
    /// The terminal announced the operation it will perform.
    Op(Op),
    /// The terminal dropped the drag back on this window, with the target under
    /// the drop cell (or none).
    SelfDrop(Option<Target>),
    /// The drag moved over this window, resolving a target (or a gap).
    SelfHover(Option<Target>),
    /// The terminal wants the data at one zero-based MIME index.
    SendRequest(u32),
    /// The terminal finished the drag.
    End {
        /// Whether the user canceled instead of dropping.
        canceled: bool,
    },
    /// A session token's epilogue timer came due.
    TimerFired(u64),
    /// The shell is shutting down.
    Shutdown,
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
    /// Write one byte-exact OSC frame.
    Write(Vec<u8>),
    /// Serve the payload entry at one zero-based index.
    Serve(u32),
    /// Route a finished self-drop to a target, or reject it when absent.
    SelfDrop(Option<Target>),
    /// Trash these source paths.
    Trash(Vec<PathBuf>),
    /// Push one toast.
    Notify {
        /// The toast level.
        level: Level,
        /// The toast title.
        title: String,
        /// The toast message.
        message: String,
    },
    /// Arm the epilogue timer for one token.
    ArmTimer {
        /// The session token the timer must match.
        token: u64,
        /// The delay.
        ms: u64,
    },
    /// Cancel the armed epilogue timer.
    CancelTimer,
}

/// The session phase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Live {
    /// No session.
    #[default]
    Idle,
    /// The offer was answered; the terminal has not started the drag yet.
    Negotiating {
        /// The session token.
        token: u64,
        /// The offered payload.
        payload: Payload,
    },
    /// The terminal owns the pointer.
    Dragging {
        /// The session token.
        token: u64,
        /// The offered payload.
        payload: Payload,
        /// The announced operation.
        op: Op,
        /// The hover target under the drag.
        hover: Option<Target>,
        /// Whether a self-drop already finished.
        self_done: bool,
    },
    /// The drag ended and the epilogue is armed.
    Ending {
        /// The session token.
        token: u64,
        /// The snapshot of the payload.
        payload: Payload,
        /// The announced operation.
        op: Op,
        /// Whether a self-drop already finished.
        self_done: bool,
    },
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

/// The one owner of the local gesture and the outgoing session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dnd {
    local: Local,
    live: Live,
    /// The rising session token.
    next_token: u64,
    /// The injected log path; `None` resolves the environment default.
    log_path: Option<PathBuf>,
    /// The toggle the last release owed, readable after the transition.
    committed: Option<PendingToggle>,
}

impl Dnd {
    /// A machine with no gesture.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The same machine with an injected log file.
    #[must_use]
    pub fn with_log_path(mut self, path: PathBuf) -> Self {
        self.log_path = Some(path);
        self
    }

    /// Append one diagnostics line.
    pub fn log(&self, text: &str) {
        match &self.log_path {
            Some(path) => crate::dnd::log::write(path, text),
            None => crate::dnd::log::write(&crate::dnd::log::path(), text),
        }
    }

    /// Whether any gesture owns the pointer.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        !matches!(self.local, Local::Idle)
    }

    /// Whether the local gesture or the session owns the pointer.
    #[must_use]
    pub const fn owns_pointer(&self) -> bool {
        self.is_live() || self.is_session_live()
    }

    /// Whether a session is negotiating or dragging.
    #[must_use]
    pub const fn is_session_live(&self) -> bool {
        matches!(self.live, Live::Negotiating { .. } | Live::Dragging { .. })
    }

    /// Why a terminal offer would be declined, or `None` when it is accepted.
    ///
    /// The runtime checks the open menus and dialogs itself; this covers every
    /// state fact the machine owns.
    #[must_use]
    pub fn offer_refusal(&self) -> Option<&'static str> {
        if !matches!(self.live, Live::Idle) {
            return Some("session live");
        }
        match &self.local {
            Local::Pressed { payload, ctrl, .. } | Local::Tripped { payload, ctrl, .. } => {
                if *ctrl {
                    Some("ctrl held")
                } else if payload.is_empty() {
                    Some("no payload")
                } else {
                    None
                }
            }
            Local::Idle | Local::Band { .. } => Some("no press"),
        }
    }

    /// Whether a terminal offer would be accepted.
    #[must_use]
    pub fn can_accept_offer(&self) -> bool {
        self.offer_refusal().is_none()
    }

    /// The session payload, while a session holds one.
    #[must_use]
    pub fn session_payload(&self) -> Option<&Payload> {
        match &self.live {
            Live::Negotiating { payload, .. } | Live::Dragging { payload, .. } | Live::Ending { payload, .. } => {
                Some(payload)
            }
            Live::Idle => None,
        }
    }

    /// The live session token.
    #[must_use]
    pub const fn session_token(&self) -> Option<u64> {
        match &self.live {
            Live::Negotiating { token, .. } | Live::Dragging { token, .. } | Live::Ending { token, .. } => Some(*token),
            Live::Idle => None,
        }
    }

    /// The announced operation.
    #[must_use]
    pub const fn op(&self) -> Op {
        match &self.live {
            Live::Dragging { op, .. } | Live::Ending { op, .. } => *op,
            Live::Idle | Live::Negotiating { .. } => Op::Unannounced,
        }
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
            DndEvent::Offer => self.offered(),
            DndEvent::Op(op) => self.operated(op),
            DndEvent::SelfDrop(target) => self.landed(target),
            DndEvent::SelfHover(target) => self.self_hovered(target),
            DndEvent::SendRequest(index) => self.serve(index),
            DndEvent::End { canceled } => self.ended(canceled),
            DndEvent::TimerFired(token) => self.timer_fired(token),
            DndEvent::Shutdown => self.shutdown(),
            DndEvent::Cancel => self.cancelled(),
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

    /// The offered payload when an offer would be accepted, cloned for the session.
    fn offered_payload(&self) -> Option<Payload> {
        if !matches!(self.live, Live::Idle) {
            return None;
        }
        match &self.local {
            Local::Pressed { payload, ctrl: false, .. } | Local::Tripped { payload, ctrl: false, .. } => {
                (!payload.is_empty()).then(|| payload.clone())
            }
            Local::Idle
            | Local::Pressed { ctrl: true, .. }
            | Local::Tripped { ctrl: true, .. }
            | Local::Band { .. } => None,
        }
    }

    /// Accept a terminal offer: clear the gesture, present the data, and start.
    ///
    /// The frames go out in the protocol's fixed order: agree, the chunked
    /// present, the badge, then start.
    fn offered(&mut self) -> Vec<DndEffect> {
        let Some(payload) = self.offered_payload() else {
            return Vec::new();
        };
        let mut effects = self.end_effects();
        self.committed = None;
        self.local = Local::Idle;
        self.next_token = self.next_token.wrapping_add(1);
        let token = self.next_token;
        let count = count(&payload);
        let uri_list = crate::dnd::protocol::uri_list(&payload);
        effects.push(DndEffect::Write(crate::dnd::protocol::agree_drag()));
        effects.extend(crate::dnd::protocol::present(&uri_list).into_iter().map(DndEffect::Write));
        effects.push(DndEffect::Write(crate::dnd::protocol::badge(payload.len())));
        effects.push(DndEffect::Write(crate::dnd::protocol::start_drag()));
        effects.push(DndEffect::StatusDrag(count));
        self.live = Live::Negotiating { token, payload };
        effects
    }

    /// Promote a negotiating session once the terminal starts drag traffic.
    fn dragging(&mut self) {
        if let Live::Negotiating { token, payload } = &self.live {
            self.live = Live::Dragging {
                token: *token,
                payload: payload.clone(),
                op: Op::Unannounced,
                hover: None,
                self_done: false,
            };
        }
    }

    /// Record the announced operation, starting the drag if it was only offered.
    fn operated(&mut self, op: Op) -> Vec<DndEffect> {
        self.dragging();
        if let Live::Dragging { op: slot, .. } = &mut self.live {
            *slot = op;
        }
        Vec::new()
    }

    /// Track the self-drop hover under the drag.
    fn self_hovered(&mut self, target: Option<Target>) -> Vec<DndEffect> {
        self.dragging();
        let Live::Dragging { payload, hover, .. } = &mut self.live else {
            return Vec::new();
        };
        let target = target.filter(|target| target.path().is_none_or(|path| !payload.contains(path)));
        if *hover == target {
            return Vec::new();
        }
        hover.clone_from(&target);
        vec![DndEffect::Hover(target)]
    }

    /// Finish a self-drop on the current hover, or reject it.
    fn landed(&mut self, target: Option<Target>) -> Vec<DndEffect> {
        self.dragging();
        let Live::Dragging { payload, hover, self_done, .. } = &mut self.live else {
            return Vec::new();
        };
        let stored = hover.clone();
        *hover = None;
        let target = target.or(stored).filter(|target| target.path().is_none_or(|path| !payload.contains(path)));
        *self_done = target.is_some();
        vec![DndEffect::Hover(None), DndEffect::SelfDrop(target)]
    }

    /// Ask the runtime to serve one payload entry.
    fn serve(&mut self, index: u32) -> Vec<DndEffect> {
        match self.live {
            Live::Negotiating { .. } | Live::Dragging { .. } | Live::Ending { .. } => vec![DndEffect::Serve(index)],
            Live::Idle => Vec::new(),
        }
    }

    /// Handle the terminal's end frame.
    fn ended(&mut self, canceled: bool) -> Vec<DndEffect> {
        let (token, payload, op, self_done) = match &self.live {
            Live::Negotiating { token, payload } => (*token, payload.clone(), Op::Unannounced, false),
            Live::Dragging { token, payload, op, self_done, .. } | Live::Ending { token, payload, op, self_done } => {
                (*token, payload.clone(), *op, *self_done)
            }
            Live::Idle => return Vec::new(),
        };
        let was_ending = matches!(self.live, Live::Ending { .. });
        let mut effects = vec![DndEffect::Hover(None), DndEffect::StatusClear];
        if canceled {
            self.live = Live::Idle;
            if was_ending {
                effects.push(DndEffect::CancelTimer);
            }
            if !self_done {
                effects.push(DndEffect::Notify {
                    level: Level::Info,
                    title: "Drag".to_owned(),
                    message: "drag cancelled".to_owned(),
                });
            }
        } else {
            self.live = Live::Ending { token, payload, op, self_done };
            effects.push(DndEffect::CancelTimer);
            effects.push(DndEffect::ArmTimer { token, ms: END_EPILOGUE_MS });
        }
        effects
    }

    /// Run the epilogue for one token: trash a move, else report the send.
    fn timer_fired(&mut self, token: u64) -> Vec<DndEffect> {
        let Live::Ending { token: live, payload, op, .. } = &self.live else {
            return Vec::new();
        };
        if *live != token {
            return Vec::new();
        }
        let op = *op;
        let paths = payload.paths();
        let mut effects = vec![DndEffect::CancelTimer];
        match op {
            Op::Move => effects.push(DndEffect::Trash(paths)),
            Op::Copy | Op::Unannounced => effects.push(DndEffect::Notify {
                level: Level::Success,
                title: "Drag & drop".to_owned(),
                message: format!("Sent {}", item_count(paths.len())),
            }),
        }
        effects.push(DndEffect::StatusClear);
        self.live = Live::Idle;
        effects
    }

    /// Stop everything for a quit.
    fn shutdown(&mut self) -> Vec<DndEffect> {
        let session = !matches!(self.live, Live::Idle);
        let local = self.is_live();
        if !session && !local {
            return Vec::new();
        }
        let mut effects = self.end_effects();
        self.committed = None;
        self.local = Local::Idle;
        self.live = Live::Idle;
        effects.push(DndEffect::Hover(None));
        effects.push(DndEffect::StatusClear);
        effects.push(DndEffect::CancelTimer);
        effects
    }

    /// End the gesture, and cancel a negotiating or dragging session with `t=E`.
    fn cancelled(&mut self) -> Vec<DndEffect> {
        let mut effects = self.end_effects();
        self.committed = None;
        self.local = Local::Idle;
        if self.is_session_live() {
            effects.push(DndEffect::Hover(None));
            effects.push(DndEffect::StatusClear);
            effects.push(DndEffect::Write(crate::dnd::protocol::cancel_drag()));
            self.live = Live::Idle;
        }
        effects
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

/// One `"N item(s)"` label.
fn item_count(items: usize) -> String {
    if items == 1 { "1 item".to_owned() } else { format!("{items} items") }
}

#[cfg(test)]
mod tests {
    use super::{Dnd, DndEffect, DndEvent, Op, Payload, PendingItem, PendingToggle, PressMods, Target};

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

    fn press_plain(machine: &mut Dnd, names: &[&str], pending: Option<PendingToggle>) -> Vec<DndEffect> {
        machine.transition(
            DndEvent::PressEntry { payload: payload(names), pending, mods: PressMods::default(), at: (10, 10) },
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
        let _ = press_plain(&mut machine, &["a"], Some(toggle("a", false)));
        let _ = machine.transition(DndEvent::Move((10, 12)), 1);
        let _ = machine.transition(DndEvent::Hover(Some(folder("dir"))), 1);
        let effects = machine.transition(DndEvent::Offer, 1);
        assert!(effects.contains(&DndEffect::Hover(None)));
        assert!(effects.contains(&DndEffect::Freeze(false)));
        assert!(!machine.is_live());
        assert_eq!(machine.payload(), None);
        assert_eq!(machine.pending(), None, "the terminal owns the pointer, so no toggle");
        assert!(machine.is_session_live());
        let writes: Vec<&Vec<u8>> = effects
            .iter()
            .filter_map(|effect| if let DndEffect::Write(frame) = effect { Some(frame) } else { None })
            .collect();
        assert_eq!(writes.len(), 5, "agree, present data, present EOF, badge, and start");
        assert_eq!(writes.first().map(|frame| frame.as_slice()), Some(&b"\x1b]72;t=o:o=3;text/uri-list\x1b\\"[..]));
        assert_eq!(writes.last().map(|frame| frame.as_slice()), Some(&b"\x1b]72;t=P:x=-1\x1b\\"[..]));
    }

    #[test]
    fn an_op_promotes_a_negotiating_offer_to_dragging() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        assert!(machine.is_session_live());
        let _ = machine.transition(DndEvent::Op(Op::Move), 1);
        assert_eq!(machine.op(), Op::Move);
        let _ = machine.transition(DndEvent::End { canceled: false }, 1);
        assert!(machine.transition(DndEvent::TimerFired(1), 1).contains(&DndEffect::Trash(vec!["/t/a".into()])));
    }

    #[test]
    fn a_self_drop_from_negotiating_starts_the_drag() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        let effects = machine.transition(DndEvent::SelfDrop(Some(folder("dir"))), 1);
        assert!(effects.contains(&DndEffect::SelfDrop(Some(folder("dir")))));
    }

    #[test]
    fn an_offer_from_a_ctrl_press_is_refused() {
        let mut machine = Dnd::new();
        let _ = press(&mut machine, &["a"], None);
        assert_eq!(machine.offer_refusal(), Some("ctrl held"));
        assert_eq!(machine.transition(DndEvent::Offer, 1), Vec::new());
        assert!(!machine.is_session_live());
    }

    #[test]
    fn an_offer_without_a_press_or_payload_is_refused() {
        let mut machine = Dnd::new();
        assert_eq!(machine.offer_refusal(), Some("no press"));
        let _ = machine.transition(DndEvent::PressBackground((1, 1)), 1);
        assert_eq!(machine.offer_refusal(), Some("no press"));
        let _ = press_plain(&mut machine, &[], None);
        assert_eq!(machine.offer_refusal(), Some("no payload"));
    }

    #[test]
    fn a_session_token_refuses_every_later_offer() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        assert_eq!(machine.offer_refusal(), Some("session live"));
        let _ = press_plain(&mut machine, &["b"], None);
        assert_eq!(machine.transition(DndEvent::Offer, 1), Vec::new());
        assert_eq!(machine.session_token(), Some(1));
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
        assert_eq!(machine.transition(DndEvent::Offer, 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::Move((1, 1)), 1), Vec::new());
        assert_eq!(machine.transition(DndEvent::Hover(Some(Target::Terminal)), 1), Vec::new());
        assert!(machine.origin().is_none());
    }
}
