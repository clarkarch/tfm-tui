//! Linux process memory figures for the debug overlay.
//!
//! The sampler reads `/proc/self/status` once per tick. A failed read does
//! nothing, so the overlay keeps the last figures and hides the row while both
//! values are still zero. Sampling never errors the app.

use crate::sys;
use opentui::prelude::App;

/// Push the current resident and peak RSS to the overlay, in bytes.
pub(super) fn report(app: &App) {
    let Ok(bytes) = sys::proc::read_status_bytes() else {
        return;
    };
    let Ok(status) = std::str::from_utf8(&bytes) else {
        return;
    };
    let Some((resident, peak)) = sample(status) else {
        return;
    };
    app.set_memory_stats(saturate(resident), saturate(peak), 0);
}

/// Parse `VmRSS` and `VmHWM` in bytes from status text.
fn sample(status: &str) -> Option<(u64, u64)> {
    let mut resident = None;
    let mut peak = None;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            resident = parse_kilobytes(rest);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            peak = parse_kilobytes(rest);
        }
    }
    Some((resident?.saturating_mul(1024), peak?.saturating_mul(1024)))
}

fn parse_kilobytes(rest: &str) -> Option<u64> {
    rest.trim().strip_suffix("kB")?.trim().parse().ok()
}

/// The `u32` ABI saturates at 4 GiB instead of wrapping.
fn saturate(bytes: u64) -> u32 {
    u32::try_from(bytes).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::sample;

    #[test]
    fn sample_reads_both_fields_in_bytes() {
        let fixture = "Name:\ttfm\nVmHWM:\t      24576 kB\nVmRSS:\t      12288 kB\nThreads:\t4\n";
        assert_eq!(sample(fixture), Some((12_288 * 1024, 24_576 * 1024)));
    }

    #[test]
    fn sample_needs_both_fields() {
        assert_eq!(sample("VmRSS:\t12288 kB\n"), None);
        assert_eq!(sample("VmHWM:\t24576 kB\n"), None);
        assert_eq!(sample("Name:\ttfm\n"), None);
        assert_eq!(sample("VmRSS:\t12288 MB\nVmHWM:\t24576 kB\n"), None);
    }
}
