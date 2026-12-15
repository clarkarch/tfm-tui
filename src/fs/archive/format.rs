//! Archive format detection by compound suffix first, then by magic header.
//!
//! `src/fs/filetype.rs` keeps its broader icon categories. It classifies icons,
//! not browsability, so it is not the archive-format source.

use std::path::Path;

/// One archive container this build can list in process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// A zip container.
    Zip,
    /// An uncompressed tar.
    Tar,
    /// A gzip-compressed tar.
    TarGz,
    /// A bzip2-compressed tar.
    TarBz2,
    /// An xz-compressed tar.
    TarXz,
    /// A zstd-compressed tar.
    TarZst,
    /// A 7z container.
    SevenZ,
    /// A rar container.
    Rar,
}

/// The magic prefixes, longest first so none shadows another.
const MAGIC: [(&[u8], ArchiveFormat); 8] = [
    (b"\x37\x7a\xbc\xaf\x27\x1c", ArchiveFormat::SevenZ),
    (b"\xfd\x37\x7a\x58\x5a\x00", ArchiveFormat::TarXz),
    (b"\x28\xb5\x2f\xfd", ArchiveFormat::TarZst),
    (b"Rar!\x1a\x07", ArchiveFormat::Rar),
    (b"PK\x03\x04", ArchiveFormat::Zip),
    (b"PK\x05\x06", ArchiveFormat::Zip),
    (b"\x1f\x8b", ArchiveFormat::TarGz),
    (b"BZh", ArchiveFormat::TarBz2),
];

/// Detect one format by its suffix, compound suffixes longest first.
#[must_use]
pub fn detect_by_suffix(path: &Path) -> Option<ArchiveFormat> {
    let name = path.file_name()?.as_encoded_bytes().to_ascii_lowercase();
    let name = String::from_utf8_lossy(&name);
    let table: [(&str, ArchiveFormat); 16] = [
        (".tar.gz", ArchiveFormat::TarGz),
        (".tar.bz2", ArchiveFormat::TarBz2),
        (".tar.xz", ArchiveFormat::TarXz),
        (".tar.zst", ArchiveFormat::TarZst),
        (".tar", ArchiveFormat::Tar),
        (".tgz", ArchiveFormat::TarGz),
        (".tbz2", ArchiveFormat::TarBz2),
        (".tbz", ArchiveFormat::TarBz2),
        (".txz", ArchiveFormat::TarXz),
        (".tzst", ArchiveFormat::TarZst),
        (".zip", ArchiveFormat::Zip),
        (".jar", ArchiveFormat::Zip),
        (".7z", ArchiveFormat::SevenZ),
        (".rar", ArchiveFormat::Rar),
        (".gz", ArchiveFormat::TarGz),
        (".zst", ArchiveFormat::TarZst),
    ];
    table.iter().find(|(suffix, _)| name.ends_with(suffix)).map(|(_, format)| *format)
}

/// Detect one format from a header sniff.
///
/// A bare gzip, bzip2, xz, or zstd stream is not a browsable archive. The
/// reader reports `NotArchive` when the decoded stream is not a tar.
#[must_use]
pub fn detect_by_magic(header: &[u8]) -> Option<ArchiveFormat> {
    for (magic, format) in MAGIC {
        if header.starts_with(magic) {
            return Some(format);
        }
    }
    // A tar is identified by the ustar magic at offset 257.
    if header.get(257..262) == Some(b"ustar") {
        return Some(ArchiveFormat::Tar);
    }
    None
}

/// Whether the suffix names a tar with an exotic filter no chosen codec reads.
///
/// Those fall back to one external lister job per archive.
#[must_use]
pub fn is_exotic_tar(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy().to_ascii_lowercase();
    [".tar.z", ".tar.lz", ".tar.lzma", ".tar.lzo", ".tar.lz4", ".tar.br", ".taz"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::{ArchiveFormat, detect_by_magic, detect_by_suffix, is_exotic_tar};
    use std::path::Path;

    #[test]
    fn compound_suffixes_win_and_case_is_ignored() {
        assert_eq!(detect_by_suffix(Path::new("a.tar.gz")), Some(ArchiveFormat::TarGz));
        assert_eq!(detect_by_suffix(Path::new("a.TAR.GZ")), Some(ArchiveFormat::TarGz));
        assert_eq!(detect_by_suffix(Path::new("a.tar")), Some(ArchiveFormat::Tar));
        assert_eq!(detect_by_suffix(Path::new("a.zip")), Some(ArchiveFormat::Zip));
        assert_eq!(detect_by_suffix(Path::new("a.7z")), Some(ArchiveFormat::SevenZ));
        assert_eq!(detect_by_suffix(Path::new("a.rar")), Some(ArchiveFormat::Rar));
        assert_eq!(detect_by_suffix(Path::new("a.txt")), None);
    }

    #[test]
    fn magic_headers_are_recognized() {
        assert_eq!(detect_by_magic(b"PK\x03\x04rest"), Some(ArchiveFormat::Zip));
        assert_eq!(detect_by_magic(b"\x1f\x8brest"), Some(ArchiveFormat::TarGz));
        assert_eq!(detect_by_magic(b"\x37\x7a\xbc\xaf\x27\x1crest"), Some(ArchiveFormat::SevenZ));
        assert_eq!(detect_by_magic(b"Rar!\x1a\x07\x00"), Some(ArchiveFormat::Rar));
        assert_eq!(detect_by_magic(b"not an archive"), None);
    }

    #[test]
    fn a_tar_header_is_recognized_at_its_magic_offset() {
        let mut header = vec![0_u8; 512];
        header[257..262].copy_from_slice(b"ustar");
        assert_eq!(detect_by_magic(&header), Some(ArchiveFormat::Tar));
    }

    #[test]
    fn exotic_tar_filters_are_named() {
        assert!(is_exotic_tar(Path::new("a.tar.Z")));
        assert!(is_exotic_tar(Path::new("a.tar.lz4")));
        assert!(!is_exotic_tar(Path::new("a.tar.gz")));
    }
}
