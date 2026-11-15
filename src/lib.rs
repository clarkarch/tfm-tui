//! tfm is a terminal file manager for Rust, built on the `OpenTUI` fork.
//!
//! The fork keeps upstream's crate names, so we keep using `opentui::…`. Only
//! the dependency source tells us which fork we have.

pub mod cli;
pub mod fs;
pub mod launch;

use launch::Target;
use opentui::prelude::*;

/// Build the root view the user sees when tfm starts.
///
/// The app and its tests use this function, so tests drive the same widgets the
/// user sees. The current view is a launch-target placeholder.
pub fn build(app: &App, target: &Target) {
    let theme = app.theme();
    app.root().justify(Justify::Center).align_items(Align::Center);

    let title = Text::new(app, "tfm").fg(theme.accent).bold();
    let location = target.directory.to_string_lossy().into_owned();
    let hint = Text::new(app, location).fg(theme.muted);

    let card = View::new(app)
        .border(BorderStyle::Rounded)
        .border_color(theme.accent)
        .padding_x(4)
        .padding_y(1)
        .gap(1)
        .width(72)
        .child(&title)
        .child(&hint);

    app.root().add(&card);

    app.on_key(|cx, key| {
        if key.matches("q") {
            cx.quit();
        }
    });
}
