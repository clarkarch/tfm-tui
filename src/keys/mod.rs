//! Keymap domain and the framework adapter that dispatches keys.
//!
//! The domain modules own actions, presets, config, and capture state and keep
//! framework state out of them. Presets borrow the engine's pure parsers for
//! shortcut text; the live engine lives in a named adapter at the framework
//! boundary because it stores handlers and conditions with interior
//! mutability.

pub mod action;
pub mod capture;
pub mod config;
pub mod presets;
pub mod pretty;
pub(crate) mod runtime_bindings;
