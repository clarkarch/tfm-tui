//! The Properties dialog state.
//!
//! One target per dialog: a single path or a frozen multi-selection. The modal
//! owner is [`crate::shell::dialog::DialogKind::Properties`]; the runtime feeds
//! it with generation-stamped settles and applies chmod through `sys`.
//!
//! ## States
//!
//! [`PropsPhase`] is `Loading`, `Ready`, or `Gone(path)`. A `Ready` single
//! target carries its facts and mode; a `Multi` target carries no mode, no
//! popup, and no toggles.
//!
//! ## Invariants
//!
//! - A stale generation mutates nothing.
//! - A `Gone` target keeps the dialog open with no actions.
//! - `selected` is an index into [`Properties::actions`], or 0 while the list
//!   is empty (a loading or gone target).
//! - A `Multi` has no mode and no popup.
//! - Escape closes the class popup first, then the dialog.
//! - The class popup carries the class and its current choice.

#![allow(unreachable_pub, reason = "the dialog and runtime reach these through the shell tree")]

use crate::fs::props::DirStats;
use crate::ops::OpFailure;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// What the dialog targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropsTarget {
    /// One item.
    Single(PathBuf),
    /// A frozen multi-selection.
    Multi(Arc<[PathBuf]>),
}

impl PropsTarget {
    /// The single path, when there is one.
    #[must_use]
    pub fn single(&self) -> Option<&PathBuf> {
        match self {
            Self::Single(path) => Some(path),
            Self::Multi(_) => None,
        }
    }

    /// The multi paths.
    #[must_use]
    pub fn multi(&self) -> Option<&[PathBuf]> {
        match self {
            Self::Single(_) => None,
            Self::Multi(paths) => Some(paths),
        }
    }
}

/// The load phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropsPhase {
    /// Stats are still being read.
    Loading,
    /// The facts are ready.
    Ready,
    /// The target vanished; the dialog keeps the path and a Close row.
    Gone(String),
}

/// The one facts record shown for a single target.
///
/// The flags are independent, so separate booleans read better than an enum.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "the flags are independent")]
pub struct Facts {
    /// The displayed size in bytes.
    pub size: u64,
    /// Modification time.
    pub modified: Option<SystemTime>,
    /// Access time.
    pub accessed: Option<SystemTime>,
    /// Owner uid.
    pub uid: u32,
    /// Group gid.
    pub gid: u32,
    /// Whether the target is a directory.
    pub is_dir: bool,
    /// Whether the target is a symlink.
    pub is_symlink: bool,
    /// Whether the target carries any execute bit.
    pub executable: bool,
    /// Whether the target is runnable by content.
    pub runnable: bool,
}

/// The permission triad a class popup edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermClass {
    /// The owner triad.
    You,
    /// The group triad.
    Group,
    /// The other triad.
    Others,
}

impl PermClass {
    /// The triad shift.
    #[must_use]
    pub const fn shift(self) -> u32 {
        match self {
            Self::You => 6,
            Self::Group => 3,
            Self::Others => 0,
        }
    }

    /// The row label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::You => "you",
            Self::Group => "group",
            Self::Others => "others",
        }
    }
}

/// The open class popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermPopup {
    /// The edited class.
    pub class: PermClass,
    /// The current choice index.
    pub choice: Option<usize>,
}

/// One interactive property row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropAction {
    /// Toggle the bookmark.
    Bookmark,
    /// Toggle the star.
    Star,
    /// Open one permission class.
    Class(PermClass),
    /// Toggle every execute bit.
    Execute,
}

pub use crate::fs::props::{apply_class, choice_of, execute_off, execute_on, perm_choices};

/// Whether the target looks runnable by extension or head.
#[must_use]
pub fn runnable(path: &Path, is_dir: bool) -> bool {
    if is_dir {
        return false;
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let extension = crate::fs::filetype::extension_of(name).unwrap_or_default();
    if matches!(extension.as_str(), "sh" | "bash" | "zsh" | "fish" | "py" | "rb" | "pl" | "lua" | "js") {
        return true;
    }
    let Ok(fd) = crate::sys::file::open_read(path) else {
        return false;
    };
    let Ok(read) = crate::sys::file::read_capped(&fd, 4) else {
        return false;
    };
    read.bytes.starts_with(b"#!") || read.bytes.starts_with(&[0x7f, b'E', b'L', b'F'])
}

/// What one settle carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropsOutcome {
    /// The single target's facts and mode.
    Facts(Facts, u32),
    /// The target vanished.
    Gone(String),
    /// A folder or aggregate walk settled. `None` means capped or cancelled.
    Size(Option<DirStats>),
    /// A mode re-read settled.
    Mode(u32),
    /// A chmod write settled with its fresh mode.
    Applied(u32),
    /// A bookmark write settled to `on`, or reverted on failure.
    Bookmark {
        /// The state the write tried to set.
        on: bool,
        /// Whether the write succeeded.
        ok: bool,
    },
    /// A star write settled to `on`, or reverted on failure.
    Star {
        /// The state the write tried to set.
        on: bool,
        /// Whether the write succeeded.
        ok: bool,
    },
    /// A chmod failed with a typed cause.
    ChmodFailed(OpFailure),
}

/// One properties dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "starred and bookmarked are independent")]
pub struct Properties {
    target: PropsTarget,
    generation: u64,
    phase: PropsPhase,
    mode: Option<u32>,
    size: Option<DirStats>,
    capped: bool,
    selected: usize,
    popup: Option<PermPopup>,
    facts: Option<Facts>,
    bookmarked: bool,
    starred: bool,
}

impl Properties {
    /// Opens a single-target dialog in the loading phase.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools, reason = "two independent store states")]
    pub fn single(path: PathBuf, generation: u64, starred: bool, bookmarked: bool) -> Self {
        Self {
            target: PropsTarget::Single(path),
            generation,
            phase: PropsPhase::Loading,
            mode: None,
            size: None,
            capped: false,
            selected: 0,
            popup: None,
            facts: None,
            bookmarked,
            starred,
        }
    }

    /// Opens a multi-selection dialog in the loading phase.
    #[must_use]
    pub fn multi(paths: Arc<[PathBuf]>, generation: u64) -> Self {
        Self {
            target: PropsTarget::Multi(paths),
            generation,
            phase: PropsPhase::Loading,
            mode: None,
            size: None,
            capped: false,
            selected: 0,
            popup: None,
            facts: None,
            bookmarked: false,
            starred: false,
        }
    }

    /// The target.
    #[must_use]
    pub const fn target(&self) -> &PropsTarget {
        &self.target
    }

    /// The generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The phase.
    #[must_use]
    pub const fn phase(&self) -> &PropsPhase {
        &self.phase
    }

    /// The facts, once loaded.
    #[must_use]
    pub const fn facts(&self) -> Option<&Facts> {
        self.facts.as_ref()
    }

    /// The current mode, single targets only.
    #[must_use]
    pub const fn mode(&self) -> Option<u32> {
        self.mode
    }

    /// Whether the walk hit its cap or was cancelled.
    #[must_use]
    pub const fn capped(&self) -> bool {
        self.capped
    }

    /// The aggregate size, once a walk settles.
    #[must_use]
    pub const fn size(&self) -> Option<DirStats> {
        self.size
    }

    /// Whether the target is bookmarked.
    #[must_use]
    pub const fn bookmarked(&self) -> bool {
        self.bookmarked
    }

    /// Whether the target is starred.
    #[must_use]
    pub const fn starred(&self) -> bool {
        self.starred
    }

    /// The open popup.
    #[must_use]
    pub const fn popup(&self) -> Option<&PermPopup> {
        self.popup.as_ref()
    }

    /// The selected action index.
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// Puts the row cursor on one index, clamped to the action list.
    pub fn focus(&mut self, index: usize) {
        self.selected = index.min(self.actions().len().saturating_sub(1));
    }

    /// Whether the target is a directory.
    #[must_use]
    pub fn target_is_dir(&self) -> bool {
        self.facts.as_ref().is_some_and(|facts| facts.is_dir)
    }

    /// Whether this is a multi-selection.
    #[must_use]
    pub const fn is_multi(&self) -> bool {
        matches!(self.target, PropsTarget::Multi(_))
    }

    /// The interactive rows in display order.
    #[must_use]
    pub fn actions(&self) -> Vec<PropAction> {
        let Some(facts) = &self.facts else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        if facts.is_dir {
            actions.push(PropAction::Bookmark);
        }
        actions.push(PropAction::Star);
        if let Some(mode) = self.mode {
            actions.push(PropAction::Class(PermClass::You));
            actions.push(PropAction::Class(PermClass::Group));
            actions.push(PropAction::Class(PermClass::Others));
            if !facts.is_dir {
                actions.push(PropAction::Execute);
            }
            let _ = mode;
        }
        actions
    }

    /// The action at `index`.
    #[must_use]
    pub fn action(&self, index: usize) -> Option<PropAction> {
        self.actions().get(index).copied()
    }

    /// Clamps the cursor to the action list after a change.
    pub fn clamp_cursor(&mut self) {
        let len = self.actions().len();
        self.selected = self.selected.min(len.saturating_sub(1));
    }

    /// Moves the popup choice, or the row cursor.
    pub fn move_selection(&mut self, down: bool) {
        if self.popup.is_some() {
            let is_dir = self.target_is_dir();
            let len = perm_choices(is_dir).len();
            let Some(popup) = &mut self.popup else {
                return;
            };
            popup.choice = match popup.choice {
                None => Some(0),
                Some(current) if down => Some((current + 1).min(len - 1)),
                Some(current) => Some(current.saturating_sub(1)),
            };
            return;
        }
        let len = self.actions().len();
        if len == 0 {
            return;
        }
        self.selected = if down { (self.selected + 1).min(len - 1) } else { self.selected.saturating_sub(1) };
    }

    /// Left, right, or space on the focused row.
    pub fn toggle(&mut self, forward: bool) {
        let is_dir = self.target_is_dir();
        if let Some(popup) = &mut self.popup {
            let len = perm_choices(is_dir).len();
            popup.choice = match popup.choice {
                None => Some(0),
                Some(current) if forward => Some((current + 1).min(len - 1)),
                Some(current) => Some(current.saturating_sub(1)),
            };
            return;
        }
        let Some(action) = self.action(self.selected) else {
            return;
        };
        if matches!(action, PropAction::Class(_)) {
            self.open_popup(action);
        }
    }

    /// Opens the class popup for one action.
    pub fn open_popup(&mut self, action: PropAction) {
        let PropAction::Class(class) = action else {
            return;
        };
        let Some(mode) = self.mode else {
            return;
        };
        let is_dir = self.target_is_dir();
        self.popup = Some(PermPopup { class, choice: choice_of(mode, class.shift(), is_dir) });
    }

    /// Closes the popup. Returns whether one was open.
    pub fn close_popup(&mut self) -> bool {
        self.popup.take().is_some()
    }

    /// The chosen triad bits of the popup.
    #[must_use]
    pub fn popup_bits(&self) -> Option<u32> {
        let popup = self.popup.as_ref()?;
        let bits = perm_choices(self.target_is_dir()).get(popup.choice?).map(|(_, bits)| *bits)?;
        Some(bits)
    }

    /// Applies a settle. Returns whether the generation matched.
    pub fn settle(&mut self, generation: u64, outcome: PropsOutcome) -> bool {
        if generation != self.generation {
            return false;
        }
        match outcome {
            PropsOutcome::Facts(facts, mode) => {
                self.phase = PropsPhase::Ready;
                self.mode = Some(mode);
                self.facts = Some(facts);
                self.popup = None;
            }
            PropsOutcome::Gone(reason) => {
                self.phase = PropsPhase::Gone(reason);
                self.mode = None;
                self.facts = None;
                self.popup = None;
            }
            PropsOutcome::Size(stats) => {
                self.capped = stats.is_none();
                self.size = stats;
            }
            PropsOutcome::Mode(mode) | PropsOutcome::Applied(mode) => {
                self.mode = Some(mode);
                if let Some(facts) = &mut self.facts {
                    facts.executable = mode & 0o111 != 0;
                }
            }
            PropsOutcome::Bookmark { on, ok } => {
                if ok {
                    self.bookmarked = on;
                }
            }
            PropsOutcome::Star { on, ok } => {
                if ok {
                    self.starred = on;
                }
            }
            PropsOutcome::ChmodFailed(_) => {}
        }
        self.clamp_cursor();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Facts, PermClass, PropAction, Properties, PropsOutcome, apply_class, execute_off, execute_on, perm_choices,
    };
    use std::path::PathBuf;

    fn facts(is_dir: bool) -> Facts {
        Facts {
            size: 123,
            modified: None,
            accessed: None,
            uid: 1000,
            gid: 1000,
            is_dir,
            is_symlink: false,
            executable: false,
            runnable: false,
        }
    }

    fn ready(is_dir: bool, mode: u32) -> Properties {
        let mut properties = Properties::single(PathBuf::from("/tmp/a"), 1, false, false);
        assert!(properties.settle(1, PropsOutcome::Facts(facts(is_dir), mode)));
        properties
    }

    #[test]
    fn a_stale_settle_changes_nothing() {
        let mut properties = Properties::single(PathBuf::from("/tmp/a"), 2, false, false);
        assert!(!properties.settle(1, PropsOutcome::Facts(facts(false), 0o644)));
        assert_eq!(properties.phase(), &super::PropsPhase::Loading);
        assert!(properties.facts().is_none());
    }

    #[test]
    fn a_gone_target_keeps_the_dialog_with_no_actions() {
        let mut properties = Properties::single(PathBuf::from("/tmp/a"), 1, false, false);
        properties.settle(1, PropsOutcome::Gone("/tmp/a".to_owned()));
        assert!(matches!(properties.phase(), super::PropsPhase::Gone(_)));
        assert_eq!(properties.actions(), []);
        assert_eq!(properties.action(properties.selected()), None, "the cursor has no row to point at");
        assert_eq!(properties.mode(), None);
    }

    #[test]
    fn a_directory_offers_a_bookmark_and_no_execute() {
        let properties = ready(true, 0o755);
        let actions = properties.actions();
        assert_eq!(actions.first(), Some(&PropAction::Bookmark));
        assert!(!actions.contains(&PropAction::Execute));
        assert!(actions.contains(&PropAction::Class(PermClass::You)));
    }

    #[test]
    fn a_file_offers_a_star_and_no_bookmark() {
        let properties = ready(false, 0o644);
        let actions = properties.actions();
        assert!(!actions.contains(&PropAction::Bookmark));
        assert!(actions.contains(&PropAction::Star));
    }

    #[test]
    fn a_multi_target_has_no_mode_or_actions_before_a_settle() {
        let mut properties = Properties::multi(vec![PathBuf::from("/a"), PathBuf::from("/b")].into(), 1);
        assert!(properties.is_multi());
        properties.settle(1, PropsOutcome::Size(Some(super::DirStats { bytes: 3, files: 2, folders: 0 })));
        assert_eq!(properties.actions(), []);
        assert_eq!(properties.size(), Some(super::DirStats { bytes: 3, files: 2, folders: 0 }));
    }

    #[test]
    fn escape_closes_the_popup_first() {
        let mut properties = ready(true, 0o755);
        properties.open_popup(PropAction::Class(PermClass::Group));
        assert!(properties.popup().is_some());
        assert!(properties.close_popup());
        assert!(properties.popup().is_none());
        assert!(!properties.close_popup());
    }

    #[test]
    fn a_class_choice_replaces_only_its_triad() {
        assert_eq!(apply_class(0o644, PermClass::Group.shift(), 0o7), 0o674);
        assert_eq!(apply_class(0o755, PermClass::Others.shift(), 0o4), 0o754);
    }

    #[test]
    fn execute_on_sets_reading_classes_and_the_owner_off_clears_all() {
        assert_eq!(execute_on(0o644), 0o755);
        assert_eq!(execute_on(0o600), 0o700);
        assert_eq!(execute_off(0o777), 0o666);
    }

    #[test]
    fn the_popup_choice_tracks_the_live_mode() {
        let mut properties = ready(false, 0o644);
        properties.open_popup(PropAction::Class(PermClass::Others));
        assert_eq!(properties.popup().and_then(|popup| popup.choice), Some(1));
        assert_eq!(properties.popup_bits(), Some(0o4));
    }

    #[test]
    fn choices_name_the_dir_read_only_bits() {
        assert_eq!(perm_choices(true).get(1).map(|(_, bits)| *bits), Some(0o5));
        assert_eq!(perm_choices(false).get(1).map(|(_, bits)| *bits), Some(0o4));
    }

    #[test]
    fn a_failed_toggle_keeps_the_icon_off() {
        let mut properties = ready(true, 0o755);
        assert!(!properties.bookmarked());
        assert!(!properties.starred());
        properties.settle(1, PropsOutcome::Bookmark { on: true, ok: false });
        assert!(!properties.bookmarked(), "a failed bookmark write never turns the icon on");
        properties.settle(1, PropsOutcome::Star { on: true, ok: false });
        assert!(!properties.starred(), "a failed star write never turns the icon on");
    }
    #[test]
    fn bookmark_and_star_settles_set_the_exact_target_state() {
        let mut properties = ready(true, 0o644);
        assert!(properties.settle(1, PropsOutcome::Bookmark { on: true, ok: true }));
        assert!(properties.bookmarked());
        assert!(properties.settle(1, PropsOutcome::Bookmark { on: true, ok: true }));
        assert!(properties.bookmarked(), "a repeated settle does not toggle off");
        assert!(properties.settle(1, PropsOutcome::Star { on: true, ok: true }));
        assert!(properties.starred());
        assert!(properties.settle(1, PropsOutcome::Star { on: true, ok: true }));
        assert!(properties.starred(), "a repeated star settle does not toggle off");
        assert!(properties.settle(1, PropsOutcome::Star { on: false, ok: true }));
        assert!(!properties.starred());
    }

    #[test]
    fn a_gone_settle_clears_an_open_permission_popup() {
        let mut properties = ready(true, 0o755);
        properties.open_popup(PropAction::Class(PermClass::Group));
        assert!(properties.popup().is_some());
        properties.settle(1, PropsOutcome::Gone("gone".to_owned()));
        assert!(properties.popup().is_none());
    }

    #[test]
    fn a_plain_file_offers_the_execute_toggle() {
        let properties = ready(false, 0o644);
        assert!(properties.actions().contains(&PropAction::Execute));
        assert_eq!(properties.facts().map(|facts| facts.executable), Some(false));
        let mut properties = properties;
        properties.settle(1, PropsOutcome::Applied(0o755));
        assert_eq!(properties.facts().map(|facts| facts.executable), Some(true));
    }
}
