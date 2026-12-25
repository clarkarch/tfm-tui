// Throwaway diagnostic: cost of the in-process replacement for `lsblk --pairs`.
// Build and run with:
//   rustc -O .scripts/lsblk-sysfs-probe.rs -o /tmp/lsblk-sysfs-probe && /tmp/lsblk-sysfs-probe

use std::collections::HashMap;
use std::fs;
use std::time::Instant;

fn main() {
    let mut total = 0_u128;
    let mut best = u128::MAX;
    let mut worst = 0_u128;
    let mut rows = 0;
    for _ in 0..20 {
        let started = Instant::now();
        rows = probe();
        let micros = started.elapsed().as_micros();
        best = best.min(micros);
        worst = worst.max(micros);
        total += micros;
    }
    println!("rows: {rows}");
    println!("best: {best} us, avg: {} us, worst: {worst} us", total / 20);
}

fn probe() -> usize {
    let mut mounts: HashMap<u64, String> = HashMap::new();
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    for line in mountinfo.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let (Some(major), Some(minor), Some(point)) = (fields.get(2), fields.get(3), fields.get(4)) else {
            continue;
        };
        if let (Ok(major), Ok(minor)) = (major.parse::<u64>(), minor.parse::<u64>()) {
            mounts.insert((major << 8) | minor, (*point).to_owned());
        }
    }

    let mut count = 0;
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return 0;
    };
    for entry in entries.flatten() {
        count += 1;
        let base = entry.path();
        let dev = fs::read_to_string(base.join("dev")).unwrap_or_default();
        let dev = dev.trim().to_owned();
        if mounts.contains_key(&dev_key(&dev)) {
            count += 0;
        }
        let _removable = fs::read_to_string(base.join("removable"));
        let _uevent = fs::read_to_string(base.join("uevent"));
        if let Ok(data) = fs::read_to_string(format!("/run/udev/data/b{dev}")) {
            for line in data.lines() {
                if line.starts_with("E:ID_FS_TYPE=") || line.starts_with("E:ID_FS_LABEL=") {
                    count += 0;
                }
            }
        }
    }
    count
}

fn dev_key(dev: &str) -> u64 {
    let mut parts = dev.split(':');
    let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
        return u64::MAX;
    };
    match (major.parse::<u64>(), minor.parse::<u64>()) {
        (Ok(major), Ok(minor)) => (major << 8) | minor,
        _ => u64::MAX,
    }
}
