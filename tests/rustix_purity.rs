//! Guards the `rustix` syscall boundary in production source.
//!
//! Every `src/**/*.rs` file is scanned with its `#[cfg(test)]` items removed, so
//! fixtures may still use `std::fs` while production code may not. A test-only
//! enum or re-export in the middle of a file must not hide the rest of it. Four
//! documented exceptions stay: the non-Linux canonicalize fallback in
//! `src/sys/path.rs`, the worker spawn in `src/work/mod.rs`, the `File` wrapper
//! in `src/sys/file.rs`, and the last-resort child reaper in
//! `src/shell/runtime/navigation.rs`.

use std::fs;
use std::path::{Path, PathBuf};

/// The allowed `std::fs` and `std::thread` uses, each on one file.
const ALLOWED: [(&str, &str); 4] = [
    ("src/sys/path.rs", "std::fs::canonicalize"),
    ("src/work/mod.rs", "std::thread::Builder"),
    ("src/sys/file.rs", "std::fs::File"),
    // The reaper pool can fail to start, so navigation keeps a plain thread
    // fallback rather than dropping the child.
    ("src/shell/runtime/navigation.rs", "std::thread::spawn"),
];

fn sources(root: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// The `src/sys` replacement a forbidden call should use.
fn replacement(line: &str) -> &'static str {
    if line.contains("canonicalize") {
        "crate::sys::path::canonicalize"
    } else if line.contains("thread::sleep") {
        "crate::sys::time::sleep"
    } else if line.contains("Builder") || line.contains("thread::spawn") {
        "crate::work::WorkPool"
    } else if line.contains("read_dir")
        || line.contains("create_dir")
        || line.contains("remove_dir")
        || line.contains("remove_file")
        || line.contains("rename")
        || line.contains("symlink")
    {
        "the matching crate::sys::dir helper"
    } else if line.contains("metadata") || line.contains("exists") || line.contains("Permissions") {
        "crate::sys::stat"
    } else if line.contains("File") || line.contains("read") {
        "crate::sys::file (open_read, read_capped, open_write_new, write_all)"
    } else if line.contains("write") {
        "crate::sys::file::open_write_new plus write_all"
    } else {
        "the matching crate::sys helper"
    }
}

fn violation(relative: &str, line: &str) -> bool {
    if ALLOWED.iter().any(|(file, needle)| *file == relative && line.contains(needle)) {
        return false;
    }
    line.contains("use std::fs")
        || line.contains("std::fs::")
        || line.contains("std::thread::Builder")
        || line.contains("std::thread::spawn")
        || line.contains("std::thread::sleep")
}

fn ident_byte(byte: Option<&u8>) -> bool {
    byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// End of a `"..."` string whose opening quote is at `start`.
fn quoted_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 1;
    while let Some(byte) = bytes.get(index) {
        match byte {
            b'\\' => index += 2,
            b'"' => return index + 1,
            _ => index += 1,
        }
    }
    bytes.len()
}

/// End of a char literal at `start`, or `None` when this is a lifetime.
fn char_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    if bytes.get(index)? == &b'\\' {
        index += 1;
        match bytes.get(index)? {
            b'u' if bytes.get(index + 1) == Some(&b'{') => {
                index += 2;
                while bytes.get(index).is_some_and(|byte| *byte != b'}') {
                    index += 1;
                }
                index += 1;
            }
            b'x' => index += 3,
            _ => index += 1,
        }
    } else {
        index += 1;
        while bytes.get(index).is_some_and(|byte| (*byte & 0xC0) == 0x80) {
            index += 1;
        }
    }
    (bytes.get(index) == Some(&b'\'')).then_some(index + 1)
}

/// End of a raw string (`r"..."`, `r#"..."#`, `br#"..."#`) at `start`.
fn raw_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start;
    if matches!(bytes.get(index).copied(), Some(b'b' | b'c')) {
        index += 1;
    }
    if bytes.get(index) != Some(&b'r') {
        return None;
    }
    index += 1;
    let mut hashes = 0;
    while bytes.get(index) == Some(&b'#') {
        hashes += 1;
        index += 1;
    }
    if bytes.get(index) != Some(&b'"') {
        return None;
    }
    index += 1;
    while let Some(byte) = bytes.get(index) {
        if *byte == b'"' {
            let mut end = index + 1;
            let mut matched = 0;
            while matched < hashes && bytes.get(end) == Some(&b'#') {
                matched += 1;
                end += 1;
            }
            if matched == hashes {
                return Some(end);
            }
        }
        index += 1;
    }
    Some(bytes.len())
}

/// End of a string, char, or raw-string literal at `start`, or `None`.
fn literal_end(bytes: &[u8], start: usize) -> Option<usize> {
    let byte = *bytes.get(start)?;
    let previous = start.checked_sub(1).and_then(|index| bytes.get(index));
    match byte {
        b'"' => Some(quoted_end(bytes, start)),
        b'\'' => char_end(bytes, start),
        b'b' | b'c' => match bytes.get(start + 1).copied() {
            Some(b'"') => Some(quoted_end(bytes, start + 1)),
            Some(b'\'') if byte == b'b' => char_end(bytes, start + 1),
            Some(b'r') if !ident_byte(previous) => raw_end(bytes, start),
            _ => None,
        },
        b'r' if !ident_byte(previous) => raw_end(bytes, start),
        _ => None,
    }
}

fn blank(out: &mut [u8], start: usize, end: usize) {
    for byte in out.iter_mut().take(end).skip(start) {
        if *byte != b'\n' {
            *byte = b' ';
        }
    }
}

/// Blank comments and literal contents, keeping byte offsets and newlines.
///
/// Braces inside a string, char, or comment must not move the structural scan:
/// a `"{"` in a skipped test item would otherwise extend the skip over the
/// production code after it.
fn mask(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut index = 0;
    while index < bytes.len() {
        match (bytes.get(index), bytes.get(index + 1)) {
            (Some(b'/'), Some(b'/')) => {
                let end =
                    text.get(index..).and_then(|rest| rest.find('\n')).map_or(bytes.len(), |offset| index + offset);
                blank(&mut out, index, end);
                index = end;
            }
            (Some(b'/'), Some(b'*')) => {
                let mut depth = 1;
                let mut end = index + 2;
                while depth > 0 && end < bytes.len() {
                    match (bytes.get(end), bytes.get(end + 1)) {
                        (Some(b'/'), Some(b'*')) => {
                            depth += 1;
                            end += 2;
                        }
                        (Some(b'*'), Some(b'/')) => {
                            depth -= 1;
                            end += 2;
                        }
                        _ => end += 1,
                    }
                }
                blank(&mut out, index, end);
                index = end;
            }
            _ => match literal_end(bytes, index) {
                Some(end) => {
                    blank(&mut out, index, end);
                    index = end;
                }
                None => index += 1,
            },
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a `cfg` predicate is test-only under a conservative reading.
///
/// Only a bare `test` or an `all(...)` that names `test` and holds neither
/// `any(` nor `not(test)` counts. `#[cfg(any(test, feature = "x"))]` also
/// compiles in production, so it stays, matching `scripts/production-tree.py`.
fn is_test_predicate(predicate: &str) -> bool {
    let compact: String = predicate.chars().filter(|c| !c.is_whitespace()).collect();
    if compact == "test" {
        return true;
    }
    let Some(body) = compact.strip_prefix("all(").and_then(|body| body.strip_suffix(')')) else {
        return false;
    };
    if body.contains("not(test)") || body.contains("any(") {
        return false;
    }
    body.split(',').any(|part| part.split('=').next() == Some("test"))
}

/// The remainder of a line that starts with a test-only `cfg` attribute.
///
/// Parsing only the attribute prefix (not the whole line) keeps a one-line
/// item such as `#[cfg(test)] use std::fs;` test-only.
fn test_cfg_prefix(trimmed: &str) -> Option<&str> {
    let rest = trimmed.strip_prefix("#[cfg(").or_else(|| trimmed.strip_prefix("#![cfg("))?;
    let close = rest.find(")]")?;
    if is_test_predicate(rest.get(..close)?) { rest.get(close + 2..) } else { None }
}

/// The lines that stay in production, with their masked twin.
fn production_lines(text: &str) -> Vec<(usize, String, String)> {
    let masked = mask(text);
    let mut kept = Vec::new();
    let mut armed = false;
    let mut skip_depth: isize = 0;
    for (index, (line, masked_line)) in text.lines().zip(masked.lines()).enumerate() {
        let trimmed = masked_line.trim_start();
        if skip_depth > 0 {
            skip_depth = (skip_depth + brace_delta(masked_line)).max(0);
            continue;
        }
        if armed {
            if trimmed.starts_with('#') {
                continue;
            }
            skip_depth = brace_delta(masked_line).max(0);
            armed = false;
            continue;
        }
        if let Some(rest) = test_cfg_prefix(trimmed) {
            if rest.trim().is_empty() {
                // The item starts on a later line (or after another attribute).
                armed = true;
            } else {
                skip_depth = brace_delta(rest).max(0);
            }
            continue;
        }
        kept.push((index + 1, line.to_owned(), masked_line.to_owned()));
    }
    kept
}

fn brace_delta(line: &str) -> isize {
    let opens = line.bytes().filter(|byte| *byte == b'{').count();
    let closes = line.bytes().filter(|byte| *byte == b'}').count();
    let opens = isize::try_from(opens).unwrap_or(isize::MAX);
    let closes = isize::try_from(closes).unwrap_or(isize::MAX);
    opens.saturating_sub(closes)
}

fn kept_lines(text: &str) -> Vec<String> {
    production_lines(text).into_iter().map(|(_, line, _)| line).collect()
}

#[test]
fn a_test_item_in_the_middle_does_not_hide_the_rest() {
    let text = "use std::fs;\n#[cfg(test)]\nuse std::fs::File;\nafter_one();\n#[cfg(test)]\nmod tests {\n    fn x() {}\n}\nafter_two();\n";
    assert_eq!(kept_lines(text), vec!["use std::fs;", "after_one();", "after_two();"]);
}

#[test]
fn a_one_line_test_item_is_still_test_only() {
    let text = "#[cfg(test)] use std::fs;\nkept();\n";
    assert_eq!(kept_lines(text), vec!["kept();"]);
}

#[test]
fn a_combined_test_cfg_is_recognized_but_a_negated_one_is_not() {
    let text = "#[cfg(all(test, target_os = \"linux\"))]\nmod tests {\n    use std::fs;\n}\nkept();\n#[cfg(not(test))]\nuse std::fs::File;\n";
    assert_eq!(kept_lines(text), vec!["kept();", "#[cfg(not(test))]", "use std::fs::File;"]);
}

#[test]
fn cfg_any_with_test_is_not_treated_as_test_only() {
    // `any(test, ...)` may hold without `test`, so the item also compiles in
    // production: the conservative reading keeps it.
    let text = "#[cfg(any(test, feature = \"x\"))]\nuse std::fs;\nkept();\n";
    assert_eq!(kept_lines(text), vec!["#[cfg(any(test, feature = \"x\"))]", "use std::fs;", "kept();"]);
}

#[test]
fn braces_inside_a_skipped_test_item_do_not_hide_production() {
    // A `"{"` used to extend the skip and swallow `fn keep`, while a `"}"` used
    // to end it early.
    let text = "#[cfg(test)]\nfn hidden() {\n    let open = \"{\";\n    let close = \"}\";\n}\nfn keep() {}\n";
    assert_eq!(kept_lines(text), vec!["fn keep() {}"]);
}

#[test]
fn a_thread_spawn_is_a_violation_unless_it_is_the_allowed_reaper() {
    assert!(violation("src/fs/listing.rs", "std::thread::spawn(move || {});"));
    assert!(!violation("src/shell/runtime/navigation.rs", "std::thread::spawn(move || {});"));
}

#[test]
fn production_source_stays_on_the_syscall_layer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    files.sort();

    let mut failures = Vec::new();
    for path in files {
        // A file named `tests.rs`, or any file under a `tests` module
        // directory, is only compiled for tests.
        let under_tests = path
            .strip_prefix(&root)
            .is_ok_and(|relative| relative.components().any(|part| part.as_os_str() == "tests"));
        if under_tests || path.file_name().is_some_and(|name| name == "tests.rs") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(relative) =
            path.strip_prefix(root.parent().unwrap_or(&root)).ok().map(|path| path.to_string_lossy().into_owned())
        else {
            continue;
        };
        let relative = relative.replace('\\', "/");
        for (number, line, masked) in production_lines(&text) {
            if violation(&relative, &masked) {
                failures.push(format!("{relative}:{number}: {}\n  use {}", line.trim(), replacement(&masked)));
            }
        }
    }

    assert!(failures.is_empty(), "std calls outside the syscall layer:\n{}", failures.join("\n"));
}
