//! The device probe model: `lsblk --pairs` parsing and probe outcomes.
//!
//! Pure parsing only; the runtime owns the subprocess and its deadline.
//!
//! ## States
//!
//! A probe outcome is [`DeviceProbe::Found`] with a list (possibly empty:
//! the probe succeeded and there are no drives) or [`DeviceProbe::Failed`]
//! (unknown: a wedged helper, a missing binary, garbage output). A failure
//! keeps the previous device list; it never reads as "every drive vanished".
//!
//! ## Invariants
//!
//! - Only mounted, non-system, non-pseudo filesystems become places.
//! - Removable and USB-attached drives get the USB icon. The kernel RM flag
//!   lies on many USB-SATA bridges, so TRAN marks a drive USB too, and both
//!   RM and TRAN inherit from the parent device through PKNAME.
//! - One place per mount target, deduplicated, in probe order.
//! - `lsblk --pairs` leaves spaces literal inside quoted values, so a
//!   mountpoint containing spaces arrives as several segments. A segment
//!   that does not start with `/` continues the previous path.

use super::model::{Place, PlaceIcon, PlaceTarget};
use crate::fs::location::Location;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The outcome of one device probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceProbe {
    /// The probe succeeded. An empty list means there are no drives.
    Found(Vec<Place>),
    /// The probe failed; the previous list stays.
    Failed,
}

/// The pseudo filesystems that never name a user drive.
const PSEUDO_FSTYPES: &[&str] =
    &["squashfs", "tmpfs", "devtmpfs", "proc", "sysfs", "efivarfs", "overlay", "ramfs", "devfs", "cgroup"];

/// Filesystem-less partition types that never become an unmounted place:
/// there is no filesystem to mount, so a row would be a dead end.
const NON_FILESYSTEM_FSTYPES: &[&str] = &["swap", "crypto_LUKS", "LVM2_member", "linux_raid_member"];

/// The system mounts that never appear in the sidebar.
const SYSTEM_MOUNTS: &[&str] = &["/", "/boot", "/boot/efi", "/efi", "/swap"];

/// One parsed `lsblk --pairs` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RawNode {
    name: String,
    path: String,
    rm: bool,
    tran: String,
    label: String,
    fstype: String,
    mountpoints: Vec<String>,
    pkname: String,
}

/// Parse `lsblk -P -o NAME,PATH,RM,TRAN,LABEL,FSTYPE,MOUNTPOINTS,PKNAME`
/// output into mounted device places.
#[must_use]
pub fn parse_lsblk_pairs(text: &str) -> Vec<Place> {
    let nodes: Vec<RawNode> = text.lines().filter_map(parse_line).collect();
    let parents: BTreeMap<&str, &RawNode> = nodes.iter().map(|node| (node.name.as_str(), node)).collect();

    let mut places: Vec<Place> = Vec::new();
    for node in &nodes {
        if is_virtual_device(&node.name) {
            continue;
        }
        let (removable, usb) = inherited_flags(node, &parents);
        let icon = if removable || usb { PlaceIcon::Usb } else { PlaceIcon::HardDisk };
        if node.mountpoints.is_empty() {
            // An unmounted partition with a real filesystem is a place that
            // asks for a mount; the mount subsystem does not exist yet.
            if !node.fstype.is_empty()
                && !PSEUDO_FSTYPES.contains(&node.fstype.as_str())
                && !NON_FILESYSTEM_FSTYPES.contains(&node.fstype.as_str())
            {
                let device = if node.path.is_empty() { format!("/dev/{}", node.name) } else { node.path.clone() };
                let label = if node.label.is_empty() { node.name.clone() } else { node.label.clone() };
                places.push(Place { label, target: PlaceTarget::Unmounted { device }, icon });
            }
            continue;
        }
        for target in &node.mountpoints {
            if target.starts_with('[') || SYSTEM_MOUNTS.contains(&target.as_str()) {
                continue;
            }
            if target.starts_with("/snap") || target.starts_with("/var/lib/docker") {
                continue;
            }
            if PSEUDO_FSTYPES.contains(&node.fstype.as_str()) {
                continue;
            }
            let wanted = PlaceTarget::Openable(Location::Directory(PathBuf::from(target)));
            if places.iter().any(|place| place.target == wanted) {
                continue;
            }
            let label = if node.label.is_empty() {
                PathBuf::from(target)
                    .file_name()
                    .map_or_else(|| node.name.clone(), |name| name.to_string_lossy().into_owned())
            } else {
                node.label.clone()
            };
            places.push(Place { label, target: wanted, icon });
        }
    }
    places
}

/// Whether one device name is a virtual block device that never owns a place.
fn is_virtual_device(name: &str) -> bool {
    name.starts_with("loop") || name.starts_with("zram") || name.starts_with("ram")
}

/// The effective removable and USB flags, inherited through PKNAME.
fn inherited_flags(node: &RawNode, parents: &BTreeMap<&str, &RawNode>) -> (bool, bool) {
    let mut removable = node.rm;
    let mut usb = node.tran.eq_ignore_ascii_case("usb");
    let mut current = node.pkname.as_str();
    // Bounded walk: a malformed PKNAME cycle cannot loop forever.
    for _ in 0..8 {
        if current.is_empty() {
            break;
        }
        let Some(parent) = parents.get(current) else {
            break;
        };
        removable = removable || parent.rm;
        usb = usb || parent.tran.eq_ignore_ascii_case("usb");
        current = parent.pkname.as_str();
    }
    (removable, usb)
}

/// Parse one pairs line into a raw node, skipping malformed lines.
fn parse_line(line: &str) -> Option<RawNode> {
    let fields = parse_pairs(line)?;
    let mut node = RawNode::default();
    for (key, value) in fields {
        match key.as_str() {
            "NAME" => node.name = value,
            "PATH" => node.path = value,
            "RM" => node.rm = value == "1",
            "TRAN" => node.tran = value,
            "LABEL" => node.label = value,
            "FSTYPE" => node.fstype = value,
            "PKNAME" => node.pkname = value,
            "MOUNTPOINTS" => node.mountpoints = split_mountpoints(&value),
            _ => {}
        }
    }
    if node.name.is_empty() { None } else { Some(node) }
}

/// Split one MOUNTPOINTS value, rejoining segments of paths with spaces.
fn split_mountpoints(value: &str) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    for segment in value.split(' ') {
        if segment.is_empty() {
            continue;
        }
        if segment.starts_with('/') || targets.is_empty() {
            targets.push(segment.to_owned());
        } else if let Some(last) = targets.last_mut() {
            last.push(' ');
            last.push_str(segment);
        }
    }
    targets
}

/// Parse `KEY="value"` pairs with lsblk's backslash escapes.
fn parse_pairs(line: &str) -> Option<Vec<(String, String)>> {
    let mut fields = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.peek() == Some(&' ') {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut key = String::new();
        for character in chars.by_ref() {
            if character == '=' {
                break;
            }
            key.push(character);
        }
        if chars.next() != Some('"') {
            return None;
        }
        let mut value = String::new();
        let mut closed = false;
        while let Some(character) = chars.next() {
            match character {
                '\\' => value.push(chars.next()?),
                '"' => {
                    closed = true;
                    break;
                }
                other => value.push(other),
            }
        }
        if !closed {
            return None;
        }
        fields.push((key, value));
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::{DeviceProbe, parse_lsblk_pairs};
    use crate::fs::location::Location;
    use crate::places::model::{PlaceIcon, PlaceTarget};
    use std::path::PathBuf;

    fn mounted(target: &str) -> PlaceTarget {
        PlaceTarget::Openable(Location::Directory(PathBuf::from(target)))
    }

    const SAMPLE: &str = concat!(
        "NAME=\"sda\" PATH=\"/dev/sda\" RM=\"0\" TRAN=\"sata\" LABEL=\"\" FSTYPE=\"\" MOUNTPOINTS=\"\" PKNAME=\"\"\n",
        "NAME=\"sda1\" PATH=\"/dev/sda1\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"vfat\" MOUNTPOINTS=\"/boot\" PKNAME=\"sda\"\n",
        "NAME=\"sda2\" PATH=\"/dev/sda2\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"ext4\" MOUNTPOINTS=\"/\" PKNAME=\"sda\"\n",
        "NAME=\"sdb\" PATH=\"/dev/sdb\" RM=\"0\" TRAN=\"usb\" LABEL=\"\" FSTYPE=\"\" MOUNTPOINTS=\"\" PKNAME=\"\"\n",
        "NAME=\"sdb1\" PATH=\"/dev/sdb1\" RM=\"0\" TRAN=\"\" LABEL=\"My Stick\" FSTYPE=\"exfat\" MOUNTPOINTS=\"/media/test/My Stick\" PKNAME=\"sdb\"\n",
        "NAME=\"sdc\" PATH=\"/dev/sdc\" RM=\"1\" TRAN=\"\" LABEL=\"\" FSTYPE=\"\" MOUNTPOINTS=\"\" PKNAME=\"\"\n",
        "NAME=\"sdc1\" PATH=\"/dev/sdc1\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"ext4\" MOUNTPOINTS=\"/mnt/card /mnt/second\" PKNAME=\"sdc\"\n",
        "NAME=\"sdd1\" PATH=\"/dev/sdd1\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"ext4\" MOUNTPOINTS=\"/snap/core/x /var/lib/docker/a /mnt/ok\" PKNAME=\"sdd\"\n",
        "NAME=\"sde1\" PATH=\"/dev/sde1\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"squashfs\" MOUNTPOINTS=\"/mnt/squash\" PKNAME=\"sde\"\n",
        "NAME=\"sdf1\" PATH=\"/dev/sdf1\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"ntfs\" MOUNTPOINTS=\"\" PKNAME=\"sdf\"\n",
        "NAME=\"zram0\" PATH=\"/dev/zram0\" RM=\"0\" TRAN=\"\" LABEL=\"zram0\" FSTYPE=\"swap\" MOUNTPOINTS=\"[SWAP]\" PKNAME=\"\"\n",
        "NAME=\"loop0\" PATH=\"/dev/loop0\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"squashfs\" MOUNTPOINTS=\"/mnt/loop\" PKNAME=\"\"\n",
    );

    #[test]
    fn mounted_drives_become_places_and_system_mounts_stay_out() {
        let places = parse_lsblk_pairs(SAMPLE);
        let targets: Vec<_> = places.iter().map(|place| place.target.identity()).collect();
        assert_eq!(targets, ["/media/test/My Stick", "/mnt/card", "/mnt/second", "/mnt/ok", "unmounted:/dev/sdf1"]);
    }

    #[test]
    fn usb_transport_inherits_through_pkname_and_marks_the_icon() {
        let places = parse_lsblk_pairs(SAMPLE);
        assert_eq!(places[0].icon, PlaceIcon::Usb, "the USB-SATA bridge lies about RM, TRAN does not");
        assert_eq!(places[0].label, "My Stick");
        assert_eq!(places[1].icon, PlaceIcon::Usb, "RM inherits from the removable disk");
        assert_eq!(places[3].icon, PlaceIcon::HardDisk);
        assert_eq!(places[4].target, PlaceTarget::Unmounted { device: "/dev/sdf1".to_owned() });
        assert_eq!(places[4].label, "sdf1", "an unmounted row falls back to the device name");
    }

    #[test]
    fn a_label_falls_back_to_the_mountpoint_basename() {
        let places = parse_lsblk_pairs(SAMPLE);
        assert_eq!(places[1].label, "card");
        assert_eq!(places[2].label, "second");
    }

    #[test]
    fn spaces_inside_a_mountpoint_rejoin_into_one_path() {
        let places = parse_lsblk_pairs(SAMPLE);
        assert_eq!(places[0].target, mounted("/media/test/My Stick"));
    }

    #[test]
    fn escaped_quotes_and_backslashes_survive_a_label() {
        let line = "NAME=\"sdg1\" PATH=\"/dev/sdg1\" RM=\"0\" TRAN=\"\" LABEL=\"say \\\"hi\\\" \\\\ ok\" FSTYPE=\"ext4\" MOUNTPOINTS=\"/mnt/x\" PKNAME=\"sdg\"\n";
        let places = parse_lsblk_pairs(line);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "say \"hi\" \\ ok");
    }

    #[test]
    fn malformed_lines_are_skipped_without_losing_good_rows() {
        let text = format!("NAME=\"broken\" RM=\n{SAMPLE}");
        let places = parse_lsblk_pairs(&text);
        assert_eq!(places.len(), 5, "the broken line is skipped, the rest survive");
    }

    #[test]
    fn an_empty_probe_is_a_list_not_a_failure() {
        let places = parse_lsblk_pairs("");
        assert_eq!(places, Vec::new());
        let outcome = DeviceProbe::Found(places);
        assert_ne!(outcome, DeviceProbe::Failed);
    }

    #[test]
    fn an_unmounted_usb_partition_keeps_the_usb_icon() {
        let line = concat!(
            "NAME=\"sdi\" PATH=\"/dev/sdi\" RM=\"0\" TRAN=\"usb\" LABEL=\"\" FSTYPE=\"\" MOUNTPOINTS=\"\" PKNAME=\"\"\n",
            "NAME=\"sdi1\" PATH=\"/dev/sdi1\" RM=\"0\" TRAN=\"\" LABEL=\"Backup\" FSTYPE=\"ntfs\" MOUNTPOINTS=\"\" PKNAME=\"sdi\"\n",
        );
        let places = parse_lsblk_pairs(line);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Backup");
        assert_eq!(places[0].icon, PlaceIcon::Usb);
        assert_eq!(places[0].target, PlaceTarget::Unmounted { device: "/dev/sdi1".to_owned() });
    }

    #[test]
    fn swap_and_luks_partitions_never_become_places() {
        let line = concat!(
            "NAME=\"sdh1\" PATH=\"/dev/sdh1\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"swap\" MOUNTPOINTS=\"\" PKNAME=\"sdh\"\n",
            "NAME=\"sdh2\" PATH=\"/dev/sdh2\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"crypto_LUKS\" MOUNTPOINTS=\"\" PKNAME=\"sdh\"\n",
            "NAME=\"sdh3\" PATH=\"/dev/sdh3\" RM=\"0\" TRAN=\"\" LABEL=\"Data\" FSTYPE=\"ext4\" MOUNTPOINTS=\"\" PKNAME=\"sdh\"\n",
        );
        let places = parse_lsblk_pairs(line);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Data");
    }

    #[test]
    fn duplicate_targets_appear_once() {
        let line = concat!(
            "NAME=\"sdh1\" PATH=\"/dev/sdh1\" RM=\"0\" TRAN=\"\" LABEL=\"one\" FSTYPE=\"ext4\" MOUNTPOINTS=\"/mnt/dup\" PKNAME=\"sdh\"\n",
            "NAME=\"sdh2\" PATH=\"/dev/sdh2\" RM=\"0\" TRAN=\"\" LABEL=\"two\" FSTYPE=\"ext4\" MOUNTPOINTS=\"/mnt/dup\" PKNAME=\"sdh\"\n",
        );
        let places = parse_lsblk_pairs(line);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "one");
    }
}
