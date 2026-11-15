//! Check that the app boots and paints.
//!
//! The app and its tests use the same `OpenTUI` widgets, so we build them
//! headlessly and read the frame back. If the Rust API breaks, this test fails
//! here instead of in someone else's build.

use opentui::testing::TestApp;
use std::path::PathBuf;
use tfm::launch::Target;

#[test]
fn the_app_boots_and_paints_the_launch_directory() {
    let app = TestApp::new(80, 10);
    let target = Target { directory: PathBuf::from("/tmp/tfm-launch"), selected: None, explicit: true };
    tfm::build(&app, &target);

    let frame = app.render();
    assert!(frame.text().contains("tfm"), "the title is on the frame:\n{}", frame.text());
    assert!(frame.text().contains("/tmp/tfm-launch"), "the launch directory is on the frame:\n{}", frame.text());
}
