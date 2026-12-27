//! Settings effects that the shell effect sink leaves to its caller.
//!
//! `ResetSettings` and `SettingChanged` are handled where a `Cx` is
//! available, so they never reach the widget-only path. `ConfigChanged` and
//! `ClearCache` land here and do their real work.

use super::super::ShellRuntime;
use crate::config::writer::ConfigChange;
use crate::notify::text::items;
use crate::theme::ThemeSettings;
use opentui::prelude::App;

/// Exhaustiveness arm only: the `Cx` sink handles a reset before routing here.
///
/// A direct caller that reaches this function with a reset gets nothing done,
/// which is why the sink must keep that arm.
pub(crate) fn reset(_runtime: &mut ShellRuntime, _app: &App, _changes: Vec<ConfigChange>) {}

pub(crate) fn config_changed(runtime: &mut ShellRuntime, app: &App, change: &ConfigChange) {
    if is_runtime_only(change) {
        runtime.reload_bindings(app);
        return;
    }
    if let ConfigChange::KeymapPreset(preset) = change {
        runtime.reload_bindings(app);
        runtime.apply_preset_behavior(app, *preset, true);
    }
    runtime.save_config(change);
}

/// Whether a change is applied live but never written back.
///
/// A binding edit changes this session's table only; the config file stays as
/// the user wrote it. Reset is the exception: it writes the whole default
/// document, keys included, through its own save.
pub(in crate::shell::runtime) const fn is_runtime_only(change: &ConfigChange) -> bool {
    matches!(change, ConfigChange::Binding { .. })
}

/// Exhaustiveness arm only: the `Cx` sink handles a live setting before
/// routing here. A direct caller that reaches this function changes nothing.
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
                crate::text::format_size(bytes, runtime.state.size_units()),
                items(usize::try_from(entries).unwrap_or(usize::MAX))
            ),
        ),
    }
}
