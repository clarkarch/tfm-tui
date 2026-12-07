//! Settings effects that the shell effect sink leaves to its caller.
//!
//! `ResetSettings`, `ConfigChanged`, and `SettingChanged` are handled where a
//! `Cx` is available, so they never reach the widget-only path.

use super::super::ShellRuntime;
use crate::config::writer::ConfigChange;
use crate::theme::ThemeSettings;
use opentui::prelude::App;

pub(crate) fn reset(_runtime: &mut ShellRuntime, _app: &App, _changes: Vec<ConfigChange>) {}

pub(crate) fn config_changed(_runtime: &mut ShellRuntime, _app: &App, _change: ConfigChange) {}

pub(crate) fn setting_changed(
    _runtime: &mut ShellRuntime,
    _app: &App,
    _settings: ThemeSettings,
    _change: ConfigChange,
) {
}
