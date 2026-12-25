//! The device probe model: in-process derivation.
//!
//! [`places_from`] is the shipped derivation: pure filters over the sysfs rows
//! from [`crate::sys::block`] and the already parsed [`MountTable`]. The old
//! `lsblk --pairs` parser is kept only for its tests; `.scripts/device-probe-compare.rs`
//! carries its own copy for the hardware comparison.
//!
//! ## States
//!
//! A probe outcome is [`DeviceProbe::Found`] with a list (possibly empty:
//! the probe succeeded and there are no drives) or [`DeviceProbe::Failed`]
//! (unknown: a missing or unreadable source). A failure keeps the previous
//! device list; it never reads as "every drive vanished".
//!
//! ## Invariants
//!
//! - Only mounted, non-system, non-pseudo filesystems become places.
//! - Removable and USB-attached drives get the USB icon. The kernel RM flag
//!   lies on many USB-SATA bridges, so the udev bus marks a drive USB too,
//!   and both flags inherit through the disk row.
//! - One place per mount target, deduplicated, in probe order.
//! - A mounted row takes its filesystem type from the mount table, so it needs
//!   no udev record; only an unmounted row needs the udev type.
//! - Mount points come from mountinfo, whose escapes are already decoded, so
//!   a path with spaces stays one path.

use super::model::{Place, PlaceIcon, PlaceTarget};
use crate::fs::location::Location;
use crate::sys::block::BlockDevice;
use crate::sys::mounts::MountTable;
use rustix::io::Errno;
#[cfg(test)]
use std::collections::BTreeMap;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

/// The outcome of one device probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceProbe {
    /// The probe succeeded. An empty list means there are no drives.
    Found {
        /// The mounted and unmounted device places.
        places: Vec<Place>,
        /// The root filesystem's available space for `This Device`.
        root_free_space: Option<u64>,
    },
    /// The probe failed; the previous list stays.
    Failed,
}

/// Attach available free space to mounted device places and the root filesystem.
///
/// `lookup` runs once per mounted mount point and once for `/`; a failed query
/// leaves only that value `None` and never fails the probe. Unmounted rows and
/// non-device places stay `None`.
#[must_use]
pub fn attach_free_space<F>(mut places: Vec<Place>, lookup: F) -> (Vec<Place>, Option<u64>)
where
    F: Fn(&Path) -> Result<u64, Errno>,
{
    for place in &mut places {
        if let PlaceTarget::Openable(Location::Directory(path)) = &place.target {
            place.free_space = lookup(path).ok();
        }
    }
    let root_free_space = lookup(Path::new("/")).ok();
    (places, root_free_space)
}

/// The pseudo filesystems that never name a user drive.
const PSEUDO_FSTYPES: &[&str] =
    &["squashfs", "tmpfs", "devtmpfs", "proc", "sysfs", "efivarfs", "overlay", "ramfs", "devfs", "cgroup"];

/// Filesystem-less partition types that never become an unmounted place:
/// there is no filesystem to mount, so a row would be a dead end.
const NON_FILESYSTEM_FSTYPES: &[&str] = &["swap", "crypto_LUKS", "LVM2_member", "linux_raid_member"];

/// The system mounts that never appear in the sidebar.
const SYSTEM_MOUNTS: &[&str] = &["/", "/boot", "/boot/efi", "/efi", "/swap"];

/// Derive the sidebar device places from sysfs rows and the mount table.
///
/// A device with a mount row becomes one place per mount point, using the
/// mountinfo filesystem type. A device with no mount row becomes an unmounted
/// place only when its udev record names a real filesystem. A mount target
/// that is a system, container, or pseudo filesystem is skipped whole.
#[must_use]
pub fn places_from(devices: &[BlockDevice], mounts: &MountTable) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for device in devices {
        if is_virtual_device(&device.name) {
            continue;
        }
        let icon = if device.removable || device.usb { PlaceIcon::Usb } else { PlaceIcon::HardDisk };
        let mut mounted = false;
        for mount in mounts.mounts_of(device.major, device.minor) {
            mounted = true;
            let target = mount.mount_point.to_string_lossy();
            if target.starts_with('[') || SYSTEM_MOUNTS.contains(&target.as_ref()) {
                continue;
            }
            if target.starts_with("/snap") || target.starts_with("/var/lib/docker") {
                continue;
            }
            if PSEUDO_FSTYPES.contains(&mount.filesystem.as_str()) {
                continue;
            }
            let wanted = PlaceTarget::Openable(Location::Directory(mount.mount_point.clone()));
            if places.iter().any(|place| place.target == wanted) {
                continue;
            }
            let label = if device.label.is_empty() {
                mount
                    .mount_point
                    .file_name()
                    .map_or_else(|| device.name.clone(), |name| name.to_string_lossy().into_owned())
            } else {
                device.label.clone()
            };
            places.push(Place { label, target: wanted, icon, free_space: None });
        }
        if mounted {
            continue;
        }
        if !device.fstype.is_empty()
            && !PSEUDO_FSTYPES.contains(&device.fstype.as_str())
            && !NON_FILESYSTEM_FSTYPES.contains(&device.fstype.as_str())
        {
            let label = if device.label.is_empty() { device.name.clone() } else { device.label.clone() };
            places.push(Place {
                label,
                target: PlaceTarget::Unmounted { device: device.device.clone() },
                icon,
                free_space: None,
            });
        }
    }
    places
}

/// One parsed `lsblk --pairs` row.
#[cfg(test)]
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
#[cfg(test)]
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
                places.push(Place { label, target: PlaceTarget::Unmounted { device }, icon, free_space: None });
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
            places.push(Place { label, target: wanted, icon, free_space: None });
        }
    }
    places
}

/// Whether one device name is a virtual block device that never owns a place.
fn is_virtual_device(name: &str) -> bool {
    name.starts_with("loop") || name.starts_with("zram") || name.starts_with("ram")
}

/// The effective removable and USB flags, inherited through PKNAME.
#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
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
    use super::{DeviceProbe, parse_lsblk_pairs, places_from};
    use crate::fs::location::Location;
    use crate::places::model::{Place, PlaceIcon, PlaceTarget};
    use crate::sys::block::BlockDevice;
    use crate::sys::mounts::MountTable;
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
        let outcome = DeviceProbe::Found { places, root_free_space: None };
        assert_ne!(outcome, DeviceProbe::Failed);
    }

    #[test]
    fn free_space_attaches_to_mounted_places_and_the_root() {
        let mounted_place = Place {
            label: "Stick".to_owned(),
            target: mounted("/media/stick"),
            icon: PlaceIcon::Usb,
            free_space: None,
        };
        let unmounted_place = Place {
            label: "Windows".to_owned(),
            target: PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            icon: PlaceIcon::HardDisk,
            free_space: None,
        };
        let (places, root) = super::attach_free_space(vec![mounted_place, unmounted_place], |path| {
            if path == std::path::Path::new("/media/stick") {
                Ok(46_413_340_672)
            } else if path == std::path::Path::new("/") {
                Ok(100)
            } else {
                Err(rustix::io::Errno::NOENT)
            }
        });
        assert_eq!(places[0].free_space, Some(46_413_340_672));
        assert_eq!(places[1].free_space, None, "an unmounted row has no free space");
        assert_eq!(root, Some(100));
    }

    #[test]
    fn one_failed_free_space_lookup_leaves_only_that_value_none() {
        let stick = Place {
            label: "Stick".to_owned(),
            target: mounted("/media/stick"),
            icon: PlaceIcon::Usb,
            free_space: None,
        };
        let card = Place {
            label: "Card".to_owned(),
            target: mounted("/mnt/card"),
            icon: PlaceIcon::HardDisk,
            free_space: None,
        };
        let (places, root) = super::attach_free_space(vec![stick, card], |path| {
            if path == std::path::Path::new("/mnt/card") { Err(rustix::io::Errno::IO) } else { Ok(7) }
        });
        assert_eq!(places[0].free_space, Some(7));
        assert_eq!(places[1].free_space, None);
        assert_eq!(root, Some(7));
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

    const MOUNTS: &str = concat!(
        "36 29 8:1 / /media/me/Stick\\040Drive rw - exfat /dev/sdb1 rw\n",
        "37 29 8:2 / /mnt/one rw - ext4 /dev/sdc1 rw\n",
        "38 29 8:2 / /mnt/two rw - ext4 /dev/sdc1 rw\n",
        "39 29 8:3 / /boot rw - vfat /dev/sdd1 rw\n",
        "40 29 8:3 / /snap/core/1 rw - squashfs /dev/sdd2 rw\n",
        "41 29 8:3 / /var/lib/docker/a rw - ext4 /dev/sdd3 rw\n",
        "42 29 8:3 / /mnt/tmpfs rw - tmpfs tmpfs rw\n",
        "43 29 8:3 / /mnt/ok rw - ext4 /dev/sdd4 rw\n",
        "44 29 8:6 / /mnt/removable rw - ext4 /dev/sdf1 rw\n",
        "45 29 8:7 / /mnt/usb rw - ext4 /dev/sdg1 rw\n",
        "46 29 8:8 / /mnt/dup rw - ext4 /dev/sdh1 rw\n",
        "47 29 8:9 / /mnt/dup rw - ext4 /dev/sdi1 rw\n",
        "48 29 8:10 / /mnt/plain rw - ext4 /dev/sdj1 rw\n",
    );

    #[derive(Clone, Copy)]
    enum Attachment {
        Fixed,
        Removable,
        Usb,
    }

    fn row(name: &str, major: u32, minor: u32, attachment: Attachment, fstype: &str, label: &str) -> BlockDevice {
        BlockDevice {
            name: name.to_owned(),
            disk: name.to_owned(),
            device: format!("/dev/{name}"),
            major,
            minor,
            removable: matches!(attachment, Attachment::Removable),
            usb: matches!(attachment, Attachment::Usb),
            fstype: fstype.to_owned(),
            label: label.to_owned(),
        }
    }

    #[test]
    fn a_mounted_row_uses_the_mountinfo_type_and_keeps_the_label_spaces() {
        let devices = [row("sdb1", 8, 1, Attachment::Fixed, "", "My Stick")];
        let places = places_from(&devices, &MountTable::parse(MOUNTS));
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "My Stick");
        assert_eq!(places[0].target, mounted("/media/me/Stick Drive"));
    }

    #[test]
    fn every_mount_row_for_one_device_becomes_a_place() {
        let devices = [row("sdc1", 8, 2, Attachment::Fixed, "", "")];
        let places = places_from(&devices, &MountTable::parse(MOUNTS));
        let targets: Vec<_> = places.iter().map(|place| place.target.identity()).collect();
        assert_eq!(targets, ["/mnt/one", "/mnt/two"]);
        assert_eq!(places[0].label, "one", "a missing label falls back to the mount basename");
        assert_eq!(places[1].label, "two");
    }

    #[test]
    fn a_mounted_device_needs_no_udev_record_but_an_unmounted_one_does() {
        let mounts = MountTable::parse(MOUNTS);
        let mounted_rows = [row("sdc1", 8, 2, Attachment::Fixed, "", "")];
        assert_eq!(places_from(&mounted_rows, &mounts).len(), 2, "mountinfo supplies the filesystem type");

        let recordless = [row("sdq1", 8, 200, Attachment::Fixed, "", "")];
        assert!(places_from(&recordless, &mounts).is_empty(), "no record and no mount means no place");
    }

    #[test]
    fn system_pseudo_and_container_mounts_stay_out() {
        let devices = [row("sdd", 8, 3, Attachment::Fixed, "", "")];
        let places = places_from(&devices, &MountTable::parse(MOUNTS));
        let targets: Vec<_> = places.iter().map(|place| place.target.identity()).collect();
        assert_eq!(targets, ["/mnt/ok"], "root, boot, snap, docker, and tmpfs are all skipped");
    }

    #[test]
    fn an_unmounted_real_filesystem_becomes_an_unmounted_place() {
        let mounts = MountTable::parse(MOUNTS);
        let devices = [
            row("sdk1", 8, 30, Attachment::Fixed, "ext4", "Data"),
            row("sdk2", 8, 31, Attachment::Fixed, "swap", ""),
            row("sdk3", 8, 32, Attachment::Fixed, "crypto_LUKS", ""),
            row("sdk4", 8, 33, Attachment::Fixed, "squashfs", ""),
        ];
        let places = places_from(&devices, &mounts);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Data");
        assert_eq!(places[0].target, PlaceTarget::Unmounted { device: "/dev/sdk1".to_owned() });
    }

    #[test]
    fn removable_and_usb_rows_take_the_usb_icon() {
        let mounts = MountTable::parse(MOUNTS);
        let devices = [
            row("sdf1", 8, 6, Attachment::Removable, "", ""),
            row("sdg1", 8, 7, Attachment::Usb, "", ""),
            row("sdj1", 8, 10, Attachment::Fixed, "", ""),
        ];
        let places = places_from(&devices, &mounts);
        assert_eq!(places[0].icon, PlaceIcon::Usb, "the removable flag marks USB");
        assert_eq!(places[1].icon, PlaceIcon::Usb, "the USB bus marks USB even when RM lies");
        assert_eq!(places[2].icon, PlaceIcon::HardDisk);
    }

    #[test]
    fn duplicate_targets_appear_once_for_the_row_based_derivation() {
        let mounts = MountTable::parse(MOUNTS);
        let devices =
            [row("sdh1", 8, 8, Attachment::Fixed, "", "one"), row("sdi1", 8, 9, Attachment::Fixed, "", "two")];
        let places = places_from(&devices, &mounts);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "one");
    }

    #[test]
    fn virtual_names_never_become_places() {
        let mounts = MountTable::parse(MOUNTS);
        let devices = [
            row("loop0", 7, 0, Attachment::Fixed, "ext4", "loop"),
            row("zram0", 252, 0, Attachment::Fixed, "ext4", "zram"),
            row("ram0", 1, 0, Attachment::Fixed, "ext4", "ram"),
        ];
        assert_eq!(places_from(&devices, &mounts), Vec::new());
    }

    /// A btrfs subvolume mount reports an anonymous device number while its
    /// source still names the real block device.
    const BTRFS_MOUNTS: &str = concat!(
        "574 56 0:73 / /mnt/btrfs rw - btrfs /dev/loop0 rw\n",
        "587 574 0:73 /@home /mnt/btrfs/home rw - btrfs /dev/loop0 rw\n",
    );

    #[test]
    fn btrfs_subvolume_mounts_attribute_by_source_device() {
        let mounts = MountTable::parse(BTRFS_MOUNTS).with_source_devices(|_| Some((7, 0)));
        let devices = [row("sdb1", 7, 0, Attachment::Fixed, "btrfs", "")];

        let places = places_from(&devices, &mounts);
        let targets: Vec<_> = places.iter().map(|place| place.target.identity()).collect();
        assert_eq!(targets, ["/mnt/btrfs", "/mnt/btrfs/home"], "every subvolume mount becomes a place");
        assert!(
            places.iter().all(|place| matches!(place.target, PlaceTarget::Openable(_))),
            "an already-mounted btrfs disk is never listed as unmounted"
        );
    }

    #[test]
    fn an_unattributed_btrfs_mount_without_a_udev_type_yields_nothing() {
        let mounts = MountTable::parse(BTRFS_MOUNTS).with_source_devices(|_| None);
        let devices = [row("sdb1", 7, 0, Attachment::Fixed, "", "")];

        assert_eq!(places_from(&devices, &mounts), Vec::new());
        assert_eq!(mounts.mounts()[0].source_device, None, "the source stayed unattributed");
    }
}
