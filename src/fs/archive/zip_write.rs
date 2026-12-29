//! Zip entry options: DOS timestamps, Unix kind modes, and ZIP64 size flags.

use super::write::mode_of;

/// The file type bits a zip entry stores in its Unix mode.
const ZIP_FILE_TYPE: u32 = 0o100_000;
const ZIP_DIR_TYPE: u32 = 0o040_000;
const ZIP_LINK_TYPE: u32 = 0o120_000;

/// One zip entry's kind, for the mode and name it stores.
pub(super) enum ZipKind {
    File,
    Directory,
    Symlink,
}

/// Civil date and time from days since the Unix epoch, for a DOS timestamp.
fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u8::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u8::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// The DOS timestamp a zip entry carries, in UTC like the reader's choice.
fn zip_time(metadata: &rustix::fs::Stat) -> zip::DateTime {
    let seconds = metadata.st_mtime;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let in_range = (1980..=2107).contains(&year);
    let (month, day) = if in_range { (month, day) } else { (1, 1) };
    zip::DateTime::from_date_and_time(
        u16::try_from(year.clamp(1980, 2107)).unwrap_or(1980),
        month,
        day,
        u8::try_from(day_seconds / 3_600).unwrap_or(0),
        u8::try_from((day_seconds % 3_600) / 60).unwrap_or(0),
        u8::try_from((day_seconds % 60) / 2 * 2).unwrap_or(0),
    )
    .unwrap_or_default()
}

/// Build one zip entry's options for a raw name and its metadata.
pub(super) fn zip_options<'a>(
    metadata: &rustix::fs::Stat,
    name: &'a [u8],
    kind: &ZipKind,
) -> zip::write::FileOptions<'static, 'a, ()> {
    let file_type = match kind {
        ZipKind::File => ZIP_FILE_TYPE,
        ZipKind::Directory => ZIP_DIR_TYPE,
        ZipKind::Symlink => ZIP_LINK_TYPE,
    };
    let size = metadata.st_size.cast_unsigned();
    let large = size >= zip::ZIP64_BYTES_THR.saturating_sub(1 << 20);
    let compression = match kind {
        ZipKind::File => zip::CompressionMethod::Deflated,
        ZipKind::Directory | ZipKind::Symlink => zip::CompressionMethod::Stored,
    };
    zip::write::SimpleFileOptions::default()
        .compression_method(compression)
        .last_modified_time(zip_time(metadata))
        .system(zip::System::Unix)
        .external_attributes((file_type | mode_of(metadata)) << 16)
        .large_file(large)
        .name(name)
}
