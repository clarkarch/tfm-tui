//! Probe.
use rustix::io::Errno;
use std::path::PathBuf;
use tfm::browser::{Browser, Effect, Event, Phase, Preferences, SortDirection, SortMode, ViewMode};
use tfm::fs::listing::ListingError;
use tfm::fs::location::Location;

#[test]
fn refresh_before_first_listing_then_failure_is_not_stuck_loading() {
    let prefs = Preferences {
        show_hidden: false,
        sort: SortMode::Name,
        direction: SortDirection::Ascending,
        zoom: 0,
        view: ViewMode::Grid,
    };
    let (mut browser, first) = Browser::start(Location::Directory(PathBuf::from("/dir")), prefs);
    let Effect::Load { .. } = first else { panic!("start loads") };
    let Effect::Load { generation, .. } = browser.transition(Event::Refresh) else { panic!("refresh loads") };
    let effect = browser.transition(Event::ListingFailed {
        generation,
        error: ListingError::Open { path: PathBuf::from("/dir"), source: Errno::ACCESS },
    });
    assert!(matches!(effect, Effect::Error(_) | Effect::ErrorThen { .. }), "effect = {effect:?}");
    assert!(matches!(browser.phase(), Phase::Failed { .. }), "phase = {:?}", browser.phase());
}