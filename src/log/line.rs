//! Pure formatting of one log entry.
//!
//! The shape is fixed and greppable:
//!
//! ```text
//! 2026-12-21T14:03:11.123+01:00 INFO  nav: opened /home/clark
//! ```
//!
//! - The timestamp is ISO 8601 with milliseconds and a colon in the offset,
//!   rendered in the system time zone.
//! - The level label fills five columns, so the tag starts at one place.
//! - The tag is lowercase, then `": "`.
//! - A multi-line message keeps its first line after the tag and indents every
//!   later line by two spaces.

use super::Level;

/// The timestamp pattern: date, time, milliseconds, and the colon offset.
const STAMP: &str = "%Y-%m-%dT%H:%M:%S%.3f%:z";

/// Format one entry at the current time and system time zone.
#[must_use]
pub fn format(level: Level, tag: &str, message: &str) -> String {
    let now = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system());
    format_at(&now, level, tag, message)
}

/// Format one entry at a fixed time, for tests and deterministic callers.
#[must_use]
pub fn format_at(zoned: &jiff::ZonedDateTime, level: Level, tag: &str, message: &str) -> String {
    let stamp = zoned.strftime(STAMP).to_string();
    let tag = tag.to_ascii_lowercase();
    let mut lines = message.lines();
    let mut text = format!("{stamp} {:<5} {tag}: {}", level.label(), lines.next().unwrap_or_default());
    for line in lines {
        text.push_str("\n  ");
        text.push_str(line);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::format_at;
    use crate::log::Level;

    /// 2023-11-14T22:13:20Z, a fixed instant.
    fn fixed() -> jiff::ZonedDateTime {
        let timestamp = jiff::Timestamp::from_second(1_700_000_000).expect("the fixed instant");
        timestamp.to_zoned_datetime(jiff::tz::TimeZone::UTC)
    }

    #[test]
    fn one_entry_has_a_stamp_a_padded_level_and_a_lowercase_tag() {
        assert_eq!(
            format_at(&fixed(), Level::Info, "NAV", "opened /home/clark"),
            "2023-11-14T22:13:20.000+00:00 INFO  nav: opened /home/clark"
        );
        assert_eq!(
            format_at(&fixed(), Level::Warn, "watch", "re-arm failed"),
            "2023-11-14T22:13:20.000+00:00 WARN  watch: re-arm failed"
        );
        assert_eq!(
            format_at(&fixed(), Level::Error, "panic", "boom"),
            "2023-11-14T22:13:20.000+00:00 ERROR panic: boom"
        );
        assert_eq!(
            format_at(&fixed(), Level::Debug, "dnd", "offer accepted"),
            "2023-11-14T22:13:20.000+00:00 DEBUG dnd: offer accepted"
        );
    }

    #[test]
    fn a_multiline_message_indents_every_later_line() {
        assert_eq!(
            format_at(&fixed(), Level::Debug, "ops", "first\nsecond\nthird"),
            "2023-11-14T22:13:20.000+00:00 DEBUG ops: first\n  second\n  third"
        );
    }

    #[test]
    fn an_empty_message_keeps_the_prefix() {
        assert_eq!(format_at(&fixed(), Level::Info, "startup", ""), "2023-11-14T22:13:20.000+00:00 INFO  startup: ");
    }
}
