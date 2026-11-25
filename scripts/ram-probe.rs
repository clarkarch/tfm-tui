#!/usr/bin/env rustc
//! Throwaway RAM probe: framework and stage baselines, no terminal needed.
//!
//! cargo run --release --example ram-probe -- bare
//! cargo run --release --example ram-probe -- font
//! cargo run --release --example ram-probe -- icons
//! cargo run --release --example ram-probe -- shell

// The probe is a throwaway harness, so printing and hard failures are expected.
#![allow(clippy::expect_used, clippy::print_stdout, reason = "throwaway probe harness")]

use opentui::prelude::{Container, Text};
use opentui::testing::TestApp;
use std::path::PathBuf;

fn report(label: &str) {
    let mut rss = 0u64;
    for line in std::fs::read_to_string("/proc/self/status").unwrap_or_default().lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
    }
    let mut pss = 0u64;
    for line in std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default().lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            pss = rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
    }
    println!("{label}: rss={rss}k pss={pss}k");
}

fn main() {
    let stage = std::env::args().nth(1).unwrap_or_default();
    let app = TestApp::new(120, 40);
    app.root().add(&Text::new(&app, "probe"));
    let _ = app.render();
    report("bare");
    if stage == "bare" {
        return;
    }

    if stage == "font" || stage == "icons" || stage == "shell" {
        let font = tfm::icons::glyph::BundledFont::load().expect("font");
        let _ = font.has_glyph('\u{e6b2}');
        report("font");
    }
    if stage == "icons" || stage == "shell" {
        let mut runtime = tfm::icons::runtime::IconRuntime::new();
        runtime.set_terminal_metrics(120, 40, Some((2160, 1080)));
        report("runtime");
        for _ in 0..32 {
            let _ = app.render();
        }
        report("runtime+frames");
    }
    if stage == "shell" {
        let dir = PathBuf::from("/tmp/opencode/empty");
        std::fs::create_dir_all(&dir).expect("dir");
        let places = tfm::places::PlacesEnvironment::new(
            PathBuf::from("/tmp/opencode/empty-home"),
            PathBuf::from("/tmp/opencode/empty-home/.config"),
        );
        std::fs::create_dir_all("/tmp/opencode/empty-home/.config").expect("places");
        let target = tfm::launch::Target { directory: dir, selected: None, explicit: true };
        let _shell = tfm::shell::build_with_places(&app, &target, places);
        report("shell");
        let _ = app.render();
        report("shell+frame");
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    println!("done");
}
