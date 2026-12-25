//! Kitty's drag-and-drop escape protocol (OSC 72).
//!
//! The protocol lives in three machines, each a private tagged enum with one
//! owner and one transition method (`.docs/plans/drag-and-drop-plan.md` 6):
//!
//! - the **local gesture**, `Idle`, `Pressed`, `Tripped`, or `Band`;
//! - the **outgoing session**, `Negotiating`, `Dragging`, or `Ending`;
//! - the **incoming drop**, `Idle`, `Negotiating`, `Receiving`, or `Fetching`,
//!   and inside `Fetching` the **remote fetch**, `Idle`, `Entries`, or
//!   `Children`.
//!
//! Every event is listed in the plan's state sections; the runtime adapter is
//! their only caller. The incoming drop and the remote fetch are pure: they
//! return frames to write and staging effects, and touch no filesystem.
//!
//! ## Invariants
//!
//! - One press replaces the whole local state, so a stale pending toggle cannot
//!   outlive it.
//! - Only `Pressed` carries a pending toggle; a band never does.
//! - `Tripped` keeps a hover target that is not in the payload and is a
//!   directory, the trash view, the terminal, or the pane background.
//! - A release from `Pressed` commits the toggle; a canceled or tripped gesture
//!   never does.
//! - A band exists only from a background press and commits only past the
//!   threshold.
//! - Accepting an offer clears the local gesture: the terminal owns the pointer
//!   from then on.
//! - Every timer carries the session or fetch token; a stale timer changes
//!   nothing.
//! - `Live::Ending` holds the payload and the announced op after `Live` stops
//!   accepting hovers, so the epilogue can still trash the sources.
//! - Only one incoming drop and one remote fetch may be non-idle, ever.
//! - The incoming assembly and the remote walk are bounded: a payload, a
//!   request, an entry count, and a staged byte total all have ceilings, and
//!   passing one cancels instead of growing.
//! - The staging directory is removed on finish, error, leave, abort, and
//!   shutdown; a batch that copies out of staging keeps it until the last of its
//!   jobs settles.
//! - Nothing in `incoming` holds a raw path that a far machine chose without
//!   basename and separator validation.
//! - A refused enter or ready writes its reject frame; a dropped one does
//!   nothing, so the terminal's own retries cannot reset a live drop.

pub mod incoming;
mod local;
pub mod machine_id;
pub mod protocol;
pub mod remote;
mod session;
mod state;

pub use incoming::{Effect as IncomingEffect, Event as IncomingEvent, Incoming};
pub use remote::{Effect as FetchEffect, Event as FetchEvent, Fetch};
pub use state::{
    BandRect, Dnd, DndEffect, DndEvent, DropSource, MemberSource, Op, Payload, PendingItem, PendingToggle, Point,
    PressMods, Target,
};
