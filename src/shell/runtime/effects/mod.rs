//! Effect arm bodies, one module per concern.
//!
//! [`super::ShellRuntime::apply_effect`] is the router. Each module owns the
//! widget or worker changes for one kind of effect.

pub(super) mod context;
pub(super) mod dialog;
pub(super) mod files;
pub(super) mod focus;
pub(super) mod icon;
pub(super) mod inline;
pub(super) mod layout;
pub(super) mod menu;
pub(super) mod navigation;
pub(super) mod notice;
pub(super) mod overlay;
pub(super) mod post;
pub(super) mod quit;
pub(super) mod restart;
pub(super) mod route;
pub(super) mod scrim;
pub(super) mod settings;
pub(super) mod toolbar;
