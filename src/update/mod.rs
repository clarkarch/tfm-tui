//! Update versions, release copy, and the tagged update state.
//!
//! ## States
//!
//! [`UpdateStatus`] is the single update state:
//!
//! - `Idle` has not checked yet.
//! - `Checking { generation }` owns the one live check generation.
//! - `Current { version }` is up to date for that installed or running version.
//! - `Available { latest }` has a newer release to offer.
//! - `Unknown` could not parse or reach a release tag.
//! - `Installing { generation, latest }` owns the one live install generation.
//!
//! ## Events
//!
//! - Activating the About update row starts a check or opens the install confirm.
//! - A confirmed install starts only from `Available`.
//! - A check or install result settles only while its generation is live.
//!
//! ## Invariants
//!
//! - At most one check or install is in flight.
//! - Equal versions are not newer, and a prerelease is older than its final release.
//! - An invalid tag settles as `Unknown`, never as `Current`.
//! - Every row copy fits the 24-cell About value room.

pub mod run;

/// The release page used for the redirect lookup.
pub const RELEASES_LATEST_URL: &str = "https://github.com/clarkarch/tfm-tui/releases/latest";
/// The published installer script for the latest release.
pub const INSTALL_SCRIPT_URL: &str = "https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh";

/// One software version with an optional prerelease suffix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

impl Version {
    /// Build one final release version.
    #[must_use]
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch, prerelease: None }
    }

    /// Parse `X.Y.Z`, `X.Y.Z-suffix`, and an optional `+build` metadata tail.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let (without_build, build) = match value.split_once('+') {
            Some((core, build)) => (core, Some(build)),
            None => (value, None),
        };
        if let Some(build) = build
            && (!valid_identifiers(build) || build.contains('+'))
        {
            return None;
        }
        let (core, prerelease) = match without_build.split_once('-') {
            Some((core, suffix)) if valid_prerelease(suffix) => (core, Some(suffix.to_owned())),
            Some(_) => return None,
            None => (without_build, None),
        };
        let mut segments = core.split('.');
        let major = parse_number(segments.next()?)?;
        let minor = parse_number(segments.next()?)?;
        let patch = parse_number(segments.next()?)?;
        if segments.next().is_some() {
            return None;
        }
        Some(Self { major, minor, patch, prerelease })
    }

    /// Parse a release tag such as `v2.1.0`.
    #[must_use]
    pub fn parse_tag(tag: &str) -> Option<Self> {
        tag.strip_prefix('v').and_then(Self::parse)
    }

    /// The major segment.
    #[must_use]
    pub const fn major(&self) -> u64 {
        self.major
    }

    /// The minor segment.
    #[must_use]
    pub const fn minor(&self) -> u64 {
        self.minor
    }

    /// The patch segment.
    #[must_use]
    pub const fn patch(&self) -> u64 {
        self.patch
    }

    /// The prerelease suffix, when this is a prerelease.
    #[must_use]
    pub fn prerelease(&self) -> Option<&str> {
        self.prerelease.as_deref()
    }
}

fn parse_number(segment: &str) -> Option<u64> {
    if segment.is_empty()
        || !segment.bytes().all(|byte| byte.is_ascii_digit())
        || (segment.len() > 1 && segment.starts_with('0'))
    {
        return None;
    }
    segment.parse().ok()
}

fn valid_identifiers(text: &str) -> bool {
    !text.is_empty()
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
}

fn valid_prerelease(suffix: &str) -> bool {
    valid_identifiers(suffix)
        && suffix.split('.').all(|part| !part.bytes().all(|byte| byte.is_ascii_digit()) || parse_number(part).is_some())
}

fn compare_prerelease(left: Option<&str>, right: Option<&str>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => {
            for (left_part, right_part) in left.split('.').zip(right.split('.')) {
                let left_number = parse_number(left_part);
                let right_number = parse_number(right_part);
                let order = match (left_number, right_number) {
                    (Some(left), Some(right)) => left.cmp(&right),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => left_part.cmp(right_part),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
            left.split('.').count().cmp(&right.split('.').count())
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| compare_prerelease(self.prerelease.as_deref(), other.prerelease.as_deref()))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(prerelease) = &self.prerelease {
            write!(formatter, "-{prerelease}")?;
        }
        Ok(())
    }
}

/// The running package version.
#[must_use]
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|| Version::new(0, 0, 0))
}

/// Extract the tag segment from a release redirect URL.
#[must_use]
pub fn extract_tag(redirect: &str) -> Option<&str> {
    let (_, after) = redirect.trim().split_once("/releases/tag/")?;
    let tag = after
        .split(|character: char| character == '/' || character == '?' || character == '#' || character.is_whitespace())
        .next()?;
    (!tag.is_empty() && tag.starts_with('v')).then_some(tag)
}

/// The outcome of one network check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// A valid tag was read.
    Latest(Version),
    /// The check failed or the tag was malformed.
    Unknown,
}

/// The tagged update row state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    /// No check has run.
    Idle,
    /// One manual check is in flight for a generation.
    Checking {
        /// The check token.
        generation: u64,
    },
    /// The running or installed version is current.
    Current {
        /// The version the row reports.
        version: Version,
    },
    /// A newer release is ready to install.
    Available {
        /// The newer release.
        latest: Version,
    },
    /// The check could not reach or parse a release tag.
    Unknown,
    /// One install is in flight for a generation.
    Installing {
        /// The install token.
        generation: u64,
        /// The release being installed.
        latest: Version,
    },
}

impl UpdateStatus {
    /// The row value copy for this state, clipped to the About value room.
    #[must_use]
    pub fn copy(&self) -> String {
        let text = match self {
            Self::Idle => "Check for updates".to_owned(),
            Self::Checking { .. } => "Checking…".to_owned(),
            Self::Current { version } => format!("Up to date · v{version}"),
            Self::Available { latest } => format!("Update to v{latest}"),
            Self::Unknown => "Couldn't check".to_owned(),
            Self::Installing { latest, .. } => format!("Installing v{latest}…"),
        };
        crate::text::truncate_chars(&text, Self::VALUE_ROOM)
    }

    /// The 24-cell About value room, kept as one shared limit.
    pub const VALUE_ROOM: usize = 24;

    /// Whether activating the row does something.
    #[must_use]
    pub const fn is_actionable(&self) -> bool {
        matches!(self, Self::Idle | Self::Current { .. } | Self::Available { .. } | Self::Unknown)
    }
}

/// One update request from the shell state to the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateRequest {
    /// Start a manual check for one generation.
    Check {
        /// The stamped check generation.
        generation: u64,
    },
    /// Ask for confirmation before installing one release.
    Confirm {
        /// The newer release.
        latest: Version,
    },
    /// Start installing one release for one generation.
    Install {
        /// The stamped install generation.
        generation: u64,
        /// The release to install.
        latest: Version,
    },
}

#[cfg(test)]
mod tests {
    use super::{
        CheckOutcome, INSTALL_SCRIPT_URL, RELEASES_LATEST_URL, UpdateRequest, UpdateStatus, Version, current_version,
        extract_tag,
    };

    #[test]
    fn versions_parse_and_compare_numerically_with_prereleases_below_release() {
        let final_release = Version::parse("2.1.0").expect("final");
        let prerelease = Version::parse("2.1.0-rc.1").expect("prerelease");
        assert_eq!(final_release, Version::parse_tag("v2.1.0").expect("tag"));
        assert!(final_release > prerelease);
        assert!(Version::parse("2.10.0").expect("ten") > Version::parse("2.9.9").expect("nine"));
        assert_eq!(Version::parse("2.0.0").expect("equal"), current_version());
        assert_eq!(Version::parse("v2.0.0"), None, "parse does not accept the tag prefix");
        assert_eq!(Version::parse_tag("2.0.0"), None);
        assert_eq!(Version::parse("2.1"), None);
        assert_eq!(Version::parse("2.1.x"), None);
        assert_eq!(Version::parse("2.1.0-"), None);
        assert_eq!(Version::parse("2.1.0+"), None, "empty build metadata is rejected");
        assert_eq!(Version::parse("2.1.0+build.1"), Some(Version::parse("2.1.0").expect("final")));
        assert_eq!(Version::parse("2.1.0+a+b"), None, "a second plus is not build metadata");
        assert_eq!(Version::parse("2.1.0+bad-char"), Some(Version::parse("2.1.0").expect("final")));
        assert_eq!(Version::parse("2.1.0+bad!"), None);
        assert_eq!(Version::parse("02.1.0"), None, "leading zeros are not canonical segments");
        assert_eq!(Version::parse("2.1.0-01"), None, "numeric prerelease identifiers reject leading zeros");
    }

    #[test]
    fn tag_extraction_accepts_the_redirect_shape_and_rejects_malformed_targets() {
        assert_eq!(extract_tag("https://github.com/clarkarch/tfm-tui/releases/tag/v2.1.0"), Some("v2.1.0"));
        assert_eq!(extract_tag("https://github.com/clarkarch/tfm-tui/releases/tag/v2.1.0\n"), Some("v2.1.0"));
        assert_eq!(extract_tag("https://github.com/clarkarch/tfm-tui/releases/latest"), None);
        assert_eq!(extract_tag("https://github.com/clarkarch/tfm-tui/releases/tag/"), None);
        assert_eq!(extract_tag("https://github.com/clarkarch/tfm-tui/releases/tag/2.1.0"), None);
    }

    #[test]
    fn every_update_row_copy_fits_the_24_cell_value_room() {
        let latest = Version::parse("2.1.0").expect("version");
        let states = [
            UpdateStatus::Idle,
            UpdateStatus::Checking { generation: 1 },
            UpdateStatus::Current { version: Version::parse("2.0.0").expect("version") },
            UpdateStatus::Available { latest: latest.clone() },
            UpdateStatus::Unknown,
            UpdateStatus::Installing { generation: 2, latest },
        ];
        for state in states {
            let copy = state.copy();
            assert!(crate::text::char_width(&copy) <= 24, "{copy:?} fits the 24-cell room");
            assert_ne!(copy, "");
        }
        let long = Version::parse("123456789.123456789.123456789-rc.12345").expect("long version");
        let long_copy = UpdateStatus::Installing { generation: 2, latest: long }.copy();
        assert!(crate::text::char_width(&long_copy) <= 24, "{long_copy:?} fits the 24-cell room");
        assert!(long_copy.ends_with('…'), "{long_copy:?} marks the cut");
        assert_eq!(UpdateStatus::Idle.copy(), "Check for updates");
        assert_eq!(UpdateStatus::Checking { generation: 1 }.copy(), "Checking…");
        assert_eq!(UpdateStatus::Current { version: Version::new(2, 0, 0) }.copy(), "Up to date · v2.0.0");
        assert_eq!(UpdateStatus::Available { latest: Version::new(2, 1, 0) }.copy(), "Update to v2.1.0");
        assert_eq!(UpdateStatus::Unknown.copy(), "Couldn't check");
        assert_eq!(
            UpdateStatus::Installing { generation: 2, latest: Version::new(2, 1, 0) }.copy(),
            "Installing v2.1.0…"
        );
        assert!(!UpdateStatus::Checking { generation: 1 }.is_actionable());
        assert!(!UpdateStatus::Installing { generation: 2, latest: Version::new(2, 1, 0) }.is_actionable());
        assert!(UpdateStatus::Unknown.is_actionable());
    }

    #[test]
    fn release_urls_and_outcomes_stay_distinct() {
        assert_eq!(RELEASES_LATEST_URL, "https://github.com/clarkarch/tfm-tui/releases/latest");
        assert_eq!(INSTALL_SCRIPT_URL, "https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh");
        assert_eq!(
            CheckOutcome::Latest(Version::new(2, 1, 0)),
            CheckOutcome::Latest(Version::parse_tag("v2.1.0").expect("version"))
        );
        assert_ne!(CheckOutcome::Latest(Version::new(2, 1, 0)), CheckOutcome::Unknown);
        assert_ne!(UpdateRequest::Check { generation: 1 }, UpdateRequest::Check { generation: 2 });
    }
}
