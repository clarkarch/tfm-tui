//! Throwaway diagnostic: dump a rendered grid frame as text.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]

use opentui::testing::TestApp;
use std::fs;
use tfm::launch::Target;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join("tfm-dump-grid");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    for index in 0..6 {
        fs::write(root.join(format!("f{index:03}.txt")), b"x")?;
    }

    let app = TestApp::new(120, 24);
    let target = Target { directory: root.clone(), selected: None, explicit: false };
    let _shell =
        tfm::shell::build_with_places(&app, &target, tfm::places::PlacesEnvironment::new(root.clone(), root.clone()));
    let frame = app.render();
    for y in 0..frame.height {
        let row = frame.row(y);
        println!("{y:>3} |{}|", row.replace(' ', "·"));
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}
