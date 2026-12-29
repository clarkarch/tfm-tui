//! The incoming drop handshake: agree, request `text/uri-list`, reassemble, and
//! hand the drop to either the local decoder or the remote fetch.
//!
//! ## States
//!
//! - `Idle`: no drop.
//! - `Negotiating`: the terminal moved a drag into the window and the client
//!   agreed. Only the `text/uri-list` index is held. A hover never requests
//!   data; the terminal rejects a request before the drop with `EPERM`.
//! - `Receiving`: the drop landed and the data request is out. Chunks accumulate
//!   and the remote marker is sticky once seen.
//! - `Fetching`: the payload was a URI list of the far machine's files, and the
//!   [`super::remote::Fetch`] stages them before the handshake ends.
//!
//! ## Events
//!
//! [`Event`] is `Enter`, `Hover`, `Landed`, `Data`, `Continue`, `Report`,
//! `Leave`, `Fetch`, or `Shutdown`.
//!
//! ## Invariants
//!
//! - [`Incoming::transition`] is the only mutator; every field stays private.
//! - One drop at a time: `Enter` is the hover entry. While the drag only
//!   hovers it is answered with agree or reject, so the terminal keeps showing
//!   the drop as accepted; once the drop has landed (`Receiving` or
//!   `Fetching`) a repeated enter changes nothing. Only `Landed` (`t=M`)
//!   requests the data.
//! - A refusal for a missing `text/uri-list` writes the reject frame.
//! - A chunk is matched to the receiving index; another index is ignored, and a
//!   keyless `Continue` is accepted there too.
//! - Only an empty chunk with `more == false` ends the reception.
//! - The drop ends through exactly one of: a local payload, a staged remote
//!   fetch, a report, a leave, or a shutdown. Every ending lands in `Idle`.
//! - A report clears the drop so the next enter is accepted again.
//! - The finish frame is written when the data is ours: at once for a decoded
//!   local payload, and only after the last remote byte is staged.
//! - A fetch is aborted on leave and on shutdown, and its staging is cancelled.
//! - The assembled payload is bounded by [`PAYLOAD_MAX`] bytes and
//!   [`CHUNKS_MAX`] chunks. An overflow cancels the drop instead of growing the
//!   assembly without limit.

use super::protocol;
use super::remote;
use std::path::PathBuf;

/// The assembled payload ceiling: a URI list, not file content, so 64 MiB is
/// already hundreds of thousands of paths.
pub const PAYLOAD_MAX: usize = 64 * 1024 * 1024;

/// The chunk ceiling for one reception, so a flood of tiny frames cannot grow
/// the chunk vector without bound.
pub const CHUNKS_MAX: usize = 65_536;

/// One effect the runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Write one frame: an agreement, a request, a finish, or a cancel.
    Write(Vec<u8>),
    /// The handshake is over; land what [`Self::Drop`] or [`Self::Staged`] gave.
    Finish,
    /// Cancel the drop and tear the staging down silently.
    Cancel,
    /// Show a terminal report as a toast.
    ReportToast(String),
    /// Land these decoded local paths.
    Drop(Vec<PathBuf>),
    /// Land whatever the runtime staged, into the landing snapshot taken when
    /// the drop was accepted.
    Staged(Option<PathBuf>),
    /// Apply one fetch effect.
    Fetch(remote::Effect),
}

/// One event the runtime feeds the incoming machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A drag moved into the window (`t=m`); the payload is the resolved index
    /// of `text/uri-list` in the offered MIME list, when it offered one.
    Enter {
        /// The one-based index of `text/uri-list`, if the list had it.
        mime_index: Option<u32>,
    },
    /// A later hover (`t=m`) while the drag stays in the window.
    Hover {
        /// The one-based index, when this frame repeated the MIME list.
        mime_index: Option<u32>,
    },
    /// The drop landed (`t=M`) with the same resolved index. Only now may the
    /// data be requested.
    Landed {
        /// The one-based index of `text/uri-list` in the drop's MIME list.
        mime_index: Option<u32>,
        /// The landing directory at accept time, so a remote fetch that the
        /// user navigates away from still lands where the drop was accepted.
        landing: Option<PathBuf>,
    },
    /// One data chunk carrying its MIME index.
    Data {
        /// The `x` key of the frame.
        mime_index: Option<u32>,
        /// Whether the frame carried `X=1`, the remote marker.
        remote: bool,
        /// Whether more chunks follow.
        more: bool,
        /// The decoded bytes.
        bytes: Vec<u8>,
    },
    /// One keyless continuation chunk.
    Continue {
        /// Whether the frame carried `X=1`, the remote marker.
        remote: bool,
        /// Whether more chunks follow.
        more: bool,
        /// The decoded bytes.
        bytes: Vec<u8>,
    },
    /// A terminal error report, terminal for the drop.
    Report {
        /// The `POSIX` error name.
        errno: String,
        /// The optional description.
        description: String,
    },
    /// The drag left the window.
    Leave,
    /// One fetch event for the remote walk.
    Fetch(remote::Event),
    /// The shell is quitting.
    Shutdown,
}

/// The incoming drop phase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum State {
    /// No drop.
    #[default]
    Idle,
    /// The drag is over the window and the client agreed.
    Negotiating {
        /// The one-based `text/uri-list` index.
        mime_index: u32,
    },
    /// The drop is landing and its payload is being received.
    Receiving {
        /// The one-based `text/uri-list` index.
        mime_index: u32,
        /// Whether the terminal marked the drop as a far machine's.
        remote: bool,
        /// The chunks received so far.
        chunks: Vec<Vec<u8>>,
        /// The decoded bytes received so far.
        received: usize,
        /// The landing directory at accept time.
        landing: Option<PathBuf>,
    },
    /// The payload named remote files and they are being staged.
    Fetching {
        /// The walk that stages them.
        fetch: remote::Fetch,
        /// The landing directory at accept time.
        landing: Option<PathBuf>,
    },
}

/// The one owner of the incoming drop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Incoming {
    state: State,
}

impl Incoming {
    /// A machine with no drop.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a drop owns the handshake.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Whether the drop is only hovering.
    #[must_use]
    pub const fn state_negotiating(&self) -> bool {
        matches!(self.state, State::Negotiating { .. })
    }

    /// Whether a remote fetch is staging the payload.
    #[must_use]
    pub const fn is_fetching(&self) -> bool {
        matches!(self.state, State::Fetching { .. })
    }

    /// Apply one event and return its effects.
    pub fn transition(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Enter { mime_index } => self.hover(mime_index),
            Event::Hover { mime_index } => self.hovered(mime_index),
            Event::Landed { mime_index, landing } => self.landed(mime_index, landing),
            Event::Data { mime_index, remote, more, bytes } => self.received(mime_index, remote, more, bytes),
            Event::Continue { remote, more, bytes } => self.chunk(remote, more, bytes),
            Event::Report { errno, description } => self.reported(&errno, &description),
            Event::Leave => self.left(),
            Event::Fetch(event) => self.fetch(event),
            Event::Shutdown => self.shutdown(),
        }
    }

    /// Agree to a hover, or refuse one without `text/uri-list`.
    ///
    /// A hover while the drag is already negotiating agrees again, so the
    /// terminal keeps showing the drop as accepted, and adopts a repeated MIME
    /// list.
    fn hover(&mut self, mime_index: Option<u32>) -> Vec<Effect> {
        match &mut self.state {
            State::Idle => match mime_index {
                Some(index) => {
                    self.state = State::Negotiating { mime_index: index };
                    vec![Effect::Write(protocol::agree_incoming())]
                }
                None => vec![Effect::Write(protocol::reject_hover())],
            },
            State::Negotiating { mime_index: slot } => {
                if let Some(index) = mime_index {
                    *slot = index;
                }
                vec![Effect::Write(protocol::agree_incoming())]
            }
            State::Receiving { .. } | State::Fetching { .. } => Vec::new(),
        }
    }

    /// Keep answering a hover, without requesting anything.
    fn hovered(&mut self, mime_index: Option<u32>) -> Vec<Effect> {
        self.hover(mime_index)
    }

    /// Request the payload for a landing drop.
    fn landed(&mut self, mime_index: Option<u32>, landing: Option<PathBuf>) -> Vec<Effect> {
        let (negotiated, idle) = match &self.state {
            State::Negotiating { mime_index } => (Some(*mime_index), false),
            State::Idle => (None, true),
            State::Receiving { .. } | State::Fetching { .. } => return Vec::new(),
        };
        let Some(index) = mime_index.or(negotiated) else {
            self.state = State::Idle;
            return vec![Effect::Write(protocol::cancel_drop())];
        };
        self.state = State::Receiving { mime_index: index, remote: false, chunks: Vec::new(), received: 0, landing };
        let mut effects = Vec::new();
        if idle {
            effects.push(Effect::Write(protocol::agree_incoming()));
        }
        effects.push(Effect::Write(protocol::start_incoming(index)));
        effects
    }

    /// Accept one data chunk only for the receiving index.
    #[allow(clippy::fn_params_excessive_bools, reason = "the two flags are independent wire facts: remote and chunked")]
    fn received(&mut self, mime_index: Option<u32>, remote: bool, more: bool, bytes: Vec<u8>) -> Vec<Effect> {
        let State::Receiving { mime_index: index, .. } = &self.state else {
            return Vec::new();
        };
        if mime_index != Some(*index) {
            return Vec::new();
        }
        self.chunk(remote, more, bytes)
    }

    /// Store one chunk and end the reception on the empty terminator.
    ///
    /// A chunk that would pass the byte or chunk ceiling cancels the drop and
    /// clears it, so the terminal's remaining chunks are ignored.
    #[allow(clippy::fn_params_excessive_bools, reason = "the two flags are independent wire facts: remote and chunked")]
    fn chunk(&mut self, remote: bool, more: bool, bytes: Vec<u8>) -> Vec<Effect> {
        let State::Receiving { remote: marked, chunks, received, .. } = &mut self.state else {
            return Vec::new();
        };
        *marked |= remote;
        let end = !more && bytes.is_empty();
        // The empty terminator is always let through: at exactly the chunk
        // ceiling it is what finishes the payload instead of cancelling it.
        if !end && (chunks.len() >= CHUNKS_MAX || received.saturating_add(bytes.len()) > PAYLOAD_MAX) {
            return self.overflowed();
        }
        *received = received.saturating_add(bytes.len());
        chunks.push(bytes);
        if end { self.finish() } else { Vec::new() }
    }

    /// Cancel a reception that outgrew its ceiling.
    fn overflowed(&mut self) -> Vec<Effect> {
        self.state = State::Idle;
        vec![Effect::Write(protocol::cancel_drop()), Effect::Cancel]
    }

    /// The payload is ours: decode it, or hand a remote list to the fetch.
    fn finish(&mut self) -> Vec<Effect> {
        let State::Receiving { mime_index, remote, chunks, landing, .. } = std::mem::take(&mut self.state) else {
            return Vec::new();
        };
        let mut payload = Vec::new();
        for chunk in chunks {
            payload.extend_from_slice(&chunk);
        }
        if remote {
            let mut fetch = remote::Fetch::new(mime_index);
            let uri_list = protocol::uri_list_lines(&payload);
            let effects = fetch.transition(remote::Event::Start { uri_list });
            self.state = State::Fetching { fetch, landing: landing.clone() };
            // The first fetch answer can already be an ending: an empty URI
            // list finishes and an unsafe one aborts. Both must settle the
            // handshake instead of leaving it stuck in `Fetching`.
            return self.settle(effects, landing);
        }
        let mut effects = vec![Effect::Write(protocol::finish_incoming())];
        effects.push(Effect::Drop(protocol::decode_uri_list(&payload)));
        effects.push(Effect::Finish);
        effects
    }

    /// Clear the drop on a terminal report and toast it.
    fn reported(&mut self, errno: &str, description: &str) -> Vec<Effect> {
        if !self.is_live() {
            return Vec::new();
        }
        let mut effects = vec![Effect::Write(protocol::cancel_drop()), Effect::Cancel];
        effects.extend(self.drain_fetch());
        self.state = State::Idle;
        effects.push(Effect::ReportToast(report_text(errno, description)));
        effects
    }

    /// Clear the drop because the drag left.
    fn left(&mut self) -> Vec<Effect> {
        if !self.is_live() {
            return Vec::new();
        }
        if self.is_fetching() {
            let mut effects = vec![Effect::Cancel];
            effects.extend(self.drain_fetch());
            return effects;
        }
        self.state = State::Idle;
        Vec::new()
    }

    /// Clear the drop and the shutdown leaves the frames to the quit path.
    fn shutdown(&mut self) -> Vec<Effect> {
        if !self.is_live() {
            return Vec::new();
        }
        let mut effects = vec![Effect::Cancel];
        effects.extend(self.drain_fetch());
        self.state = State::Idle;
        effects
    }

    /// Abort the fetch silently and pass its releases on.
    ///
    /// Only a `Fetching` drop owns a fetch; every other phase is left alone.
    fn drain_fetch(&mut self) -> Vec<Effect> {
        if !self.is_fetching() {
            return Vec::new();
        }
        let State::Fetching { mut fetch, .. } = std::mem::replace(&mut self.state, State::Idle) else {
            return Vec::new();
        };
        fetch
            .transition(remote::Event::Abort)
            .into_iter()
            .filter_map(|effect| match effect {
                remote::Effect::Abort(_) => None,
                other => Some(Effect::Fetch(other)),
            })
            .collect()
    }

    /// Forward one fetch event and settle the handshake on its ending.
    fn fetch(&mut self, event: remote::Event) -> Vec<Effect> {
        let State::Fetching { fetch, landing } = &mut self.state else {
            return Vec::new();
        };
        let landing = landing.clone();
        let effects = fetch.transition(event);
        self.settle(effects, landing)
    }

    /// Pass fetch effects on and land the handshake on an ending.
    ///
    /// Exactly one of `Finish` or `Abort` ends the fetch; anything else is data
    /// the runtime applies. Both endings leave the machine `Idle`, so no first
    /// answer can strand the drop in `Fetching`.
    fn settle(&mut self, effects: Vec<remote::Effect>, landing: Option<PathBuf>) -> Vec<Effect> {
        let mut passed = Vec::new();
        let mut toast = None;
        let mut finished = false;
        for effect in effects {
            match effect {
                remote::Effect::Finish => finished = true,
                remote::Effect::Abort(message) => toast = Some(message),
                other => passed.push(Effect::Fetch(other)),
            }
        }
        if finished {
            self.state = State::Idle;
            let mut all = vec![Effect::Write(protocol::finish_incoming())];
            all.extend(passed);
            all.push(Effect::Staged(landing));
            all.push(Effect::Finish);
            return all;
        }
        if let Some(message) = toast {
            self.state = State::Idle;
            let mut all = vec![Effect::Write(protocol::cancel_drop()), Effect::Cancel];
            all.extend(passed);
            all.push(Effect::ReportToast(message));
            return all;
        }
        passed
    }
}

/// The toast text of one terminal report.
fn report_text(errno: &str, description: &str) -> String {
    if description.is_empty() {
        format!("Drop failed: {errno}")
    } else {
        format!("Drop failed: {errno} ({description})")
    }
}

#[cfg(test)]
mod tests {
    use super::{Effect, Event, Incoming, remote};

    const AGREE: &[u8] = b"\x1b]72;t=m:o=1;text/uri-list\x1b\\";
    const REJECT: &[u8] = b"\x1b]72;t=m:o=0\x1b\\";
    const FINISH: &[u8] = b"\x1b]72;t=r:o=1\x1b\\";
    const CANCEL: &[u8] = b"\x1b]72;t=r:o=0\x1b\\";

    fn request(index: u32) -> Vec<u8> {
        format!("\x1b]72;t=r:x={index}\x1b\\").into_bytes()
    }

    fn write(bytes: &[u8]) -> Effect {
        Effect::Write(bytes.to_vec())
    }

    fn keys(index: u32, sub: u32) -> remote::Keys {
        remote::Keys { index: Some(index), sub: Some(sub), ..remote::Keys::default() }
    }

    fn entered(machine: &mut Incoming, index: Option<u32>) -> Vec<Effect> {
        machine.transition(Event::Enter { mime_index: index })
    }

    fn landed(machine: &mut Incoming, index: Option<u32>) -> Vec<Effect> {
        machine.transition(Event::Landed { mime_index: index, landing: None })
    }

    fn hovered(machine: &mut Incoming, index: Option<u32>) -> Vec<Effect> {
        machine.transition(Event::Hover { mime_index: index })
    }

    #[allow(clippy::fn_params_excessive_bools, reason = "the two flags are independent wire facts")]
    fn data(machine: &mut Incoming, index: Option<u32>, remote: bool, more: bool, bytes: &[u8]) -> Vec<Effect> {
        machine.transition(Event::Data { mime_index: index, remote, more, bytes: bytes.to_vec() })
    }

    fn continued(machine: &mut Incoming, more: bool, bytes: &[u8]) -> Vec<Effect> {
        machine.transition(Event::Continue { remote: false, more, bytes: bytes.to_vec() })
    }

    /// A remote drop whose first entry is a directory, so a handle stays open.
    fn fetching(machine: &mut Incoming) {
        let _ = entered(machine, Some(1));
        let _ = landed(machine, Some(1));
        let _ = data(machine, Some(1), true, true, b"file:///far/dir");
        let _ = data(machine, Some(1), true, false, b"");
        let _ = machine.transition(Event::Fetch(remote::Event::Chunk {
            keys: keys(1, 1),
            served: remote::Served::Directory(9),
            more: true,
            payload: b"a\0b\0".to_vec(),
        }));
        let _ = machine.transition(Event::Fetch(remote::Event::Eof { keys: keys(1, 1) }));
    }

    #[test]
    fn a_local_drop_agrees_requests_assembles_and_finishes() {
        let mut machine = Incoming::new();
        assert_eq!(entered(&mut machine, Some(1)), vec![write(AGREE)]);
        assert_eq!(landed(&mut machine, Some(1)), vec![Effect::Write(request(1))]);
        assert_eq!(data(&mut machine, Some(1), false, true, b"file:///tmp/a\r\n"), Vec::new());
        assert_eq!(data(&mut machine, Some(1), false, true, b"file:///tmp/b"), Vec::new());
        assert_eq!(
            data(&mut machine, Some(1), false, false, b""),
            vec![write(FINISH), Effect::Drop(vec!["/tmp/a".into(), "/tmp/b".into()]), Effect::Finish,]
        );
        assert!(!machine.is_live());
    }

    #[test]
    fn an_enter_without_a_uri_list_is_refused() {
        let mut machine = Incoming::new();
        assert_eq!(entered(&mut machine, None), vec![write(REJECT)]);
        assert!(!machine.is_live());
    }

    #[test]
    fn a_landed_without_a_uri_list_is_cancelled() {
        let mut machine = Incoming::new();
        assert_eq!(landed(&mut machine, None), vec![write(CANCEL)]);
        assert!(!machine.is_live());
    }

    #[test]
    fn a_hover_agrees_without_requesting_and_a_landed_requests() {
        let mut machine = Incoming::new();
        assert_eq!(entered(&mut machine, Some(1)), vec![write(AGREE)]);
        assert_eq!(hovered(&mut machine, None), vec![write(AGREE)], "a later hover agrees again");
        assert_eq!(hovered(&mut machine, Some(1)), vec![write(AGREE)]);
        assert!(machine.state_negotiating(), "agreeing a hover opens no reception");
        assert_eq!(landed(&mut machine, Some(1)), vec![Effect::Write(request(1))]);
        assert_eq!(hovered(&mut machine, None), Vec::new(), "no hover after the drop");
    }

    #[test]
    fn a_landed_after_an_idle_hover_agrees_and_requests() {
        let mut machine = Incoming::new();
        assert_eq!(hovered(&mut machine, Some(1)), vec![write(AGREE)], "a hover from idle enters");
        assert_eq!(landed(&mut machine, None), vec![Effect::Write(request(1))]);
    }

    #[test]
    fn a_second_enter_while_live_agrees_again_and_a_second_landed_does_nothing() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        assert_eq!(entered(&mut machine, Some(1)), vec![write(AGREE)]);
        let _ = landed(&mut machine, Some(1));
        assert_eq!(entered(&mut machine, Some(1)), Vec::new());
        assert_eq!(landed(&mut machine, Some(1)), Vec::new());
    }

    #[test]
    fn keyless_continuations_extend_the_received_chunks() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        assert_eq!(continued(&mut machine, true, b"file:///t"), Vec::new());
        assert_eq!(continued(&mut machine, true, b"mp/a"), Vec::new());
        assert_eq!(
            continued(&mut machine, false, b""),
            vec![write(FINISH), Effect::Drop(vec!["/tmp/a".into()]), Effect::Finish]
        );
    }

    #[test]
    fn a_chunk_for_another_index_is_ignored() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(2));
        let _ = landed(&mut machine, Some(2));
        assert_eq!(data(&mut machine, Some(1), false, true, b"file:///tmp/a"), Vec::new());
        assert_eq!(
            data(&mut machine, Some(2), false, false, b""),
            vec![write(FINISH), Effect::Drop(Vec::new()), Effect::Finish]
        );
    }

    #[test]
    fn a_later_chunk_marks_the_drop_remote_and_fetches() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), false, true, b"file:///far/");
        let _ = data(&mut machine, Some(1), true, true, b"x");
        let effects = data(&mut machine, Some(1), true, false, b"");
        assert_eq!(
            effects,
            vec![
                Effect::Fetch(remote::Effect::Request(remote::Request::File { index: 1, sub: 1 })),
                Effect::Fetch(remote::Effect::ArmTimeout { token: 1, ms: remote::TIMEOUT_MS }),
            ]
        );
        assert!(machine.is_fetching());
        assert!(!effects.contains(&write(FINISH)), "the finish waits for the staging");
    }

    #[test]
    fn an_empty_remote_list_finishes_instead_of_sticking_in_fetching() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        assert_eq!(
            data(&mut machine, Some(1), true, false, b""),
            vec![write(FINISH), Effect::Staged(None), Effect::Finish],
            "the first fetch answer is already an ending"
        );
        assert!(!machine.is_live());
    }

    #[test]
    fn an_unsafe_remote_name_cancels_instead_of_sticking_in_fetching() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), true, true, b"file:///a/..");
        assert_eq!(
            data(&mut machine, Some(1), true, false, b""),
            vec![write(CANCEL), Effect::Cancel, Effect::ReportToast("unsafe remote name: file:///a/..".to_owned())]
        );
        assert!(!machine.is_live());
    }

    #[test]
    fn a_payload_over_the_byte_cap_cancels_the_drop() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), false, true, &vec![0; super::PAYLOAD_MAX]);
        assert_eq!(
            data(&mut machine, Some(1), false, true, b"x"),
            vec![write(CANCEL), Effect::Cancel],
            "one byte over the ceiling cancels instead of growing the assembly"
        );
        assert!(!machine.is_live());
        assert_eq!(entered(&mut machine, Some(1)), vec![write(AGREE)], "the next drop is accepted again");
    }

    #[test]
    fn a_chunk_flood_over_the_chunk_cap_cancels_the_drop() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        for _ in 0..super::CHUNKS_MAX {
            assert_eq!(continued(&mut machine, true, b"x"), Vec::new());
        }
        assert_eq!(continued(&mut machine, true, b"x"), vec![write(CANCEL), Effect::Cancel]);
        assert!(!machine.is_live());
    }

    #[test]
    fn a_finished_fetch_finishes_the_handshake() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), true, true, b"file:///far/a");
        let _ = data(&mut machine, Some(1), true, false, b"");
        let _ = machine.transition(Event::Fetch(remote::Event::Chunk {
            keys: keys(1, 1),
            served: remote::Served::File,
            more: true,
            payload: b"data".to_vec(),
        }));
        let effects = machine.transition(Event::Fetch(remote::Event::Eof { keys: keys(1, 1) }));
        assert_eq!(
            effects,
            vec![
                write(FINISH),
                Effect::Fetch(remote::Effect::Entry {
                    name: "a".into(),
                    directory: false,
                    kind: remote::EntryKind::File,
                    bytes: b"data".to_vec(),
                }),
                Effect::Staged(None),
                Effect::Finish,
            ]
        );
        assert!(!machine.is_live());
    }

    #[test]
    fn the_landing_snapshot_survives_the_remote_fetch() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = machine.transition(Event::Landed { mime_index: Some(1), landing: Some("/first".into()) });
        let _ = data(&mut machine, Some(1), true, true, b"file:///far/a");
        let _ = data(&mut machine, Some(1), true, false, b"");
        let _ = machine.transition(Event::Fetch(remote::Event::Chunk {
            keys: keys(1, 1),
            served: remote::Served::File,
            more: true,
            payload: b"data".to_vec(),
        }));
        let effects = machine.transition(Event::Fetch(remote::Event::Eof { keys: keys(1, 1) }));
        assert!(
            effects.contains(&Effect::Staged(Some("/first".into()))),
            "the landing is the one taken when the drop was accepted"
        );
    }

    #[test]
    fn a_failed_fetch_cancels_and_toasts() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), true, true, b"file:///far/a");
        let _ = data(&mut machine, Some(1), true, false, b"");
        let effects = machine.transition(Event::Fetch(remote::Event::Report {
            keys: keys(1, 1),
            errno: "EPERM".to_owned(),
            description: String::new(),
        }));
        assert_eq!(
            effects,
            vec![write(CANCEL), Effect::Cancel, Effect::ReportToast("the remote drop failed: EPERM".to_owned()),]
        );
        assert!(!machine.is_live());
    }

    #[test]
    fn a_report_mid_fetch_aborts_it_and_releases_the_handle() {
        let mut machine = Incoming::new();
        fetching(&mut machine);
        let effects = machine.transition(Event::Report { errno: "EPERM".to_owned(), description: String::new() });
        assert_eq!(
            effects,
            vec![
                write(CANCEL),
                Effect::Cancel,
                Effect::Fetch(remote::Effect::ReleaseHandle(9)),
                Effect::ReportToast("Drop failed: EPERM".to_owned()),
            ]
        );
        assert!(!machine.is_live());
    }

    #[test]
    fn a_report_clears_the_drop_so_the_next_enter_is_accepted() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), false, true, b"file:///tmp/a");
        assert_eq!(
            machine.transition(Event::Report { errno: "ENOENT".to_owned(), description: "gone".to_owned() }),
            vec![write(CANCEL), Effect::Cancel, Effect::ReportToast("Drop failed: ENOENT (gone)".to_owned()),]
        );
        assert_eq!(entered(&mut machine, Some(1)), vec![write(AGREE)]);
    }

    #[test]
    fn leaving_mid_fetch_cancels_silently_and_releases_the_handle() {
        let mut machine = Incoming::new();
        fetching(&mut machine);
        assert_eq!(
            machine.transition(Event::Leave),
            vec![Effect::Cancel, Effect::Fetch(remote::Effect::ReleaseHandle(9))]
        );
        assert!(!machine.is_live());
        assert_eq!(entered(&mut machine, Some(1)), vec![write(AGREE)]);
    }

    #[test]
    fn leaving_before_the_drop_clears_without_a_frame() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        assert_eq!(machine.transition(Event::Leave), Vec::new());
        assert!(!machine.is_live());
        assert_eq!(machine.transition(Event::Leave), Vec::new());
    }

    #[test]
    fn shutdown_clears_without_a_frame_and_releases_the_handle() {
        let mut machine = Incoming::new();
        fetching(&mut machine);
        assert_eq!(
            machine.transition(Event::Shutdown),
            vec![Effect::Cancel, Effect::Fetch(remote::Effect::ReleaseHandle(9))]
        );
        assert!(!machine.is_live());
    }
    #[test]
    fn a_remote_uri_list_ignores_blank_and_comment_lines() {
        let mut machine = Incoming::new();
        let _ = entered(&mut machine, Some(1));
        let _ = landed(&mut machine, Some(1));
        let _ = data(&mut machine, Some(1), true, true, b"# remote files\r\n\r\nfile:///far/a\r\n");
        let effects = data(&mut machine, Some(1), true, false, b"");
        assert_eq!(
            effects,
            vec![
                Effect::Fetch(remote::Effect::Request(remote::Request::File { index: 1, sub: 1 })),
                Effect::Fetch(remote::Effect::ArmTimeout { token: 1, ms: remote::TIMEOUT_MS }),
            ],
            "comments and blank lines are not fetched as URIs"
        );
        assert!(machine.is_fetching());
    }
}
