//! The places cursor state machine.
//!
//! ## States
//!
//! - The loaded [`PlacesData`] and [`SectionVisibility`] are the one record of
//!   sidebar facts. Sections are built from them on demand.
//! - The cursor is [`Cursor::Absent`] while the sidebar does not own focus,
//!   and [`Cursor::At`] with an index into the flattened place list while it
//!   does.
//! - The hover names a [`PlaceKey`], never a bare index.
//!
//! ## Events
//!
//! `Loaded` and `VisibilityChanged` rebuild the sections. `FocusTaken` starts
//! the cursor at the current-directory place, or the first place. `FocusLeft`
//! clears it. `Move`, `Click`, and `Activate` steer and open places. `Hover`
//! tracks the pointer.
//!
//! ## Invariants
//!
//! - The cursor index is inside the flattened place list at every write.
//! - A rebuild keeps the cursor on the same place identity when it survives;
//!   otherwise it repairs to the first place and reports the repair.
//! - A hover whose place disappeared is cleared, never re-pointed.
//! - Moves clamp at the edges; a clamped move changes nothing.
//! - The current-directory highlight stays a projection: this machine never
//!   stores the browser location.

use super::model::{Place, PlaceKey, PlacesData, Section, SectionVisibility, build_sections, opens_directory};
use std::path::PathBuf;

/// The keyboard cursor over the flattened place list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    /// The sidebar does not own the keyboard cursor.
    Absent,
    /// The cursor sits on one place index.
    At(usize),
}

/// One cursor movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveCursor {
    /// One place toward the start.
    Previous,
    /// One place toward the end.
    Next,
    /// The first place.
    First,
    /// The last place.
    Last,
    /// A page of places, counted by the view.
    Page {
        /// The number of places to move.
        count: usize,
        /// Whether to move toward the start.
        backwards: bool,
    },
}

/// An event that may change the places state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Replace the loaded data and visibility, repairing the cursor.
    Loaded {
        /// The freshly loaded sources.
        data: PlacesData,
        /// The visibility to rebuild with.
        visibility: SectionVisibility,
    },
    /// Rebuild the sections with new visibility flags.
    VisibilityChanged(SectionVisibility),
    /// Replace the device list after a probe, keeping every other source.
    DevicesChanged(Vec<Place>),
    /// The sidebar took focus: start the cursor at the current directory.
    FocusTaken {
        /// The browser's current location.
        current_location: PathBuf,
    },
    /// The sidebar lost focus: clear the cursor.
    FocusLeft,
    /// Move the cursor.
    Move(MoveCursor),
    /// The pointer entered or left a place.
    Hover(Option<PlaceKey>),
    /// A place row was clicked: move the cursor there and open it.
    Click(usize),
    /// Open the place under the cursor.
    Activate,
}

/// An effect the runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// The sidebar presentation changed and should be synced.
    Changed,
    /// Open one place in the browser.
    Navigate {
        /// The directory to open.
        target: PathBuf,
    },
    /// A rebuild could not keep the cursor on its place and repaired it.
    CursorRepaired,
}

/// The complete mutable places state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacesState {
    data: PlacesData,
    visibility: SectionVisibility,
    cursor: Cursor,
    hovered: Option<PlaceKey>,
}

impl PlacesState {
    /// Create the state from loaded data, with no cursor and no hover.
    #[must_use]
    pub fn new(data: PlacesData, visibility: SectionVisibility) -> Self {
        Self { data, visibility, cursor: Cursor::Absent, hovered: None }
    }

    /// Apply one event and return the effects the runtime must apply.
    pub fn transition(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Loaded { data, visibility } => self.rebuild(data, visibility),
            Event::VisibilityChanged(visibility) => {
                let data = self.data.clone();
                self.rebuild(data, visibility)
            }
            Event::DevicesChanged(devices) => {
                let data = self.data.clone().with_devices(devices);
                let visibility = self.visibility;
                self.rebuild(data, visibility)
            }
            Event::FocusTaken { current_location } => self.focus_taken(&current_location),
            Event::FocusLeft => {
                if self.cursor == Cursor::Absent {
                    Vec::new()
                } else {
                    self.cursor = Cursor::Absent;
                    vec![Effect::Changed]
                }
            }
            Event::Move(movement) => self.move_cursor(movement),
            Event::Hover(key) => {
                if self.hovered == key {
                    Vec::new()
                } else {
                    self.hovered = key;
                    vec![Effect::Changed]
                }
            }
            Event::Click(index) => {
                let Some(place) = self.place_at(index) else {
                    return Vec::new();
                };
                let target = place.target.clone();
                self.cursor = Cursor::At(index);
                vec![Effect::Changed, Effect::Navigate { target }]
            }
            Event::Activate => {
                let Cursor::At(index) = self.cursor else {
                    return Vec::new();
                };
                let Some(place) = self.place_at(index) else {
                    return Vec::new();
                };
                vec![Effect::Navigate { target: place.target.clone() }]
            }
        }
    }

    /// The visible sections, built from the loaded facts on demand.
    #[must_use]
    pub fn sections(&self) -> Vec<Section> {
        build_sections(&self.data, self.visibility)
    }

    /// The flattened place list in presentation order.
    #[must_use]
    pub fn places(&self) -> Vec<Place> {
        self.sections().into_iter().flat_map(|section| section.places).collect()
    }

    /// The place at one index of the flattened list, when it exists.
    #[must_use]
    pub fn place_at(&self, index: usize) -> Option<Place> {
        self.places().into_iter().nth(index)
    }

    /// The number of places in the flattened list.
    #[must_use]
    pub fn place_count(&self) -> usize {
        self.places().len()
    }

    /// The current cursor.
    #[must_use]
    pub const fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// The hovered place identity, when the pointer rests on one.
    #[must_use]
    pub const fn hovered(&self) -> Option<&PlaceKey> {
        self.hovered.as_ref()
    }

    /// The loaded data.
    #[must_use]
    pub const fn data(&self) -> &PlacesData {
        &self.data
    }

    /// The running visibility flags.
    #[must_use]
    pub const fn visibility(&self) -> SectionVisibility {
        self.visibility
    }

    /// Replace the facts and repair the cursor and hover by place identity.
    fn rebuild(&mut self, data: PlacesData, visibility: SectionVisibility) -> Vec<Effect> {
        let previous_cursor = match self.cursor {
            Cursor::At(index) => self.place_at(index).map(|place| place.key()),
            Cursor::Absent => None,
        };
        let previous_hover = self.hovered.clone();

        self.data = data;
        self.visibility = visibility;
        let places = self.places();

        let mut effects = vec![Effect::Changed];
        self.cursor = match previous_cursor {
            Some(key) => {
                if let Some(index) = places.iter().position(|place| place.key() == key) {
                    Cursor::At(index)
                } else {
                    effects.push(Effect::CursorRepaired);
                    if places.is_empty() { Cursor::Absent } else { Cursor::At(0) }
                }
            }
            None => Cursor::Absent,
        };
        if let Some(key) = previous_hover
            && !places.iter().any(|place| place.key() == key)
        {
            self.hovered = None;
        }
        effects
    }

    fn focus_taken(&mut self, current_location: &std::path::Path) -> Vec<Effect> {
        let places = self.places();
        let next = if places.is_empty() {
            Cursor::Absent
        } else {
            let index = places.iter().position(|place| opens_directory(place, current_location)).unwrap_or(0);
            Cursor::At(index)
        };
        if next == self.cursor {
            Vec::new()
        } else {
            self.cursor = next;
            vec![Effect::Changed]
        }
    }

    fn move_cursor(&mut self, movement: MoveCursor) -> Vec<Effect> {
        let Cursor::At(index) = self.cursor else {
            return Vec::new();
        };
        let count = self.place_count();
        if count == 0 {
            self.cursor = Cursor::Absent;
            return vec![Effect::Changed, Effect::CursorRepaired];
        }
        let last = count - 1;
        let next = match movement {
            MoveCursor::Previous => index.checked_sub(1),
            MoveCursor::Next => index.checked_add(1).filter(|next| *next <= last),
            MoveCursor::First => Some(0),
            MoveCursor::Last => Some(last),
            MoveCursor::Page { count: page, backwards } => {
                Some(if backwards { index.saturating_sub(page) } else { index.saturating_add(page).min(last) })
            }
        };
        match next {
            Some(next) if next != index => {
                self.cursor = Cursor::At(next);
                vec![Effect::Changed]
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cursor, Effect, Event, MoveCursor, PlacesState};
    use crate::places::model::{GroupVisibility, HomePlace, Place, PlaceIcon, PlacesData, SectionVisibility};
    use std::path::PathBuf;

    fn visibility(flags: [bool; 3]) -> SectionVisibility {
        let [user_dirs, bookmarks, devices] = flags;
        SectionVisibility::new(
            GroupVisibility::from_bool(user_dirs),
            GroupVisibility::from_bool(bookmarks),
            GroupVisibility::from_bool(devices),
        )
    }

    fn place(label: &str, target: &str) -> Place {
        Place { label: label.to_owned(), target: PathBuf::from(target), icon: PlaceIcon::Folder }
    }

    fn data() -> PlacesData {
        PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![place("Documents", "/home/test/Documents"), place("Downloads", "/home/test/Downloads")],
            vec![place("projects", "/home/test/projects")],
        )
    }

    fn state() -> PlacesState {
        PlacesState::new(data(), SectionVisibility::default())
    }

    fn focused() -> PlacesState {
        let mut state = state();
        let _ = state.transition(Event::FocusTaken { current_location: PathBuf::from("/nowhere") });
        state
    }

    #[test]
    fn focus_starts_at_the_current_directory_place_or_the_first() {
        let mut state = state();
        let effects = state.transition(Event::FocusTaken { current_location: PathBuf::from("/home/test/projects") });
        assert_eq!(state.cursor(), Cursor::At(3), "Home, Documents, Downloads, projects");
        assert_eq!(effects, vec![Effect::Changed]);

        let effects = state.transition(Event::FocusTaken { current_location: PathBuf::from("/elsewhere") });
        assert_eq!(state.cursor(), Cursor::At(0));
        assert_eq!(effects, vec![Effect::Changed]);
    }

    #[test]
    fn leaving_focus_clears_the_cursor() {
        let mut state = focused();
        assert_eq!(state.transition(Event::FocusLeft), vec![Effect::Changed]);
        assert_eq!(state.cursor(), Cursor::Absent);
        assert!(state.transition(Event::FocusLeft).is_empty(), "a repeated leave is quiet");
    }

    #[test]
    fn moves_clamp_at_the_edges() {
        let mut state = focused();
        assert!(state.transition(Event::Move(MoveCursor::Previous)).is_empty(), "clamped at the top");
        assert_eq!(state.cursor(), Cursor::At(0));

        let _ = state.transition(Event::Move(MoveCursor::Last));
        assert_eq!(state.cursor(), Cursor::At(4), "Home, two dirs, bookmark, This Device");
        assert!(state.transition(Event::Move(MoveCursor::Next)).is_empty(), "clamped at the bottom");
        assert_eq!(state.cursor(), Cursor::At(4));
    }

    #[test]
    fn an_absent_cursor_does_not_move() {
        let mut state = state();
        assert_eq!(state.transition(Event::Move(MoveCursor::Next)), Vec::new());
        assert_eq!(state.cursor(), Cursor::Absent);
    }

    #[test]
    fn pages_clamp_into_the_list() {
        let mut state = focused();
        let _ = state.transition(Event::Move(MoveCursor::Page { count: 3, backwards: false }));
        assert_eq!(state.cursor(), Cursor::At(3));
        let _ = state.transition(Event::Move(MoveCursor::Page { count: 10, backwards: false }));
        assert_eq!(state.cursor(), Cursor::At(4));
        let _ = state.transition(Event::Move(MoveCursor::Page { count: 10, backwards: true }));
        assert_eq!(state.cursor(), Cursor::At(0));
    }

    #[test]
    fn a_click_sets_the_cursor_and_navigates() {
        let mut state = state();
        let effects = state.transition(Event::Click(2));
        assert_eq!(state.cursor(), Cursor::At(2));
        assert_eq!(effects, vec![Effect::Changed, Effect::Navigate { target: PathBuf::from("/home/test/Downloads") }]);
        assert!(state.transition(Event::Click(99)).is_empty(), "an stale index is rejected");
    }

    #[test]
    fn activate_opens_the_cursor_place_and_keeps_the_cursor() {
        let mut state = focused();
        let _ = state.transition(Event::Move(MoveCursor::Next));
        let effects = state.transition(Event::Activate);
        assert_eq!(effects, vec![Effect::Navigate { target: PathBuf::from("/home/test/Documents") }]);
        assert_eq!(state.cursor(), Cursor::At(1));
    }

    #[test]
    fn activate_without_a_cursor_does_nothing() {
        let mut state = state();
        assert_eq!(state.transition(Event::Activate), Vec::new());
    }

    #[test]
    fn a_rebuild_keeps_the_cursor_on_the_same_place_identity() {
        let mut state = focused();
        let _ = state.transition(Event::Move(MoveCursor::Last));
        assert_eq!(state.cursor(), Cursor::At(4));

        // Hide the folders group: This Device moves from index 4 to index 2.
        let effects = state.transition(Event::VisibilityChanged(visibility([false, true, true])));
        assert_eq!(state.cursor(), Cursor::At(2), "the cursor follows This Device, not the index");
        assert!(!effects.contains(&Effect::CursorRepaired));
    }

    #[test]
    fn a_rebuild_that_drops_the_cursor_place_repairs_and_reports() {
        let mut state = focused();
        let _ = state.transition(Event::Move(MoveCursor::Next));
        assert_eq!(state.cursor(), Cursor::At(1), "Documents");

        let effects = state.transition(Event::VisibilityChanged(visibility([false, true, true])));
        assert_eq!(state.cursor(), Cursor::At(0), "repaired to the first place");
        assert!(effects.contains(&Effect::CursorRepaired));
    }

    #[test]
    fn a_rebuild_to_no_places_leaves_no_cursor() {
        let mut state = PlacesState::new(
            PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new()),
            visibility([false, false, false]),
        );
        let _ = state.transition(Event::FocusTaken { current_location: PathBuf::from("/") });
        assert_eq!(state.cursor(), Cursor::Absent);
        let effects = state.transition(Event::Loaded {
            data: PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new()),
            visibility: visibility([false, false, false]),
        });
        assert_eq!(state.cursor(), Cursor::Absent);
        assert!(!effects.contains(&Effect::CursorRepaired), "there was no cursor to repair");
    }

    #[test]
    fn hover_is_keyed_by_identity_and_survives_a_reorder() {
        let mut state = state();
        let key = place("projects", "/home/test/projects").key();
        assert_eq!(state.transition(Event::Hover(Some(key.clone()))), vec![Effect::Changed]);
        assert!(state.transition(Event::Hover(Some(key.clone()))).is_empty(), "an unchanged hover is quiet");

        let _ = state.transition(Event::VisibilityChanged(visibility([false, true, true])));
        assert_eq!(state.hovered(), Some(&key), "the hover follows the place, not the index");
    }

    #[test]
    fn a_hover_whose_place_disappeared_is_cleared() {
        let mut state = state();
        let key = place("Documents", "/home/test/Documents").key();
        let _ = state.transition(Event::Hover(Some(key)));
        let _ = state.transition(Event::VisibilityChanged(visibility([false, true, true])));
        assert_eq!(state.hovered(), None);
    }

    #[test]
    fn a_device_probe_keeps_the_cursor_on_its_place() {
        let mut state = focused();
        let stick = place("Stick", "/media/stick");
        let other = place("Other", "/media/other");

        let _ = state.transition(Event::DevicesChanged(vec![stick.clone()]));
        let _ = state.transition(Event::Move(MoveCursor::Last));
        assert_eq!(state.cursor(), Cursor::At(5), "the cursor sits on Stick");

        // A new drive lands before Stick: the index shifts, the identity does not.
        let effects = state.transition(Event::DevicesChanged(vec![other, stick]));
        assert_eq!(state.cursor(), Cursor::At(6), "the cursor follows Stick past the new drive");
        assert!(!effects.contains(&Effect::CursorRepaired));
        assert_eq!(state.place_count(), 7);

        // An empty probe drops Stick: the cursor repairs and reports.
        let effects = state.transition(Event::DevicesChanged(Vec::new()));
        assert_eq!(state.cursor(), Cursor::At(0));
        assert!(effects.contains(&Effect::CursorRepaired));
    }

    #[test]
    fn loaded_replaces_the_facts() {
        let mut state = state();
        let fresh = PlacesData::new(HomePlace::Known(PathBuf::from("/home/other")), Vec::new(), Vec::new());
        let _ = state.transition(Event::Loaded { data: fresh, visibility: SectionVisibility::default() });
        let places = state.places();
        assert_eq!(places.len(), 2, "Home and This Device");
        assert_eq!(places[0].target, PathBuf::from("/home/other"));
    }
}
