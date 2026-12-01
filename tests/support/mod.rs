//! Shared integration-test setup.
//!
//! Every integration test binary is a separate process, so one call per binary
//! is enough. `cargo run` never calls this, which keeps the real app opening
//! files through the desktop handler.
#![allow(dead_code, reason = "only the binaries that open files call this")]

/// Suppress the desktop opener for this test process.
pub(crate) fn no_open() {
    set("1");
}

/// Re-enable the desktop opener, for a test that needs the spawn to fail.
pub(crate) fn allow_open() {
    set("0");
}

#[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
fn set(value: &str) {
    unsafe {
        std::env::set_var("TFM_NO_OPEN", value);
    }
}
