//! Desktop integration: entries, default manager, and `FileManager1`.
//!
//! `entry` and `filemanager1` are pure over injected input. `register` owns
//! atomic artifact writes and guarded removal, `default_manager` owns the
//! default-manager record and transitions, and `service` owns the blocking
//! D-Bus daemon. `apps`, `clipboard`, and `mime` cover MIME classification,
//! application discovery, and clipboard formats.

pub mod apps;
pub mod clipboard;
pub mod default_manager;
pub mod entry;
pub mod filemanager1;
pub mod mime;
pub mod register;
pub mod service;
