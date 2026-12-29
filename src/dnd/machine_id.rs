//! The protocol's machine id: a keyed digest of `/etc/machine-id`.
//!
//! The id is `1:<hex HMAC-SHA256>` with the key `tty-dnd-protocol-machine-id`.
//! It names this machine without revealing the raw id, so a terminal can tell a
//! local drop from a remote one. A missing, empty, or unreadable file yields an
//! empty string, and the caller then leaves the id out of the enable frames.
//!
//! Reads go through [`crate::sys::file`], capped because the id is 32 hex
//! digits and a longer file is not one.

use crate::sys::file::{open_read, read_capped};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::fmt::Write as _;
use std::path::Path;

/// Where the protocol reads the machine id from.
const MACHINE_ID_PATH: &str = "/etc/machine-id";

/// The HMAC key the protocol fixes.
const KEY: &[u8] = b"tty-dnd-protocol-machine-id";

/// Enough for 32 hex digits and whitespace; more means the file is not an id.
const READ_MAX: usize = 128;

/// The machine id for the running machine, or `""`.
#[must_use]
pub fn machine_id() -> String {
    machine_id_at(Path::new(MACHINE_ID_PATH))
}

/// The machine id read from `path`, or `""`.
#[must_use]
pub fn machine_id_at(path: &Path) -> String {
    let Ok(fd) = open_read(path) else {
        return String::new();
    };
    let Ok(read) = read_capped(&fd, READ_MAX) else {
        return String::new();
    };
    let Ok(text) = std::str::from_utf8(&read.bytes) else {
        return String::new();
    };
    let id = text.trim();
    if id.is_empty() {
        return String::new();
    }
    if read.truncated && id.len() != 32 {
        // A file longer than an id is not one, even if its prefix looks like it.
        // Trailing whitespace past the read cap still trims to a 32-digit id.
        return String::new();
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(KEY) else {
        return String::new();
    };
    mac.update(id.as_bytes());
    let digest = mac.finalize().into_bytes();
    let mut out = String::with_capacity(2 + digest.len() * 2);
    out.push_str("1:");
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
#[cfg(test)]
mod tests {
    use super::machine_id_at;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempFile {
        path: PathBuf,
    }

    impl TempFile {
        fn holding(text: &str) -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-machine-id-{}-{id}", std::process::id()));
            std::fs::write(&path, text).expect("the id file should be written");
            Self { path }
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[test]
    fn the_digest_matches_the_protocol_vector() {
        let file = TempFile::holding("0123456789abcdef0123456789abcdef\n");
        assert_eq!(machine_id_at(&file.path), "1:a81b6c3c9d37b0caa4a9c6b7de41059238bc101829db2975223b93d39d663b08");
    }

    #[test]
    fn surrounding_whitespace_is_trimmed() {
        let padded = TempFile::holding("  0123456789abcdef0123456789abcdef  \n");
        assert_eq!(machine_id_at(&padded.path), "1:a81b6c3c9d37b0caa4a9c6b7de41059238bc101829db2975223b93d39d663b08");
    }

    #[test]
    fn a_missing_file_has_no_id() {
        assert_eq!(machine_id_at(Path::new("/nonexistent/tfm-machine-id")), "");
    }

    #[test]
    fn an_empty_file_has_no_id() {
        assert_eq!(machine_id_at(&TempFile::holding("\n").path), "");
    }

    #[test]
    fn a_truncated_file_has_no_id() {
        let long = TempFile::holding(&"a".repeat(200));
        assert_eq!(machine_id_at(&long.path), "", "a file longer than an id is not one");
    }

    #[test]
    fn an_unreadable_file_has_no_id() {
        let directory = std::env::temp_dir();
        assert_eq!(machine_id_at(&directory), "");
    }
    #[test]
    fn crlf_and_tabs_are_trimmed() {
        let file = TempFile::holding("\t 0123456789abcdef0123456789abcdef\r\n");
        assert_eq!(machine_id_at(&file.path), "1:a81b6c3c9d37b0caa4a9c6b7de41059238bc101829db2975223b93d39d663b08");
        assert_eq!(machine_id_at(&TempFile::holding("\r\n\t ").path), "");
    }
    #[test]
    fn trailing_whitespace_past_the_read_cap_still_trims() {
        let long = TempFile::holding(&format!("0123456789abcdef0123456789abcdef{}", " ".repeat(200)));
        assert_eq!(machine_id_at(&long.path), "1:a81b6c3c9d37b0caa4a9c6b7de41059238bc101829db2975223b93d39d663b08");
    }
}
