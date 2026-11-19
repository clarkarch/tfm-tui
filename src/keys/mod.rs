//! Keymap domain and the framework adapter that dispatches keys.
//!
//! The domain modules own actions, presets, config, and capture state without
//! `OpenTUI`. The engine lives in a named adapter at the framework boundary
//! because it stores handlers and conditions with interior mutability.

pub mod action;
pub mod capture;
pub mod config;
pub mod presets;
pub(crate) mod runtime_bindings;
