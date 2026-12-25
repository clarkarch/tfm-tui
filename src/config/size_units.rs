//! The global byte-size display units from `[appearance] size-units`.

use std::fmt;

/// How every byte count in the UI is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SizeUnits {
    /// Base 1024 with one-letter suffixes, such as `43.2G`.
    #[default]
    Compact,
    /// Base 1024 with IEC suffixes, such as `43.2 GiB`.
    Binary,
    /// Base 1000 with SI suffixes, such as `43.2 GB`.
    Decimal,
    /// The exact byte count, such as `46413340672 B`.
    Bytes,
}

impl SizeUnits {
    /// Parse a stable size-units name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "compact" => Some(Self::Compact),
            "binary" => Some(Self::Binary),
            "decimal" => Some(Self::Decimal),
            "bytes" => Some(Self::Bytes),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Binary => "binary",
            Self::Decimal => "decimal",
            Self::Bytes => "bytes",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Binary => "Binary",
            Self::Decimal => "Decimal",
            Self::Bytes => "Bytes",
        }
    }
}

impl fmt::Display for SizeUnits {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::SizeUnits;

    #[test]
    fn every_size_unit_name_round_trips() {
        for (text, units) in [
            ("compact", SizeUnits::Compact),
            ("binary", SizeUnits::Binary),
            ("decimal", SizeUnits::Decimal),
            ("bytes", SizeUnits::Bytes),
        ] {
            assert_eq!(SizeUnits::parse(text), Some(units));
            assert_eq!(units.as_str(), text);
        }
        assert_eq!(SizeUnits::parse("human"), None);
        assert_eq!(SizeUnits::default(), SizeUnits::Compact);
        assert_eq!(SizeUnits::Decimal.label(), "Decimal");
    }
}
