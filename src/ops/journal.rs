//! Version 1 persistent undo journal: codec, validation, and atomic file work.
//!
//! ## States and events
//!
//! The journal is a document with one version, an undo stack, and a redo stack.
//! [`render_journal`] encodes a snapshot deterministically, trimming the oldest
//! batches until the document fits [`JOURNAL_MAX_BYTES`]. Parsing validates one
//! document against `now` and drops invalid or expired batches one at a time.
//! [`read_journal_at`] reads the whole file or nothing; [`write_journal_at`]
//! replaces it atomically through a sibling temporary file;
//! [`clear_journal_at`] removes it.
//!
//! ## Invariants
//!
//! - The encoded path is the injective `path_display` form, so non-UTF-8 names
//!   survive exactly.
//! - Every field is type-checked before it becomes an [`UndoStep`]; an unknown
//!   operation or a bad number drops only its batch.
//! - Unknown versions read as empty, and a malformed document warns once.
//! - A batch expires when `now - at > JOURNAL_MAX_AGE_MS`; exactly seven days
//!   old is still live.
//! - Both stacks keep at most [`JOURNAL_MAX_BATCHES`] entries, newest kept.
//! - The rendered document always parses back, and a batch too large to fit
//!   alone leaves an empty document, never a truncated one.
//! - A write creates the parent directory, claims a unique temporary name,
//!   applies mode `0600`, and atomically renames over the target.

use crate::fs::identity::{BirthTime, FileId};
use crate::fs::path_display;
use crate::json::Json;
use crate::ops::{CreateKind, HISTORY_CAP, HistorySnapshot, UndoBatch, UndoStep};
use crate::places::PlacesEnvironment;
use crate::sys::{dir, file};
use rustix::fs::Mode;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The document version this build writes and reads.
pub const JOURNAL_VERSION: usize = 1;

/// The longest age a batch may have before the journal drops it.
pub const JOURNAL_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// The most batches kept per stack.
pub const JOURNAL_MAX_BATCHES: usize = HISTORY_CAP;

/// The largest journal document, in bytes.
pub const JOURNAL_MAX_BYTES: usize = 256 * 1024;

/// One serial per temporary journal file.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Owner-only mode for the journal file.
const FILE_MODE: Mode = Mode::from_raw_mode(0o600);

/// Where the journal lives under the state home.
#[must_use]
pub fn journal_path(environment: &PlacesEnvironment) -> PathBuf {
    environment.state_home().join("tfm").join("undo-journal.json")
}

/// Read the journal for one environment.
#[must_use]
pub fn read_journal(environment: &PlacesEnvironment, now: u64) -> HistorySnapshot {
    read_journal_at(&journal_path(environment), now)
}

/// Write the journal for one environment.
///
/// # Errors
///
/// The failing directory or file syscall.
pub fn write_journal(environment: &PlacesEnvironment, snapshot: &HistorySnapshot) -> Result<(), Errno> {
    write_journal_at(&journal_path(environment), snapshot)
}

/// Clear the journal for one environment.
///
/// # Errors
///
/// The failing parent open or unlink except `ENOENT`.
pub fn clear_journal(environment: &PlacesEnvironment) -> Result<(), Errno> {
    clear_journal_at(&journal_path(environment))
}

/// Read one journal file, returning empty when it is missing or unusable.
#[must_use]
pub fn read_journal_at(path: &Path, now: u64) -> HistorySnapshot {
    if validate_journal_path(path).is_err() {
        return HistorySnapshot::default();
    }
    let fd = match file::open_read(path) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return HistorySnapshot::default(),
        Err(_) => return HistorySnapshot::default(),
    };
    let Ok(read) = file::read_capped(&fd, JOURNAL_MAX_BYTES) else {
        return HistorySnapshot::default();
    };
    if read.truncated {
        crate::log::warn("journal", "ignoring a journal larger than the file cap");
        return HistorySnapshot::default();
    }
    let Ok(text) = std::str::from_utf8(&read.bytes) else {
        crate::log::warn("journal", "ignoring a journal that is not UTF-8");
        return HistorySnapshot::default();
    };
    parse_journal(text, now)
}

/// Render one snapshot as a deterministic version 1 document.
///
/// Each stack is capped at [`JOURNAL_MAX_BATCHES`] newest entries, then the
/// oldest batches are trimmed until the bytes fit [`JOURNAL_MAX_BYTES`]. When
/// the newest batch alone does not fit, the empty document is returned.
#[must_use]
pub fn render_journal(snapshot: &HistorySnapshot) -> String {
    let mut undo = keep_newest(&snapshot.undo);
    let mut redo = keep_newest(&snapshot.redo);
    loop {
        let text = render_stacks(&undo, &redo);
        if text.len() <= JOURNAL_MAX_BYTES || (undo.is_empty() && redo.is_empty()) {
            return text;
        }
        trim_oldest(&mut undo, &mut redo);
    }
}

/// Write one snapshot atomically at `path`.
///
/// # Errors
///
/// The failing directory or file syscall.
pub fn write_journal_at(path: &Path, snapshot: &HistorySnapshot) -> Result<(), Errno> {
    validate_journal_path(path)?;
    let rendered = render_journal(snapshot);
    let bytes = rendered.as_bytes();
    let parent = parent_dir(path);
    let anchor_fd = dir::open_dir(Path::new("/"))?;
    dir::create_dir_all_at_following(&anchor_fd, parent)?;
    let directory = dir::open_dir(parent)?;
    let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temporary = PathBuf::from(format!("undo-journal.json.{}.{serial}.tmp", std::process::id()));
    let name = path.file_name().unwrap_or_else(|| OsStr::new("undo-journal.json"));
    file::write_atomic_vectored_with(&directory, &temporary, Path::new(name), &[bytes], FILE_MODE)
}

/// Remove the journal at `path`, accepting an absent file or parent.
///
/// # Errors
///
/// The failing parent open or unlink except `ENOENT`.
pub fn clear_journal_at(path: &Path) -> Result<(), Errno> {
    validate_journal_path(path)?;
    let parent = parent_dir(path);
    let directory = match dir::open_dir(parent) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some(name) = path.file_name() else {
        return Ok(());
    };
    match dir::remove_file_at(&directory, Path::new(name)) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error),
    }
}

/// A journal path must be absolute and name one file.
fn validate_journal_path(path: &Path) -> Result<(), Errno> {
    if path.as_os_str().is_empty() || !path.is_absolute() || path.file_name().is_none() {
        return Err(Errno::INVAL);
    }
    Ok(())
}

/// Read one document, dropping malformed or expired batches individually.
#[must_use]
fn parse_journal(text: &str, now: u64) -> HistorySnapshot {
    let Some(root) = Json::parse(text) else {
        crate::log::warn("journal", "ignoring a malformed undo journal");
        return HistorySnapshot::default();
    };
    let Some(version) = root.get("version").and_then(Json::as_usize) else {
        crate::log::warn("journal", "ignoring a journal with a missing version");
        return HistorySnapshot::default();
    };
    if version != JOURNAL_VERSION {
        return HistorySnapshot::default();
    }
    let Some(undo) = root.get("undo").and_then(Json::as_array) else {
        crate::log::warn("journal", "ignoring a journal without an undo list");
        return HistorySnapshot::default();
    };
    let redo = match root.get("redo") {
        None => Some(&[][..]),
        Some(value) => value.as_array(),
    };
    let Some(redo) = redo else {
        crate::log::warn("journal", "ignoring a journal with a non-list redo");
        return HistorySnapshot::default();
    };
    let undo = decode_stack(undo, now);
    let redo = decode_stack(redo, now);
    HistorySnapshot { undo, redo }
}

fn decode_stack(raw: &[Json], now: u64) -> Vec<UndoBatch> {
    let mut batches: Vec<UndoBatch> = raw.iter().filter_map(|value| decode_batch(value, now)).collect();
    let excess = batches.len().saturating_sub(JOURNAL_MAX_BATCHES);
    if excess > 0 {
        batches.drain(..excess);
    }
    batches
}

fn decode_batch(value: &Json, now: u64) -> Option<UndoBatch> {
    let label = value.get("label")?.as_str()?.to_owned();
    let at = value.get("at")?.as_u64()?;
    if now.saturating_sub(at) > JOURNAL_MAX_AGE_MS {
        return None;
    }
    let raw_steps = value.get("steps")?.as_array()?;
    if raw_steps.is_empty() {
        return None;
    }
    let steps = raw_steps.iter().map(decode_step).collect::<Option<Vec<_>>>()?;
    Some(UndoBatch::recorded(label, at, steps))
}

fn decode_step(value: &Json) -> Option<UndoStep> {
    let op = value.get("op")?.as_str()?;
    match op {
        "copy" => {
            let from = decode_path(value.get("from")?)?;
            let path = decode_path(value.get("path")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            let source_identity = match value.get("sourceIdentity") {
                None | Some(Json::Null) => None,
                Some(value) => Some(decode_identity(value)?),
            };
            Some(UndoStep::CopyLanded { from, path, identity, source_identity })
        }
        "move" => {
            let from = decode_path(value.get("from")?)?;
            let to = decode_path(value.get("to")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            Some(UndoStep::MoveLanded { from, to, identity })
        }
        "trash" => {
            let original = decode_path(value.get("original")?)?;
            let trash_name = decode_path(value.get("trashName")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            Some(UndoStep::Trashed { original, trash_name, identity })
        }
        "restore" => {
            let original = decode_path(value.get("original")?)?;
            let trash_name = decode_path(value.get("trashName")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            Some(UndoStep::Restored { original, trash_name, identity })
        }
        "create" => {
            let path = decode_path(value.get("path")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            let kind = match value.get("kind")?.as_str()? {
                "file" => CreateKind::File,
                "folder" => CreateKind::Folder,
                _ => return None,
            };
            Some(UndoStep::Created { path, identity, kind })
        }
        "rename" => {
            let from = decode_path(value.get("from")?)?;
            let to = decode_path(value.get("to")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            Some(UndoStep::Renamed { from, to, identity })
        }
        "extract" => {
            let path = decode_path(value.get("path")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            Some(UndoStep::Extracted { path, identity })
        }
        "victim" => {
            let trash_name = decode_path(value.get("trashName")?)?;
            let original = decode_path(value.get("original")?)?;
            let identity = decode_identity(value.get("identity")?)?;
            Some(UndoStep::VictimStashed { trash_name, original, identity })
        }
        _ => None,
    }
}

fn decode_path(value: &Json) -> Option<PathBuf> {
    let text = value.as_str()?;
    path_display::decode_os_string(text).ok().map(PathBuf::from)
}

fn decode_identity(value: &Json) -> Option<FileId> {
    let device = value.get("device")?.as_u64()?;
    let inode = value.get("inode")?.as_u64()?;
    let birth = match value.get("birth") {
        None | Some(Json::Null) => None,
        Some(birth) => Some(decode_birth(birth)?),
    };
    Some(FileId { device, inode, birth })
}

fn decode_birth(value: &Json) -> Option<BirthTime> {
    let seconds = value.get("seconds")?.as_i64()?;
    if seconds < 0 {
        return None;
    }
    let nanos = value.get("nanos")?.as_u64()?;
    if nanos >= 1_000_000_000 {
        return None;
    }
    Some(BirthTime { seconds, nanos: u32::try_from(nanos).ok()? })
}

fn render_stacks(undo: &[UndoBatch], redo: &[UndoBatch]) -> String {
    let members = vec![
        ("version".to_owned(), Json::Integer(JOURNAL_VERSION)),
        ("undo".to_owned(), Json::Array(undo.iter().map(encode_batch).collect())),
        ("redo".to_owned(), Json::Array(redo.iter().map(encode_batch).collect())),
    ];
    Json::Object(members).render()
}

fn encode_batch(batch: &UndoBatch) -> Json {
    Json::Object(vec![
        ("label".to_owned(), Json::String(batch.label.clone())),
        ("at".to_owned(), encode_u64(batch.at)),
        ("steps".to_owned(), Json::Array(batch.steps.iter().map(encode_step).collect())),
    ])
}

fn encode_step(step: &UndoStep) -> Json {
    match step {
        UndoStep::CopyLanded { from, path, identity, source_identity } => {
            let mut members = vec![
                ("op".to_owned(), Json::String("copy".to_owned())),
                ("from".to_owned(), encode_path(from)),
                ("path".to_owned(), encode_path(path)),
                ("identity".to_owned(), encode_identity(*identity)),
            ];
            if let Some(source_identity) = source_identity {
                members.push(("sourceIdentity".to_owned(), encode_identity(*source_identity)));
            }
            Json::Object(members)
        }
        UndoStep::MoveLanded { from, to, identity } => step_object(
            "move",
            vec![
                ("from".to_owned(), encode_path(from)),
                ("to".to_owned(), encode_path(to)),
                ("identity".to_owned(), encode_identity(*identity)),
            ],
        ),
        UndoStep::Trashed { original, trash_name, identity } => step_object(
            "trash",
            vec![
                ("original".to_owned(), encode_path(original)),
                ("trashName".to_owned(), encode_path(trash_name)),
                ("identity".to_owned(), encode_identity(*identity)),
            ],
        ),
        UndoStep::Restored { original, trash_name, identity } => step_object(
            "restore",
            vec![
                ("original".to_owned(), encode_path(original)),
                ("trashName".to_owned(), encode_path(trash_name)),
                ("identity".to_owned(), encode_identity(*identity)),
            ],
        ),
        UndoStep::Created { path, identity, kind } => step_object(
            "create",
            vec![
                ("path".to_owned(), encode_path(path)),
                ("identity".to_owned(), encode_identity(*identity)),
                ("kind".to_owned(), Json::String(if *kind == CreateKind::File { "file" } else { "folder" }.to_owned())),
            ],
        ),
        UndoStep::Renamed { from, to, identity } => step_object(
            "rename",
            vec![
                ("from".to_owned(), encode_path(from)),
                ("to".to_owned(), encode_path(to)),
                ("identity".to_owned(), encode_identity(*identity)),
            ],
        ),
        UndoStep::Extracted { path, identity } => step_object(
            "extract",
            vec![("path".to_owned(), encode_path(path)), ("identity".to_owned(), encode_identity(*identity))],
        ),
        UndoStep::VictimStashed { trash_name, original, identity } => step_object(
            "victim",
            vec![
                ("trashName".to_owned(), encode_path(trash_name)),
                ("original".to_owned(), encode_path(original)),
                ("identity".to_owned(), encode_identity(*identity)),
            ],
        ),
    }
}

fn step_object(op: &str, mut members: Vec<(String, Json)>) -> Json {
    let mut all = Vec::with_capacity(members.len() + 1);
    all.push(("op".to_owned(), Json::String(op.to_owned())));
    all.append(&mut members);
    Json::Object(all)
}

fn encode_path(path: &Path) -> Json {
    Json::String(path_display::encode_path(path))
}

fn encode_identity(identity: FileId) -> Json {
    let mut members =
        vec![("device".to_owned(), encode_u64(identity.device)), ("inode".to_owned(), encode_u64(identity.inode))];
    if let Some(birth) = identity.birth {
        members.push((
            "birth".to_owned(),
            Json::Object(vec![
                ("seconds".to_owned(), encode_i64(birth.seconds)),
                ("nanos".to_owned(), encode_u64(u64::from(birth.nanos))),
            ]),
        ));
    }
    Json::Object(members)
}

fn encode_u64(value: u64) -> Json {
    Json::Integer(usize::try_from(value).unwrap_or(usize::MAX))
}

fn encode_i64(value: i64) -> Json {
    match usize::try_from(value) {
        Ok(value) => Json::Integer(value),
        Err(_) => {
            #[allow(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "JSON numbers carry negative integers as floats"
            )]
            let number = value as f64;
            Json::Number(number)
        }
    }
}

fn keep_newest(stack: &[UndoBatch]) -> Vec<UndoBatch> {
    let start = stack.len().saturating_sub(JOURNAL_MAX_BATCHES);
    stack.get(start..).unwrap_or_default().to_vec()
}

fn trim_oldest(undo: &mut Vec<UndoBatch>, redo: &mut Vec<UndoBatch>) {
    let undo_oldest = oldest_position(undo);
    let redo_oldest = oldest_position(redo);
    match (undo_oldest, redo_oldest) {
        (Some(undo_index), Some(redo_index)) => {
            let undo_at = undo.get(undo_index).map_or(u64::MAX, |batch| batch.at);
            let redo_at = redo.get(redo_index).map_or(u64::MAX, |batch| batch.at);
            if undo_at <= redo_at {
                let _ = undo.remove(undo_index);
            } else {
                let _ = redo.remove(redo_index);
            }
        }
        (Some(index), None) => {
            let _ = undo.remove(index);
        }
        (None, Some(index)) => {
            let _ = redo.remove(index);
        }
        (None, None) => {}
    }
}

fn oldest_position(stack: &[UndoBatch]) -> Option<usize> {
    stack.iter().enumerate().min_by_key(|(index, batch)| (batch.at, *index)).map(|(index, _)| index)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::{
        JOURNAL_MAX_AGE_MS, JOURNAL_MAX_BATCHES, JOURNAL_MAX_BYTES, JOURNAL_VERSION, clear_journal_at, parse_journal,
        read_journal_at, render_journal, write_journal_at,
    };
    use crate::fs::identity::{BirthTime, FileId};
    use crate::ops::{CreateKind, HistorySnapshot, UndoBatch, UndoStep};
    use rustix::io::Errno;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Tree(PathBuf);

    impl Tree {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tfm-journal-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the tree creates");
            Self(path)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn id(inode: u64, birth: Option<(i64, u32)>) -> FileId {
        FileId { device: 42, inode, birth: birth.map(|(seconds, nanos)| BirthTime { seconds, nanos }) }
    }

    fn all_steps() -> Vec<UndoStep> {
        vec![
            UndoStep::CopyLanded {
                from: PathBuf::from("/a"),
                path: PathBuf::from("/b"),
                identity: id(1, Some((10, 5))),
                source_identity: Some(id(2, None)),
            },
            UndoStep::MoveLanded { from: PathBuf::from("/c"), to: PathBuf::from("/d"), identity: id(3, Some((11, 0))) },
            UndoStep::Trashed {
                original: PathBuf::from("/e"),
                trash_name: PathBuf::from("/trash/files/e"),
                identity: id(4, None),
            },
            UndoStep::Restored {
                original: PathBuf::from("/f"),
                trash_name: PathBuf::from("/trash/files/f"),
                identity: id(5, Some((12, 999_999_999))),
            },
            UndoStep::Created { path: PathBuf::from("/g"), identity: id(6, None), kind: CreateKind::File },
            UndoStep::Created { path: PathBuf::from("/h"), identity: id(7, Some((13, 1))), kind: CreateKind::Folder },
            UndoStep::Renamed { from: PathBuf::from("/i"), to: PathBuf::from("/j"), identity: id(8, None) },
            UndoStep::Extracted { path: PathBuf::from("/k"), identity: id(9, Some((14, 2))) },
            UndoStep::VictimStashed {
                trash_name: PathBuf::from("/trash/files/v"),
                original: PathBuf::from("/v"),
                identity: id(10, None),
            },
        ]
    }

    fn batch(label: &str, at: u64, steps: Vec<UndoStep>) -> UndoBatch {
        UndoBatch::recorded(label, at, steps)
    }

    fn simple(label: &str, at: u64) -> UndoBatch {
        batch(label, at, vec![UndoStep::Extracted { path: PathBuf::from(label), identity: id(1, None) }])
    }

    #[test]
    fn round_trips_every_step_variant_and_both_stacks() {
        let snapshot = HistorySnapshot {
            undo: vec![batch("Copy", 1_766_500_000_000, all_steps())],
            redo: vec![batch(
                "Move",
                1_766_500_000_001,
                vec![UndoStep::Renamed {
                    from: PathBuf::from("/one"),
                    to: PathBuf::from("/two"),
                    identity: id(99, Some((123, 456))),
                }],
            )],
        };
        let text = render_journal(&snapshot);
        let parsed = parse_journal(&text, 1_766_500_000_010);
        assert_eq!(parsed, snapshot);
        assert!(text.starts_with(&format!("{{\"version\":{JOURNAL_VERSION},")));
    }

    #[test]
    fn non_utf8_paths_round_trip_exactly() {
        let path = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0xff, b'\\', b'b']));
        let snapshot = HistorySnapshot {
            undo: vec![batch("Extract", 10, vec![UndoStep::Extracted { path: path.clone(), identity: id(1, None) }])],
            redo: Vec::new(),
        };
        let parsed = parse_journal(&render_journal(&snapshot), 20);
        let UndoStep::Extracted { path: decoded, .. } = &parsed.undo[0].steps[0] else { panic!("an extracted step") };
        assert_eq!(decoded.as_os_str().as_encoded_bytes(), path.as_os_str().as_encoded_bytes());
        assert_eq!(parsed, snapshot);
    }

    #[test]
    fn identity_and_birth_round_trip_and_validate() {
        let snapshot = HistorySnapshot {
            undo: vec![batch(
                "Create",
                10,
                vec![UndoStep::Created {
                    path: PathBuf::from("/birth"),
                    identity: id(7, Some((1_234_567, 42))),
                    kind: CreateKind::Folder,
                }],
            )],
            redo: Vec::new(),
        };
        let parsed = parse_journal(&render_journal(&snapshot), 20);
        assert_eq!(parsed, snapshot, "birth seconds and nanos are preserved");

        let base = render_journal(&snapshot);
        let bad_nanos = base.replace("\"nanos\":42", "\"nanos\":1000000000");
        assert_eq!(parse_journal(&bad_nanos, 20).undo.len(), 0, "a bad birth nanos drops the batch");
        let negative_seconds = base.replace("\"seconds\":1234567", "\"seconds\":-1");
        assert_eq!(parse_journal(&negative_seconds, 20).undo.len(), 0, "a negative birth second drops the batch");
        let negative_device = base.replace("\"device\":42", "\"device\":-1");
        assert_eq!(parse_journal(&negative_device, 20).undo.len(), 0, "a negative device drops the batch");
        let wrong_type = base.replace("\"inode\":7", "\"inode\":\"7\"");
        assert_eq!(parse_journal(&wrong_type, 20).undo.len(), 0, "a wrong field type drops the batch");
    }

    #[test]
    fn expiry_boundary_is_seven_days() {
        let at = 1_000_000_000;
        let snapshot = HistorySnapshot { undo: vec![simple("kept", at), simple("expired", at + 1)], redo: Vec::new() };
        let text = render_journal(&snapshot);
        let exact = parse_journal(&text, at + JOURNAL_MAX_AGE_MS);
        assert_eq!(exact.undo.len(), 2, "exactly seven days is still live");
        let over = parse_journal(&text, at + JOURNAL_MAX_AGE_MS + 1);
        assert_eq!(over.undo.len(), 1, "one millisecond over drops the batch");
        assert_eq!(over.undo[0].label, "expired");
    }

    #[test]
    fn a_malformed_step_drops_only_its_batch() {
        let good = render_journal(&HistorySnapshot { undo: vec![simple("good", 10)], redo: Vec::new() });
        let mixed = good.replace(
            &render_journal(&HistorySnapshot {
                undo: vec![simple("good", 10)],
                redo: Vec::new(),
            }),
            "{\"version\":1,\"undo\":[{\"label\":\"good\",\"at\":10,\"steps\":[{\"op\":\"extract\",\"path\":\"good\",\"identity\":{\"device\":42,\"inode\":1}}]},{\"label\":\"bad\",\"at\":11,\"steps\":[{\"op\":\"unknown\",\"path\":\"x\"}]},{\"label\":\"also\",\"at\":12,\"steps\":[]}],\"redo\":[]}",
        );
        let parsed = parse_journal(&mixed, 20);
        assert_eq!(parsed.undo.len(), 1);
        assert_eq!(parsed.undo[0].label, "good");
    }

    #[test]
    fn unknown_versions_and_broken_documents_read_empty() {
        for text in [
            "{\"version\":2,\"undo\":[],\"redo\":[]}",
            "{\"undo\":[],\"redo\":[]}",
            "{\"version\":1,\"undo\":\"no\",\"redo\":[]}",
            "{\"version\":1,\"undo\":[],\"redo\":\"no\"}",
            "not json",
        ] {
            assert_eq!(parse_journal(text, 20), HistorySnapshot::default(), "{text}");
        }
        assert_eq!(
            parse_journal("{\"version\":1,\"undo\":[{\"label\":\"a\",\"at\":1,\"steps\":[]}]}", 20).undo.len(),
            0,
            "empty step arrays are rejected"
        );
    }

    #[test]
    fn the_cap_keeps_the_newest_batches_per_stack() {
        let undo: Vec<UndoBatch> = (0..JOURNAL_MAX_BATCHES + 4)
            .map(|i| simple(&format!("u{i}"), u64::try_from(i).expect("a small test index")))
            .collect();
        let redo: Vec<UndoBatch> = (0..JOURNAL_MAX_BATCHES + 2)
            .map(|i| simple(&format!("r{i}"), u64::try_from(i).expect("a small test index")))
            .collect();
        let snapshot = HistorySnapshot { undo, redo };
        let parsed = parse_journal(&render_journal(&snapshot), 1000);
        assert_eq!(parsed.undo.len(), JOURNAL_MAX_BATCHES);
        assert_eq!(parsed.redo.len(), JOURNAL_MAX_BATCHES);
        assert_eq!(parsed.undo[0].label, "u4");
        assert_eq!(parsed.redo[0].label, "r2");
    }

    #[test]
    fn render_trims_to_the_cap_and_newest_too_large_writes_empty() {
        let big = "x".repeat(JOURNAL_MAX_BYTES / 4);
        let snapshot = HistorySnapshot {
            undo: (0..6)
                .map(|index| {
                    batch(
                        "Copy",
                        index,
                        vec![UndoStep::Extracted {
                            path: PathBuf::from(format!("{big}{index}")),
                            identity: id(1, None),
                        }],
                    )
                })
                .collect(),
            redo: Vec::new(),
        };
        let text = render_journal(&snapshot);
        assert!(text.len() <= JOURNAL_MAX_BYTES, "{} bytes fit the cap", text.len());
        let parsed = parse_journal(&text, 100);
        assert!(!parsed.undo.is_empty(), "some newest batches survive");
        assert_eq!(parsed.undo.last().expect("the newest batch").at, 5);
        assert!(text.contains("xxxx"), "the newest batch is kept");

        let newest_too_large = HistorySnapshot {
            undo: vec![batch(
                "Copy",
                1,
                vec![UndoStep::Extracted {
                    path: PathBuf::from("y".repeat(JOURNAL_MAX_BYTES + 100)),
                    identity: id(1, None),
                }],
            )],
            redo: Vec::new(),
        };
        let empty = render_journal(&newest_too_large);
        assert_eq!(parse_journal(&empty, 100), HistorySnapshot::default());
        assert_eq!(empty, format!("{{\"version\":{JOURNAL_VERSION},\"undo\":[],\"redo\":[]}}"));
    }

    #[test]
    fn missing_corrupt_oversized_reads_and_clear_missing_file() {
        let tree = Tree::new("read");
        let path = tree.0.join("tfm").join("undo-journal.json");
        assert_eq!(read_journal_at(&path, 100), HistorySnapshot::default(), "missing is empty");
        clear_journal_at(&path).expect("clearing a missing file succeeds");

        std::fs::create_dir_all(path.parent().expect("parent")).expect("parent creates");
        std::fs::write(&path, b"{not json").expect("corrupt writes");
        assert_eq!(read_journal_at(&path, 100), HistorySnapshot::default(), "corrupt is empty");

        std::fs::write(&path, [0xff, 0xfe]).expect("invalid utf8 writes");
        assert_eq!(read_journal_at(&path, 100), HistorySnapshot::default(), "invalid utf8 is empty");

        std::fs::write(&path, "x".repeat(JOURNAL_MAX_BYTES + 1)).expect("oversized writes");
        assert_eq!(read_journal_at(&path, 100), HistorySnapshot::default(), "oversized is ignored whole");

        clear_journal_at(&path).expect("clear removes it");
        assert!(!path.exists(), "the journal is gone");
        clear_journal_at(&path).expect("clearing again succeeds");
    }

    #[test]
    fn atomic_write_leaves_valid_json_mode_and_cleans_temp_on_failure() {
        use std::os::unix::fs::PermissionsExt;

        let tree = Tree::new("write");
        let path = tree.0.join("tfm").join("undo-journal.json");
        let snapshot = HistorySnapshot { undo: vec![simple("written", 10)], redo: vec![simple("redo", 11)] };
        write_journal_at(&path, &snapshot).expect("the journal writes");
        let mode = std::fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the journal is owner-only");
        assert_eq!(read_journal_at(&path, 20), snapshot);
        let entries: Vec<_> = std::fs::read_dir(path.parent().expect("parent"))
            .expect("parent reads")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert!(entries.iter().all(|name| !name.to_string_lossy().ends_with(".tmp")), "{entries:?}");

        let failing = tree.0.join("failing");
        std::fs::create_dir(&failing).expect("the target directory stands in for a file");
        let _ = write_journal_at(&failing, &snapshot).expect_err("a directory cannot be replaced by a file");
        let names: Vec<_> = std::fs::read_dir(&tree.0)
            .expect("tree reads")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert!(names.iter().all(|name| !name.to_string_lossy().ends_with(".tmp")), "temp was cleaned: {names:?}");
        assert!(Path::new(&failing).is_dir(), "the failed target is unchanged");
    }

    #[test]
    fn empty_and_relative_paths_are_rejected() {
        let snapshot = HistorySnapshot { undo: vec![simple("a", 10)], redo: Vec::new() };
        for path in [Path::new(""), Path::new("undo-journal.json"), Path::new("tfm/undo-journal.json")] {
            assert_eq!(write_journal_at(path, &snapshot), Err(Errno::INVAL), "{path:?}");
            assert_eq!(clear_journal_at(path), Err(Errno::INVAL), "{path:?}");
            assert_eq!(read_journal_at(path, 20), HistorySnapshot::default(), "{path:?}");
        }
    }

    #[test]
    fn a_symlinked_parent_is_followed_when_the_journal_writes() {
        let tree = Tree::new("symlink");
        let real = tree.0.join("real");
        std::fs::create_dir_all(&real).expect("the real state directory");
        std::os::unix::fs::symlink(&real, tree.0.join("state")).expect("the state link");
        let path = tree.0.join("state").join("tfm").join("undo-journal.json");
        let snapshot = HistorySnapshot { undo: vec![simple("linked", 10)], redo: Vec::new() };

        write_journal_at(&path, &snapshot).expect("the journal writes through the linked parent");

        assert!(real.join("tfm").join("undo-journal.json").is_file());
        assert_eq!(read_journal_at(&path, 20), snapshot);
    }
}
