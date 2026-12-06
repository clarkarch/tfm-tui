//! Path navigation effects.

use super::super::ShellRuntime;
use crate::fs::location::Location;
use opentui::prelude::App;

pub(crate) fn navigate(runtime: &mut ShellRuntime, app: &App, location: Location) {
    runtime.navigate_fresh(app, location, None);
}
