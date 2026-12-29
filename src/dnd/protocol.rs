//! Byte-exact OSC 72 frames and their parser.
//!
//! Every frame is `ESC ] 72 ; metadata ; payload ESC \`. The metadata is a
//! colon separated list of `key=value` pairs and the metadata keys this module
//! parses are `t`, `x`, `y`, `X`, `Y`, `o`, and `m`; unknown keys are ignored.
//! Integers are 32-bit, so a key that is absent stays `None` and `X=0` is
//! distinct from an absent `X`.
//!
//! Chunked payloads are base64 with the standard alphabet and no padding, cut at
//! 4096 **encoded** characters. The limit applies after encoding, and the
//! terminating frame is empty with `m=0`.
//!
//! A chunked continuation may omit the first frame's metadata, so a missing `t`
//! parses as [`MetaKind::Continue`]. An error frame (`t=E`) also answers an
//! `OK`; [`Meta::acknowledged`] tells the two apart from the payload, which
//! [`parse_meta`] does not see.

use crate::fs::uri::file_uri_to_path;
use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

/// The one MIME type the protocol always carries.
pub const MIME_URI_LIST: &str = "text/uri-list";

/// The escape sequence prefix: `ESC ] 72 ;`.
const PREFIX: &[u8] = b"\x1b]72;";

/// The terminator the terminal expects: `ESC \`.
const TERMINATOR: &[u8] = b"\x1b\\";

/// The encoded chunk limit.
pub const ENCODED_CHUNK_MAX: usize = 4096;

/// The encoded chunk limit.
const CHUNK: usize = ENCODED_CHUNK_MAX;

/// What a metadata `t` key announces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MetaKind {
    /// `t=o` without an `o` key: a drag offer from the terminal.
    Offer,
    /// `t=o` with an `o` key: the client's answer to an offer.
    Op,
    /// `t=M`: a drop landed.
    Landed,
    /// `t=e:x=4`: the drag is over.
    End,
    /// `t=e` with any other `x`: an acceptance (`x=1`) or a drop onto a
    /// client (`x=3`). Neither ends the session.
    DragEvent,
    /// `t=e:x=5`: the terminal wants the offered data.
    SendRequest,
    /// `t=p`: presented payload.
    Present,
    /// `t=P`: change the drag image, or start the drag with `x=-1`.
    DragStart,
    /// `t=m` without an `o` key: the drag entered or moved.
    Enter,
    /// `t=m` with an `o` key: the client's answer to an enter.
    Ready,
    /// `t=r`: a data request.
    Request,
    /// `t=R`: a terminal error report.
    Report,
    /// `t=k`: remote drag-offer data.
    Serve,
    /// A chunked continuation with no `t` key.
    Continue,
    /// `t=q`: a support query.
    Query,
    /// `t=E`: a drag offer error, or an `OK` acknowledgement.
    Error,
    /// A `t` this module does not know.
    #[default]
    Unknown,
}

/// The metadata of one frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// What the `t` key announced.
    pub kind: MetaKind,
    /// The `x` cell or index.
    pub x: Option<i64>,
    /// The `y` cell or index.
    pub y: Option<i64>,
    /// The `X` pixel offset, or the serve kind (`0` file, `1` symlink).
    pub pixel_x: Option<i64>,
    /// The `Y` pixel offset, or the parent directory handle.
    pub pixel_y: Option<i64>,
    /// The `o` operation set.
    pub op: Option<u8>,
    /// The directory handle carried by `Y`, or by an `X` above `1`.
    pub handle: Option<i64>,
    /// Whether the `m` chunk flag is `1`.
    pub more: bool,
}

impl Meta {
    /// Whether an [`MetaKind::Error`] is really the terminal's `OK` ack.
    ///
    /// The ack and a real error share the `t=E` frame and differ only in the
    /// payload, which [`parse_meta`] does not take.
    #[must_use]
    pub fn acknowledged(&self, payload: &[u8]) -> bool {
        self.kind == MetaKind::Error && (payload.is_empty() || payload == b"OK")
    }

    /// Whether the frame is a movement/hover announcement (`t=m`), which is
    /// never the drop itself.
    #[must_use]
    pub const fn is_hover(&self) -> bool {
        matches!(self.kind, MetaKind::Enter | MetaKind::Ready)
    }
}

/// Wraps one metadata string in a frame with no payload and no separator.
fn frame(meta: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(PREFIX.len() + meta.len() + TERMINATOR.len());
    out.extend_from_slice(PREFIX);
    out.extend_from_slice(meta.as_bytes());
    out.extend_from_slice(TERMINATOR);
    out
}

/// Wraps one metadata string and one payload in a frame.
///
/// The payload is always separated, so an empty payload keeps its `;`.
fn framed(meta: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PREFIX.len() + meta.len() + 1 + payload.len() + TERMINATOR.len());
    out.extend_from_slice(PREFIX);
    out.extend_from_slice(meta);
    out.push(b';');
    out.extend_from_slice(payload);
    out.extend_from_slice(TERMINATOR);
    out
}

/// Enables drag offers and drops, carrying the machine id when it is known.
///
/// The frames are `t=o:x=1`, `t=a`, and `t=a:x=1`; an empty id keeps the first
/// and third frame without their `;` payload.
#[must_use]
pub fn enable_frames(machine_id: &str) -> Vec<Vec<u8>> {
    let offer = if machine_id.is_empty() { frame("t=o:x=1") } else { framed(b"t=o:x=1", machine_id.as_bytes()) };
    let drop_id = if machine_id.is_empty() { frame("t=a:x=1") } else { framed(b"t=a:x=1", machine_id.as_bytes()) };
    vec![offer, frame("t=a"), drop_id]
}

/// Disables drag offers and drops: `t=o:x=2` and `t=A`.
#[must_use]
pub fn disable_frames() -> Vec<Vec<u8>> {
    vec![frame("t=o:x=2"), frame("t=A")]
}

/// Accepts a drag offer for either operation: `t=o:o=3;text/uri-list`.
#[must_use]
pub fn agree_drag() -> Vec<u8> {
    framed(b"t=o:o=3", MIME_URI_LIST.as_bytes())
}

/// Starts the drag after the data and images went out: `t=P:x=-1`.
#[must_use]
pub fn start_drag() -> Vec<u8> {
    frame("t=P:x=-1")
}

/// Presents the URI list for the offer's `text/uri-list` index.
#[must_use]
pub fn present(uri_list: &[u8]) -> Vec<Vec<u8>> {
    chunked("t=p:x=0", uri_list)
}

/// The `text/uri-list` payload of one drag payload: one `file://` line per
/// item, CRLF separated, with a trailing slash on every directory.
///
/// A directory URL without the slash is read as a file by the far side.
#[must_use]
pub fn uri_list(payload: &super::state::Payload) -> Vec<u8> {
    let mut out = Vec::new();
    for item in payload.served_items() {
        out.extend_from_slice(crate::fs::uri::path_to_uri(&item.path).as_bytes());
        if item.is_dir && !item.path.as_os_str().as_bytes().ends_with(b"/") {
            out.push(b'/');
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// The cursor badge for `items` items: `t=p:x=-1:y=0:X=..:Y=1:o=0:m=0;<b64>`.
///
/// The text is the count label, one cell tall, with two cells of padding in the
/// announced width.
#[must_use]
pub fn badge(items: usize) -> Vec<u8> {
    let label = if items == 1 { "1 item".to_owned() } else { format!("{items} items") };
    let meta = format!("t=p:x=-1:y=0:X={}:Y=1:o=0:m=0", label.len() + 2);
    framed(meta.as_bytes(), STANDARD_NO_PAD.encode(label).as_bytes())
}

/// Accepts a self-drop hover as a move: `t=m:o=2;text/uri-list`.
#[must_use]
pub fn agree_self_drop() -> Vec<u8> {
    framed(b"t=m:o=2", MIME_URI_LIST.as_bytes())
}

/// Rejects a hover so the terminal treats the place as not accepting: `t=m:o=0`.
#[must_use]
pub fn reject_hover() -> Vec<u8> {
    frame("t=m:o=0")
}

/// Completes a self-drop: `t=r:o=2`.
#[must_use]
pub fn finish_self_drop() -> Vec<u8> {
    frame("t=r:o=2")
}

/// Cancels the drop: `t=r:o=0`.
#[must_use]
pub fn cancel_drop() -> Vec<u8> {
    frame("t=r:o=0")
}

/// Cancels the whole drag from the source side: `t=E:y=-1`.
#[must_use]
pub fn cancel_drag() -> Vec<u8> {
    frame("t=E:y=-1")
}

/// Accepts an incoming drop as a copy: `t=m:o=1;text/uri-list`.
#[must_use]
pub fn agree_incoming() -> Vec<u8> {
    framed(b"t=m:o=1", MIME_URI_LIST.as_bytes())
}

/// Requests the dropped data at a 1-based MIME index: `t=r:x=<index>`.
#[must_use]
pub fn start_incoming(mime_index: u32) -> Vec<u8> {
    frame(&format!("t=r:x={mime_index}"))
}

/// Finishes an incoming drop with a copy: `t=r:o=1`.
#[must_use]
pub fn finish_incoming() -> Vec<u8> {
    frame("t=r:o=1")
}

/// Requests one URI-list entry for a remote terminal: `t=r:x=<uri>:y=<sub>`.
#[must_use]
pub fn request_remote(uri_index: u32, sub_index: u32) -> Vec<u8> {
    frame(&format!("t=r:x={uri_index}:y={sub_index}"))
}

/// Requests one child of a served directory: `t=r:Y=<handle>:x=<number>`.
#[must_use]
pub fn request_remote_child(handle: u32, number: u32) -> Vec<u8> {
    frame(&format!("t=r:Y={handle}:x={number}"))
}

/// Releases a served directory handle: `t=r:Y=<handle>`.
#[must_use]
pub fn release_remote_dir(handle: u32) -> Vec<u8> {
    frame(&format!("t=r:Y={handle}"))
}

/// Serves `bytes` under `meta`, base64 encoded and chunked, then ended with an
/// empty `m=0` frame.
///
/// Empty content still gets one typed `m=1` frame before the terminator: a bare
/// `m=0` frame carries no kind, and the receiver would abort the whole drop
/// because it never learned what the entry was.
#[must_use]
pub fn serve_data(meta: &str, bytes: &[u8]) -> Vec<Vec<u8>> {
    if bytes.is_empty() {
        return vec![framed(format!("{meta}:m=1").as_bytes(), b""), frame(&format!("{meta}:m=0"))];
    }
    chunked(meta, bytes)
}

/// Serves one piece of a streamed payload: every encoded chunk is flagged
/// `m=1` and no terminator is written, so [`serve_end`] closes the stream once.
///
/// A caller streams a large file by feeding whole base64 groups per call; a
/// piece that is not a whole number of groups still decodes on its own only as
/// the last one.
#[must_use]
pub fn serve_stream(meta: &str, bytes: &[u8]) -> Vec<Vec<u8>> {
    let encoded = STANDARD_NO_PAD.encode(bytes);
    encoded.as_bytes().chunks(CHUNK).map(|chunk| framed(format!("{meta}:m=1").as_bytes(), chunk)).collect()
}

/// Ends a streamed serve: the empty `m=0` frame.
#[must_use]
pub fn serve_end(meta: &str) -> Vec<u8> {
    frame(&format!("{meta}:m=0"))
}

/// Answers a failed serve: `t=E;<errno name>`.
///
/// `y` stays out because a single MIME type is offered.
#[must_use]
pub fn serve_error(errno_name: &str) -> Vec<u8> {
    framed(b"t=E", errno_name.as_bytes())
}

/// Encodes `bytes` and splits it into `meta` frames of 4096 encoded characters,
/// then one empty `m=0` frame. No byte produces only the terminating frame.
fn chunked(meta: &str, bytes: &[u8]) -> Vec<Vec<u8>> {
    let encoded = STANDARD_NO_PAD.encode(bytes);
    if encoded.is_empty() {
        return vec![frame(&format!("{meta}:m=0"))];
    }
    let mut frames = Vec::with_capacity(encoded.len().div_ceil(CHUNK) + 1);
    for (index, chunk) in encoded.as_bytes().chunks(CHUNK).enumerate() {
        let more = usize::from((index + 1) * CHUNK < encoded.len());
        frames.push(framed(format!("{meta}:m={more}").as_bytes(), chunk));
    }
    frames.push(frame(&format!("{meta}:m=0")));
    frames
}

/// Parses a metadata string. Keys may arrive in any order; unknown keys are
/// ignored and an absent number stays `None`.
#[must_use]
pub fn parse_meta(meta: &str) -> Meta {
    let mut parsed = Meta::default();
    let mut event = None;
    let mut has_op = false;
    for field in meta.split(':').filter(|field| !field.is_empty()) {
        let (key, value) = field.split_once('=').unwrap_or((field, ""));
        match key {
            "t" => event = value.chars().next(),
            "x" => parsed.x = number(value),
            "y" => parsed.y = number(value),
            "X" => parsed.pixel_x = number(value),
            "Y" => parsed.pixel_y = number(value),
            "o" => {
                has_op = true;
                parsed.op = number(value).and_then(|value| u8::try_from(value).ok());
            }
            "m" => parsed.more = value == "1",
            _ => {}
        }
    }
    parsed.kind = match event {
        None => MetaKind::Continue,
        Some('o') if has_op => MetaKind::Op,
        Some('o') => MetaKind::Offer,
        Some('M') => MetaKind::Landed,
        Some('e') if parsed.x == Some(5) => MetaKind::SendRequest,
        Some('e') if parsed.x == Some(2) => MetaKind::Op,
        Some('e') if parsed.x == Some(4) => MetaKind::End,
        Some('e') => MetaKind::DragEvent,
        Some('p') => MetaKind::Present,
        Some('P') => MetaKind::DragStart,
        Some('m') if has_op => MetaKind::Ready,
        Some('m') => MetaKind::Enter,
        Some('r') => MetaKind::Request,
        Some('k') => MetaKind::Serve,
        Some('R') => MetaKind::Report,
        Some('q') => MetaKind::Query,
        Some('E') => MetaKind::Error,
        Some(_) => MetaKind::Unknown,
    };
    // A remote request names its parent in `Y`; a directory serve names the
    // child handle in `X`, where 0 and 1 mean a file and a symlink.
    parsed.handle = parsed.pixel_y.or_else(|| parsed.pixel_x.filter(|handle| *handle > 1));
    parsed
}

/// One 64-bit integer, or `None`.
///
/// Wider than the wire's 32-bit fields on purpose: a directory handle is a
/// terminal-chosen `u32`, so parsing as `i32` would drop every handle above
/// `i32::MAX`.
fn number(value: &str) -> Option<i64> {
    value.parse().ok()
}

/// Splits one sequence into its metadata and payload.
///
/// Exactly one leading `ESC ] 72 ;` and one trailing `ESC \`, `BEL`, or C1 ST
/// is stripped. Returns `None` for another sequence, a missing terminator, or
/// metadata that is not UTF-8.
#[must_use]
pub fn split_sequence(sequence: &[u8]) -> Option<(&str, &[u8])> {
    let rest = sequence.strip_prefix(PREFIX)?;
    let body =
        rest.strip_suffix(TERMINATOR).or_else(|| rest.strip_suffix(b"\x07")).or_else(|| rest.strip_suffix(b"\x9c"))?;
    let (meta, payload) = match body.iter().position(|byte| *byte == b';') {
        Some(index) => (body.get(..index)?, body.get(index.saturating_add(1)..)?),
        None => (body, &[][..]),
    };
    Some((std::str::from_utf8(meta).ok()?, payload))
}

/// One ASCII-whitespace-trimmed line without its line ending.
#[must_use]
pub fn trim_line(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let mut start = 0;
    let mut end = line.len();
    while start < end && line.get(start).is_some_and(u8::is_ascii_whitespace) {
        start = start.saturating_add(1);
    }
    while end > start && line.get(end.saturating_sub(1)).is_some_and(u8::is_ascii_whitespace) {
        end = end.saturating_sub(1);
    }
    line.get(start..end).unwrap_or(&[])
}

/// The non-empty, non-comment lines of a URI-list payload.
#[must_use]
pub fn uri_list_lines(text: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// The paths of a dropped URI list.
///
/// `file://` lines decode first; only when none did do bare absolute lines
/// count, which some sources send as `text/plain`. Blank lines and lines
/// starting with `#` are comments.
#[must_use]
pub fn decode_uri_list(text: &[u8]) -> Vec<PathBuf> {
    let mut uris = Vec::new();
    let mut bare = Vec::new();
    for line in text.split(|byte| *byte == b'\n') {
        let line = trim_line(line);
        if line.is_empty() || line.first() == Some(&b'#') {
            continue;
        }
        if line.starts_with(b"file://") {
            if let Ok(line) = std::str::from_utf8(line)
                && let Ok(path) = file_uri_to_path(line)
            {
                uris.push(path);
            }
        } else if line.first() == Some(&b'/') {
            bare.push(PathBuf::from(OsString::from_vec(line.to_vec())));
        }
    }
    if uris.is_empty() { bare } else { uris }
}
#[cfg(test)]
mod tests {
    use super::{
        MIME_URI_LIST, MetaKind, agree_drag, agree_incoming, agree_self_drop, badge, cancel_drag, cancel_drop,
        decode_uri_list, disable_frames, enable_frames, finish_incoming, finish_self_drop, parse_meta, present,
        reject_hover, release_remote_dir, request_remote, request_remote_child, serve_data, serve_end, serve_error,
        serve_stream, split_sequence, start_drag, start_incoming,
    };
    use std::path::PathBuf;

    #[test]
    fn a_uri_list_ends_directories_with_a_slash() {
        let payload = super::super::state::Payload::new(vec![
            super::super::state::PendingItem::real(PathBuf::from("/t/a b"), false),
            super::super::state::PendingItem::real(PathBuf::from("/t/dir"), true),
        ]);
        assert_eq!(super::uri_list(&payload), b"file:///t/a%20b\r\nfile:///t/dir/\r\n");
    }

    #[test]
    fn a_uri_list_never_carries_a_member_uri() {
        let payload = super::super::state::Payload::new(vec![
            super::super::state::PendingItem::member("/t/a.zip".into(), "one.txt".into(), false),
            super::super::state::PendingItem::real(PathBuf::from("/t/real.txt"), false),
        ]);
        assert_eq!(super::uri_list(&payload), b"file:///t/real.txt\r\n");
    }

    #[test]
    fn a_uri_list_keeps_one_trailing_slash() {
        let payload = super::super::state::Payload::new(vec![super::super::state::PendingItem::real(
            PathBuf::from("/t/dir/"),
            true,
        )]);
        assert_eq!(super::uri_list(&payload), b"file:///t/dir/\r\n");
    }

    /// The base64 of 3072 `a` bytes: exactly the 4096 character chunk limit.
    fn at_limit() -> String {
        "YWFh".repeat(1024)
    }

    #[test]
    fn enable_frames_name_the_machine_id() {
        assert_eq!(
            enable_frames("1:ab"),
            [
                b"\x1b]72;t=o:x=1;1:ab\x1b\\".to_vec(),
                b"\x1b]72;t=a\x1b\\".to_vec(),
                b"\x1b]72;t=a:x=1;1:ab\x1b\\".to_vec(),
            ]
        );
    }

    #[test]
    fn enable_frames_omit_the_id_when_it_is_unknown() {
        assert_eq!(
            enable_frames(""),
            [b"\x1b]72;t=o:x=1\x1b\\".to_vec(), b"\x1b]72;t=a\x1b\\".to_vec(), b"\x1b]72;t=a:x=1\x1b\\".to_vec(),]
        );
    }

    #[test]
    fn disable_frames_turn_both_sides_off() {
        assert_eq!(disable_frames(), [b"\x1b]72;t=o:x=2\x1b\\".to_vec(), b"\x1b]72;t=A\x1b\\".to_vec()]);
    }

    #[test]
    fn the_negotiation_frames_are_byte_exact() {
        assert_eq!(agree_drag(), b"\x1b]72;t=o:o=3;text/uri-list\x1b\\");
        assert_eq!(start_drag(), b"\x1b]72;t=P:x=-1\x1b\\");
        assert_eq!(agree_self_drop(), b"\x1b]72;t=m:o=2;text/uri-list\x1b\\");
        assert_eq!(reject_hover(), b"\x1b]72;t=m:o=0\x1b\\");
        assert_eq!(finish_self_drop(), b"\x1b]72;t=r:o=2\x1b\\");
        assert_eq!(cancel_drop(), b"\x1b]72;t=r:o=0\x1b\\");
        assert_eq!(cancel_drag(), b"\x1b]72;t=E:y=-1\x1b\\");
        assert_eq!(agree_incoming(), b"\x1b]72;t=m:o=1;text/uri-list\x1b\\");
        assert_eq!(start_incoming(2), b"\x1b]72;t=r:x=2\x1b\\");
        assert_eq!(finish_incoming(), b"\x1b]72;t=r:o=1\x1b\\");
        assert_eq!(MIME_URI_LIST, "text/uri-list");
    }

    #[test]
    fn the_remote_frames_are_byte_exact() {
        assert_eq!(request_remote(1, 2), b"\x1b]72;t=r:x=1:y=2\x1b\\");
        assert_eq!(request_remote_child(5, 2), b"\x1b]72;t=r:Y=5:x=2\x1b\\");
        assert_eq!(release_remote_dir(5), b"\x1b]72;t=r:Y=5\x1b\\");
        assert_eq!(serve_error("ENOENT"), b"\x1b]72;t=E;ENOENT\x1b\\");
    }

    #[test]
    fn a_badge_sizes_its_label_and_encodes_it_unpadded() {
        assert_eq!(badge(1), b"\x1b]72;t=p:x=-1:y=0:X=8:Y=1:o=0:m=0;MSBpdGVt\x1b\\");
        assert_eq!(badge(3), b"\x1b]72;t=p:x=-1:y=0:X=9:Y=1:o=0:m=0;MyBpdGVtcw\x1b\\");
    }

    #[test]
    fn present_encodes_unpadded_and_ends_with_an_empty_frame() {
        assert_eq!(
            present(b"file:///tmp"),
            [b"\x1b]72;t=p:x=0:m=0;ZmlsZTovLy90bXA\x1b\\".to_vec(), b"\x1b]72;t=p:x=0:m=0\x1b\\".to_vec(),]
        );
        assert_eq!(present(b""), [b"\x1b]72;t=p:x=0:m=0\x1b\\".to_vec()]);
    }

    #[test]
    fn empty_served_content_still_names_its_kind() {
        assert_eq!(
            serve_data("t=r:x=1:X=3", b""),
            [b"\x1b]72;t=r:x=1:X=3:m=1;\x1b\\".to_vec(), b"\x1b]72;t=r:x=1:X=3:m=0\x1b\\".to_vec(),],
            "a bare terminator would leave the receiver without a kind"
        );
    }

    #[test]
    fn a_payload_at_the_chunk_limit_stays_one_chunk() {
        // 3072 bytes encode to exactly 4096 characters, the limit.
        let frames = present(&[b'a'; 3072]);
        assert_eq!(frames.len(), 2, "one data frame and the end");
        assert_eq!(frames.first(), Some(&format!("\x1b]72;t=p:x=0:m=0;{}\x1b\\", at_limit()).into_bytes()));
        assert_eq!(frames.get(1), Some(&b"\x1b]72;t=p:x=0:m=0\x1b\\".to_vec()));
    }

    #[test]
    fn a_payload_past_the_chunk_limit_splits() {
        // 3073 bytes encode to 4098 characters: one full chunk and two over.
        let frames = serve_data("t=r:x=1", &[b'a'; 3073]);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames.first(), Some(&format!("\x1b]72;t=r:x=1:m=1;{}\x1b\\", at_limit()).into_bytes()));
        assert_eq!(frames.get(1), Some(&b"\x1b]72;t=r:x=1:m=0;YQ\x1b\\".to_vec()));
        assert_eq!(frames.get(2), Some(&b"\x1b]72;t=r:x=1:m=0\x1b\\".to_vec()));
    }

    #[test]
    fn served_data_chunks_and_ends_empty() {
        assert_eq!(
            serve_data("t=k:x=1", b"abc"),
            [b"\x1b]72;t=k:x=1:m=0;YWJj\x1b\\".to_vec(), b"\x1b]72;t=k:x=1:m=0\x1b\\".to_vec(),]
        );
        assert_eq!(
            serve_data("t=e:y=0", b""),
            [b"\x1b]72;t=e:y=0:m=1;\x1b\\".to_vec(), b"\x1b]72;t=e:y=0:m=0\x1b\\".to_vec()],
            "empty content still names its kind before the terminator"
        );
    }

    #[test]
    fn a_streamed_serve_flags_every_piece_and_ends_once() {
        assert_eq!(serve_stream("t=k:x=1", b"abc"), [b"\x1b]72;t=k:x=1:m=1;YWJj\x1b\\".to_vec()]);
        assert_eq!(serve_stream("t=k:x=1", b""), Vec::<Vec<u8>>::new(), "no piece writes nothing");
        assert_eq!(serve_end("t=k:x=1"), b"\x1b]72;t=k:x=1:m=0\x1b\\");
    }

    #[test]
    fn whole_group_pieces_concatenate_into_the_same_payload() {
        // Two pieces of whole 3-byte groups decode independently and join to
        // the encoding of their concatenation, which is what a streamed file
        // needs.
        use base64::Engine;
        let first = [b'a'; 9];
        let second = [b'b'; 6];
        let mut joined = Vec::new();
        for piece in [&first[..], &second[..]] {
            let frames = serve_stream("t=k:x=1", piece);
            let frame = frames.first().expect("a piece writes one frame");
            let (_, payload) = split_sequence(frame).expect("the frame parses");
            joined
                .extend_from_slice(&base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload).expect("decodes"));
        }
        assert_eq!(joined, [first.as_slice(), second.as_slice()].concat());
    }

    #[test]
    fn metadata_keys_arrive_in_any_order_and_unknown_keys_are_ignored() {
        let meta = parse_meta("m=1:z=9:X=0:o=3:t=o:x=3");
        assert_eq!(meta.kind, MetaKind::Op);
        assert!(meta.more);
        assert_eq!(meta.pixel_x, Some(0));
        assert_eq!(meta.x, Some(3));
        assert_eq!(meta.op, Some(3));
    }

    #[test]
    fn every_t_key_maps_to_its_kind() {
        for (meta, kind) in [
            ("t=o:x=1", MetaKind::Offer),
            ("t=o:o=3", MetaKind::Op),
            ("t=M", MetaKind::Landed),
            ("t=e:x=1:y=0", MetaKind::DragEvent),
            ("t=e:x=2:o=2", MetaKind::Op),
            ("t=e:x=3", MetaKind::DragEvent),
            ("t=e:x=4", MetaKind::End),
            ("t=e:x=5:y=0", MetaKind::SendRequest),
            ("t=p:x=0", MetaKind::Present),
            ("t=P:x=-1", MetaKind::DragStart),
            ("t=m:x=1", MetaKind::Enter),
            ("t=m:o=1", MetaKind::Ready),
            ("t=r:x=1", MetaKind::Request),
            ("t=R:x=1", MetaKind::Report),
            ("t=k:x=1", MetaKind::Serve),
            ("m=1", MetaKind::Continue),
            ("t=q:i=1", MetaKind::Query),
            ("t=E:y=0", MetaKind::Error),
            ("t=z", MetaKind::Unknown),
            ("", MetaKind::Continue),
        ] {
            assert_eq!(parse_meta(meta).kind, kind, "{meta}");
        }
    }

    #[test]
    fn absent_numbers_stay_none_while_zero_is_a_value() {
        let absent = parse_meta("t=m:x=1");
        assert_eq!((absent.x, absent.pixel_x, absent.pixel_y), (Some(1), None, None));
        let zero = parse_meta("t=r:x=1:X=0");
        assert_eq!(zero.pixel_x, Some(0));
        assert_eq!(zero.handle, None, "0 names a file, not a handle");
    }

    #[test]
    fn an_absent_operation_rejects() {
        assert_eq!(parse_meta("t=m:o=1").op, Some(1));
        assert_eq!(parse_meta("t=m").op, None);
    }

    #[test]
    fn a_handle_comes_from_y_or_from_a_serve_x_above_one() {
        assert_eq!(parse_meta("t=r:Y=5:x=2").handle, Some(5));
        assert_eq!(parse_meta("t=k:x=1:X=42").handle, Some(42));
        assert_eq!(parse_meta("t=k:x=1:X=1").handle, None);
    }

    #[test]
    fn a_handle_above_i32_max_is_still_a_handle() {
        let big = u32::MAX;
        assert_eq!(parse_meta(&format!("t=r:Y={big}:x=2")).handle, Some(i64::from(big)));
        assert_eq!(parse_meta(&format!("t=k:x=1:X={big}")).handle, Some(i64::from(big)));
    }

    #[test]
    fn a_lone_ok_is_an_ack_not_an_error() {
        let meta = parse_meta("t=E");
        assert!(meta.acknowledged(b"OK"));
        assert!(meta.acknowledged(b""));
        assert!(!meta.acknowledged(b"ENOENT"));
    }

    #[test]
    fn both_terminators_parse() {
        assert_eq!(
            split_sequence(b"\x1b]72;t=m:o=2;text/uri-list\x1b\\"),
            Some(("t=m:o=2", b"text/uri-list".as_slice()))
        );
        assert_eq!(split_sequence(b"\x1b]72;t=m:o=2\x07"), Some(("t=m:o=2", b"".as_slice())));
        assert_eq!(split_sequence(b"\x1b]72;t=m:o=2\x9c"), Some(("t=m:o=2", b"".as_slice())));
    }

    #[test]
    fn exactly_one_prefix_and_terminator_are_stripped() {
        assert_eq!(split_sequence(b"\x1b]72;\x1b]72;t=a\x1b\\"), Some(("\x1b]72", b"t=a".as_slice())));
        assert_eq!(split_sequence(b"]72;t=a\x1b\\"), None);
        assert_eq!(split_sequence(b"\x1b]72;t=a"), None);
        assert_eq!(split_sequence(b"\x1b]72;\x9c"), Some(("", b"".as_slice())));
    }

    #[test]
    fn a_uri_list_decodes_percent_escapes_and_skips_other_schemes() {
        assert_eq!(
            decode_uri_list(b"file:///tmp/a%20b\r\nhttp://x/y\r\ngarbage\r\nfile:///tmp/c"),
            [PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")]
        );
        assert_eq!(decode_uri_list(b"file://localhost/tmp/z"), [PathBuf::from("/tmp/z")]);
    }

    #[test]
    fn bare_absolute_lines_count_only_without_a_file_line() {
        assert_eq!(decode_uri_list(b"/tmp/a\r\n/tmp/b c"), [PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b c")]);
        assert_eq!(decode_uri_list(b"/tmp/a\r\nfile:///tmp/b"), [PathBuf::from("/tmp/b")]);
        assert_eq!(decode_uri_list(b""), Vec::<PathBuf>::new());
    }
    #[test]
    fn uri_list_comment_and_blank_lines_are_ignored() {
        assert_eq!(
            decode_uri_list(b"# comment\r\n\r\n  file:///tmp/a%20b  \r\n# another\nfile:///tmp/c\n"),
            [PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")]
        );
        assert_eq!(decode_uri_list(b"# /tmp/a\r\n\r\n/tmp/b\r\n"), [PathBuf::from("/tmp/b")]);
        assert_eq!(super::uri_list_lines(b"# comment\r\n\r\n file:///far/x \n"), vec!["file:///far/x".to_owned()]);
    }

    #[test]
    fn a_bare_uri_list_line_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let line = b"/tmp/a\xffb\r\n";
        let decoded = decode_uri_list(line);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded.first().map(|path| path.as_os_str().as_bytes()), Some(&b"/tmp/a\xffb"[..]));
    }
}
