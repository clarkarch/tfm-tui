//! Loading for the `[notifications]` section.
//!
//! Split out of the loader so the parent keeps only the document walk and
//! the final snapshot.

use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, SettingValue, validate};
use crate::config::warning::ConfigWarning;
use toml::Value;

/// The notification settings still being loaded from `[notifications]`.
#[derive(Default)]
pub(super) struct NotificationLoading {
    pub(super) duration_ms: Option<u16>,
    pub(super) verbosity: Option<crate::config::notification::NotificationVerbosity>,
    pub(super) desktop: Option<crate::config::notification::DesktopNoticePolicy>,
    pub(super) position: Option<crate::config::notification::ToastPosition>,
    pub(super) bar_style: Option<crate::config::notification::BarStyle>,
    pub(super) show_icons: Option<bool>,
    pub(super) animation: Option<bool>,
}

pub(super) fn apply(
    entries: &[(ConfigKey, String, Value)],
    notification: &mut NotificationLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Notification(crate::config::schema::NotificationKey::ShowIcons) => {
                    notification.show_icons = Some(enabled);
                }
                ConfigKey::Notification(crate::config::schema::NotificationKey::Animation) => {
                    notification.animation = Some(enabled);
                }
                _ => {}
            },
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    notification.duration_ms = Some(crate::config::notification::NotificationDuration::new(size).get());
                }
            }
            Ok(SettingValue::DesktopNoticePolicy(policy)) => notification.desktop = Some(policy),
            Ok(SettingValue::NotificationVerbosity(verbosity)) => notification.verbosity = Some(verbosity),
            Ok(SettingValue::ToastPosition(position)) => notification.position = Some(position),
            Ok(SettingValue::BarStyle(style)) => notification.bar_style = Some(style),
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::Notification(crate::config::schema::NotificationKey::DurationMs) => {
                        notification.duration_ms = Some(crate::config::NOTIFICATION_DURATION_DEFAULT);
                    }
                    ConfigKey::Notification(crate::config::schema::NotificationKey::Desktop) => {
                        notification.desktop = Some(crate::config::DESKTOP_NOTICE_DEFAULT);
                    }
                    ConfigKey::Notification(crate::config::schema::NotificationKey::Verbosity) => {
                        notification.verbosity = Some(crate::config::notification::NOTIFICATION_VERBOSITY_DEFAULT);
                    }
                    ConfigKey::Notification(crate::config::schema::NotificationKey::Position) => {
                        notification.position = Some(crate::config::notification::TOAST_POSITION_DEFAULT);
                    }
                    ConfigKey::Notification(crate::config::schema::NotificationKey::BarStyle) => {
                        notification.bar_style = Some(crate::config::notification::BAR_STYLE_DEFAULT);
                    }
                    ConfigKey::Notification(crate::config::schema::NotificationKey::ShowIcons) => {
                        notification.show_icons = Some(crate::config::notification::SHOW_ICONS_DEFAULT);
                    }
                    ConfigKey::Notification(crate::config::schema::NotificationKey::Animation) => {
                        notification.animation = Some(crate::config::NOTIFICATION_ANIMATION_DEFAULT);
                    }
                    _ => {}
                }
            }
        }
    }
}
