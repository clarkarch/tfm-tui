//! The embedded terminal's process-independent policy.
//!
//! The module owns no widget, PTY, or framework type:
//!
//! - `session` is the one-owner phase machine for a shell process.
//! - `paste` builds the shell-quoted paste line for a drop.
//! - `palette` builds the OSC 4/10/11/12 palette sequence for a theme.
//!
//! The widget and PTY adapter lives at the framework boundary in
//! `shell::runtime::terminal`.

pub(crate) mod palette;
pub(crate) mod paste;
pub(crate) mod session;
