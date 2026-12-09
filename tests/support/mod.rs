//! Shared integration-test setup.
//!
//! Every integration test binary is a separate process, so one call per binary
//! is enough. `cargo run` never calls this, which keeps the real app opening
//! files through the desktop handler.
#![allow(dead_code, reason = "only the binaries that open files call this")]

/// Suppress the desktop opener for this test process.
pub(crate) fn no_open() {
    let _ = cache_home();
    set("1");
}

/// A per-process cache root, set once for the whole test binary.
///
/// Integration tests run in parallel and would otherwise share the real user
/// cache. The directory is left for the OS to clean.
pub(crate) fn cache_home() -> std::path::PathBuf {
    static HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let path = std::env::temp_dir().join(format!("tfm-test-cache-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&path);
        set_cache_home(&path);
        path
    })
    .clone()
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

#[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
fn set_cache_home(path: &std::path::Path) {
    unsafe {
        std::env::set_var("TFM_CACHE_HOME", path);
    }
}
