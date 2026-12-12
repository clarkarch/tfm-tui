//! The places sidebar domain.
//!
//! Pure data and state: the place model, the local sources, and the cursor
//! state machine. No `OpenTUI`, no process state. The shell runtime loads the
//! sources, owns the state machine, and projects it into the sidebar view.
//!
//! ## States
//!
//! [`state::PlacesState`] owns the loaded facts, the visibility flags, the
//! keyboard cursor, and the pointer hover. Sections are a projection built
//! from the facts on demand.
//!
//! ## Events
//!
//! Loads and visibility changes rebuild the sections; focus, movement,
//! clicks, and activation steer the cursor and open places.
//!
//! ## Invariants
//!
//! - The cursor index stays inside the flattened place list at every write.
//! - Rebuilds keep cursor and hover on their place identity, or repair and
//!   report.
//! - The current-directory highlight is computed at paint time, never stored.
//! - Tests inject every path; the machine never reads the real home.

pub mod bookmarks;
pub mod devices;
pub mod folder_kinds;
pub mod model;
pub mod sources;
pub mod state;

pub use devices::{DeviceProbe, parse_lsblk_pairs, places_from};
pub use folder_kinds::FolderHints;
pub use model::{
    GroupVisibility, HomePlace, Place, PlaceIcon, PlaceKey, PlaceTarget, PlacesData, Section, SectionVisibility,
    TrashPlace, build_sections, opens_directory,
};
pub use sources::{HomeNotSet, PlacesEnvironment, load, read_bookmarks, read_user_dirs};
pub use state::{Cursor, Effect, Event, MoveCursor, PlacesState};
