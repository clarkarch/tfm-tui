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
//! release, an accepted terminal offer, a lost button-up, a cancel, the
//! terminal's session frames (`Op`, `Landed`, `End`, `SendRequest`,
//! `TimerFired`, `Shutdown`, `SelfHover`, `SelfDrop`), and the incoming drop's
//! own events and fetch replies.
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
//! - A canceled end is immediate and never runs the epilogue; a `Cancel` also
//!   disarms an epilogue that is already armed.
//! - Only the epilogue reads the snapshot, and only it trashes a move or reports
//!   the sent count. A session that carried a self drop skips both, because the
//!   drop's target already handled the payload inside the app.
//! - `Shutdown` cancels the epilogue, clears the session, and is idempotent.
//! - A tripped release writes no terminal frame itself: it emits the payload,
//!   target, and copy flag so the runtime can route a local drop on a terminal
//!   without OSC 72 or a ctrl+drag that declined the offer.
//! - The incoming drop owns the pointer whenever it is live, and `Cancel` or
//!   `Shutdown` also clears it through its own leave and shutdown endings. The
//!   terminal's `End` feeds the same leave.
//! - The `alt` modifier is snapshotted at the press and survives the offer, so
//!   the self-drop of the session that press started copies instead of moving;
//!   a background press clears it.
//!
//! The band's covered paths are a projection the runtime refreshes with
//! [`Dnd::set_band_hits`] after each move, because only the runtime knows the
//! cell-to-entry mapping. That setter never changes the phase and emits no
//! effect.

use super::incoming::{self, Incoming};
use super::remote;
use crate::notify::Level;
use crate::panes::layout::PaneSide;
use crate::places::model::PlaceKey;
use std::path::{Path, PathBuf};

/// The epilogue delay that lets a self-drop answer a canceled terminal end.
pub(super) const END_EPILOGUE_MS: u64 = 700;

/// One archive member a payload carries: the archive file and the member's
/// inner path. The pair is explicit, so a drag never carries the archive alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSource {
    /// The archive file on the real filesystem.
    pub archive: PathBuf,
    /// The member path inside it.
    pub member: PathBuf,
}

/// One armed path of a gesture payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingItem {
    /// The absolute path, or the member URI for an archive member.
    pub path: PathBuf,
    /// Whether the path is a directory.
    pub is_dir: bool,
    /// The archive and member when this item is one of its members.
    pub member_of: Option<MemberSource>,
}

impl PendingItem {
    /// A real filesystem path.
    #[must_use]
    pub const fn real(path: PathBuf, is_dir: bool) -> Self {
        Self { path, is_dir, member_of: None }
    }

    /// One member of one archive; the path is its synthetic URI.
    #[must_use]
    pub fn member(archive: PathBuf, member: PathBuf, is_dir: bool) -> Self {
        let path = PathBuf::from(crate::fs::archive::scheme::format(&archive, &member));
        Self { path, is_dir, member_of: Some(MemberSource { archive, member }) }
    }

    /// Whether this item is an archive member.
    #[must_use]
    pub const fn is_member(&self) -> bool {
        self.member_of.is_some()
    }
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

    /// The real items in payload order, the same order an external URI list
    /// carries. Archive members are skipped, so serve requests index the same
    /// entries the terminal saw.
    pub fn served_items(&self) -> impl Iterator<Item = &PendingItem> {
        self.0.iter().filter(|item| !item.is_member())
    }

    /// The payload entry an external serve index names, skipping archive
    /// members exactly as the URI list does. An all-member payload still names
    /// its member so the serve refusal can answer it.
    #[must_use]
    pub fn served_item(&self, index: usize) -> Option<&PendingItem> {
        if self.0.iter().any(|item| !item.is_member()) { self.served_items().nth(index) } else { self.0.get(index) }
    }

    /// The armed paths, in payload order.
    #[must_use]
    pub fn paths(&self) -> Vec<PathBuf> {
        self.0.iter().map(|item| item.path.clone()).collect()
    }

    /// Whether every item is an archive member.
    #[must_use]
    pub fn all_members(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(PendingItem::is_member)
    }

    /// Whether any item is an archive member.
    #[must_use]
    pub fn any_member(&self) -> bool {
        self.0.iter().any(PendingItem::is_member)
    }

    /// The member paths of one archive, deduped, so they share one reader pass.
    #[must_use]
    pub fn member_groups(&self) -> std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<PathBuf>> {
        let mut groups: std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<PathBuf>> =
            std::collections::BTreeMap::new();
        for item in &self.0 {
            if let Some(source) = &item.member_of {
                groups.entry(source.archive.clone()).or_default().insert(source.member.clone());
            }
        }
        groups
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
    /// One tab chip: dropping a folder there navigates that tab to it.
    Tab {
        /// The pane that owns the chip.
        pane: PaneSide,
        /// The flat tab index in that pane.
        index: usize,
        /// The folder to open in that tab.
        path: PathBuf,
    },
}

impl Target {
    /// The destination path of a folder target.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Folder { path, .. } => Some(path),
            Self::Place { .. } | Self::Terminal | Self::Tab { .. } => None,
        }
    }

    /// Whether the target is a trash destination.
    #[must_use]
    pub const fn is_trash(&self) -> bool {
        matches!(self, Self::Folder { trash: true, .. } | Self::Place { trash: true, .. })
    }
}

/// The modifiers held at a press.
///
/// The runtime resolves a shift or alt press into a range selection before it
/// feeds the press, so the machine only reads `alt`: a self-drop of the session
/// that press started copies instead of moving.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each modifier is an independent gesture input")]
pub struct PressMods {
    /// Control: arm a deferred toggle.
    pub ctrl: bool,
    /// Shift was held; the runtime already extended the range.
    pub shift: bool,
    /// Alt was held: the portable range modifier, and a self-drop copies.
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
        /// The entry a plain release without movement focuses on its own,
        /// collapsing a multi-selection the press kept for the drag.
        collapse: Option<PathBuf>,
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
    /// the drop cell (or none) and that cell.
    SelfDrop {
        /// The resolved drop target.
        target: Option<Target>,
        /// The drop cell, for the ghost's last position.
        at: Option<Point>,
    },
    /// The drag moved over this window, resolving a target (or a gap).
    SelfHover {
        /// The resolved hover target.
        target: Option<Target>,
        /// The hover cell.
        at: Option<Point>,
    },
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
    /// One incoming-drop event.
    Incoming(incoming::Event),
    /// One remote-fetch event.
    Fetch(remote::Event),
}

/// Which side finished a self-drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropSource {
    /// A local pointer gesture: no OSC 72 session answered the offer.
    Local,
    /// An outgoing OSC 72 session answered by the terminal.
    Session,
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
    /// Paint the drag ghost at one cell and count, or hide it.
    Ghost(Option<(Point, u32)>),
    /// Replace the selection with the band's covered paths.
    Select(Vec<PathBuf>),
    /// Focus this entry alone, collapsing a multi-selection the press kept.
    Collapse(PathBuf),
    /// A background release without movement: clear the selection.
    EmptyClick,
    /// Write one byte-exact OSC frame.
    Write(Vec<u8>),
    /// Serve the payload entry at one zero-based index.
    Serve(u32),
    /// Route a finished self-drop to a target, or reject it when absent.
    SelfDrop {
        /// Whether the drop came from a local gesture or a terminal session.
        source: DropSource,
        /// The resolved drop target, if any.
        target: Option<Target>,
        /// The payload the gesture carried.
        payload: Payload,
        /// Whether the press asked for a copy instead of a move.
        copy: bool,
    },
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
    /// One incoming-drop effect.
    Incoming(incoming::Effect),
}

/// The session phase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Live {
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
        /// What a self-drop did, if one arrived.
        self_drop: SelfDrop,
    },
    /// The drag ended and the epilogue is armed.
    Ending {
        /// The session token.
        token: u64,
        /// The snapshot of the payload.
        payload: Payload,
        /// The announced operation.
        op: Op,
        /// What a self-drop did, if one arrived.
        self_drop: SelfDrop,
    },
}

/// What a self-drop did in one session.
///
/// The epilogue of a self drop is already handled inside the app, so it never
/// trashes the sources or reports them as sent; only an external drop does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SelfDrop {
    /// No self-drop arrived.
    #[default]
    None,
    /// A self-drop was rejected: nothing left the app.
    Rejected,
    /// A self-drop finished: its target already took the payload.
    Done,
}

/// The gesture state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Local {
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
        /// The entry a plain release collapses to, if the press kept a
        /// multi-selection for the drag.
        collapse: Option<PathBuf>,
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
    pub(super) local: Local,
    pub(super) live: Live,
    /// The incoming drop and its remote fetch.
    pub(super) incoming: Incoming,
    /// The rising session token.
    next_token: u64,
    /// The toggle the last release owed, readable after the transition.
    pub(super) committed: Option<PendingToggle>,
    /// Whether `alt` was held at the last entry press, so its self-drop copies.
    press_alt: bool,
}

impl Dnd {
    /// A machine with no gesture.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append one drag diagnostics line to the shared log.
    pub fn log(&self, text: &str) {
        crate::log::debug("dnd", text);
    }

    /// Whether any gesture owns the pointer.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        !matches!(self.local, Local::Idle)
    }

    /// Whether the local gesture or the session owns the pointer.
    #[must_use]
    pub const fn owns_pointer(&self) -> bool {
        self.is_live() || self.is_session_live() || self.incoming.is_live()
    }

    /// The incoming drop machine.
    #[must_use]
    pub const fn incoming(&self) -> &Incoming {
        &self.incoming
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

    /// Whether `alt` was held at the last entry press.
    #[must_use]
    pub const fn press_alt(&self) -> bool {
        self.press_alt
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
            DndEvent::PressEntry { payload, pending, collapse, mods, at } => {
                let mut effects = self.end_effects();
                self.committed = None;
                self.press_alt = mods.alt;
                self.local = Local::Pressed { payload, ctrl: mods.ctrl, origin: at, pending, collapse };
                effects.push(DndEffect::Freeze(true));
                effects
            }
            DndEvent::PressBackground(at) => {
                let mut effects = self.end_effects();
                self.committed = None;
                self.press_alt = false;
                self.local = Local::Band { origin: at, current: at, tripped: false, hits: Vec::new() };
                effects.push(DndEffect::Freeze(true));
                effects
            }
            DndEvent::Move(at) => self.moved(at, threshold),
            DndEvent::Hover(target) => self.hovered(target),
            DndEvent::Release(at) => self.released(at, threshold),
            DndEvent::Offer => self.offered(),
            DndEvent::Op(op) => self.operated(op),
            DndEvent::SelfDrop { target, at } => self.landed(target, at),
            DndEvent::SelfHover { target, at } => self.self_hovered(target, at),
            DndEvent::SendRequest(index) => self.serve(index),
            DndEvent::End { canceled } => {
                let mut effects = self.ended(canceled);
                // The terminal finished the drag, so any incoming drop it was
                // carrying ends with it instead of staying live forever.
                effects.extend(self.incoming.transition(incoming::Event::Leave).into_iter().map(DndEffect::Incoming));
                effects
            }
            DndEvent::TimerFired(token) => self.timer_fired(token),
            DndEvent::Shutdown => {
                let mut effects = self.shutdown();
                effects
                    .extend(self.incoming.transition(incoming::Event::Shutdown).into_iter().map(DndEffect::Incoming));
                effects
            }
            DndEvent::Cancel => {
                let mut effects = self.cancelled();
                effects.extend(self.incoming.transition(incoming::Event::Leave).into_iter().map(DndEffect::Incoming));
                effects
            }
            DndEvent::LostUp => self.lost_up(),
            DndEvent::Incoming(event) => self.incoming.transition(event).into_iter().map(DndEffect::Incoming).collect(),
            DndEvent::Fetch(event) => {
                self.incoming.transition(incoming::Event::Fetch(event)).into_iter().map(DndEffect::Incoming).collect()
            }
        }
    }

    /// The effects that return everything a live gesture touched to rest.
    pub(super) fn end_effects(&self) -> Vec<DndEffect> {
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
        if self.is_live() || self.session_payload().is_some() {
            effects.push(DndEffect::Ghost(None));
        }
        effects
    }

    fn offered(&mut self) -> Vec<DndEffect> {
        let Some(payload) = self.offered_payload() else {
            return Vec::new();
        };
        let mut effects = self.end_effects();
        // The ghost keeps the press cell after the gesture is cleared, so an
        // external drag paints at once instead of waiting for its first hover.
        let origin = self.origin();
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
        if let Some(at) = origin {
            effects.push(DndEffect::Ghost(Some((at, count))));
        }
        effects.push(DndEffect::StatusDrag(count));
        self.live = Live::Negotiating { token, payload };
        effects
    }

    /// End the gesture and every session with `t=E`, including an armed epilogue.
    ///
    /// An `Ending` session already got the terminal's end frame, so it is
    /// disarmed rather than answered with another cancel frame. Leaving it live
    /// would let its timer trash the sources after the user cancelled.
    fn cancelled(&mut self) -> Vec<DndEffect> {
        let mut effects = self.end_effects();
        self.committed = None;
        self.local = Local::Idle;
        if matches!(self.live, Live::Idle) {
            return effects;
        }
        effects.push(DndEffect::Hover(None));
        effects.push(DndEffect::StatusClear);
        if matches!(self.live, Live::Ending { .. }) {
            effects.push(DndEffect::CancelTimer);
        } else {
            effects.push(DndEffect::Write(crate::dnd::protocol::cancel_drag()));
        }
        self.live = Live::Idle;
        effects
    }
}

/// Whether a move from `origin` to `at` passes `threshold` cells.
pub(super) const fn past(origin: Point, at: Point, threshold: u16) -> bool {
    origin.0.abs_diff(at.0) > threshold || origin.1.abs_diff(at.1) > threshold
}

/// The drag count of one payload.
pub(super) fn count(payload: &Payload) -> u32 {
    u32::try_from(payload.len()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Dnd, DndEffect, DndEvent, DropSource, Op, Payload, PendingItem, PendingToggle, PressMods, Target};
    use std::path::PathBuf;

    fn item(name: &str) -> PendingItem {
        PendingItem::real(format!("/t/{name}").into(), false)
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
                collapse: None,
                pending,
                mods: PressMods { ctrl: true, shift: false, alt: false },
                at: (10, 10),
            },
            1,
        )
    }

    fn press_plain(machine: &mut Dnd, names: &[&str], pending: Option<PendingToggle>) -> Vec<DndEffect> {
        machine.transition(
            DndEvent::PressEntry {
                payload: payload(names),
                collapse: None,
                pending,
                mods: PressMods::default(),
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
    fn a_collapse_is_committed_on_a_release_but_not_on_a_trip() {
        let mut machine = Dnd::new();
        let _ = machine.transition(
            DndEvent::PressEntry {
                payload: payload(&["a", "b"]),
                pending: None,
                collapse: Some("/t/a".into()),
                mods: PressMods::default(),
                at: (1, 1),
            },
            1,
        );
        let released = machine.transition(DndEvent::Release((1, 1)), 1);
        assert!(released.contains(&DndEffect::Collapse("/t/a".into())));

        let mut machine = Dnd::new();
        let _ = machine.transition(
            DndEvent::PressEntry {
                payload: payload(&["a", "b"]),
                pending: None,
                collapse: Some("/t/a".into()),
                mods: PressMods::default(),
                at: (1, 1),
            },
            1,
        );
        let _ = machine.transition(DndEvent::Move((1, 5)), 1);
        let released = machine.transition(DndEvent::Release((1, 5)), 1);
        assert!(!released.contains(&DndEffect::Collapse("/t/a".into())));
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
    fn a_release_past_the_threshold_without_a_move_is_a_drag_not_a_click() {
        let mut machine = Dnd::new();
        let _ = machine.transition(
            DndEvent::PressEntry {
                payload: payload(&["a", "b"]),
                pending: Some(toggle("a", false)),
                collapse: Some("/t/a".into()),
                mods: PressMods::default(),
                at: (10, 10),
            },
            1,
        );
        let effects = machine.transition(DndEvent::Release((10, 20)), 1);
        assert!(!effects.contains(&DndEffect::Collapse("/t/a".into())), "a far release never collapses");
        assert_eq!(machine.pending(), None, "a far release never toggles");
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
            vec![
                DndEffect::StatusClear,
                DndEffect::Freeze(false),
                DndEffect::Ghost(None),
                DndEffect::Select(vec!["/t/a".into()])
            ]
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
    fn an_alt_press_is_snapshotted_and_a_background_press_clears_it() {
        let mut machine = Dnd::new();
        let _ = machine.transition(
            DndEvent::PressEntry {
                payload: payload(&["a"]),
                collapse: None,
                pending: None,
                mods: PressMods { ctrl: false, shift: false, alt: true },
                at: (1, 1),
            },
            1,
        );
        assert!(machine.press_alt(), "an alt press remembers the copy");
        let _ = machine.transition(DndEvent::PressBackground((2, 2)), 1);
        assert!(!machine.press_alt(), "a background press clears it");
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
    fn an_ending_session_is_not_live_but_still_serves_its_payload() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        let _ = machine.transition(DndEvent::End { canceled: false }, 1);
        assert!(!machine.is_session_live(), "the epilogue accepts no hover or drop");
        assert!(machine.session_payload().is_some(), "the snapshot stays for serve requests");
        assert!(machine.transition(DndEvent::SendRequest(0), 1).contains(&DndEffect::Serve(0)));
    }

    #[test]
    fn a_cancel_during_the_armed_epilogue_disarms_it() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        let _ = machine.transition(DndEvent::Op(Op::Move), 1);
        let _ = machine.transition(DndEvent::End { canceled: false }, 1);
        let effects = machine.transition(DndEvent::Cancel, 1);
        assert!(effects.contains(&DndEffect::CancelTimer), "the armed epilogue is disarmed");
        assert!(
            !effects.iter().any(|effect| matches!(effect, DndEffect::Write(_))),
            "the terminal already ended the drag, so no cancel frame is sent"
        );
        assert_eq!(machine.session_token(), None, "the session ends immediately");
        assert!(
            machine.transition(DndEvent::TimerFired(1), 1).is_empty(),
            "a late timer never trashes the sources after the cancel"
        );
    }

    #[test]
    fn a_self_drop_leaves_the_epilogue_nothing_to_trash_or_report() {
        for target in [Some(folder("dir")), None] {
            let mut machine = Dnd::new();
            let _ = press_plain(&mut machine, &["a"], None);
            let _ = machine.transition(DndEvent::Offer, 1);
            let _ = machine.transition(DndEvent::Op(Op::Move), 1);
            let _ = machine.transition(DndEvent::SelfDrop { target, at: Some((3, 4)) }, 1);
            let _ = machine.transition(DndEvent::End { canceled: false }, 1);
            let effects = machine.transition(DndEvent::TimerFired(1), 1);
            assert!(
                !effects.iter().any(|effect| matches!(effect, DndEffect::Trash(_))),
                "the self drop already routed the payload inside the app"
            );
            assert!(
                !effects.iter().any(|effect| matches!(effect, DndEffect::Notify { .. })),
                "a rejected drop sent nothing"
            );
            assert!(effects.contains(&DndEffect::StatusClear));
        }
    }

    #[test]
    fn a_later_operation_change_replaces_the_announced_op() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        let _ = machine.transition(DndEvent::Op(Op::Move), 1);
        let _ = machine.transition(DndEvent::Op(Op::Unannounced), 1);
        assert_eq!(machine.op(), Op::Move, "an op-less frame keeps the announced move");
        let _ = machine.transition(DndEvent::Op(Op::Copy), 1);
        assert_eq!(machine.op(), Op::Copy, "a later announced operation replaces the move");
        let _ = machine.transition(DndEvent::End { canceled: false }, 1);
        assert!(!machine.transition(DndEvent::TimerFired(1), 1).contains(&DndEffect::Trash(vec!["/t/a".into()])));
    }

    #[test]
    fn a_self_drop_from_negotiating_starts_the_drag() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Offer, 1);
        let effects = machine.transition(DndEvent::SelfDrop { target: Some(folder("dir")), at: Some((3, 4)) }, 1);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            DndEffect::SelfDrop { source: DropSource::Session, target: Some(target), .. } if *target == folder("dir")
        )));
    }

    #[test]
    fn a_self_drop_falls_back_to_the_last_hover_when_the_cell_resolves_nothing() {
        for at in [Some((5, 6)), None] {
            let mut machine = Dnd::new();
            let _ = press_plain(&mut machine, &["a"], None);
            let _ = machine.transition(DndEvent::Offer, 1);
            let _ = machine.transition(DndEvent::SelfHover { target: Some(folder("dir")), at: Some((3, 4)) }, 1);
            let effects = machine.transition(DndEvent::SelfDrop { target: None, at }, 1);
            assert!(
                effects.iter().any(|effect| matches!(
                    effect,
                    DndEffect::SelfDrop { source: DropSource::Session, target: Some(target), .. } if *target == folder("dir")
                )),
                "the stored hover names the identity even when the drop cell resolves nothing: {at:?}"
            );
        }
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
    fn an_accepted_offer_paints_the_ghost_at_the_press_cell() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let effects = machine.transition(DndEvent::Offer, 1);
        assert!(effects.contains(&DndEffect::Ghost(Some(((10, 10), 1)))));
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
    fn a_member_payload_keeps_its_explicit_pairs_and_groups_by_archive() {
        let payload = Payload::new(vec![
            PendingItem::member("/t/a.zip".into(), "one.txt".into(), false),
            PendingItem::member("/t/a.zip".into(), "two.txt".into(), false),
            PendingItem::member("/t/b.tar".into(), "deep/three.txt".into(), false),
            PendingItem::member("/t/a.zip".into(), "one.txt".into(), false),
        ]);
        assert!(payload.all_members());
        assert!(payload.any_member());
        let groups = payload.member_groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups.get(&PathBuf::from("/t/a.zip")).map(std::collections::BTreeSet::len), Some(2));
        assert_eq!(
            payload.items()[0].member_of,
            Some(super::MemberSource { archive: "/t/a.zip".into(), member: "one.txt".into() }),
            "the pair is explicit, never the archive alone"
        );
        assert!(payload.items()[0].path.starts_with("archive://"));
        assert!(!Payload::new(vec![PendingItem::real("/t/a".into(), false)]).all_members());
    }

    #[test]
    fn a_tripped_release_emits_its_payload_for_a_local_drop() {
        for alt in [false, true] {
            let mut machine = Dnd::new();
            let _ = machine.transition(
                DndEvent::PressEntry {
                    payload: payload(&["a"]),
                    collapse: None,
                    pending: None,
                    mods: PressMods { ctrl: false, shift: false, alt },
                    at: (10, 10),
                },
                1,
            );
            let _ = machine.transition(DndEvent::Move((10, 12)), 1);
            let _ = machine.transition(DndEvent::Hover(Some(folder("dir"))), 1);
            let effects = machine.transition(DndEvent::Release((10, 12)), 1);
            assert!(
                effects.iter().any(|effect| matches!(
                    effect,
                    DndEffect::SelfDrop {
                        source: DropSource::Local,
                        target: Some(target),
                        payload,
                        copy,
                    } if *target == folder("dir") && payload.len() == 1 && *copy == alt
                )),
                "the release carries the target, payload, and copy flag: alt={alt}"
            );
            assert!(!machine.is_live());
        }
    }

    #[test]
    fn a_release_over_a_gap_emits_no_local_drop() {
        let mut machine = Dnd::new();
        let _ = press_plain(&mut machine, &["a"], None);
        let _ = machine.transition(DndEvent::Move((10, 12)), 1);
        let effects = machine.transition(DndEvent::Release((10, 12)), 1);
        assert!(!effects.iter().any(|effect| matches!(effect, DndEffect::SelfDrop { .. })));
        assert!(!machine.is_live());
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
            vec![DndEffect::StatusDrag(3), DndEffect::Freeze(true), DndEffect::Ghost(Some(((0, 40), 3)))]
        );
    }

    #[test]
    fn an_end_clears_an_incoming_drop() {
        let mut machine = Dnd::new();
        let _ = machine.transition(DndEvent::Incoming(crate::dnd::incoming::Event::Enter { mime_index: Some(1) }), 1);
        assert!(machine.incoming().is_live());
        let effects = machine.transition(DndEvent::End { canceled: false }, 1);
        assert!(!machine.incoming().is_live(), "the end feeds the incoming leave");
        assert!(effects.is_empty(), "a hover leave writes no frame");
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
        assert_eq!(
            machine.transition(DndEvent::SelfHover { target: None, at: Some((1, 1)) }, 1),
            Vec::new(),
            "an idle machine ignores a self hover"
        );
        assert!(machine.origin().is_none());
    }
    #[test]
    fn a_mixed_member_payload_serves_the_real_items_in_uri_list_order() {
        let payload = Payload::new(vec![
            PendingItem::member("/t/a.zip".into(), "one.txt".into(), false),
            PendingItem::real("/t/x".into(), false),
            PendingItem::member("/t/a.zip".into(), "two.txt".into(), false),
            PendingItem::real("/t/y".into(), false),
        ]);
        assert_eq!(payload.served_item(0).map(|item| item.path.clone()), Some("/t/x".into()));
        assert_eq!(payload.served_item(1).map(|item| item.path.clone()), Some("/t/y".into()));
        assert_eq!(payload.served_item(2), None);
        let list = String::from_utf8(crate::dnd::protocol::uri_list(&payload)).expect("utf8");
        assert_eq!(list, "file:///t/x\r\nfile:///t/y\r\n");
    }
}
