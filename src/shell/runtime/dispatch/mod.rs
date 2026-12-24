//! Event arm bodies, one module per concern.
//!
//! [`super::ShellRuntime::handle`] is the router. Each module applies the
//! events for one concern, and the router keeps the original arm order so
//! overlapping layers still close and cancel in the same sequence.

pub(super) mod config;
pub(super) mod context;
pub(super) mod dialog;
pub(super) mod files;
pub(super) mod gesture;
pub(super) mod inline;
pub(super) mod input;
pub(super) mod journal;
pub(super) mod listing;
pub(super) mod menu;
pub(super) mod notify;
pub(super) mod places;
pub(super) mod route;
pub(super) mod search;
pub(super) mod session;
pub(super) mod status;
pub(super) mod tabs;
pub(super) mod terminal;
pub(super) mod theme;
pub(super) mod topbar;
pub(super) mod view;
pub(super) mod window;
