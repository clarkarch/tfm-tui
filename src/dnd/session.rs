//! The outgoing OSC 72 session transitions behind `Dnd::transition`.
//!
//! `Live`, `Op`, and the shared readers stay in `state.rs`; this module owns
//! the offer, the announced operation, the self hover and drop, serving, the
//! tokenized end epilogue, and the shutdown.

use super::state::{
    Dnd, DndEffect, DropSource, END_EPILOGUE_MS, Live, Local, Op, Payload, Point, SelfDrop, Target, count,
};
use crate::notify::Level;
use crate::notify::text::items;

impl Dnd {
    /// The frames go out in the protocol's fixed order: agree, the chunked
    /// present, the badge, then start.
    /// The offered payload when an offer would be accepted, cloned for the session.
    pub(super) fn offered_payload(&self) -> Option<Payload> {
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
    /// Promote a negotiating session once the terminal starts drag traffic.
    pub(super) fn dragging(&mut self) {
        if let Live::Negotiating { token, payload } = &self.live {
            self.live = Live::Dragging {
                token: *token,
                payload: payload.clone(),
                op: Op::Unannounced,
                hover: None,
                self_drop: SelfDrop::None,
            };
        }
    }
    /// Record the announced operation, starting the drag if it was only offered.
    ///
    /// The first specific op wins: a later frame never turns a move back into
    /// `Unannounced` or another op, or the epilogue would skip or misdo the
    /// source cleanup.
    pub(super) fn operated(&mut self, op: Op) -> Vec<DndEffect> {
        self.dragging();
        if let Live::Dragging { op: slot, .. } = &mut self.live
            && *slot == Op::Unannounced
            && op != Op::Unannounced
        {
            *slot = op;
        }
        Vec::new()
    }
    /// Track the self-drop hover under the drag.
    pub(super) fn self_hovered(&mut self, target: Option<Target>, at: Option<Point>) -> Vec<DndEffect> {
        self.dragging();
        let Live::Dragging { payload, hover, .. } = &mut self.live else {
            return Vec::new();
        };
        let target = target.filter(|target| target.path().is_none_or(|path| !payload.contains(path)));
        let count = count(payload);
        let mut effects = Vec::new();
        if let Some(at) = at {
            effects.push(DndEffect::Ghost(Some((at, count))));
        }
        if *hover == target {
            return effects;
        }
        hover.clone_from(&target);
        effects.push(DndEffect::Hover(target));
        effects
    }
    /// Finish a self-drop on the current hover, or reject it.
    ///
    /// The stored hover is the fallback even when the drop frame carried a
    /// cell: the cell may resolve to nothing (a rebuilt sidebar, a stale
    /// coordinate) while the hover still names the identity the user chose.
    pub(super) fn landed(&mut self, target: Option<Target>, _at: Option<Point>) -> Vec<DndEffect> {
        self.dragging();
        let copy = self.press_alt();
        let Live::Dragging { payload, hover, self_drop, .. } = &mut self.live else {
            return Vec::new();
        };
        let stored = hover.clone();
        *hover = None;
        let target = target.or(stored).filter(|target| target.path().is_none_or(|path| !payload.contains(path)));
        *self_drop = if target.is_some() { SelfDrop::Done } else { SelfDrop::Rejected };
        let payload = payload.clone();
        vec![
            DndEffect::Hover(None),
            DndEffect::Ghost(None),
            DndEffect::SelfDrop { source: DropSource::Session, target, payload, copy },
        ]
    }
    /// Ask the runtime to serve one payload entry.
    pub(super) fn serve(&mut self, index: u32) -> Vec<DndEffect> {
        match self.live {
            Live::Negotiating { .. } | Live::Dragging { .. } | Live::Ending { .. } => vec![DndEffect::Serve(index)],
            Live::Idle => Vec::new(),
        }
    }
    /// Handle the terminal's end frame.
    pub(super) fn ended(&mut self, canceled: bool) -> Vec<DndEffect> {
        let (token, payload, op, self_drop) = match &self.live {
            Live::Negotiating { token, payload } => (*token, payload.clone(), Op::Unannounced, SelfDrop::None),
            Live::Dragging { token, payload, op, self_drop, .. } | Live::Ending { token, payload, op, self_drop } => {
                (*token, payload.clone(), *op, *self_drop)
            }
            Live::Idle => return Vec::new(),
        };
        let was_ending = matches!(self.live, Live::Ending { .. });
        let mut effects = vec![DndEffect::Hover(None), DndEffect::Ghost(None), DndEffect::StatusClear];
        if canceled {
            self.live = Live::Idle;
            if was_ending {
                effects.push(DndEffect::CancelTimer);
            }
            if self_drop != SelfDrop::Done {
                effects.push(DndEffect::Notify {
                    level: Level::Info,
                    title: String::new(),
                    message: "Drag cancelled.".to_owned(),
                });
            }
        } else {
            self.live = Live::Ending { token, payload, op, self_drop };
            effects.push(DndEffect::CancelTimer);
            effects.push(DndEffect::ArmTimer { token, ms: END_EPILOGUE_MS });
        }
        effects
    }
    /// Run the epilogue for one token: trash a move, else report the send.
    pub(super) fn timer_fired(&mut self, token: u64) -> Vec<DndEffect> {
        let Live::Ending { token: live, payload, op, self_drop } = &self.live else {
            return Vec::new();
        };
        if *live != token {
            return Vec::new();
        }
        let op = *op;
        let self_drop = *self_drop;
        let paths = payload.paths();
        let mut effects = vec![DndEffect::CancelTimer, DndEffect::Ghost(None)];
        if self_drop == SelfDrop::None {
            match op {
                Op::Move => effects.push(DndEffect::Trash(paths)),
                Op::Copy | Op::Unannounced => effects.push(DndEffect::Notify {
                    level: Level::Success,
                    title: String::new(),
                    message: format!("Sent {}.", items(paths.len())),
                }),
            }
        }
        effects.push(DndEffect::StatusClear);
        self.live = Live::Idle;
        effects
    }
    /// Stop everything for a quit.
    pub(super) fn shutdown(&mut self) -> Vec<DndEffect> {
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
}
