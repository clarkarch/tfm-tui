//! tfm is a terminal file manager for Rust, built on the `OpenTUI` fork.
//!
//! The fork keeps upstream's crate names, so we keep using `opentui::…`. Only
//! the dependency source tells us which fork we have.

pub mod browser;
pub mod cli;
pub mod config;
pub mod fs;
pub mod icons;
pub mod keys;
pub mod launch;
pub mod places;
pub mod shell;
pub mod theme;
pub mod thumbs;
