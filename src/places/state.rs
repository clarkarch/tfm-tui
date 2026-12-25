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

use super::model::{
    Place, PlaceKey, PlaceTarget, PlacesData, Section, SectionVisibility, build_sections, opens_directory,
};
use crate::fs::location::Location;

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
    /// Replace the device list and root free space after a probe.
    DevicesChanged {
        /// The device places from the probe.
        devices: Vec<Place>,
        /// The root filesystem's available space for `This Device`.
        root_free_space: Option<u64>,
    },
    /// The sidebar took focus: start the cursor at the current location.
    FocusTaken {
        /// The browser's current location.
        current_location: Location,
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
    /// Open one place in the browser, or ask for a mount.
    Navigate {
        /// Where activation leads.
        target: PlaceTarget,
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
            Event::DevicesChanged { devices, root_free_space } => {
                let data = self.data.clone().with_devices(devices).with_root_free_space(root_free_space);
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

    fn focus_taken(&mut self, current_location: &Location) -> Vec<Effect> {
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
    use crate::fs::location::Location;
    use crate::places::model::{
        GroupVisibility, HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, SectionVisibility, TrashPlace,
    };
    use std::path::PathBuf;

    fn visibility(flags: [bool; 6]) -> SectionVisibility {
        let [recent, starred, trash, user_dirs, bookmarks, devices] = flags;
        SectionVisibility::new(
            GroupVisibility::from_bool(recent),
            GroupVisibility::from_bool(starred),
            GroupVisibility::from_bool(trash),
            GroupVisibility::from_bool(user_dirs),
            GroupVisibility::from_bool(bookmarks),
            GroupVisibility::from_bool(devices),
        )
    }

    fn place(label: &str, target: &str) -> Place {
        Place {
            label: label.to_owned(),
            target: PlaceTarget::Openable(Location::Directory(PathBuf::from(target))),
            icon: PlaceIcon::Folder,
            free_space: None,
        }
    }

    fn directory(target: &str) -> PlaceTarget {
        PlaceTarget::Openable(Location::Directory(PathBuf::from(target)))
    }

    fn data() -> PlacesData {
        PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![place("Documents", "/home/test/Documents"), place("Downloads", "/home/test/Downloads")],
            vec![place("projects", "/home/test/projects")],
            TrashPlace::Absent,
        )
    }

    fn state() -> PlacesState {
        PlacesState::new(data(), SectionVisibility::default())
    }

    fn focused() -> PlacesState {
        let mut state = state();
        let _ =
            state.transition(Event::FocusTaken { current_location: Location::Directory(PathBuf::from("/nowhere")) });
        state
    }

    #[test]
    fn focus_starts_at_the_current_location_place_or_the_first() {
        let mut state = state();
        let effects = state.transition(Event::FocusTaken {
            current_location: Location::Directory(PathBuf::from("/home/test/projects")),
        });
        assert_eq!(state.cursor(), Cursor::At(5), "Home, Recent, Starred, Documents, Downloads, projects");
        assert_eq!(effects, vec![Effect::Changed]);

        let effects =
            state.transition(Event::FocusTaken { current_location: Location::Directory(PathBuf::from("/elsewhere")) });
        assert_eq!(state.cursor(), Cursor::At(0));
        assert_eq!(effects, vec![Effect::Changed]);
    }

    #[test]
    fn a_virtual_location_matches_its_place_on_focus() {
        let mut state = state();
        let _ = state.transition(Event::FocusTaken { current_location: Location::Recent });
        assert_eq!(state.cursor(), Cursor::At(1), "the Recent place matches recent://");
    }

    #[test]
    fn leaving_focus_clears_the_cursor() {
        let mut state = focused();
        assert_eq!(state.transition(Event::FocusLeft), vec![Effect::Changed]);
        assert_eq!(state.cursor(), Cursor::Absent);
        assert_eq!(state.transition(Event::FocusLeft), Vec::new(), "a repeated leave is quiet");
    }

    #[test]
    fn moves_clamp_at_the_edges() {
        let mut state = focused();
        assert_eq!(state.transition(Event::Move(MoveCursor::Previous)), Vec::new(), "clamped at the top");
        assert_eq!(state.cursor(), Cursor::At(0));

        let _ = state.transition(Event::Move(MoveCursor::Last));
        assert_eq!(state.cursor(), Cursor::At(6), "Home, Recent, Starred, two dirs, bookmark, This Device");
        assert_eq!(state.transition(Event::Move(MoveCursor::Next)), Vec::new(), "clamped at the bottom");
        assert_eq!(state.cursor(), Cursor::At(6));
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
        assert_eq!(state.cursor(), Cursor::At(6));
        let _ = state.transition(Event::Move(MoveCursor::Page { count: 10, backwards: true }));
        assert_eq!(state.cursor(), Cursor::At(0));
    }

    #[test]
    fn a_click_sets_the_cursor_and_navigates() {
        let mut state = state();
        let effects = state.transition(Event::Click(4));
        assert_eq!(state.cursor(), Cursor::At(4));
        assert_eq!(effects, vec![Effect::Changed, Effect::Navigate { target: directory("/home/test/Downloads") }]);
        assert_eq!(state.transition(Event::Click(99)), Vec::new(), "a stale index is rejected");
    }

    #[test]
    fn activate_opens_the_cursor_place_and_keeps_the_cursor() {
        let mut state = focused();
        for _ in 0..3 {
            let _ = state.transition(Event::Move(MoveCursor::Next));
        }
        let effects = state.transition(Event::Activate);
        assert_eq!(effects, vec![Effect::Navigate { target: directory("/home/test/Documents") }]);
        assert_eq!(state.cursor(), Cursor::At(3));
    }

    #[test]
    fn activate_without_a_cursor_does_nothing() {
        let mut state = state();
        assert_eq!(state.transition(Event::Activate), Vec::new());
    }

    #[test]
    fn activating_an_unmounted_partition_asks_for_a_mount() {
        let mut state = focused();
        let unmounted = Place {
            label: "Windows".to_owned(),
            target: PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            icon: PlaceIcon::HardDisk,
            free_space: None,
        };
        let _ = state.transition(Event::DevicesChanged { devices: vec![unmounted], root_free_space: None });
        let _ = state.transition(Event::Move(MoveCursor::Last));
        let effects = state.transition(Event::Activate);
        assert_eq!(
            effects,
            vec![Effect::Navigate { target: PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() } }]
        );
    }

    #[test]
    fn a_rebuild_keeps_the_cursor_on_the_same_place_identity() {
        let mut state = focused();
        let _ = state.transition(Event::Move(MoveCursor::Last));
        assert_eq!(state.cursor(), Cursor::At(6));

        // Hide the folders group: This Device moves from index 6 to index 4.
        let effects = state.transition(Event::VisibilityChanged(visibility([true, true, true, false, true, true])));
        assert_eq!(state.cursor(), Cursor::At(4), "the cursor follows This Device, not the index");
        assert!(!effects.contains(&Effect::CursorRepaired));
    }

    #[test]
    fn a_rebuild_that_drops_the_cursor_place_repairs_and_reports() {
        let mut state = focused();
        for _ in 0..3 {
            let _ = state.transition(Event::Move(MoveCursor::Next));
        }
        assert_eq!(state.cursor(), Cursor::At(3), "Documents");

        let effects = state.transition(Event::VisibilityChanged(visibility([true, true, true, false, true, true])));
        assert_eq!(state.cursor(), Cursor::At(0), "repaired to the first place");
        assert!(effects.contains(&Effect::CursorRepaired));
    }

    #[test]
    fn a_rebuild_to_no_places_leaves_no_cursor() {
        let mut state = PlacesState::new(
            PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new(), TrashPlace::Absent),
            visibility([false, false, false, false, false, false]),
        );
        let _ = state.transition(Event::FocusTaken { current_location: Location::Directory(PathBuf::from("/")) });
        assert_eq!(state.cursor(), Cursor::Absent);
        let effects = state.transition(Event::Loaded {
            data: PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new(), TrashPlace::Absent),
            visibility: visibility([false, false, false, false, false, false]),
        });
        assert_eq!(state.cursor(), Cursor::Absent);
        assert!(!effects.contains(&Effect::CursorRepaired), "there was no cursor to repair");
    }

    #[test]
    fn hover_is_keyed_by_identity_and_survives_a_reorder() {
        let mut state = state();
        let key = place("projects", "/home/test/projects").key();
        assert_eq!(state.transition(Event::Hover(Some(key.clone()))), vec![Effect::Changed]);
        assert_eq!(state.transition(Event::Hover(Some(key.clone()))), Vec::new(), "an unchanged hover is quiet");

        let _ = state.transition(Event::VisibilityChanged(visibility([true, true, true, false, true, true])));
        assert_eq!(state.hovered(), Some(&key), "the hover follows the place, not the index");
    }

    #[test]
    fn a_hover_whose_place_disappeared_is_cleared() {
        let mut state = state();
        let key = place("Documents", "/home/test/Documents").key();
        let _ = state.transition(Event::Hover(Some(key)));
        let _ = state.transition(Event::VisibilityChanged(visibility([true, true, true, false, true, true])));
        assert_eq!(state.hovered(), None);
    }

    #[test]
    fn a_device_probe_keeps_the_cursor_on_its_place() {
        let mut state = focused();
        let stick = place("Stick", "/media/stick");
        let other = place("Other", "/media/other");

        let _ = state.transition(Event::DevicesChanged { devices: vec![stick.clone()], root_free_space: Some(10) });
        let _ = state.transition(Event::Move(MoveCursor::Last));
        assert_eq!(state.cursor(), Cursor::At(7), "the cursor sits on Stick");

        // A new drive lands before Stick: the index shifts, the identity does not.
        let effects =
            state.transition(Event::DevicesChanged { devices: vec![other, stick], root_free_space: Some(11) });
        assert_eq!(state.cursor(), Cursor::At(8), "the cursor follows Stick past the new drive");
        assert!(!effects.contains(&Effect::CursorRepaired));
        assert_eq!(state.place_count(), 9);
        assert_eq!(state.data().root_free_space(), Some(11));

        // An empty probe drops Stick: the cursor repairs and reports.
        let effects = state.transition(Event::DevicesChanged { devices: Vec::new(), root_free_space: None });
        assert_eq!(state.cursor(), Cursor::At(0));
        assert!(effects.contains(&Effect::CursorRepaired));
    }

    #[test]
    fn loaded_replaces_the_facts() {
        let mut state = state();
        let fresh =
            PlacesData::new(HomePlace::Known(PathBuf::from("/home/other")), Vec::new(), Vec::new(), TrashPlace::Absent);
        let _ = state.transition(Event::Loaded { data: fresh, visibility: SectionVisibility::default() });
        let places = state.places();
        assert_eq!(places.len(), 4, "Home, Recent, Starred, and This Device");
        assert_eq!(places[0].target, directory("/home/other"));
    }
}
