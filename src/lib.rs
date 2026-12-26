//! tfm is a terminal file manager for Rust, built on the `OpenTUI` fork.
//!
//! The fork keeps upstream's crate names, so we keep using `opentui::…`. Only
//! the dependency source tells us which fork we have.

pub mod browser;
pub mod cache;
pub mod cli;
pub mod config;
pub mod desktop;
pub mod dnd;
pub mod fs;
pub mod icons;
pub mod json;
pub mod keys;
pub mod launch;
pub mod log;
pub mod notify;
pub mod ops;
pub mod panes;
pub mod places;
pub mod preview;
pub mod restart;
pub mod shell;
pub mod sudo;
pub mod sys;
pub mod terminal;
pub mod text;
pub mod theme;
pub mod thumbs;
pub mod update;
pub mod work;
