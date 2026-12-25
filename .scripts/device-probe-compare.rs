#!/usr/bin/env rustc
//! Diagnostic: compare the in-process device probe against `lsblk --pairs`.
//!
//! cargo run --locked --example device-probe-compare
//!
//! The helper is spawned on purpose: a diagnostic may fork, production may not.
//! This harness survives stage 5 of the in-process probe plan, so it parses the
//! `lsblk` rows itself instead of calling the legacy parser.

// The harness is throwaway, so printing and hard failures are expected.
#![allow(clippy::expect_used, clippy::print_stdout, reason = "throwaway comparison harness")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tfm::fs::location::Location;
use tfm::places::model::{Place, PlaceIcon, PlaceTarget};
use tfm::places::places_from;
use tfm::sys::block::{BlockDevice, read_block_devices};
use tfm::sys::mounts::MountTable;

/// The pseudo filesystems that never name a user drive.
const PSEUDO_FSTYPES: &[&str] =
    &["squashfs", "tmpfs", "devtmpfs", "proc", "sysfs", "efivarfs", "overlay", "ramfs", "devfs", "cgroup"];

/// Filesystem-less partition types that never become an unmounted place.
const NON_FILESYSTEM_FSTYPES: &[&str] = &["swap", "crypto_LUKS", "LVM2_member", "linux_raid_member"];

/// The system mounts that never appear in the sidebar.
const SYSTEM_MOUNTS: &[&str] = &["/", "/boot", "/boot/efi", "/efi", "/swap"];

/// One `lsblk --pairs` row.
#[derive(Debug, Default)]
struct RefRow {
    name: String,
    path: String,
    rm: String,
    tran: String,
    label: String,
    fstype: String,
    mountpoints: Vec<String>,
    pkname: String,
}

fn main() {
    let rows = run_lsblk();
    let mounts = MountTable::read().expect("the mount table should read");
    let devices =
        read_block_devices(Path::new("/sys/block"), Path::new("/run/udev/data")).expect("the sysfs tree should read");

    let reference_places = reference_places(&rows);
    let new_places = places_from(&devices, &mounts);

    print_rows("lsblk", &rows);
    print_devices(&devices);
    print_places("lsblk places", &reference_places);
    print_places("in-process places", &new_places);

    let mut differences = diff_rows(&rows, &devices, &mounts);
    differences.extend(diff_places(&reference_places, &new_places));
    if differences.is_empty() {
        println!("diff: empty");
    } else {
        println!("diff: {} difference(s)", differences.len());
        for difference in &differences {
            println!("  {difference}");
        }
        std::process::exit(1);
    }
}

/// Runs the reference helper and returns its parsed rows.
fn run_lsblk() -> Vec<RefRow> {
    let output = std::process::Command::new("lsblk")
        .args(["-P", "-o", "NAME,PATH,RM,TRAN,LABEL,FSTYPE,MOUNTPOINTS,PKNAME"])
        .output()
        .expect("lsblk should run");
    assert!(output.status.success(), "lsblk failed: {:?}", output.status);
    String::from_utf8_lossy(&output.stdout).lines().filter_map(parse_line).collect()
}

/// Parses one `KEY="value"` line with lsblk's backslash escapes.
fn parse_line(line: &str) -> Option<RefRow> {
    let mut row = RefRow::default();
    for (key, value) in parse_pairs(line)? {
        match key.as_str() {
            "NAME" => row.name = decode_value(&value),
            "PATH" => row.path = decode_value(&value),
            "RM" => row.rm = decode_value(&value),
            "TRAN" => row.tran = decode_value(&value),
            "LABEL" => row.label = decode_value(&value),
            "FSTYPE" => row.fstype = decode_value(&value),
            "PKNAME" => row.pkname = decode_value(&value),
            "MOUNTPOINTS" => row.mountpoints = split_mountpoints(&value),
            _ => {}
        }
    }
    if row.name.is_empty() { None } else { Some(row) }
}

/// Parses every `KEY="value"` pair, keeping escapes for the caller to decode.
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
                '\\' => {
                    value.push(character);
                    value.push(chars.next()?);
                }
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

/// Splits one raw MOUNTPOINTS value into decoded mount points.
///
/// util-linux 2.42 separates several mount points with `\x0a`; older versions
/// separate them with literal spaces, where a segment without a leading `/`
/// continues the previous path. Both forms appear here.
fn split_mountpoints(raw: &str) -> Vec<String> {
    if raw.contains("\\x0a") {
        return raw.split("\\x0a").filter(|segment| !segment.is_empty()).map(decode_value).collect();
    }
    let mut targets: Vec<String> = Vec::new();
    for segment in raw.split(' ') {
        if segment.is_empty() {
            continue;
        }
        if segment.starts_with('/') || targets.is_empty() {
            targets.push(decode_value(segment));
        } else if let Some(last) = targets.last_mut() {
            last.push(' ');
            last.push_str(&decode_value(segment));
        }
    }
    targets
}

/// Decodes lsblk's `\xNN` and backslash escapes into text.
fn decode_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\' {
            if bytes.get(index + 1) == Some(&b'x')
                && let (Some(high), Some(low)) = (
                    bytes.get(index + 2).copied().and_then(hex_value),
                    bytes.get(index + 3).copied().and_then(hex_value),
                )
            {
                out.push(high << 4 | low);
                index += 4;
                continue;
            }
            if let Some(&next) = bytes.get(index + 1) {
                out.push(next);
                index += 2;
                continue;
            }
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

/// The effective removable and USB flags, inherited through PKNAME.
fn inherited_flags(row: &RefRow, rows: &BTreeMap<&str, &RefRow>) -> (bool, bool) {
    let mut removable = row.rm == "1";
    let mut usb = row.tran.eq_ignore_ascii_case("usb");
    let mut current = row.pkname.as_str();
    for _ in 0..8 {
        if current.is_empty() {
            break;
        }
        let Some(parent) = rows.get(current) else {
            break;
        };
        removable = removable || parent.rm == "1";
        usb = usb || parent.tran.eq_ignore_ascii_case("usb");
        current = parent.pkname.as_str();
    }
    (removable, usb)
}

/// The old `lsblk` derivation, kept as the independent oracle.
fn reference_places(rows: &[RefRow]) -> Vec<Place> {
    let parents: BTreeMap<&str, &RefRow> = rows.iter().map(|row| (row.name.as_str(), row)).collect();
    let mut places: Vec<Place> = Vec::new();
    for row in rows {
        if is_virtual(&row.name) {
            continue;
        }
        let (removable, usb) = inherited_flags(row, &parents);
        let icon = if removable || usb { PlaceIcon::Usb } else { PlaceIcon::HardDisk };
        if row.mountpoints.is_empty() {
            if !row.fstype.is_empty()
                && !PSEUDO_FSTYPES.contains(&row.fstype.as_str())
                && !NON_FILESYSTEM_FSTYPES.contains(&row.fstype.as_str())
            {
                let device = if row.path.is_empty() { format!("/dev/{}", row.name) } else { row.path.clone() };
                let label = if row.label.is_empty() { row.name.clone() } else { row.label.clone() };
                places.push(Place { label, target: PlaceTarget::Unmounted { device }, icon, free_space: None });
            }
            continue;
        }
        for target in &row.mountpoints {
            if target.starts_with('[') || SYSTEM_MOUNTS.contains(&target.as_str()) {
                continue;
            }
            if target.starts_with("/snap") || target.starts_with("/var/lib/docker") {
                continue;
            }
            if PSEUDO_FSTYPES.contains(&row.fstype.as_str()) {
                continue;
            }
            let wanted = PlaceTarget::Openable(Location::Directory(target.into()));
            if places.iter().any(|place| place.target == wanted) {
                continue;
            }
            let label = if row.label.is_empty() {
                Path::new(target)
                    .file_name()
                    .map_or_else(|| row.name.clone(), |name| name.to_string_lossy().into_owned())
            } else {
                row.label.clone()
            };
            places.push(Place { label, target: wanted, icon, free_space: None });
        }
    }
    places
}

/// Whether one device name is a virtual block device that never owns a place.
fn is_virtual(name: &str) -> bool {
    name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram")
}

/// Prints one lsblk row per line.
fn print_rows(label: &str, rows: &[RefRow]) {
    println!("{label}: {} row(s)", rows.len());
    for row in rows {
        println!(
            "  {} path={} rm={} tran={} label={:?} fstype={} mounts={:?} pkname={}",
            row.name, row.path, row.rm, row.tran, row.label, row.fstype, row.mountpoints, row.pkname
        );
    }
}

/// Prints one in-process device row per line.
fn print_devices(devices: &[BlockDevice]) {
    println!("in-process: {} device row(s)", devices.len());
    for device in devices {
        println!(
            "  {} disk={} device={} {}:{} removable={} usb={} label={:?} fstype={}",
            device.name,
            device.disk,
            device.device,
            device.major,
            device.minor,
            device.removable,
            device.usb,
            device.label,
            device.fstype
        );
    }
}

/// Prints one derived place list.
fn print_places(label: &str, places: &[Place]) {
    println!("{label}: {} place(s)", places.len());
    for place in places {
        println!("  {:?} {:?} {}", place.icon, place.target, place.label);
    }
}

/// Diffs every device field against its lsblk row and mountpoints.
fn diff_rows(rows: &[RefRow], devices: &[BlockDevice], mounts: &MountTable) -> Vec<String> {
    let by_name: BTreeMap<&str, &RefRow> = rows.iter().map(|row| (row.name.as_str(), row)).collect();
    let mut differences = Vec::new();
    for device in devices {
        let Some(row) = by_name.get(device.name.as_str()) else {
            differences.push(format!("in-process only: {}", device.name));
            continue;
        };
        let (removable, usb) = inherited_flags(row, &by_name);
        if device.device != row.path {
            differences.push(field(&device.name, "device", &device.device, &row.path));
        }
        if device.removable != removable {
            differences.push(field(&device.name, "removable", &device.removable, &removable));
        }
        if device.usb != usb {
            differences.push(field(&device.name, "usb", &device.usb, &usb));
        }
        if device.label != row.label {
            differences.push(field(&device.name, "label", &device.label, &row.label));
        }
        if device.fstype != row.fstype {
            differences.push(field(&device.name, "fstype", &device.fstype, &row.fstype));
        }
        let mut expected = row.mountpoints.clone();
        expected.sort();
        let mut actual: Vec<String> = mounts
            .mounts_of(device.major, device.minor)
            .map(|mount| mount.mount_point.to_string_lossy().into_owned())
            .collect();
        actual.sort();
        if actual != expected {
            differences.push(field(&device.name, "mounts", &actual, &expected));
        }
    }
    let ours: BTreeSet<&str> = devices.iter().map(|device| device.name.as_str()).collect();
    for row in rows {
        if !is_virtual(&row.name) && !ours.contains(row.name.as_str()) {
            differences.push(format!("lsblk only: {}", row.name));
        }
    }
    differences
}

/// Diffs the two place lists by target identity, label, and icon.
fn diff_places(reference: &[Place], new: &[Place]) -> Vec<String> {
    let expected: BTreeMap<String, &Place> = reference.iter().map(|place| (place.target.identity(), place)).collect();
    let actual: BTreeMap<String, &Place> = new.iter().map(|place| (place.target.identity(), place)).collect();
    let mut differences = Vec::new();
    for (identity, place) in &actual {
        let Some(wanted) = expected.get(identity) else {
            differences.push(format!("in-process place only: {identity} ({})", place.label));
            continue;
        };
        if place.label != wanted.label {
            differences.push(field(identity, "place label", &place.label, &wanted.label));
        }
        if place.icon != wanted.icon {
            differences.push(field(identity, "place icon", &place.icon, &wanted.icon));
        }
    }
    for (identity, place) in &expected {
        if !actual.contains_key(identity) {
            differences.push(format!("lsblk place only: {identity} ({})", place.label));
        }
    }
    differences
}

/// Formats one field difference.
fn field<T: std::fmt::Debug>(name: &str, field: &str, actual: &T, expected: &T) -> String {
    format!("{name}: {field} in-process={actual:?} lsblk={expected:?}")
}

#[cfg(test)]
mod tests {
    use super::{parse_line, split_mountpoints};

    #[test]
    fn a_multi_mount_value_splits_on_the_encoded_newline() {
        let points = split_mountpoints("/tmp/mnt/home\\x0a/tmp/mnt");
        assert_eq!(points, ["/tmp/mnt/home", "/tmp/mnt"]);
    }

    #[test]
    fn a_space_inside_one_mount_point_is_decoded() {
        assert_eq!(split_mountpoints("/media/My\\x20Stick"), ["/media/My Stick"]);
    }

    #[test]
    fn a_pairs_line_carries_every_mount_point() {
        let line = "NAME=\"loop0\" PATH=\"/dev/loop0\" RM=\"0\" TRAN=\"\" LABEL=\"\" FSTYPE=\"btrfs\" MOUNTPOINTS=\"/tmp/mnt/home\\x0a/tmp/mnt\" PKNAME=\"\"";
        let row = parse_line(line).expect("the line should parse");
        assert_eq!(row.mountpoints, ["/tmp/mnt/home", "/tmp/mnt"]);
        assert_eq!(row.fstype, "btrfs");
    }
}
