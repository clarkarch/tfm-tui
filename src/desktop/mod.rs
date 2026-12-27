//! Desktop integration: MIME classification and application discovery.
//!
//! Both children are pure over injected input. The runtime owns the `gio`
//! process and the launch; this module owns the parse and the table.

pub mod apps;
pub mod clipboard;
pub mod mime;
