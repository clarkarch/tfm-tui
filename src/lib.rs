//! tfm is a terminal file manager for Rust, built on the `OpenTUI` fork.
//!
//! The fork keeps upstream's crate names, so we keep using `opentui::…`. Only
//! the dependency source tells us which fork we have.

pub mod browser;
pub mod cli;
pub mod config;
pub mod fs;
pub mod launch;

use config::ConfigLoad;
use launch::Target;
use opentui::prelude::*;

/// Build the root view the user sees when tfm starts.
///
/// The app and its tests use this function, so tests drive the same widgets the
/// user sees. The current view is an honest config and launch placeholder. It
/// will be replaced by the browser UI in a later slice.
pub fn build(app: &App, target: &Target, config: &ConfigLoad) {
    let theme = app.theme();
    app.root().justify(Justify::Center).align_items(Align::Center);

    let title = Text::new(app, "tfm").fg(theme.accent).bold();
    let location = target.directory.to_string_lossy().into_owned();
    let hint = Text::new(app, location).fg(theme.muted);
    let config_source = format!("Config: {}", config.source().description());
    let source = Text::new(app, config_source).fg(theme.muted);

    let mut card = View::new(app)
        .border(BorderStyle::Rounded)
        .border_color(theme.accent)
        .padding_x(4)
        .padding_y(1)
        .gap(1)
        .width(72)
        .child(&title)
        .child(&hint)
        .child(&source);

    for warning in config.warnings() {
        let text = format!("Warning: {warning}");
        let warning = Text::new(app, text).fg(theme.warning);
        card = card.child(&warning);
    }

    app.root().add(&card);

    app.on_key(|cx, key| {
        if key.matches("q") {
            cx.quit();
        }
    });
}
