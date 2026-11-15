//! Check that the app boots and paints.
//!
//! The app and its tests use the same `OpenTUI` widgets, so we build them
//! headlessly and read the frame back. If the Rust API breaks, this test fails
//! here instead of in someone else's build.

use opentui::testing::TestApp;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tfm::config::ConfigRequest;
use tfm::launch::Target;

#[test]
fn the_app_boots_and_paints_the_launch_directory() {
    let app = TestApp::new(80, 10);
    let target = Target { directory: PathBuf::from("/tmp/tfm-launch"), selected: None, explicit: true };
    let request = ConfigRequest::new("/tmp").with_xdg_config_home(None).with_home_directory(None);
    let config = tfm::config::load(&request).expect("default config should load");
    tfm::build(&app, &target, &config);

    let frame = app.render();
    assert!(frame.text().contains("tfm"), "the title is on the frame:\n{}", frame.text());
    assert!(frame.text().contains("/tmp/tfm-launch"), "the launch directory is on the frame:\n{}", frame.text());
    assert!(frame.text().contains("Config:"), "the config source is on the frame:\n{}", frame.text());
}

#[test]
fn the_placeholder_paints_config_warnings() -> Result<(), Box<dyn std::error::Error>> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!("tfm-boot-config-{}-{timestamp}", std::process::id()));
    fs::write(&path, "[browser]\nshow_hidden = \"yes\"\nunknown = true\n")?;
    let request = ConfigRequest::new("/tmp").with_command_line_path(Some(path.clone()));
    let config = tfm::config::load(&request).expect("config should load with warnings");
    let app = TestApp::new(100, 12);
    let target = Target { directory: PathBuf::from("/tmp/tfm-launch"), selected: None, explicit: true };
    tfm::build(&app, &target, &config);

    let frame = app.render();
    let _ = fs::remove_file(&path);
    assert!(frame.text().contains("Warning:"), "the warning is on the frame:\n{}", frame.text());
    assert!(frame.text().contains("browser.show_hidden"), "the warning key is on the frame:\n{}", frame.text());
    Ok(())
}
