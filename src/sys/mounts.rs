//! The mount table from `/proc/self/mountinfo`.
//!
//! API: [`MountTable::read`], [`MountTable::find`], [`MountTable::mounts_of`],
//! [`MountTable::deepest`], [`is_network_type`].
//!
//! The parser keeps the mount point, filesystem type, and source for every
//! mount. The optional fields between the options and the `-` separator are
//! skipped. Octal escapes are decoded in the mount point and source, and the
//! mount point keeps raw path bytes when the table is not UTF-8.
//!
//! The table is a probe, not a live subscription: a caller reads a fresh table
//! for one decision. [`MountTable::read`] and [`MountTable::parse`] stay free
//! of stats; [`MountTable::with_source_devices`] attaches the device number
//! behind an absolute source path when a caller explicitly resolves it.

use crate::sys::file::{open_read, read_capped};
use rustix::io::Errno;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Cap for `/proc/self/mountinfo`.
pub const MOUNTINFO_READ_MAX: usize = 4 * 1024 * 1024;

/// Filesystem types whose paths are treated as network locations.
const NETWORK_TYPES: [&str; 12] =
    ["nfs", "nfs4", "cifs", "smb3", "sshfs", "fuse.sshfs", "davfs", "9p", "afs", "ceph", "glusterfs", "fuse.rclone"];

/// One mount table row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The major device number.
    pub major: u32,
    /// The minor device number.
    pub minor: u32,
    /// The mount point.
    pub mount_point: PathBuf,
    /// The filesystem type.
    pub filesystem: String,
    /// The mount source.
    pub source: String,
    /// The device number behind an absolute source path, when one resolves.
    ///
    /// A btrfs subvolume mount reports an anonymous kernel device number, so
    /// the source path is the only evidence that ties the row to its disk.
    pub source_device: Option<(u32, u32)>,
}

/// A parsed mount table.
///
/// Cloning is cheap: the rows live in one shared `Arc`, so a table can be
/// handed to each consumer of a decision instead of re-reading mountinfo per
/// call site. [`Self::with_source_devices`] is copy-on-write and only clones the
/// rows when the table is still shared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MountTable {
    mounts: Arc<[Mount]>,
    truncated: bool,
}

impl MountTable {
    /// Reads and parses `/proc/self/mountinfo`.
    ///
    /// A source longer than [`MOUNTINFO_READ_MAX`] is read up to the cap; the
    /// table then keeps every complete line it got and reports truncation
    /// through [`Self::truncated`], so a caller never mistakes a partial table
    /// for the whole one.
    ///
    /// # Errors
    ///
    /// The error of the failing open or read.
    pub fn read() -> Result<Self, Errno> {
        let fd = open_read(Path::new("/proc/self/mountinfo"))?;
        let read = read_capped(&fd, MOUNTINFO_READ_MAX)?;
        Ok(Self::parse_bytes(&read.bytes, read.truncated))
    }

    /// Parses mountinfo text.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        Self::parse_bytes(text.as_bytes(), false)
    }

    #[cfg(test)]
    fn parse_capped(text: &str, truncated: bool) -> Self {
        Self::parse_bytes(text.as_bytes(), truncated)
    }

    fn parse_bytes(text: &[u8], truncated: bool) -> Self {
        // A capped read can end mid-line; that tail is not a mount row, so it
        // is dropped. A complete last line without its newline is still kept.
        let text = if truncated {
            match text.iter().rposition(|byte| *byte == b'\n') {
                Some(end) => text.get(..=end).unwrap_or_default(),
                None => &[],
            }
        } else {
            text
        };
        let mut mounts = Vec::new();
        for line in text.split(|byte| *byte == b'\n') {
            if let Some(mount) = parse_line(line) {
                mounts.push(mount);
            }
        }
        Self { mounts: mounts.into(), truncated }
    }

    /// Whether [`Self::read`] stopped at the cap before the end of the file.
    ///
    /// A truncated table is still usable, but a lookup may miss a mount that
    /// sat past the cap.
    #[must_use]
    pub const fn truncated(&self) -> bool {
        self.truncated
    }

    /// Every parsed mount.
    #[must_use]
    pub fn mounts(&self) -> &[Mount] {
        &self.mounts
    }

    /// The mount whose point is the deepest prefix of `path`.
    ///
    /// A path equal to a mount point matches it. A relative path matches
    /// nothing.
    #[must_use]
    pub fn deepest(&self, path: &Path) -> Option<&Mount> {
        if !path.is_absolute() {
            return None;
        }
        // One pass: a candidate only pays its component walk when a prefix
        // match could still beat the current best, and the depth is computed
        // once per matching row instead of again in a `max_by_key`.
        let mut best: Option<(&Mount, usize)> = None;
        for mount in self.mounts.iter() {
            let depth = mount.mount_point.components().count();
            if best.is_some_and(|(_, best_depth)| depth < best_depth) {
                continue;
            }
            if path_has_prefix(path, &mount.mount_point) && best.is_none_or(|(_, best_depth)| depth >= best_depth) {
                best = Some((mount, depth));
            }
        }
        best.map(|(mount, _)| mount)
    }

    /// The mount for one device number pair.
    #[must_use]
    pub fn find(&self, major: u32, minor: u32) -> Option<&Mount> {
        self.mounts.iter().find(|mount| mount.major == major && mount.minor == minor)
    }

    /// Every mount for one device number pair, in table order.
    ///
    /// A row matches when its kernel device number equals the pair or when an
    /// absolute source path resolved to it. One device can be mounted several
    /// times (bind mounts and subvolumes), so all rows are returned.
    pub fn mounts_of(&self, major: u32, minor: u32) -> impl Iterator<Item = &Mount> {
        self.mounts.iter().filter(move |mount| {
            (mount.major == major && mount.minor == minor) || mount.source_device == Some((major, minor))
        })
    }

    /// Resolves the device number behind every absolute mount source.
    ///
    /// The resolver runs once per absolute source, so a caller pays the stats
    /// on its worker, never in [`Self::read`] on the UI thread. A relative or
    /// pseudo source (`host:/share`, `tmpfs`) is never resolved and stays
    /// unattributed. An unresolvable source also stays unattributed.
    #[must_use]
    pub fn with_source_devices(self, resolve: impl Fn(&str) -> Option<(u32, u32)>) -> Self {
        let mut table = self;
        let mounts = Arc::make_mut(&mut table.mounts);
        for mount in mounts {
            mount.source_device = if Path::new(&mount.source).is_absolute() { resolve(&mount.source) } else { None };
        }
        table
    }
}

/// Reports whether a filesystem type is a network type.
#[must_use]
pub fn is_network_type(filesystem: &str) -> bool {
    NETWORK_TYPES.contains(&filesystem)
}

fn parse_line(line: &[u8]) -> Option<Mount> {
    let mut fields = line.split(|byte| *byte == b' ');
    let _id = fields.next()?;
    let _parent = fields.next()?;
    let device = fields.next()?;
    let colon = device.iter().position(|byte| *byte == b':')?;
    let (major_bytes, rest) = device.split_at(colon);
    let major = parse_ascii(major_bytes)?;
    let minor = parse_ascii(rest.get(1..)?)?;
    let _root = fields.next()?;
    let mount_point = PathBuf::from(OsString::from_vec(decode_escape_bytes(fields.next()?)));
    let _options = fields.next()?;
    for field in fields.by_ref() {
        if field == b"-" {
            break;
        }
    }
    let filesystem = String::from_utf8_lossy(fields.next()?).into_owned();
    let source_bytes = decode_escape_bytes(fields.next()?);
    let source = String::from_utf8_lossy(&source_bytes).into_owned();
    if filesystem.is_empty() || source.is_empty() {
        return None;
    }
    Some(Mount { major, minor, mount_point, filesystem, source, source_device: None })
}

fn parse_ascii<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

/// Whether `path` has `prefix` as a component-aligned prefix.
#[must_use]
pub fn path_has_prefix(path: &Path, prefix: &Path) -> bool {
    let mut path_components = path.components();
    for prefix_component in prefix.components() {
        let Some(component) = path_components.next() else {
            return false;
        };
        if component != prefix_component {
            return false;
        }
    }
    true
}

/// Whether a mount point sits under a user removable-media root.
#[must_use]
pub fn is_user_mount_point(path: &Path) -> bool {
    ["/media", "/run/media", "/mnt"].iter().any(|root| {
        let root = Path::new(root);
        path != root && {
            let mut components = path.components();
            root.components().zip(components.by_ref()).all(|(left, right)| left == right)
                && matches!(components.next(), Some(Component::Normal(_)))
        }
    })
}

#[cfg(test)]
fn decode_escapes(text: &str) -> String {
    String::from_utf8_lossy(&decode_escape_bytes(text.as_bytes())).into_owned()
}

/// Decode every three-digit octal escape, preserving raw path bytes.
fn decode_escape_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\'
            && let (Some(high), Some(mid), Some(low)) = (
                bytes.get(index + 1).copied().and_then(octal_digit),
                bytes.get(index + 2).copied().and_then(octal_digit),
                bytes.get(index + 3).copied().and_then(octal_digit),
            )
        {
            out.push((high << 6) | (mid << 3) | low);
            index += 4;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    out
}

fn octal_digit(byte: u8) -> Option<u8> {
    (matches!(byte, b'0'..=b'7')).then_some(byte - b'0')
}

#[cfg(test)]
mod tests {
    use super::{MountTable, Path, decode_escapes, is_network_type, is_user_mount_point, path_has_prefix};
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    const SAMPLE: &str = concat!(
        "36 29 0:32 / / rw,relatime shared:1 - ext4 /dev/sda2 rw\n",
        "37 36 8:1 / /media/me/Stick\\040Drive rw,nosuid - vfat /dev/sdb1 rw\n",
        "38 36 0:50 / /home/me/net rw - nfs server:/export rw\n",
    );

    #[test]
    fn parsing_keeps_mount_points_and_decodes_spaces() {
        let table = MountTable::parse(SAMPLE);
        assert_eq!(table.mounts().len(), 3);
        assert_eq!(table.mounts()[1].mount_point, Path::new("/media/me/Stick Drive"));
        assert_eq!(table.mounts()[1].filesystem, "vfat");
    }

    #[test]
    fn non_utf8_mount_points_and_raw_bytes_survive_parsing() {
        let raw = b"36 29 0:32 / / rw - ext4 /dev/sda2 rw\n37 29 8:1 / /mnt/caf\xff\\040tab\\011x\\012y rw - vfat /dev/sdb1 rw\n";
        let table = MountTable::parse_bytes(raw, false);
        assert_eq!(table.mounts().len(), 2);
        assert_eq!(
            table.mounts()[1].mount_point,
            PathBuf::from(std::ffi::OsString::from_vec(b"/mnt/caf\xff tab\tx\ny".to_vec()))
        );
        assert_eq!(table.mounts()[1].filesystem, "vfat");
    }

    #[test]
    fn the_deepest_mount_wins() {
        let table = MountTable::parse(SAMPLE);
        let mount = table.deepest(Path::new("/media/me/Stick Drive/movie")).expect("a mount should match");
        assert_eq!(mount.mount_point, Path::new("/media/me/Stick Drive"));
        assert_eq!(
            table.deepest(Path::new("/media/me/other")).map(|mount| mount.mount_point.clone()),
            Some(PathBuf::from("/"))
        );
        assert_eq!(table.deepest(Path::new("relative")), None);
    }

    #[test]
    fn the_deepest_mount_wins_whatever_the_table_order() {
        let table = MountTable::parse(concat!(
            "1 0 8:1 / /media/me/deep rw - vfat /dev/sdc1 rw\n",
            "2 0 8:2 / /media/me rw - vfat /dev/sdb1 rw\n",
            "3 0 8:3 / /media rw - vfat /dev/sda1 rw\n",
            "4 0 8:3 / / rw - ext4 /dev/sda2 rw\n",
        ));

        let mount = table.deepest(Path::new("/media/me/deep/file")).expect("a mount should match");

        assert_eq!(mount.mount_point, Path::new("/media/me/deep"));
    }

    #[test]
    fn a_truncated_table_is_reported() {
        assert!(!MountTable::parse(SAMPLE).truncated());
        assert!(MountTable::parse_capped(SAMPLE, true).truncated());
    }

    #[test]
    fn a_malformed_line_is_dropped_and_a_partial_tail_is_not_a_row() {
        let table = MountTable::parse("36 29 0:32 / / rw - ext4\n");
        assert!(table.mounts().is_empty(), "a line without a source is not a mount");
        let table = MountTable::parse("36 29 0:32 / / rw - ext4  rw\n");
        assert!(table.mounts().is_empty(), "an empty source is not a mount");
        let table = MountTable::parse_capped(
            "36 29 0:32 / / rw - ext4 /dev/sda2 rw\n37 29 8:1 / /media/stick rw - vfat /dev/sd",
            true,
        );
        assert_eq!(table.mounts().len(), 1, "the partial tail is dropped");
        assert_eq!(table.mounts()[0].source, "/dev/sda2");
        let table = MountTable::parse_capped("36 29 0:32 / / rw - ext4 /dev/sda2 rw", true);
        assert!(table.mounts().is_empty(), "a single partial line is dropped");
    }

    #[test]
    fn device_lookup_finds_the_number_pair() {
        let table = MountTable::parse(SAMPLE);
        assert!(table.find(8, 1).is_some());
        assert!(table.find(9, 9).is_none());
    }

    #[test]
    fn every_mount_of_one_device_is_returned() {
        let table = MountTable::parse(
            "36 29 8:1 / /media/one rw - vfat /dev/sdb1 rw\n37 29 8:1 / /mnt/two rw - vfat /dev/sdb1 rw\n",
        );
        let points: Vec<_> = table.mounts_of(8, 1).map(|mount| mount.mount_point.clone()).collect();
        assert_eq!(points, [PathBuf::from("/media/one"), PathBuf::from("/mnt/two")]);
        assert_eq!(table.mounts_of(8, 2).count(), 0);
    }

    #[test]
    fn a_kernel_devno_and_a_source_device_both_attribute_rows() {
        let table = MountTable::parse(concat!(
            "36 29 8:1 / /media/kernel rw - vfat /dev/sdb1 rw\n",
            "37 29 0:50 / /media/source rw - vfat /dev/sdb1 rw\n",
        ))
        .with_source_devices(|source| (source == "/dev/sdb1").then_some((8, 1)));
        let points: Vec<_> = table.mounts_of(8, 1).map(|mount| mount.mount_point.clone()).collect();
        assert_eq!(points, [PathBuf::from("/media/kernel"), PathBuf::from("/media/source")]);
        assert_eq!(table.mounts_of(0, 50).count(), 1, "the anonymous kernel number still matches its own row");
    }

    #[test]
    fn source_devices_are_resolved_only_for_absolute_sources() {
        let table = MountTable::parse(concat!(
            "36 29 8:1 / /media/stick rw - vfat /dev/sdb1 rw\n",
            "37 29 0:50 / /home/me/share rw - nfs host:/share rw\n",
            "38 29 0:51 / /run/user/me rw - tmpfs tmpfs rw\n",
        ));
        let seen = std::sync::Mutex::new(Vec::new());
        let table = table.with_source_devices(|source| {
            if let Ok(mut seen) = seen.lock() {
                seen.push(source.to_owned());
            }
            Some((8, 1))
        });
        let seen = seen.lock().expect("the resolver log should lock");
        assert_eq!(*seen, ["/dev/sdb1"], "relative and pseudo sources are never resolved");
        assert_eq!(table.mounts()[0].source_device, Some((8, 1)));
        assert_eq!(table.mounts()[1].source_device, None);
        assert_eq!(table.mounts()[2].source_device, None);
    }

    #[test]
    fn an_unresolvable_source_stays_unattributed() {
        let table =
            MountTable::parse("36 29 0:73 / /mnt/btrfs rw - btrfs /dev/loop0 rw\n").with_source_devices(|_| None);
        assert_eq!(table.mounts()[0].source_device, None);
        assert_eq!(table.mounts_of(7, 0).count(), 0);
    }

    #[test]
    fn a_clone_shares_the_rows_until_one_side_resolves_devices() {
        let table = MountTable::parse("36 29 8:1 / /media/stick rw - vfat /dev/sdb1 rw\n");
        let resolved = table.clone().with_source_devices(|_| Some((8, 1)));

        assert_eq!(resolved.mounts()[0].source_device, Some((8, 1)));
        assert_eq!(table.mounts()[0].source_device, None, "the clone's copy-on-write leaves the original alone");
    }

    #[test]
    fn network_types_are_known() {
        assert!(is_network_type("nfs"));
        assert!(is_network_type("fuse.sshfs"));
        assert!(!is_network_type("ext4"));
    }

    #[test]
    fn user_mount_points_need_a_child() {
        assert!(is_user_mount_point(Path::new("/media/me/Stick")));
        assert!(is_user_mount_point(Path::new("/run/media/me/Stick")));
        assert!(!is_user_mount_point(Path::new("/media")));
        assert!(!is_user_mount_point(Path::new("/boot")));
    }

    #[test]
    fn prefixes_align_on_components() {
        assert!(path_has_prefix(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!path_has_prefix(Path::new("/a/bc/c"), Path::new("/a/b")));
    }

    #[test]
    fn escapes_decode_or_stay() {
        assert_eq!(decode_escapes(r"a\040b\134c\999"), r"a b\c\999");
    }
}
