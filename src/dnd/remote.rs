//! The remote fetch plan: request every dropped URI in order, descend into
//! served directories, and assemble the answers for staging.
//!
//! The far machine chose every byte this module turns into a staged name, so
//! nothing leaves here without [`crate::fs::name::validate`].
//!
//! ## States
//!
//! - `Idle`: nothing is requested.
//! - `Entries`: request the next top-level URI, in URI order.
//! - `Children`: request the next child of an open directory handle, in entry
//!   order; `parents` holds the directories it was reached through, so the
//!   walk is depth first and every handle still closes.
//!
//! ## Events
//!
//! [`Event`] is `Start`, `Chunk`, `Eof`, `Report`, `Timeout`, `Abort`, or
//! `Shutdown`.
//!
//! ## Invariants
//!
//! - [`Fetch::transition`] is the only mutator; every field stays private.
//! - At most one request is pending. A response whose keys do not match the
//!   pending request is ignored, so an out-of-order or late frame never
//!   corrupts the assembly.
//! - Only the first chunk of a request decides its [`Served`] kind; continuation
//!   chunks extend the assembly and usually carry no keys at all, so a keyless
//!   frame belongs to the one pending request.
//! - A directory listing stops at the entry budget while it is split, so a far
//!   machine cannot make the walk materialize an unbounded name vector.
//! - One request holds at most [`CHUNKS_MAX`] chunks; one more aborts it.
//! - Exactly one of `Eof`, `Timeout`, `Report`, or `Abort` settles a request.
//!   A settle that does not match the pending keys does nothing.
//! - Every request is capped from the bytes assembled so far; the assembled
//!   length is checked again before an entry is handed out.
//! - A directory handle is released on the last child, on an abort, and on a
//!   shutdown.
//! - Every staged name is one validated basename, and the effect carries a
//!   path relative to the staging root.

use crate::fs::name;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

/// The per-request timeout the runtime arms.
pub const TIMEOUT_MS: u64 = 30_000;

/// The staged byte ceiling: 512 MiB counted from decoded lengths.
pub const CAP: usize = 512 * 1024 * 1024;

/// The staged entry ceiling for one fetch, so a far machine listing cannot
/// grow the walk without bound.
pub const ENTRY_CAP: usize = 100_000;

/// The chunk ceiling for one request, so a flood of empty chunks cannot grow
/// the assembly vector without bound.
pub const CHUNKS_MAX: usize = 65_536;

/// The keys one response carries, once the frame is split.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Keys {
    /// The `x` key: a MIME index or a child number.
    pub index: Option<u32>,
    /// The `y` key: a sub index into the URI list.
    pub sub: Option<u32>,
    /// The `Y` key: the parent directory handle.
    pub handle: Option<u32>,
}

/// What the first chunk of a request says the entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// A regular file; the payload is its content.
    File,
    /// A symbolic link; the payload is the target.
    Symlink,
    /// A directory; the payload is its NUL separated entry list, and the
    /// carried number is the terminal's handle.
    Directory(u32),
}

/// The kind a staged entry has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A symbolic link.
    Symlink,
    /// A directory.
    Directory,
}

/// One request the runtime writes on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// One URI-list entry: `t=r:x=<index>:y=<sub>`.
    File {
        /// The one-based `text/uri-list` MIME index.
        index: u32,
        /// The one-based URI-list entry.
        sub: u32,
    },
    /// One child of an open directory handle: `t=r:Y=<handle>:x=<number>`.
    Child {
        /// The parent directory handle.
        handle: u32,
        /// The one-based entry within that directory.
        number: u32,
    },
}

/// One effect the runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Write one request.
    Request(Request),
    /// Start the request timeout.
    ArmTimeout {
        /// The request token, echoed by the matching timeout.
        token: u64,
        /// The timeout in milliseconds.
        ms: u64,
    },
    /// Write one directory release.
    ReleaseHandle(u32),
    /// Stage one entry under `name`, relative to the staging root.
    Entry {
        /// The relative path, already validated segment by segment.
        name: PathBuf,
        /// Whether the runtime must create a directory before writing.
        directory: bool,
        /// What the far machine served.
        kind: EntryKind,
        /// The file content or the symlink target; empty for a directory.
        bytes: Vec<u8>,
    },
    /// Every entry is staged and no handle is open.
    Finish,
    /// Give up, with a message to toast; the runtime removes staging.
    Abort(String),
}

/// One event the runtime feeds the fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A remote `text/uri-list` payload, one line per entry.
    Start {
        /// The URI lines, in wire order.
        uri_list: Vec<String>,
    },
    /// One base64-decoded response frame.
    Chunk {
        /// The response keys.
        keys: Keys,
        /// The kind, taken from the first chunk only.
        served: Served,
        /// Whether more chunks follow.
        more: bool,
        /// The decoded payload bytes.
        payload: Vec<u8>,
    },
    /// The empty `m=0` frame that ends a response.
    Eof {
        /// The response keys.
        keys: Keys,
    },
    /// A terminal error response.
    Report {
        /// The response keys.
        keys: Keys,
        /// The `POSIX` error name.
        errno: String,
        /// The optional description.
        description: String,
    },
    /// The timeout the runtime armed for this token.
    Timeout(u64),
    /// Abort silently.
    Abort,
    /// Abort because the shell is quitting.
    Shutdown,
}

/// One request key, derived from the response shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// A URI-list entry.
    Uri {
        /// The MIME index.
        index: u32,
        /// The URI-list entry.
        sub: u32,
    },
    /// A child of an open directory handle.
    Child {
        /// The parent handle.
        handle: u32,
        /// The entry within the parent.
        number: u32,
    },
}

impl Key {
    /// The request that asks for this key again.
    const fn request(self) -> Request {
        match self {
            Self::Uri { index, sub } => Request::File { index, sub },
            Self::Child { handle, number } => Request::Child { handle, number },
        }
    }

    /// The entry index within its own parent.
    const fn dir_index(self) -> u32 {
        match self {
            Self::Uri { sub, .. } => sub,
            Self::Child { number, .. } => number,
        }
    }
}

/// The one request awaiting an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    /// The response keys that settle it.
    key: Key,
    /// The staged path the answer becomes.
    name: PathBuf,
    /// The token the matching timeout carries.
    token: u64,
    /// The kind the first chunk named.
    served: Option<Served>,
    /// The assembled chunks.
    chunks: Vec<Vec<u8>>,
    /// The decoded length so far.
    bytes: usize,
}

/// One open directory whose children are being read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    /// The terminal's handle, released when the frame ends.
    handle: u32,
    /// The entry index this directory was reached through.
    dir_index: u32,
    /// The still unrequested child names.
    names: Vec<OsString>,
    /// The one-based index of the next child.
    next: u32,
    /// The staged path of this directory.
    prefix: PathBuf,
}

/// The fetch phase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Phase {
    /// Nothing is requested.
    #[default]
    Idle,
    /// The next top-level URI is requested.
    Entries,
    /// The next child of one open directory is requested.
    Children(Frame),
}

/// The one owner of the remote fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetch {
    /// The one-based MIME index of `text/uri-list` in the drop.
    mime_index: u32,
    /// The current phase.
    phase: Phase,
    /// The open directories above the current frame.
    parents: Vec<Frame>,
    /// The validated basename of every URI, in URI order.
    roots: Vec<OsString>,
    /// The one-based index of the next root to request.
    next: u32,
    /// The decoded bytes already staged.
    staged: usize,
    /// The entries handed out so far.
    entries: usize,
    /// The pending request, if any.
    pending: Option<Pending>,
    /// The last request token, monotonic.
    token: u64,
}

impl Fetch {
    /// A fetch for the `mime_index`th MIME type of the drop.
    #[must_use]
    pub const fn new(mime_index: u32) -> Self {
        Self {
            mime_index,
            phase: Phase::Idle,
            parents: Vec::new(),
            roots: Vec::new(),
            next: 1,
            staged: 0,
            entries: 0,
            pending: None,
            token: 0,
        }
    }

    /// Whether the fetch requests nothing and holds no handle.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        matches!(self.phase, Phase::Idle) && self.pending.is_none() && self.parents.is_empty()
    }

    /// The decoded bytes staged so far.
    #[must_use]
    pub const fn staged(&self) -> usize {
        self.staged
    }

    /// The entry index of the directory being read, if any.
    #[must_use]
    pub const fn dir_index(&self) -> Option<u32> {
        match &self.phase {
            Phase::Children(frame) => Some(frame.dir_index),
            Phase::Idle | Phase::Entries => None,
        }
    }

    /// Apply one event and return its effects.
    #[allow(clippy::too_many_lines, reason = "one exhaustive transition table over every state and event")]
    pub fn transition(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Start { uri_list } => self.start(&uri_list),
            Event::Chunk { keys, served, more, payload } => self.chunk(keys, served, more, payload),
            Event::Eof { keys } => self.eof(keys),
            Event::Report { keys, errno, description } => self.reported(keys, &errno, &description),
            Event::Timeout(token) => self.timed_out(token),
            Event::Abort | Event::Shutdown => self.abort("the remote drop was aborted".to_owned()),
        }
    }

    /// Validate every URI and start asking for the first one.
    fn start(&mut self, uri_list: &[String]) -> Vec<Effect> {
        if !matches!(self.phase, Phase::Idle) {
            return Vec::new();
        }
        if over_cap(0, uri_list.len()) {
            return self.abort(over_entries());
        }
        let mut names = Vec::with_capacity(uri_list.len());
        for uri in uri_list {
            let Some(name) = root_name(uri) else {
                self.phase = Phase::Idle;
                return self.abort(format!("unsafe remote name: {uri}"));
            };
            names.push(name);
        }
        self.roots = names;
        self.next = 1;
        self.phase = Phase::Entries;
        self.drive()
    }

    /// Extend the pending request with one chunk.
    fn chunk(&mut self, keys: Keys, served: Served, more: bool, payload: Vec<u8>) -> Vec<Effect> {
        let _ = more;
        let Some(pending) = self.pending.as_mut() else {
            return Vec::new();
        };
        let key = match keyed(keys) {
            Some(key) => key,
            None if keyless(keys) => pending.key,
            None => return Vec::new(),
        };
        if pending.key != key {
            return Vec::new();
        }
        if self.staged.saturating_add(pending.bytes).saturating_add(payload.len()) > CAP {
            return self.abort(format!("the remote drop is over {} MiB", CAP / (1024 * 1024)));
        }
        if pending.chunks.len() >= CHUNKS_MAX {
            return self.abort(format!("a remote entry is over {CHUNKS_MAX} chunks"));
        }
        pending.served.get_or_insert(served);
        pending.bytes = pending.bytes.saturating_add(payload.len());
        pending.chunks.push(payload);
        Vec::new()
    }

    /// Assemble the settled request and continue with the next one.
    fn eof(&mut self, keys: Keys) -> Vec<Effect> {
        let Some(pending) = self.take(keys) else {
            return Vec::new();
        };
        let mut bytes = Vec::new();
        for chunk in &pending.chunks {
            bytes.extend_from_slice(chunk);
        }
        if self.staged.saturating_add(bytes.len()) > CAP {
            return self.abort(format!("the remote drop is over {} MiB", CAP / (1024 * 1024)));
        }
        let Some(served) = pending.served else {
            return self.abort("a remote entry arrived without a kind".to_owned());
        };
        if over_cap(self.entries, 1) {
            return self.abort(over_entries());
        }
        self.entries = self.entries.saturating_add(1);
        match served {
            Served::File | Served::Symlink => {
                let kind = if served == Served::File { EntryKind::File } else { EntryKind::Symlink };
                self.staged = self.staged.saturating_add(bytes.len());
                let mut effects = vec![Effect::Entry { name: pending.name, directory: false, kind, bytes }];
                effects.extend(self.drive());
                effects
            }
            Served::Directory(handle) => {
                let budget = ENTRY_CAP.saturating_sub(self.entries);
                let (names, failure) = match child_names(&bytes, budget) {
                    Ok(names) => (names, None),
                    Err(NamesError::Unsafe) => (Vec::new(), Some("a remote folder held an unsafe name".to_owned())),
                    Err(NamesError::OverCap) => (Vec::new(), Some(over_entries())),
                };
                let mut effects = vec![Effect::Entry {
                    name: pending.name.clone(),
                    directory: true,
                    kind: EntryKind::Directory,
                    bytes: Vec::new(),
                }];
                if let Phase::Children(parent) = std::mem::replace(&mut self.phase, Phase::Idle) {
                    self.parents.push(parent);
                }
                self.phase = Phase::Children(Frame {
                    handle,
                    dir_index: pending.key.dir_index(),
                    names,
                    next: 1,
                    prefix: pending.name,
                });
                // The handle is registered first, so every abort releases it.
                if let Some(message) = failure {
                    effects.extend(self.abort(message));
                    return effects;
                }
                effects.extend(self.drive());
                effects
            }
        }
    }

    /// Abort on a terminal error for the pending request.
    fn reported(&mut self, keys: Keys, errno: &str, description: &str) -> Vec<Effect> {
        if self.pending_key(keys).is_none() {
            return Vec::new();
        }
        let message = if description.is_empty() { errno.to_owned() } else { format!("{errno} ({description})") };
        self.abort(format!("the remote drop failed: {message}"))
    }

    /// Abort when the timeout belongs to the pending request.
    fn timed_out(&mut self, token: u64) -> Vec<Effect> {
        let Some(pending) = self.pending.as_ref() else {
            return Vec::new();
        };
        if pending.token != token {
            return Vec::new();
        }
        self.abort(format!("the remote request timed out after {} s", TIMEOUT_MS / 1000))
    }

    /// Take the pending request when the keys match it.
    ///
    /// A keyless frame belongs to the one pending request, so a continuation
    /// terminator settles it too.
    fn take(&mut self, keys: Keys) -> Option<Pending> {
        self.pending_key(keys)?;
        self.pending.take()
    }

    /// The pending request's key when `keys` names it or names nothing.
    fn pending_key(&self, keys: Keys) -> Option<Key> {
        let pending = self.pending.as_ref()?;
        let key = match keyed(keys) {
            Some(key) => key,
            None if keyless(keys) => pending.key,
            None => return None,
        };
        (pending.key == key).then_some(key)
    }

    /// Abort: release every open handle, drop the pending request, and report.
    fn abort(&mut self, message: String) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Phase::Children(frame) = std::mem::replace(&mut self.phase, Phase::Idle) {
            effects.push(Effect::ReleaseHandle(frame.handle));
        }
        while let Some(frame) = self.parents.pop() {
            effects.push(Effect::ReleaseHandle(frame.handle));
        }
        // A directory handle named by the first chunk is not registered in a
        // frame until its `Eof`, so an abort in between still owns it here.
        if let Some(Served::Directory(handle)) = self.pending.as_ref().and_then(|pending| pending.served) {
            effects.push(Effect::ReleaseHandle(handle));
        }
        self.pending = None;
        effects.push(Effect::Abort(message));
        effects
    }

    /// Issue the next request, or finish when nothing is left.
    fn drive(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some((key, name)) = self.next_target(&mut effects) else {
            return effects;
        };
        self.token = self.token.saturating_add(1);
        let token = self.token;
        self.pending = Some(Pending { key, name, token, served: None, chunks: Vec::new(), bytes: 0 });
        effects.push(Effect::Request(key.request()));
        effects.push(Effect::ArmTimeout { token, ms: TIMEOUT_MS });
        effects
    }

    /// The next key and staged path, releasing finished directories on the way.
    fn next_target(&mut self, effects: &mut Vec<Effect>) -> Option<(Key, PathBuf)> {
        loop {
            match std::mem::replace(&mut self.phase, Phase::Idle) {
                Phase::Idle => {
                    effects.push(Effect::Finish);
                    return None;
                }
                Phase::Entries => {
                    let sub = self.next;
                    let Some(name) = sub
                        .checked_sub(1)
                        .and_then(|index| usize::try_from(index).ok())
                        .and_then(|index| self.roots.get(index).cloned())
                    else {
                        effects.push(Effect::Finish);
                        return None;
                    };
                    self.next = self.next.saturating_add(1);
                    self.phase = Phase::Entries;
                    return Some((Key::Uri { index: self.mime_index, sub }, PathBuf::from(name)));
                }
                Phase::Children(frame) => {
                    let Some(name) = frame
                        .next
                        .checked_sub(1)
                        .and_then(|index| usize::try_from(index).ok())
                        .and_then(|index| frame.names.get(index).cloned())
                    else {
                        effects.push(Effect::ReleaseHandle(frame.handle));
                        match self.parents.pop() {
                            Some(parent) => self.phase = Phase::Children(parent),
                            None => self.phase = Phase::Entries,
                        }
                        continue;
                    };
                    let number = frame.next;
                    let name = frame.prefix.join(name);
                    self.phase = Phase::Children(Frame { next: number.saturating_add(1), ..frame });
                    return Some((Key::Child { handle: frame.handle, number }, name));
                }
            }
        }
    }
}

/// Whether `adding` more entries would pass [`ENTRY_CAP`].
fn over_cap(entries: usize, adding: usize) -> bool {
    entries.saturating_add(adding) > ENTRY_CAP
}

/// The abort message for the entry ceiling.
fn over_entries() -> String {
    format!("the remote drop is over {ENTRY_CAP} entries")
}

/// The key a response frame names, or `None` when it names none.
fn keyed(keys: Keys) -> Option<Key> {
    match keys.handle {
        Some(handle) => Some(Key::Child { handle, number: keys.index? }),
        None => Some(Key::Uri { index: keys.index?, sub: keys.sub? }),
    }
}

/// Whether a response frame carries no keys at all.
fn keyless(keys: Keys) -> bool {
    keys.index.is_none() && keys.sub.is_none() && keys.handle.is_none()
}

/// The validated basename of one remote URI.
fn root_name(uri: &str) -> Option<OsString> {
    let trimmed = uri.trim().trim_end_matches('/');
    let (_, last) = trimmed.rsplit_once('/')?;
    let name = OsString::from_vec(name::percent_decode(last).ok()?);
    name::validate(&name).ok()?;
    Some(name)
}

/// Why a directory payload could not be taken whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamesError {
    /// One name failed validation.
    Unsafe,
    /// The entry budget ran out.
    OverCap,
}

/// The validated child names of one directory payload, stopping at `budget`.
fn child_names(bytes: &[u8], budget: usize) -> Result<Vec<OsString>, NamesError> {
    let mut names = Vec::new();
    for part in bytes.split(|byte| *byte == 0) {
        if part.is_empty() {
            continue;
        }
        if part == b"." || part == b".." {
            continue;
        }
        if names.len() == budget {
            // One more name than the budget allows is already an overflow.
            return Err(NamesError::OverCap);
        }
        let name = OsString::from_vec(part.to_vec());
        name::validate(&name).map_err(|_| NamesError::Unsafe)?;
        names.push(name);
    }
    Ok(names)
}
#[cfg(test)]
mod tests {
    use super::{CAP, Effect, EntryKind, Event, Fetch, Keys, Request, Served, TIMEOUT_MS};

    fn start(fetch: &mut Fetch, uris: &[&str]) -> Vec<Effect> {
        let uri_list = uris.iter().map(|uri| (*uri).to_owned()).collect();
        fetch.transition(Event::Start { uri_list })
    }

    fn uri_keys(index: u32, sub: u32) -> Keys {
        Keys { index: Some(index), sub: Some(sub), ..Keys::default() }
    }

    fn child_keys(handle: u32, number: u32) -> Keys {
        Keys { handle: Some(handle), index: Some(number), ..Keys::default() }
    }

    fn chunk(fetch: &mut Fetch, keys: Keys, served: Served, payload: &[u8], more: bool) -> Vec<Effect> {
        fetch.transition(Event::Chunk { keys, served, more, payload: payload.to_vec() })
    }

    fn eof(fetch: &mut Fetch, keys: Keys) -> Vec<Effect> {
        fetch.transition(Event::Eof { keys })
    }

    fn entry(name: &str, kind: EntryKind, bytes: &[u8]) -> Effect {
        Effect::Entry { name: name.into(), directory: false, kind, bytes: bytes.to_vec() }
    }

    fn dir_entry(name: &str) -> Effect {
        Effect::Entry { name: name.into(), directory: true, kind: EntryKind::Directory, bytes: Vec::new() }
    }

    fn request(request: Request, token: u64) -> Vec<Effect> {
        vec![Effect::Request(request), Effect::ArmTimeout { token, ms: TIMEOUT_MS }]
    }

    /// Start one URI and settle it as a directory holding `names`.
    fn open_dir(fetch: &mut Fetch, uri: &str, handle: u32, names: &[u8]) {
        let _ = start(fetch, &[uri]);
        let _ = chunk(fetch, uri_keys(1, 1), Served::Directory(handle), names, true);
        let _ = eof(fetch, uri_keys(1, 1));
    }

    #[test]
    fn uris_are_requested_strictly_in_order() {
        let mut fetch = Fetch::new(2);
        assert_eq!(start(&mut fetch, &["file:///a/x", "file:///a/y"]), request(Request::File { index: 2, sub: 1 }, 1));
        assert_eq!(chunk(&mut fetch, uri_keys(2, 1), Served::File, b"one", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, uri_keys(2, 1)),
            [vec![entry("x", EntryKind::File, b"one")], request(Request::File { index: 2, sub: 2 }, 2),].concat()
        );
        assert_eq!(chunk(&mut fetch, uri_keys(2, 2), Served::Symlink, b"/a/x", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, uri_keys(2, 2)),
            [vec![entry("y", EntryKind::Symlink, b"/a/x")], vec![Effect::Finish]].concat()
        );
        assert!(fetch.is_idle());
        assert_eq!(fetch.staged(), 3 + 4);
    }

    #[test]
    fn an_empty_file_stages_instead_of_aborting() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/empty"]);
        // The serve side sends one typed empty chunk before the terminator.
        assert_eq!(chunk(&mut fetch, uri_keys(1, 1), Served::File, b"", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [vec![entry("empty", EntryKind::File, b"")], vec![Effect::Finish]].concat()
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn an_empty_directory_stages_and_releases_instead_of_aborting() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/empty"]);
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::Directory(5), b"", true);
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [vec![dir_entry("empty")], vec![Effect::ReleaseHandle(5)], vec![Effect::Finish]].concat()
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn no_uri_finishes_at_once() {
        let mut fetch = Fetch::new(1);
        assert_eq!(start(&mut fetch, &[]), vec![Effect::Finish]);
        assert!(fetch.is_idle());
    }

    #[test]
    fn directory_children_are_walked_in_order_before_the_parent_resumes() {
        let mut fetch = Fetch::new(1);
        open_dir(&mut fetch, "file:///a/dir", 7, b"a\0b\0");
        assert_eq!(fetch.dir_index(), Some(1));
        assert_eq!(chunk(&mut fetch, child_keys(7, 1), Served::File, b"one", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, child_keys(7, 1)),
            [vec![entry("dir/a", EntryKind::File, b"one")], request(Request::Child { handle: 7, number: 2 }, 3)]
                .concat()
        );
        assert_eq!(chunk(&mut fetch, child_keys(7, 2), Served::Directory(8), b"c\0", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, child_keys(7, 2)),
            [vec![dir_entry("dir/b")], request(Request::Child { handle: 8, number: 1 }, 4),].concat()
        );
        assert_eq!(chunk(&mut fetch, child_keys(8, 1), Served::File, b"deep", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, child_keys(8, 1)),
            [
                vec![entry("dir/b/c", EntryKind::File, b"deep")],
                vec![Effect::ReleaseHandle(8)],
                vec![Effect::ReleaseHandle(7)],
                vec![Effect::Finish],
            ]
            .concat()
        );
        assert!(fetch.is_idle(), "the parent had no child left either");
    }

    #[test]
    fn a_child_directory_releases_the_parent_before_finishing() {
        let mut fetch = Fetch::new(1);
        open_dir(&mut fetch, "file:///a/dir", 7, b"sub\0");
        let _ = chunk(&mut fetch, child_keys(7, 1), Served::Directory(8), b"c\0", true);
        let _ = eof(&mut fetch, child_keys(7, 1));
        let _ = chunk(&mut fetch, child_keys(8, 1), Served::File, b"deep", true);
        assert_eq!(
            eof(&mut fetch, child_keys(8, 1)),
            [
                vec![entry("dir/sub/c", EntryKind::File, b"deep")],
                vec![Effect::ReleaseHandle(8)],
                vec![Effect::ReleaseHandle(7)],
                vec![Effect::Finish],
            ]
            .concat()
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn dot_names_in_a_listing_are_skipped() {
        let mut fetch = Fetch::new(1);
        assert_eq!(start(&mut fetch, &["file:///a/dir"]), request(Request::File { index: 1, sub: 1 }, 1));
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::Directory(3), b".\0..\0real\0", true);
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [vec![dir_entry("dir")], request(Request::Child { handle: 3, number: 1 }, 2)].concat()
        );
        assert_eq!(chunk(&mut fetch, child_keys(3, 1), Served::File, b"x", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, child_keys(3, 1)),
            [vec![entry("dir/real", EntryKind::File, b"x")], vec![Effect::ReleaseHandle(3)], vec![Effect::Finish],]
                .concat()
        );
    }

    #[test]
    fn a_continuation_extends_the_pending_request() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        assert_eq!(chunk(&mut fetch, uri_keys(1, 1), Served::File, b"a", true), Vec::new());
        assert_eq!(chunk(&mut fetch, uri_keys(1, 1), Served::File, b"b", false), Vec::new());
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [vec![entry("x", EntryKind::File, b"ab")], vec![Effect::Finish]].concat()
        );
    }

    #[test]
    fn a_keyless_continuation_and_terminator_extend_the_pending_request() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::File, b"a", true);
        assert_eq!(chunk(&mut fetch, Keys::default(), Served::File, b"b", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, Keys::default()),
            [vec![entry("x", EntryKind::File, b"ab")], vec![Effect::Finish]].concat(),
            "the keyless frames belong to the one pending request"
        );
    }

    #[test]
    fn out_of_order_and_late_frames_are_ignored() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x", "file:///a/y"]);
        assert_eq!(chunk(&mut fetch, uri_keys(1, 2), Served::File, b"early", true), Vec::new());
        assert_eq!(eof(&mut fetch, uri_keys(1, 2)), Vec::new());
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::File, b"x", true);
        let _ = eof(&mut fetch, uri_keys(1, 1));
        assert_eq!(chunk(&mut fetch, uri_keys(1, 1), Served::File, b"late", true), Vec::new());
        assert_eq!(eof(&mut fetch, uri_keys(1, 1)), Vec::new());
        assert_eq!(chunk(&mut fetch, uri_keys(1, 2), Served::File, b"y", true), Vec::new());
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 2)),
            [vec![entry("y", EntryKind::File, b"y")], vec![Effect::Finish]].concat()
        );
    }

    #[test]
    fn an_unknown_key_is_ignored() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        assert_eq!(chunk(&mut fetch, uri_keys(1, 2), Served::File, b"x", true), Vec::new());
        assert_eq!(fetch.transition(Event::Eof { keys: uri_keys(1, 2) }), Vec::new());
        assert!(fetch.pending.is_some(), "the real request is still pending");
    }

    #[test]
    fn a_request_over_the_cap_aborts_before_the_bytes_are_stored() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        let effects = fetch.transition(Event::Chunk {
            keys: uri_keys(1, 1),
            served: Served::File,
            more: true,
            payload: vec![0; CAP + 1],
        });
        assert_eq!(effects, vec![Effect::Abort("the remote drop is over 512 MiB".to_owned())]);
        assert!(fetch.is_idle());
        assert_eq!(fetch.staged(), 0);
    }

    #[test]
    fn the_accumulated_length_is_capped_again() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        let piece = vec![0; CAP / 2 + 1];
        let _ = fetch.transition(Event::Chunk {
            keys: uri_keys(1, 1),
            served: Served::File,
            more: true,
            payload: piece.clone(),
        });
        assert_eq!(
            fetch.transition(Event::Chunk { keys: uri_keys(1, 1), served: Served::File, more: false, payload: piece }),
            vec![Effect::Abort("the remote drop is over 512 MiB".to_owned())]
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn the_timeout_matches_only_the_pending_token() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        assert_eq!(fetch.transition(Event::Timeout(9)), Vec::new());
        assert_eq!(
            fetch.transition(Event::Timeout(1)),
            vec![Effect::Abort("the remote request timed out after 30 s".to_owned())]
        );
        assert_eq!(fetch.transition(Event::Timeout(1)), Vec::new(), "a settled request times out no more");
    }

    #[test]
    fn a_report_settles_the_request_and_names_the_error() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        assert_eq!(
            fetch.transition(Event::Report {
                keys: uri_keys(1, 1),
                errno: "EPERM".to_owned(),
                description: "denied".to_owned(),
            }),
            vec![Effect::Abort("the remote drop failed: EPERM (denied)".to_owned())]
        );
    }

    #[test]
    fn a_late_report_is_ignored() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        let _ = eof(&mut fetch, uri_keys(1, 1));
        assert_eq!(
            fetch.transition(Event::Report {
                keys: uri_keys(1, 1),
                errno: "EIO".to_owned(),
                description: String::new(),
            }),
            Vec::new()
        );
    }

    #[test]
    fn every_open_handle_is_released_on_abort() {
        let mut fetch = Fetch::new(1);
        open_dir(&mut fetch, "file:///a/dir", 7, b"a\0");
        let _ = chunk(&mut fetch, child_keys(7, 1), Served::Directory(8), b"c\0", true);
        let _ = eof(&mut fetch, child_keys(7, 1));
        assert_eq!(
            fetch.transition(Event::Shutdown),
            vec![
                Effect::ReleaseHandle(8),
                Effect::ReleaseHandle(7),
                Effect::Abort("the remote drop was aborted".to_owned()),
            ]
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn an_abort_before_eof_releases_the_directory_handle_named_by_the_first_chunk() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/dir"]);
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::Directory(3), b"a\0", true);
        assert_eq!(
            fetch.transition(Event::Shutdown),
            vec![Effect::ReleaseHandle(3), Effect::Abort("the remote drop was aborted".to_owned())]
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn a_report_before_eof_releases_the_directory_handle() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/dir"]);
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::Directory(3), b"a\0", true);
        assert_eq!(
            fetch.transition(Event::Report {
                keys: uri_keys(1, 1),
                errno: "EPERM".to_owned(),
                description: String::new(),
            }),
            vec![Effect::ReleaseHandle(3), Effect::Abort("the remote drop failed: EPERM".to_owned()),]
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn an_unsafe_child_name_still_releases_the_directory_handle() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/dir"]);
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::Directory(3), b"a/b\0", true);
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [
                vec![dir_entry("dir")],
                vec![Effect::ReleaseHandle(3)],
                vec![Effect::Abort("a remote folder held an unsafe name".to_owned())],
            ]
            .concat()
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn child_names_stop_at_the_budget() {
        let listing = b"a\0b\0c\0d\0";
        assert_eq!(super::child_names(listing, 4), Ok(vec!["a".into(), "b".into(), "c".into(), "d".into()]));
        assert_eq!(super::child_names(listing, 3), Err(super::NamesError::OverCap));
        assert_eq!(super::child_names(listing, 0), Err(super::NamesError::OverCap));
        assert_eq!(super::child_names(b"a/b\0", 4), Err(super::NamesError::Unsafe));
    }

    #[test]
    fn traversal_empty_and_nul_names_are_rejected() {
        for uri in ["file:///a/..", "file:///", "file:///a/b%00c"] {
            let mut fetch = Fetch::new(1);
            assert_eq!(start(&mut fetch, &[uri]), vec![Effect::Abort(format!("unsafe remote name: {uri}"))], "{uri}");
            assert!(fetch.is_idle());
        }
    }

    #[test]
    fn a_directory_name_is_percent_decoded() {
        let mut fetch = Fetch::new(1);
        assert_eq!(start(&mut fetch, &["file:///a/b%20c"]), request(Request::File { index: 1, sub: 1 }, 1));
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::File, b"x", true);
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [vec![entry("b c", EntryKind::File, b"x")], vec![Effect::Finish]].concat()
        );
    }

    #[test]
    fn a_start_while_running_is_ignored() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        assert_eq!(start(&mut fetch, &["file:///a/y"]), Vec::new());
    }

    #[test]
    fn the_entry_ceiling_boundary_saturates() {
        assert!(!super::over_cap(0, 0));
        assert!(!super::over_cap(super::ENTRY_CAP - 1, 1), "exactly the ceiling fits");
        assert!(super::over_cap(super::ENTRY_CAP, 1));
        assert!(super::over_cap(0, super::ENTRY_CAP + 1));
        assert!(super::over_cap(usize::MAX, 1));
    }

    #[test]
    fn a_directory_listing_over_the_entry_cap_aborts_and_releases_its_handle() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/dir"]);
        let names: String = (0..=super::ENTRY_CAP).map(|index| format!("n{index}")).collect::<Vec<_>>().join("\0");
        let _ = chunk(&mut fetch, uri_keys(1, 1), Served::Directory(3), names.as_bytes(), true);
        assert_eq!(
            eof(&mut fetch, uri_keys(1, 1)),
            [
                vec![dir_entry("dir")],
                vec![Effect::ReleaseHandle(3)],
                vec![Effect::Abort(format!("the remote drop is over {} entries", super::ENTRY_CAP))],
            ]
            .concat(),
            "the abort comes with the handle it opened"
        );
        assert!(fetch.is_idle());
    }

    #[test]
    fn a_uri_list_over_the_entry_cap_aborts_before_requesting_anything() {
        let mut fetch = Fetch::new(1);
        let uris: Vec<String> = (0..=super::ENTRY_CAP).map(|index| format!("file:///a/{index}")).collect();
        assert_eq!(
            fetch.transition(Event::Start { uri_list: uris }),
            vec![Effect::Abort(format!("the remote drop is over {} entries", super::ENTRY_CAP))]
        );
        assert!(fetch.is_idle());
    }
    #[test]
    fn a_chunk_flood_over_the_chunk_cap_aborts_the_request() {
        let mut fetch = Fetch::new(1);
        let _ = start(&mut fetch, &["file:///a/x"]);
        for _ in 0..super::CHUNKS_MAX {
            assert_eq!(chunk(&mut fetch, uri_keys(1, 1), Served::File, b"", true), Vec::new());
        }
        assert_eq!(
            chunk(&mut fetch, uri_keys(1, 1), Served::File, b"", true),
            vec![Effect::Abort(format!("a remote entry is over {} chunks", super::CHUNKS_MAX))]
        );
        assert!(fetch.is_idle());
    }
}
