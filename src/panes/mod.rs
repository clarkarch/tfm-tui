//! Per-pane workspace state.
//!
//! A pane owns its tab set, and each tab owns one complete browser snapshot
//! with its navigation history and scroll memory. This module is a leaf: no
//! `OpenTUI`, no filesystem, no runtime.

pub mod layout;
pub mod session;
pub mod tabs;
