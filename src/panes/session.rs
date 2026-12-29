//! The versioned session document: each pane's tabs, their histories, and
//! which pane was active.
//!
//! ## States
//!
//! - `Unknown`: the file is missing, unreadable, or declares a version this
//!   build does not read. The caller keeps its launch tab.
//! - `Restored`: a sanitized document. Every pane has at least one tab, every
//!   tab has at least one usable history entry, and every cursor and active
//!   index is inside its list.
//!
//! ## Events
//!
//! `parse` reads the declared generation: version 3 exactly, the old version 2
//! and the pre-version shapes through the legacy reader rules, and nothing for
//! any other version. `encode` writes version 3.
//!
//! ## Invariants
//!
//! 1. A restored pane never has an empty tab list.
//! 2. A restored tab never has an empty history, and its cursor names one
//!    entry.
//! 3. Every restored location passed the caller's resolver; an invalid entry
//!    is dropped, and every index that named an item is remapped through the
//!    survivors before it is clamped.
//! 4. `split` false forces the active pane to the first one.
//! 5. An unknown version is ignored whole, never half-read.

use crate::fs::location::Location;
use crate::fs::name;
use crate::fs::path_display;
use crate::json::Json;
use crate::panes::tabs::TabSet;
use crate::places::PlacesEnvironment;
use crate::sys::dir;
use crate::sys::file;
use rustix::fd::OwnedFd;
use std::path::{Path, PathBuf};

/// The generation this build writes.
pub(crate) const SESSION_VERSION: usize = 3;
/// The old TypeScript generation, still read with its own rules.
const LEGACY_VERSION: usize = 2;

/// The largest session document, in bytes.
///
/// Reading and writing share it: a document the reader could not take back
/// whole must never be written, so one cap owns both directions.
const SESSION_MAX: usize = 1024 * 1024;

/// Why a session document did not restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionReadError {
    /// The file is missing or unreadable; the ordinary first launch.
    Missing,
    /// The file is larger than `SESSION_MAX`. Its prefix is not a document,
    /// so it is never parsed as one.
    TooLarge,
    /// The bytes are not UTF-8, or no usable pane survived.
    Invalid,
}

impl SessionReadError {
    /// What to tell the user, or `None` when starting fresh is expected.
    pub(crate) const fn message(self) -> Option<&'static str> {
        match self {
            Self::Missing | Self::Invalid => None,
            Self::TooLarge => Some("The saved session is too large to restore; starting fresh."),
        }
    }
}

/// Why a session document was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionWriteError {
    /// The rendered document is over `SESSION_MAX`; writing it would make the
    /// next launch read a truncated prefix. Nothing was written.
    TooLarge {
        /// The rendered document size.
        bytes: usize,
    },
    /// The filesystem call that failed.
    Io(rustix::io::Errno),
}

impl From<rustix::io::Errno> for SessionWriteError {
    fn from(error: rustix::io::Errno) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for SessionWriteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { bytes } => {
                write!(formatter, "the document is {bytes} bytes, over the {SESSION_MAX}-byte session cap")
            }
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

/// One tab's persisted navigation history and cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabRecord {
    /// The index of the current entry.
    pub(crate) cursor: usize,
    /// The recorded entries, oldest first.
    pub(crate) history: Vec<RecordedEntry>,
}

/// One recorded navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordedEntry {
    /// The visited location.
    pub(crate) location: Location,
    /// The path to focus when this entry is replayed.
    pub(crate) selected: Option<PathBuf>,
}

/// One pane's persisted tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PaneRecord {
    /// The active tab index.
    pub(crate) active_tab: usize,
    /// The pane's tabs, never empty after sanitizing.
    pub(crate) tabs: Vec<TabRecord>,
}

/// One sanitized session document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Session {
    /// The panes, at most the two the workspace has.
    pub(crate) panes: Vec<PaneRecord>,
    /// The focused pane.
    pub(crate) active_pane: usize,
    /// Whether the workspace was split.
    pub(crate) split: bool,
}

/// Where the session file lives.
#[must_use]
pub(crate) fn session_path(environment: &PlacesEnvironment) -> PathBuf {
    environment.state_home().join("tfm").join("session.json")
}

/// Snapshot the active pane's tab set into a record.
#[must_use]
pub(crate) fn pane_record(tabs: &TabSet) -> PaneRecord {
    let records = tabs
        .iter()
        .map(|tab| {
            let history = tab.history();
            TabRecord {
                cursor: history.cursor(),
                history: history
                    .entries()
                    .iter()
                    .map(|entry| RecordedEntry { location: entry.location.clone(), selected: entry.selected.clone() })
                    .collect(),
            }
        })
        .collect();
    PaneRecord { active_tab: tabs.active_index(), tabs: records }
}

/// Render one session as a version 3 document.
#[must_use]
pub(crate) fn encode(session: &Session) -> String {
    let panes = session
        .panes
        .iter()
        .map(|pane| {
            let tabs = pane
                .tabs
                .iter()
                .map(|tab| {
                    let history = tab
                        .history
                        .iter()
                        .map(|entry| {
                            let mut members = vec![("path".to_owned(), Json::String(entry.location.label()))];
                            if let Some(selected) = &entry.selected {
                                members
                                    .push(("selected".to_owned(), Json::String(path_display::encode_path(selected))));
                            } else {
                                members.push(("selected".to_owned(), Json::Null));
                            }
                            Json::Object(members)
                        })
                        .collect();
                    Json::Object(vec![
                        ("cursor".to_owned(), number(tab.cursor)),
                        ("history".to_owned(), Json::Array(history)),
                    ])
                })
                .collect();
            Json::Object(vec![
                ("activeTab".to_owned(), number(pane.active_tab)),
                ("tabs".to_owned(), Json::Array(tabs)),
            ])
        })
        .collect();
    Json::Object(vec![
        ("version".to_owned(), number(SESSION_VERSION)),
        ("activePane".to_owned(), number(session.active_pane)),
        ("split".to_owned(), Json::Bool(session.split)),
        ("panes".to_owned(), Json::Array(panes)),
    ])
    .render()
}

/// Parse and sanitize one session document.
///
/// `resolve` validates one path text into a location; the runtime supplies the
/// path-editor resolver, so a real path must be an existing directory and a
/// virtual or archive address uses its own probe.
#[must_use]
pub(crate) fn parse(document: &str, resolve: &dyn Fn(&str) -> Option<Location>) -> Option<Session> {
    let root = Json::parse(document)?;
    match root.get("version") {
        Some(value) if value.as_usize() == Some(LEGACY_VERSION) => read_legacy(&root, resolve),
        Some(value) if value.as_usize() == Some(SESSION_VERSION) => {
            let panes = root.get("panes")?.as_array()?;
            let split = root.get("split").and_then(Json::as_bool).unwrap_or(false);
            let active_pane = if split { root.get("activePane").and_then(Json::as_usize).unwrap_or(0) } else { 0 };
            // A version 3 document records real pane slots: an unreadable
            // second pane is never mirrored over the first, while an unreadable
            // first slot is padded from the second so the right pane stays
            // right.
            finish(panes.iter().map(|pane| read_v3_pane(pane, resolve)).collect(), active_pane, split, false)
        }
        Some(_) => None,
        None => read_legacy(&root, resolve),
    }
}

/// One non-negative count as a JSON number.
///
/// The reader keeps parsed numbers as `f64`, but a count this build writes is
/// exact: it is stored as an integer so no value above 2^53 loses a digit.
fn number(value: usize) -> Json {
    Json::Integer(value)
}

/// Read one version 3 pane.
fn read_v3_pane(pane: &Json, resolve: &dyn Fn(&str) -> Option<Location>) -> Option<PaneRecord> {
    let tabs = pane.get("tabs")?.as_array()?;
    // One malformed tab is skipped; its siblings still restore. Keeping a
    // placeholder per tab lets an index follow the tab it named.
    let records: Vec<Option<TabRecord>> = tabs.iter().map(|tab| read_v3_tab(tab, resolve)).collect();
    let tabs: Vec<TabRecord> = records.iter().flatten().cloned().collect();
    if tabs.is_empty() {
        return None;
    }
    let active = remap_index(&records, pane.get("activeTab").and_then(Json::as_usize).unwrap_or(0));
    Some(PaneRecord { active_tab: active, tabs })
}

/// Read one version 3 tab, or `None` when it has no usable history.
fn read_v3_tab(tab: &Json, resolve: &dyn Fn(&str) -> Option<Location>) -> Option<TabRecord> {
    let history = tab.get("history")?.as_array()?;
    let entries: Vec<Option<RecordedEntry>> = history
        .iter()
        .map(|entry| {
            let location = resolve(entry.get("path")?.as_str()?)?;
            let selected = entry
                .get("selected")
                .and_then(Json::as_str)
                .and_then(|text| path_display::decode_os_string(text).ok())
                .map(PathBuf::from)
                .filter(|path| !path.as_os_str().is_empty())
                .filter(|path| selected_belongs(&location, path));
            Some(RecordedEntry { location, selected })
        })
        .collect();
    sanitize_tab(entries, tab.get("cursor").and_then(Json::as_usize).unwrap_or(0))
}

/// Whether a restored selected path can name an entry of the location.
fn selected_belongs(location: &Location, selected: &Path) -> bool {
    match location {
        Location::Directory(path) => selected.starts_with(path),
        // A member is selected by its synthetic `archive://` address, not by a
        // path under the archive file; a real path inside the archive's folder
        // still counts.
        Location::Archive { file, .. } => {
            selected.starts_with(file)
                || selected
                    .to_str()
                    .and_then(|text| crate::fs::archive::scheme::parse(text).ok())
                    .is_some_and(|(member_file, _)| member_file == *file)
        }
        Location::Recent | Location::Starred => selected.is_absolute(),
    }
}

/// One tab from positional entries and a requested cursor.
///
/// An entry that did not resolve leaves a `None` placeholder, so the cursor
/// follows the entry it named instead of sliding onto a neighbor.
fn sanitize_tab(entries: Vec<Option<RecordedEntry>>, cursor: usize) -> Option<TabRecord> {
    let cursor = remap_index(&entries, cursor);
    let history: Vec<RecordedEntry> = entries.into_iter().flatten().collect();
    if history.is_empty() {
        return None;
    }
    Some(TabRecord { cursor, history })
}

/// Remap one index over a list with dropped items onto the survivors.
///
/// The count of dropped items before the index is subtracted, then the result
/// is clamped: an index that named a dropped item lands on the next survivor,
/// or the last one when nothing follows.
fn remap_index<T>(items: &[Option<T>], index: usize) -> usize {
    let dropped = items.iter().take(index).filter(|item| item.is_none()).count();
    let kept = items.iter().filter(|item| item.is_some()).count();
    index.saturating_sub(dropped).min(kept.saturating_sub(1))
}

/// Read a pre-version document: `{panes}`, shared-tabs or per-tab `{tabs}`, or
/// the single `{cwd}`.
fn read_legacy(root: &Json, resolve: &dyn Fn(&str) -> Option<Location>) -> Option<Session> {
    let active_pane = root.get("activePane").and_then(Json::as_usize).unwrap_or(0).min(1);
    if let Some(panes) = root.get("panes").and_then(Json::as_array) {
        let records: Vec<Option<PaneRecord>> = panes.iter().map(|pane| read_legacy_pane(pane, resolve)).collect();
        // The old document never recorded whether the split was on: that was a
        // live config value. Restore both pane records but leave the split off
        // so a user who never used dual pane does not get it turned on.
        return finish(records, active_pane, false, true);
    }
    if let Some(tabs) = root.get("tabs").and_then(Json::as_array) {
        let active = root.get("activeTab").and_then(Json::as_usize).unwrap_or(0);
        let shared = tabs.iter().any(|tab| tab.get("panes").is_some());
        if shared {
            // Each old shared tab held one record per pane. Keep both columns
            // instead of dropping the right one, and keep the document alive
            // when only one column still resolves.
            let mut left = Vec::new();
            let mut right = Vec::new();
            for tab in tabs {
                let panes = tab.get("panes").and_then(Json::as_array).unwrap_or_default();
                left.push(panes.first().and_then(|pane| read_legacy_tab(pane, resolve)));
                right.push(panes.get(1).and_then(|pane| read_legacy_tab(pane, resolve)));
            }
            let left_active = remap_index(&left, active);
            let right_active = remap_index(&right, active);
            let left: Vec<TabRecord> = left.into_iter().flatten().collect();
            let right: Vec<TabRecord> = right.into_iter().flatten().collect();
            let left = (!left.is_empty()).then_some(PaneRecord { active_tab: left_active, tabs: left });
            let right = (!right.is_empty()).then_some(PaneRecord { active_tab: right_active, tabs: right });
            return finish(vec![left, right], active_pane, false, true);
        }
        let records: Vec<Option<TabRecord>> = tabs.iter().map(|tab| read_legacy_tab(tab, resolve)).collect();
        let active_tab = remap_index(&records, active);
        let records: Vec<TabRecord> = records.into_iter().flatten().collect();
        if records.is_empty() {
            return None;
        }
        return finish(vec![Some(PaneRecord { active_tab, tabs: records })], 0, false, false);
    }
    let cwd = root.get("cwd").and_then(Json::as_str)?;
    let location = resolve(cwd)?;
    if matches!(location, Location::Recent | Location::Starred) {
        return None;
    }
    Some(Session {
        panes: vec![PaneRecord {
            active_tab: 0,
            tabs: vec![TabRecord { cursor: 0, history: vec![RecordedEntry { location, selected: None }] }],
        }],
        active_pane: 0,
        split: false,
    })
}

/// Read one pre-version pane `{tabs, activeTab}`.
fn read_legacy_pane(pane: &Json, resolve: &dyn Fn(&str) -> Option<Location>) -> Option<PaneRecord> {
    let tabs = pane.get("tabs")?.as_array()?;
    let records: Vec<Option<TabRecord>> = tabs.iter().map(|tab| read_legacy_tab(tab, resolve)).collect();
    let active = remap_index(&records, pane.get("activeTab").and_then(Json::as_usize).unwrap_or(0));
    let records: Vec<TabRecord> = records.into_iter().flatten().collect();
    if records.is_empty() {
        return None;
    }
    Some(PaneRecord { active_tab: active, tabs: records })
}

/// Read one pre-version tab `{history: [path], histIdx}`.
fn read_legacy_tab(tab: &Json, resolve: &dyn Fn(&str) -> Option<Location>) -> Option<TabRecord> {
    let history = tab.get("history")?.as_array()?;
    let entries: Vec<Option<RecordedEntry>> = history
        .iter()
        .map(|entry| {
            let location = resolve(entry.as_str()?)?;
            Some(RecordedEntry { location, selected: None })
        })
        .collect();
    sanitize_tab(entries, tab.get("histIdx").and_then(Json::as_usize).unwrap_or(0))
}

/// Clamp the pane list and active pane of a just-read document.
///
/// `mirror_missing` fills a missing pane from the other one, which the old
/// reader did. It is separate from `split` because a legacy document carries
/// two pane records without ever saying whether the split was on.
#[allow(clippy::fn_params_excessive_bools, reason = "split and mirror_missing are independent reader rules")]
fn finish(records: Vec<Option<PaneRecord>>, active_pane: usize, split: bool, mirror_missing: bool) -> Option<Session> {
    // A record that failed to sanitize keeps its slot: a readable second pane
    // never slides into the first pane's position.
    let mut slots: [Option<PaneRecord>; 2] = [None, None];
    for (slot, record) in slots.iter_mut().zip(records) {
        *slot = record;
    }
    // A missing first slot is padded from the second, so the right record
    // stays at index one. This is only meaningful when a second pane exists.
    let [first, second] = &mut slots;
    if first.is_none() && (split || mirror_missing) {
        first.clone_from(second);
    }
    // The legacy reader mirrored a missing second pane; a version 3 document
    // knows its split, so an unreadable second pane keeps the launch tab.
    if mirror_missing && second.is_none() {
        second.clone_from(first);
    }
    let panes: Vec<PaneRecord> = slots.into_iter().flatten().collect();
    if panes.is_empty() {
        return None;
    }
    // The workspace has exactly two pane slots; a document with more keeps the
    // first two so encode never round-trips a pane the runtime cannot hold.
    let panes: Vec<PaneRecord> = panes.into_iter().take(2).collect();
    let active_pane = if split { active_pane.min(panes.len().saturating_sub(1)) } else { 0 };
    Some(Session { panes, active_pane, split })
}

/// Read the session file.
///
/// # Errors
///
/// [`SessionReadError::Missing`] when the file cannot be opened,
/// [`SessionReadError::TooLarge`] when it exceeds `SESSION_MAX`, and
/// [`SessionReadError::Invalid`] when it is not a usable document.
pub(crate) fn read(
    environment: &PlacesEnvironment,
    resolve: &dyn Fn(&str) -> Option<Location>,
) -> Result<Session, SessionReadError> {
    let path = session_path(environment);
    let fd = file::open_read(&path).map_err(|_| SessionReadError::Missing)?;
    // Truncation is checked on the bytes, before UTF-8 decoding: a cap that
    // splits a character must still report the document as too large.
    let read = file::read_capped(&fd, SESSION_MAX).map_err(|_| SessionReadError::Missing)?;
    restore_bytes(&read.bytes, read.truncated, resolve)
}

/// Parse one capped read, refusing a truncated prefix.
fn restore_bytes(
    bytes: &[u8],
    truncated: bool,
    resolve: &dyn Fn(&str) -> Option<Location>,
) -> Result<Session, SessionReadError> {
    if truncated {
        return Err(SessionReadError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SessionReadError::Invalid)?;
    parse(text, resolve).ok_or(SessionReadError::Invalid)
}

/// Write the session atomically beside its final name.
///
/// # Errors
///
/// [`SessionWriteError::TooLarge`] for a document over `SESSION_MAX`, or the
/// failing open, create, write, sync, or rename.
pub(crate) fn write(environment: &PlacesEnvironment, session: &Session) -> Result<(), SessionWriteError> {
    write_to(&session_path(environment), encode(session).as_bytes())
}

/// Write one rendered document atomically at its final path.
///
/// A document over `SESSION_MAX` is refused before any filesystem work,
/// because the next launch could not read it back whole.
///
/// # Errors
///
/// [`SessionWriteError::TooLarge`], or the failing open, create, write, sync,
/// or rename.
/// The directory a document at `path` belongs in.
///
/// `Path::parent` of a bare relative file name is the empty path, which no
/// directory call accepts. It means the current directory, so it is spelled
/// `.` explicitly.
fn parent_dir(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

pub(crate) fn write_to(path: &Path, bytes: &[u8]) -> Result<(), SessionWriteError> {
    if bytes.len() > SESSION_MAX {
        return Err(SessionWriteError::TooLarge { bytes: bytes.len() });
    }
    let parent = parent_dir(path);
    let anchor = if parent.is_absolute() { Path::new("/") } else { Path::new(".") };
    let anchor_fd = dir::open_dir(anchor)?;
    dir::create_dir_all_at(&anchor_fd, parent)?;
    let directory = dir::open_dir(parent)?;
    write_unique_temp(&directory, path, bytes).map_err(SessionWriteError::Io)
}

/// Write the document through a fresh sibling temporary name.
///
/// The shared temp-name helper mixes the process id, a process-local token,
/// and the clock, so concurrent or leftover writers never claim the same name.
/// A rare `EXIST` collision retries with a fresh name.
fn write_unique_temp(directory: &OwnedFd, path: &Path, bytes: &[u8]) -> Result<(), rustix::io::Errno> {
    let target = path.file_name().unwrap_or_else(|| std::ffi::OsStr::new("session.json"));
    for _ in 0..8 {
        let temporary = name::temp_name(target, crate::sys::proc::pid());
        match file::write_atomic(directory, Path::new(&temporary), Path::new(target), bytes) {
            Err(rustix::io::Errno::EXIST) => {}
            result => return result,
        }
    }
    Err(rustix::io::Errno::EXIST)
}

#[cfg(test)]
mod tests {
    use super::{
        PaneRecord, RecordedEntry, SESSION_MAX, SESSION_VERSION, Session, SessionReadError, SessionWriteError,
        TabRecord, encode, parent_dir, parse, restore_bytes,
    };
    use crate::fs::location::Location;
    use std::path::{Path, PathBuf};

    fn resolve(text: &str) -> Option<Location> {
        if text == "recent://" {
            return Some(Location::Recent);
        }
        if text.starts_with("archive://") {
            return Some(Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("inner")));
        }
        if text.starts_with('/') {
            return Some(Location::Directory(PathBuf::from(text)));
        }
        None
    }

    fn entry(path: &str) -> RecordedEntry {
        RecordedEntry { location: Location::Directory(PathBuf::from(path)), selected: None }
    }

    fn tab(paths: &[&str], cursor: usize) -> TabRecord {
        TabRecord { cursor, history: paths.iter().map(|path| entry(path)).collect() }
    }

    fn session() -> Session {
        Session {
            panes: vec![PaneRecord { active_tab: 1, tabs: vec![tab(&["/a", "/b"], 1), tab(&["/c"], 0)] }],
            active_pane: 0,
            split: false,
        }
    }

    #[test]
    fn a_bare_relative_path_writes_into_the_current_directory() {
        assert_eq!(
            parent_dir(Path::new("session.json")),
            Path::new("."),
            "an empty parent means the current directory"
        );
        assert_eq!(parent_dir(Path::new("/tmp/tfm/session.json")), Path::new("/tmp/tfm"));
    }

    #[test]
    fn a_version_three_document_round_trips() {
        let text = encode(&session());
        assert!(text.contains(&format!("\"version\":{SESSION_VERSION}")));
        assert_eq!(parse(&text, &resolve), Some(session()));
    }

    #[test]
    fn a_selected_path_survives() {
        let mut original = session();
        if let Some(pane) = original.panes.first_mut()
            && let Some(tab) = pane.tabs.first_mut()
            && let Some(entry) = tab.history.first_mut()
        {
            entry.selected = Some(PathBuf::from("/a/keep"));
        }
        let text = encode(&original);
        assert_eq!(parse(&text, &resolve), Some(original));
    }

    #[test]
    fn a_selected_path_outside_its_location_is_dropped() {
        let text =
            r#"{"version":3,"panes":[{"tabs":[{"cursor":0,"history":[{"path":"/a","selected":"/elsewhere/x"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the tab survives");
        let selected = restored
            .panes
            .first()
            .and_then(|pane| pane.tabs.first())
            .and_then(|tab| tab.history.first())
            .and_then(|entry| entry.selected.clone());
        assert_eq!(selected, None);
    }

    #[test]
    fn an_unknown_version_is_ignored_whole() {
        assert_eq!(parse(r#"{"version":4,"panes":[{"tabs":[{"history":[{"path":"/a"}]}]}]}"#, &resolve), None);
        assert_eq!(parse(r#"{"version":"three","panes":[]}"#, &resolve), None);
    }

    #[test]
    fn a_version_two_document_reads_with_the_legacy_rules() {
        let text = r#"{"version":2,"activePane":1,"panes":[{"activeTab":5,"tabs":[{"history":["/a","/b","/gone"],"histIdx":9},{"history":[],"histIdx":0}]}]}"#;
        let restored = parse(text, &resolve).expect("v2 reads");
        assert!(!restored.split, "a legacy document never turns the split on");
        assert_eq!(restored.panes.len(), 2, "the missing pane mirrors the other");
        let pane = restored.panes.first().expect("a pane");
        assert_eq!(pane.active_tab, 0, "the active tab clamps into the surviving list");
        assert_eq!(pane.tabs.len(), 1, "the empty tab is dropped");
        let only = pane.tabs.first().expect("a tab");
        assert_eq!(only.cursor, 2, "the cursor clamps to the last surviving entry");
        assert_eq!(only.history.len(), 3);
    }

    #[test]
    fn a_vanished_path_is_dropped_before_indices_clamp() {
        let text = r#"{"version":3,"split":false,"panes":[{"activeTab":9,"tabs":[{"cursor":9,"history":[{"path":"relative"},{"path":"/ok"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("one entry survives");
        let tab = restored.panes.first().and_then(|pane| pane.tabs.first()).expect("a tab");
        assert_eq!(tab.history.len(), 1);
        assert_eq!(tab.cursor, 0);
        assert_eq!(restored.panes.first().map(|pane| pane.active_tab), Some(0));
    }

    #[test]
    fn a_dropped_tab_remaps_the_active_tab_to_the_one_it_named() {
        let text = r#"{"version":3,"panes":[{"activeTab":1,"tabs":[{"history":[]},{"history":[{"path":"/good1"}]},{"history":[{"path":"/good2"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the good tabs restore");
        let pane = restored.panes.first().expect("a pane");
        assert_eq!(pane.tabs.len(), 2);
        assert_eq!(
            pane.tabs.get(pane.active_tab).and_then(|tab| tab.history.first()).map(|entry| entry.location.clone()),
            Some(Location::Directory(PathBuf::from("/good1"))),
            "the active tab follows the tab it named, not its old index"
        );
    }

    #[test]
    fn a_dropped_history_entry_remaps_the_cursor_to_the_one_it_named() {
        let text = r#"{"version":3,"panes":[{"tabs":[{"cursor":1,"history":[{"path":"relative"},{"path":"/b"},{"path":"/c"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the tab restores");
        let tab = restored.panes.first().and_then(|pane| pane.tabs.first()).expect("a tab");
        assert_eq!(tab.history.len(), 2);
        assert_eq!(
            tab.history.get(tab.cursor).map(|entry| entry.location.clone()),
            Some(Location::Directory(PathBuf::from("/b"))),
            "the cursor follows the entry it named"
        );
    }

    #[test]
    fn a_pane_with_no_usable_tab_is_refused() {
        assert_eq!(parse(r#"{"version":3,"panes":[{"tabs":[{"history":[]}]}]}"#, &resolve), None);
        assert_eq!(parse(r#"{"version":3,"panes":[]}"#, &resolve), None);
    }

    #[test]
    fn the_pre_dual_pane_shape_reads_both_panes_from_one_list() {
        let text = r#"{"tabs":[{"history":["/a"],"histIdx":0},{"history":["/b"],"histIdx":0}],"activeTab":1}"#;
        let restored = parse(text, &resolve).expect("legacy reads");
        let pane = restored.panes.first().expect("a pane");
        assert_eq!(pane.tabs.len(), 2);
        assert_eq!(pane.active_tab, 1);
    }

    #[test]
    fn the_shared_tabs_dual_shape_keeps_both_panes() {
        let text = r#"{"tabs":[{"panes":[{"history":["/left"]},{"history":["/right"]}]}],"activeTab":0}"#;
        let restored = parse(text, &resolve).expect("shared reads");
        assert_eq!(restored.panes.len(), 2, "both columns survive");
        let location = |pane: usize| {
            restored
                .panes
                .get(pane)
                .and_then(|pane| pane.tabs.first())
                .and_then(|tab| tab.history.first())
                .map(|entry| entry.location.clone())
        };
        assert_eq!(location(0), Some(Location::Directory(PathBuf::from("/left"))));
        assert_eq!(location(1), Some(Location::Directory(PathBuf::from("/right"))));
    }

    #[test]
    fn a_shared_document_survives_one_unreadable_column() {
        let text = r#"{"tabs":[{"panes":[{"history":[]},{"history":["/right"]}]}]}"#;
        let restored = parse(text, &resolve).expect("the readable column keeps the session");
        assert_eq!(
            restored
                .panes
                .first()
                .and_then(|pane| pane.tabs.first())
                .and_then(|tab| tab.history.first())
                .map(|e| e.location.clone()),
            Some(Location::Directory(PathBuf::from("/right")))
        );
    }

    #[test]
    fn one_malformed_tab_does_not_discard_its_pane() {
        let text = r#"{"version":3,"panes":[{"tabs":[{"cursor":0},{"history":[{"path":"/ok"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the good tab restores");
        let pane = restored.panes.first().expect("a pane");
        assert_eq!(pane.tabs.len(), 1);
        assert_eq!(
            pane.tabs.first().and_then(|tab| tab.history.first()).map(|entry| entry.location.clone()),
            Some(Location::Directory(PathBuf::from("/ok")))
        );
    }

    #[test]
    fn a_document_with_three_panes_keeps_the_two_the_workspace_has() {
        let text = r#"{"version":3,"split":true,"panes":[{"tabs":[{"history":[{"path":"/a"}]}]},{"tabs":[{"history":[{"path":"/b"}]}]},{"tabs":[{"history":[{"path":"/c"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("reads");
        assert_eq!(restored.panes.len(), 2);
    }

    #[test]
    fn a_fractional_version_is_not_truncated_to_a_known_one() {
        assert_eq!(parse(r#"{"version":3.5,"panes":[{"tabs":[{"history":[{"path":"/a"}]}]}]}"#, &resolve), None);
    }

    #[test]
    fn a_utf8_bom_is_skipped() {
        let text = format!("\u{feff}{}", encode(&session()));
        assert_eq!(parse(&text, &resolve), Some(session()));
    }

    #[test]
    fn a_v3_document_with_only_the_right_pane_readable_keeps_it_on_the_right() {
        let text = r#"{"version":3,"split":true,"activePane":1,"panes":[{"tabs":[{"history":[{"path":"relative"}]}]},{"tabs":[{"history":[{"path":"/right"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the readable pane restores");
        assert_eq!(restored.panes.len(), 2, "the first slot is padded, not skipped");
        let location = |pane: usize| {
            restored
                .panes
                .get(pane)
                .and_then(|pane| pane.tabs.first())
                .and_then(|tab| tab.history.first())
                .map(|entry| entry.location.clone())
        };
        assert_eq!(location(0), Some(Location::Directory(PathBuf::from("/right"))), "the first slot is padded");
        assert_eq!(location(1), Some(Location::Directory(PathBuf::from("/right"))), "the right pane stays right");
        assert_eq!(restored.active_pane, 1);
    }

    #[test]
    fn a_v3_document_with_only_the_left_pane_readable_does_not_mirror_it() {
        let text = r#"{"version":3,"split":true,"panes":[{"tabs":[{"history":[{"path":"/left"}]}]},{"tabs":[{"history":[{"path":"relative"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the readable pane restores");
        assert_eq!(restored.panes.len(), 1, "the unreadable second pane keeps the launch tab");
        assert_eq!(
            restored
                .panes
                .first()
                .and_then(|pane| pane.tabs.first())
                .and_then(|tab| tab.history.first())
                .map(|entry| entry.location.clone()),
            Some(Location::Directory(PathBuf::from("/left")))
        );
    }

    #[test]
    fn an_archive_member_selection_is_restored() {
        let text = r#"{"version":3,"panes":[{"tabs":[{"cursor":0,"history":[{"path":"archive:///tmp/a.zip!/inner","selected":"archive:///tmp/a.zip!/inner/one.txt"},{"path":"archive:///tmp/a.zip!/inner","selected":"archive:///tmp/other.zip!/inner/one.txt"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("the archive tab survives");
        let selected = |index: usize| {
            restored
                .panes
                .first()
                .and_then(|pane| pane.tabs.first())
                .and_then(|tab| tab.history.get(index))
                .and_then(|entry| entry.selected.clone())
        };
        assert_eq!(selected(0), Some(PathBuf::from("archive:///tmp/a.zip!/inner/one.txt")));
        assert_eq!(selected(1), None, "a member of another archive is not this location's");
    }

    #[test]
    fn a_count_above_two_to_the_fifty_third_keeps_its_last_digit() {
        let exact = (1usize << 53) + 1;
        assert_eq!(super::number(exact).as_usize(), Some(exact), "an exact integer never passes through f64");
    }

    #[test]
    fn a_large_count_is_not_clamped_to_u32() {
        assert_eq!(super::number(usize::MAX).as_usize(), Some(usize::MAX), "the count keeps its full width");
    }

    #[test]
    fn the_single_cwd_shape_reads_one_tab() {
        let restored = parse(r#"{"cwd":"/old"}"#, &resolve).expect("the cwd reads");
        assert_eq!(restored.panes.first().and_then(|pane| pane.tabs.first()).map(|tab| tab.history.len()), Some(1));
        assert_eq!(parse(r#"{"cwd":"recent://"}"#, &resolve), None, "a virtual cwd is not restored");
    }

    #[test]
    fn split_false_forces_the_first_pane() {
        let text = r#"{"version":3,"activePane":1,"split":false,"panes":[{"tabs":[{"history":[{"path":"/a"}]}]},{"tabs":[{"history":[{"path":"/b"}]}]}]}"#;
        let restored = parse(text, &resolve).expect("reads");
        assert_eq!(restored.active_pane, 0);
        assert_eq!(restored.panes.len(), 2);
    }

    #[test]
    fn a_truncated_read_is_reported_instead_of_parsed_as_a_prefix() {
        let text = encode(&session());
        assert_eq!(restore_bytes(text.as_bytes(), true, &resolve), Err(SessionReadError::TooLarge));
        assert_eq!(restore_bytes(text.as_bytes(), false, &resolve), Ok(session()));
        assert_eq!(restore_bytes(&[0xff], false, &resolve), Err(SessionReadError::Invalid));
    }

    #[test]
    fn an_oversized_document_is_refused_before_writing() {
        let bytes = vec![b'x'; SESSION_MAX.saturating_add(1)];
        // The path does not exist: only a size check that runs first can
        // return `TooLarge` instead of an I/O error.
        assert_eq!(
            super::write_to(Path::new("/nonexistent/session.json"), &bytes),
            Err(SessionWriteError::TooLarge { bytes: SESSION_MAX + 1 })
        );
    }

    #[test]
    fn a_leftover_temp_name_does_not_block_or_survive_the_write() {
        let root = std::env::temp_dir().join(format!("tfm-session-temp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the directory creates");
        let path = root.join("session.json");
        let bytes = encode(&session()).into_bytes();
        let stale_name = format!("session.json.{}.0.tmp", std::process::id());
        let stale = root.join(&stale_name);
        std::fs::write(&stale, b"old").expect("the stale temp writes");

        super::write_to(&path, &bytes).expect("the write succeeds beside a stale temp");

        assert_eq!(std::fs::read(&path).expect("the session reads"), bytes);
        assert!(stale.is_file(), "another writer's temp is left alone");
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .expect("the dir reads")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|name| name != std::ffi::OsStr::new("session.json") && name != std::ffi::OsStr::new(&stale_name))
            .collect();
        assert!(leftovers.is_empty(), "no temporary survived: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_writers_use_distinct_temp_names() {
        let root = std::env::temp_dir().join(format!("tfm-session-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the directory creates");
        let path = root.join("session.json");
        let bytes = encode(&session()).into_bytes();
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                let bytes = bytes.clone();
                std::thread::spawn(move || {
                    for _ in 0..8 {
                        super::write_to(&path, &bytes).expect("a concurrent write lands");
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("the writer finishes");
        }

        assert_eq!(std::fs::read(&path).expect("the session reads"), bytes);
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .expect("the dir reads")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|name| name != std::ffi::OsStr::new("session.json"))
            .collect();
        assert!(leftovers.is_empty(), "no temporary survived: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
