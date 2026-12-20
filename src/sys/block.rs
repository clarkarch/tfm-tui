//! The block-device tree from `/sys/block` and `/run/udev/data`.
//!
//! API: [`BlockDevice`], [`read_block_devices`].
//!
//! ## States
//!
//! A directory under `/sys/block` is a disk when it has a `dev` file. A
//! subdirectory of that disk is a partition when it has a `partition` file.
//! Everything else is metadata and is not a row.
//!
//! ## Invariants
//!
//! - One [`BlockDevice`] row exists per disk and per partition; partitions
//!   follow their disk in the returned list.
//! - A partition inherits its disk's `removable` and USB flags. Only a whole
//!   disk has a `removable` file, and udev already inherits `ID_BUS` down to
//!   each partition.
//! - `removable` is false when the file is missing. A missing or unreadable
//!   udev record only degrades that one row: `fstype` and `label` stay empty
//!   and USB detection falls back to the sysfs ancestor scan.
//! - A label comes from `ID_FS_LABEL_ENC` when present, because
//!   `ID_FS_LABEL` replaces spaces with `_`. `\xNN` escapes are decoded so a
//!   label keeps the spaces and quotes the volume actually has.
//! - `loop*`, `ram*`, and `zram*` never produce a row.
//! - A missing `/sys/block` is an error, so the caller can keep the previous
//!   device list instead of reading it as "every drive vanished".
//!
//! All reads batch on one directory handle per disk and stay inside
//! [`crate::sys`]; no path is re-resolved per entry.

use crate::sys::dir::{DirEntryName, open_dir, open_dir_at, read_names};
use crate::sys::file::{open_at, open_read, read_to_string_capped};
use crate::sys::stat::stat_at;
use rustix::fd::AsFd;
use rustix::fs::FileType;
use rustix::io::Errno;
use std::path::Path;

/// Cap for `dev`, `removable`, `partition`, and `dm/name`.
const SMALL_READ_MAX: usize = 4 * 1024;

/// Cap for one udev record.
const UDEV_READ_MAX: usize = 64 * 1024;

/// How many parents the USB ancestor fallback may walk.
const USB_WALK_MAX: usize = 8;

/// One disk or partition row from sysfs.
///
/// `removable` and `usb` are independent kernel facts, not a phase of one
/// state machine, so the row keeps both plain flags.
#[allow(clippy::struct_excessive_bools, reason = "two independent kernel facts, not parallel state")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDevice {
    /// The sysfs name, like `sda1` or `dm-0`.
    pub name: String,
    /// The parent disk's sysfs name; the disk's own name for a whole disk.
    pub disk: String,
    /// The device path, like `/dev/sda1` or `/dev/mapper/vg-data`.
    pub device: String,
    /// The device major number.
    pub major: u32,
    /// The device minor number.
    pub minor: u32,
    /// The parent disk's `removable` flag.
    pub removable: bool,
    /// Whether udev (or the sysfs ancestor scan) reports a USB bus.
    pub usb: bool,
    /// The filesystem type from udev, empty when there is no record.
    pub fstype: String,
    /// The filesystem label, with `\xNN` escapes decoded.
    pub label: String,
}

/// Reads every disk and partition below `sys_block`.
///
/// `udev_data` is the `/run/udev/data` directory used for the optional
/// filesystem, label, bus, and device-mapper evidence.
///
/// # Errors
///
/// The error of opening or listing `sys_block`. A missing root is
/// [`Errno::NOENT`], which the caller reports as a failed probe. A device that
/// disappears between listing and reading is skipped; a missing or unreadable
/// udev record only leaves that row's optional fields empty.
pub fn read_block_devices(sys_block: &Path, udev_data: &Path) -> Result<Vec<BlockDevice>, Errno> {
    let root = open_dir(sys_block)?;
    let mut buffer = Vec::new();
    let mut entries: Vec<DirEntryName> = Vec::new();
    read_names(&root, &mut buffer, &mut entries)?;

    let mut devices: Vec<BlockDevice> = Vec::new();
    for disk_name in sorted_names(&entries) {
        if is_virtual(&disk_name) {
            continue;
        }
        let Ok(disk_fd) = open_dir_at(&root, Path::new(&disk_name)) else {
            continue;
        };
        let Some(dev) = read_value_at(&disk_fd, "dev") else {
            continue;
        };
        let Some((major, minor)) = parse_dev(&dev) else {
            continue;
        };
        let record = read_record(udev_data, major, minor);
        let removable = read_value_at(&disk_fd, "removable").is_some_and(|value| value == "1");
        let usb = match &record {
            Some(record) => record.bus_usb,
            None => usb_ancestor(sys_block, &disk_name),
        };
        let mapped_name = read_value_at(&disk_fd, "dm/name");
        let device = device_path(record.as_ref(), mapped_name.as_deref(), &disk_name);
        let disk = BlockDevice {
            name: disk_name.clone(),
            disk: disk_name,
            device,
            major,
            minor,
            removable,
            usb,
            fstype: record.as_ref().map_or_else(String::new, |record| record.fstype.clone()),
            label: record.as_ref().map_or_else(String::new, UdevRecord::label),
        };
        push_disk(&disk_fd, disk, udev_data, &mut devices);
    }
    Ok(devices)
}

/// Appends one disk row and whatever partitions its listing yields.
///
/// A partition listing failure drops only the partitions, never the disk row.
fn push_disk(disk_fd: &rustix::fd::OwnedFd, disk: BlockDevice, udev_data: &Path, devices: &mut Vec<BlockDevice>) {
    let mut partitions = Vec::new();
    let _ = push_partitions(disk_fd, &disk, udev_data, &mut partitions);
    devices.push(disk);
    devices.extend(partitions);
}

/// Appends every partition of `disk`, inheriting its removable and USB flags.
///
/// # Errors
///
/// The error of listing the disk directory.
fn push_partitions(
    disk_fd: &rustix::fd::OwnedFd,
    disk: &BlockDevice,
    udev_data: &Path,
    out: &mut Vec<BlockDevice>,
) -> Result<(), Errno> {
    let mut buffer = Vec::new();
    let mut entries: Vec<DirEntryName> = Vec::new();
    read_names(disk_fd, &mut buffer, &mut entries)?;
    // A disk directory is mostly regular metadata files (`dev`, `queue`,
    // `size`). Skip the ones the dirent already types, and keep the unknown
    // case falling back to the open attempt.
    entries.retain(|entry| entry.file_type().is_dir() || entry.file_type() == FileType::Unknown);
    for name in sorted_names(&entries) {
        let Ok(partition_fd) = open_dir_at(disk_fd, Path::new(&name)) else {
            continue;
        };
        if stat_at(&partition_fd, Path::new("partition")).is_err() {
            continue;
        }
        let Some(dev) = read_value_at(&partition_fd, "dev") else {
            continue;
        };
        let Some((major, minor)) = parse_dev(&dev) else {
            continue;
        };
        let record = read_record(udev_data, major, minor);
        out.push(BlockDevice {
            name: name.clone(),
            disk: disk.name.clone(),
            device: device_path(record.as_ref(), None, &name),
            major,
            minor,
            removable: disk.removable,
            usb: disk.usb || record.as_ref().is_some_and(|record| record.bus_usb),
            fstype: record.as_ref().map_or_else(String::new, |record| record.fstype.clone()),
            label: record.as_ref().map_or_else(String::new, UdevRecord::label),
        });
    }
    // Partition minors increase with the partition number, so this keeps
    // sda2 before sda10 where a name sort would not.
    out.sort_by_key(|device| (device.major, device.minor));
    Ok(())
}

/// The sorted UTF-8 names of one directory listing.
fn sorted_names(entries: &[DirEntryName]) -> Vec<String> {
    let mut names: Vec<String> =
        entries.iter().filter_map(|entry| entry.name().to_str().ok().map(str::to_owned)).collect();
    names.sort();
    names
}

/// The filesystem evidence of one udev record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct UdevRecord {
    fstype: String,
    label: String,
    label_enc: String,
    bus_usb: bool,
    devname: String,
    dm_name: String,
}

impl UdevRecord {
    /// Extracts the `E:` fields this reader needs.
    fn parse(text: &str) -> Self {
        let mut record = Self::default();
        for line in text.lines() {
            let Some(field) = line.strip_prefix("E:") else {
                continue;
            };
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "ID_FS_TYPE" => value.clone_into(&mut record.fstype),
                "ID_FS_LABEL" => value.clone_into(&mut record.label),
                "ID_FS_LABEL_ENC" => record.label_enc = decode_label(value),
                "ID_BUS" => record.bus_usb = value == "usb",
                "DEVNAME" => value.clone_into(&mut record.devname),
                "DM_NAME" => value.clone_into(&mut record.dm_name),
                _ => {}
            }
        }
        record
    }

    /// The best label: the faithful ENC form, then the sanitized fallback.
    fn label(&self) -> String {
        if self.label_enc.is_empty() { self.label.clone() } else { self.label_enc.clone() }
    }
}

/// The device path from the udev record, then a local `dm/name`, then the name.
fn device_path(record: Option<&UdevRecord>, mapped_name: Option<&str>, name: &str) -> String {
    if let Some(mapped) = record.map(|record| record.dm_name.as_str()).filter(|value| !value.is_empty()) {
        return format!("/dev/mapper/{mapped}");
    }
    if let Some(devname) = record.map(|record| record.devname.as_str()).filter(|value| !value.is_empty()) {
        return format!("/dev/{devname}");
    }
    if let Some(mapped) = mapped_name.filter(|value| !value.is_empty()) {
        return format!("/dev/mapper/{mapped}");
    }
    format!("/dev/{name}")
}

/// Reads one optional 4 KiB value below an open directory.
fn read_value_at<Fd: AsFd>(dirfd: &Fd, name: &str) -> Option<String> {
    let fd = open_at(dirfd, Path::new(name)).ok()?;
    let text = read_to_string_capped(&fd, SMALL_READ_MAX).ok()?;
    Some(text.text.trim().to_owned())
}

/// Reads one optional udev record for a device number pair.
fn read_record(udev_data: &Path, major: u32, minor: u32) -> Option<UdevRecord> {
    let path = udev_data.join(format!("b{major}:{minor}"));
    let fd = open_read(&path).ok()?;
    let text = read_to_string_capped(&fd, UDEV_READ_MAX).ok()?;
    Some(UdevRecord::parse(&text.text))
}

/// Parses one `dev` file into its number pair.
fn parse_dev(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once(':')?;
    Some((major.trim().parse().ok()?, minor.trim().parse().ok()?))
}

/// Whether a sysfs name is a virtual block device that never owns a place.
fn is_virtual(name: &str) -> bool {
    name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram")
}

/// Whether an ancestor of the disk's `device` link has a `usb` subsystem.
///
/// The link is resolved before walking, because `/sys/block/<disk>` is itself
/// a symlink and a textual `..` would land on the wrong node.
fn usb_ancestor(sys_block: &Path, disk: &str) -> bool {
    let Ok(mut current) = crate::sys::path::canonicalize(&sys_block.join(disk).join("device")) else {
        return false;
    };
    for _ in 0..USB_WALK_MAX {
        if let Ok(target) = crate::sys::path::canonicalize(&current.join("subsystem"))
            && target.file_name().is_some_and(|name| name == "usb")
        {
            return true;
        }
        let Some(parent) = current.parent() else {
            return false;
        };
        current = parent.to_path_buf();
    }
    false
}

/// Decodes udev's `\xNN` escapes into the bytes they name.
fn decode_label(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\'
            && bytes.get(index + 1) == Some(&b'x')
            && let (Some(high), Some(low)) =
                (bytes.get(index + 2).copied().and_then(hex_value), bytes.get(index + 3).copied().and_then(hex_value))
        {
            out.push(high << 4 | low);
            index += 4;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The value of one ASCII hex digit.
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{BlockDevice, push_disk, read_block_devices};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-sys-block-{}-{id}", std::process::id()));
            std::fs::create_dir_all(root.join("sys/block")).expect("the sysfs root should be created");
            std::fs::create_dir_all(root.join("udev")).expect("the udev root should be created");
            Self { root }
        }

        fn sys_block(&self) -> PathBuf {
            self.root.join("sys/block")
        }

        fn udev_data(&self) -> PathBuf {
            self.root.join("udev")
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("the fixture parent should be created");
            }
            std::fs::write(path, text).expect("the fixture file should be written");
        }

        fn disk(&self, name: &str, dev: &str, removable: &str) {
            self.write(&format!("sys/block/{name}/dev"), dev);
            self.write(&format!("sys/block/{name}/removable"), removable);
        }

        fn partition(&self, disk: &str, name: &str, dev: &str, number: &str) {
            self.write(&format!("sys/block/{disk}/{name}/dev"), dev);
            self.write(&format!("sys/block/{disk}/{name}/partition"), number);
        }

        fn record(&self, dev: &str, fields: &str) {
            self.write(&format!("udev/b{dev}"), fields);
        }

        fn read(&self) -> Vec<BlockDevice> {
            read_block_devices(&self.sys_block(), &self.udev_data()).expect("the fixture tree should read")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn named<'a>(devices: &'a [BlockDevice], name: &str) -> &'a BlockDevice {
        devices.iter().find(|device| device.name == name).expect("the fixture row should exist")
    }

    #[test]
    fn a_disk_with_two_partitions_yields_three_rows() {
        let fixture = Fixture::new();
        fixture.disk("sda", "8:0\n", "0\n");
        fixture.partition("sda", "sda1", "8:1\n", "1\n");
        fixture.partition("sda", "sda2", "8:2\n", "2\n");

        let devices = fixture.read();
        let names: Vec<_> = devices.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["sda", "sda1", "sda2"], "the disk row precedes its partitions");
        let disk = named(&devices, "sda");
        assert_eq!(disk.disk, "sda");
        assert_eq!((disk.major, disk.minor), (8, 0));
        assert_eq!(disk.device, "/dev/sda");
        let first = named(&devices, "sda1");
        assert_eq!(first.disk, "sda");
        assert_eq!((first.major, first.minor), (8, 1));
        assert_eq!(first.device, "/dev/sda1");
        assert_eq!(named(&devices, "sda2").minor, 2);
    }

    #[test]
    fn partitions_sort_by_their_device_number_not_their_name() {
        let fixture = Fixture::new();
        fixture.disk("sda", "8:0\n", "0\n");
        fixture.partition("sda", "sda1", "8:1\n", "1\n");
        fixture.partition("sda", "sda2", "8:2\n", "2\n");
        fixture.partition("sda", "sda10", "8:10\n", "10\n");

        let devices = fixture.read();
        let names: Vec<_> = devices.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["sda", "sda1", "sda2", "sda10"]);
    }

    #[test]
    fn a_partition_inherits_the_disk_removable_flag() {
        let fixture = Fixture::new();
        fixture.disk("sdb", "8:16\n", "1\n");
        fixture.partition("sdb", "sdb1", "8:17\n", "1\n");

        let devices = fixture.read();
        assert!(named(&devices, "sdb").removable);
        assert!(named(&devices, "sdb1").removable, "partitions have no removable file of their own");
    }

    #[test]
    fn a_dm_node_uses_its_mapper_path() {
        let fixture = Fixture::new();
        fixture.disk("dm-0", "253:0\n", "0\n");
        fixture.write("sys/block/dm-0/dm/name", "vg-data\n");
        fixture.record("253:0", "E:DM_NAME=vg-data\nE:DEVNAME=dm-0\nE:ID_FS_TYPE=ext4\n");

        let devices = fixture.read();
        let node = named(&devices, "dm-0");
        assert_eq!(node.device, "/dev/mapper/vg-data");
        assert_eq!(node.disk, "dm-0");
        assert_eq!(node.fstype, "ext4");
    }

    #[test]
    fn a_mapper_name_file_is_the_fallback_without_udev() {
        let fixture = Fixture::new();
        fixture.disk("dm-1", "253:1\n", "0\n");
        fixture.write("sys/block/dm-1/dm/name", "vg-data\n");

        let devices = fixture.read();
        assert_eq!(named(&devices, "dm-1").device, "/dev/mapper/vg-data");
    }

    #[test]
    fn a_usb_bus_record_marks_the_disk_and_its_partitions() {
        let fixture = Fixture::new();
        fixture.disk("sdc", "8:32\n", "0\n");
        fixture.partition("sdc", "sdc1", "8:33\n", "1\n");
        fixture.record("8:32", "E:ID_BUS=usb\n");
        fixture.record("8:33", "E:ID_BUS=usb\nE:ID_FS_TYPE=exfat\n");

        let devices = fixture.read();
        assert!(named(&devices, "sdc").usb, "the USB-SATA bridge lies about RM, the bus does not");
        assert!(named(&devices, "sdc1").usb);
    }

    #[test]
    fn a_missing_record_falls_back_to_the_usb_ancestor() {
        let fixture = Fixture::new();
        fixture.disk("sdd", "8:48\n", "0\n");
        let interface = fixture.root.join("devices/usb1/1-1/1-1:1.0");
        std::fs::create_dir_all(&interface).expect("the interface directory should be created");
        std::fs::create_dir_all(fixture.root.join("bus/usb")).expect("the usb bus directory should be created");
        std::os::unix::fs::symlink(fixture.root.join("bus/usb"), interface.join("subsystem"))
            .expect("the subsystem link should be created");
        std::os::unix::fs::symlink(&interface, fixture.sys_block().join("sdd/device"))
            .expect("the device link should be created");

        let devices = fixture.read();
        assert!(named(&devices, "sdd").usb, "an ancestor subsystem marks the disk USB");
    }

    #[test]
    fn label_escapes_decode_and_the_plain_label_is_only_the_fallback() {
        let fixture = Fixture::new();
        fixture.disk("sde", "8:64\n", "0\n");
        fixture.partition("sde", "sde1", "8:65\n", "1\n");
        fixture.partition("sde", "sde2", "8:66\n", "2\n");
        fixture.record("8:65", "E:ID_FS_TYPE=ntfs\nE:ID_FS_LABEL=Windows_10\nE:ID_FS_LABEL_ENC=Windows\\x2010\n");
        fixture.record("8:66", "E:ID_FS_TYPE=ext4\nE:ID_FS_LABEL=Money_Box\n");

        let devices = fixture.read();
        assert_eq!(named(&devices, "sde1").label, "Windows 10");
        assert_eq!(named(&devices, "sde2").label, "Money_Box", "the sanitized label is the fallback");
    }

    #[test]
    fn an_empty_or_quoted_label_survives() {
        let fixture = Fixture::new();
        fixture.disk("sdf", "8:80\n", "0\n");
        fixture.partition("sdf", "sdf1", "8:81\n", "1\n");
        fixture.record("8:81", "E:ID_FS_TYPE=ext4\nE:ID_FS_LABEL_ENC=say\\x20\\x22hi\\x22\n");

        let devices = fixture.read();
        assert_eq!(named(&devices, "sdf1").label, "say \"hi\"");
        assert_eq!(named(&devices, "sdf").label, "", "a disk without a record has no label");
    }

    #[test]
    fn loop_ram_and_zram_never_produce_a_row() {
        let fixture = Fixture::new();
        fixture.disk("loop0", "7:0\n", "0\n");
        fixture.disk("ram0", "1:0\n", "0\n");
        fixture.disk("zram0", "252:0\n", "0\n");
        fixture.disk("sda", "8:0\n", "0\n");

        let devices = fixture.read();
        let names: Vec<_> = devices.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["sda"]);
    }

    #[test]
    fn a_missing_root_is_an_error_not_an_empty_list() {
        let fixture = Fixture::new();
        let missing = fixture.root.join("no-such-block");
        assert_eq!(
            read_block_devices(&missing, &fixture.udev_data()).expect_err("the root is missing"),
            rustix::io::Errno::NOENT
        );
    }

    #[test]
    fn an_entry_without_a_dev_file_is_not_a_disk() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.sys_block().join("notes")).expect("the plain directory should be created");
        fixture.disk("sda", "8:0\n", "0\n");

        let devices = fixture.read();
        let names: Vec<_> = devices.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["sda"]);
    }

    #[test]
    fn an_unreadable_disk_loses_only_its_partitions() {
        let fixture = Fixture::new();
        fixture.disk("sda", "8:0\n", "0\n");
        fixture.partition("sda", "sda1", "8:1\n", "1\n");
        // An O_PATH handle opens without read permission, so its listing fails
        // even though the disk row is already known.
        let fd = rustix::fs::open(
            fixture.sys_block().join("sda"),
            rustix::fs::OFlags::PATH | rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .expect("the path handle should open");
        let disk = BlockDevice {
            name: "sda".to_owned(),
            disk: "sda".to_owned(),
            device: "/dev/sda".to_owned(),
            major: 8,
            minor: 0,
            removable: false,
            usb: false,
            fstype: String::new(),
            label: String::new(),
        };
        let mut devices = Vec::new();
        push_disk(&fd, disk.clone(), &fixture.udev_data(), &mut devices);
        assert_eq!(devices, [disk], "the disk row survives a partition listing failure");
    }
}
