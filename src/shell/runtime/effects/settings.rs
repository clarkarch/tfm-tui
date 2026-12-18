//! Settings effects that the shell effect sink leaves to its caller.
//!
//! `ResetSettings`, `ConfigChanged`, `SettingChanged`, and `ClearCache` are
//! handled where a `Cx` or the live cache owners are available, so they never
//! reach the widget-only path.

use super::super::ShellRuntime;
use crate::config::writer::ConfigChange;
use crate::notify::progress::format_bytes;
use crate::notify::text::items;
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

/// Clear both cache tiers and report what was freed.
///
/// The icon and thumbnail clears each empty their in-memory state before the
/// disk tier, so a disk failure still leaves no stale entry. The first failure
/// wins the toast; a successful clear names the disk bytes and entry count.
pub(crate) fn clear_cache(runtime: &mut ShellRuntime, app: &App) {
    let reports = [runtime.icon_runtime.clear_cache(), runtime.thumbs.clear_cache()];
    runtime.repaint_icon_surfaces(app);
    let mut entries = 0_u64;
    let mut bytes = 0_u64;
    let mut failure = None;
    for report in reports {
        match report {
            Ok(report) => {
                entries = entries.saturating_add(report.entries);
                bytes = bytes.saturating_add(report.bytes);
            }
            Err(error) => {
                if failure.is_none() {
                    failure = Some(error);
                }
            }
        }
    }
    match failure {
        Some(error) => runtime.push_error(
            app,
            &format!("Couldn't clear the cache: {}.", super::super::notify_ops::ended(&error.to_string())),
        ),
        None if entries == 0 => {
            runtime.push_info(app, "Nothing to clear: the cache is already empty.");
        }
        None => runtime.push_success(
            app,
            &format!(
                "Cleared the cache: freed {} from {}.",
                format_bytes(bytes),
                items(usize::try_from(entries).unwrap_or(usize::MAX))
            ),
        ),
    }
}
