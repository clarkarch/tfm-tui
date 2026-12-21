//! The log sink in its own process, so `TFM_LOG_FILE` is isolated.
//!
//! One test drives the real global sink end to end: a debug session writes and
//! filters lines, and an off session creates and writes nothing. This is the
//! process-level proof TD-015 asks for.

use tfm::log::{Level, debug, error, info, init, path, resolve_path, session_level, set_level};

#[test]
fn a_debug_session_writes_and_an_off_session_stays_quiet() {
    let root = std::env::temp_dir().join(format!("tfm-logging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the test root");
    let file = root.join("tfm.log");
    set_log_file(&file);

    assert_eq!(path(), Some(file.clone()), "the explicit path wins");

    // The same precedence main uses: --debug, then TFM_LOG_LEVEL, then the setting.
    assert_eq!(session_level(true, Some("error"), Level::Off), Level::Debug, "a debug request wins");
    assert_eq!(session_level(false, Some("warn"), Level::Info), Level::Warn, "the environment beats the setting");
    assert_eq!(session_level(false, Some("trace"), Level::Info), Level::Info, "an unknown name keeps the setting");

    let resolved = resolve_path();
    init(session_level(true, None, Level::Off), resolved.path.as_ref());
    debug("startup", "one debug line");
    info("nav", "opened /tmp");

    let written = std::fs::read_to_string(&file).expect("the log file");
    assert!(written.contains("DEBUG startup: one debug line"), "{written:?}");
    assert!(written.contains("INFO  nav: opened /tmp"), "{written:?}");

    // A stricter level drops debug but keeps errors.
    set_level(Level::Error);
    debug("startup", "dropped");
    error("panic", "kept");
    let written = std::fs::read_to_string(&file).expect("the log file");
    assert!(!written.contains("dropped"), "{written:?}");
    assert!(written.contains("ERROR panic: kept"), "{written:?}");

    // Off writes nothing more.
    set_level(Level::Off);
    let before = std::fs::metadata(&file).map_or(0, |meta| meta.len());
    error("panic", "never written");
    assert_eq!(std::fs::metadata(&file).map_or(0, |meta| meta.len()), before);

    // Off never creates a file in the first place.
    let fresh = root.join("fresh.log");
    set_log_file(&fresh);
    init(Level::Off, resolve_path().path.as_ref());
    error("panic", "never written");
    assert!(!fresh.exists(), "an off session creates no file");

    let _ = std::fs::remove_dir_all(root);
}

#[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
fn set_log_file(path: &std::path::Path) {
    // One test owns this process, so the global environment is safe to set.
    unsafe {
        std::env::set_var("TFM_LOG_FILE", path);
    }
}
