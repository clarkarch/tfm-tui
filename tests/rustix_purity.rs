//! Guards the `rustix` syscall boundary in production source.
//!
//! Every `src/**/*.rs` file is scanned with its `#[cfg(test)]` items removed, so
//! fixtures may still use `std::fs` while production code may not. A test-only
//! enum or re-export in the middle of a file must not hide the rest of it. Two documented
//! exceptions stay: the non-Linux canonicalize fallback in `src/sys/path.rs`
//! and the worker spawn in `src/work/mod.rs`.

use std::fs;
use std::path::{Path, PathBuf};

/// The two allowed `std::fs` and `std::thread` uses, each on one file.
const ALLOWED: [(&str, &str); 3] = [
    ("src/sys/path.rs", "std::fs::canonicalize"),
    ("src/work/mod.rs", "std::thread::Builder"),
    ("src/sys/file.rs", "std::fs::File"),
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
        || line.contains("std::thread::sleep")
}

/// Whether an attribute line gates test-only code.
///
/// Matches `#[cfg(test)]` and any predicate that names `test` as a positive
/// condition, such as `#[cfg(all(test, target_os = "linux"))]`. A negated
/// `#[cfg(not(test))]` is production code and stays.
fn is_test_cfg(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("#[cfg(") else {
        return false;
    };
    let Some(predicate) = rest.strip_suffix(")]") else {
        return false;
    };
    let compact: String = predicate.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rest = compact.as_str();
    while let Some(index) = rest.find("test") {
        let before = &rest[..index];
        let after = &rest[index + "test".len()..];
        let ident_before = before.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
        let ident_after = after.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !ident_before && !ident_after && !before.ends_with("not(") {
            return true;
        }
        rest = after;
    }
    false
}

/// The lines that stay in production, skipping every test-only cfg item.
fn production_lines(text: &str) -> Vec<(usize, &str)> {
    let mut kept = Vec::new();
    let mut armed = false;
    let mut skip_depth: isize = 0;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if skip_depth > 0 {
            skip_depth += brace_delta(line);
            if skip_depth <= 0 {
                skip_depth = 0;
            }
            continue;
        }
        if armed {
            if trimmed.starts_with('#') {
                continue;
            }
            let delta = brace_delta(line);
            if delta > 0 {
                skip_depth = delta;
            }
            armed = false;
            continue;
        }
        if is_test_cfg(trimmed) {
            armed = true;
            continue;
        }
        kept.push((index + 1, line));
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

#[test]
fn a_test_item_in_the_middle_does_not_hide_the_rest() {
    let text = "use std::fs;\n#[cfg(test)]\nuse std::fs::File;\nafter_one();\n#[cfg(test)]\nmod tests {\n    fn x() {}\n}\nafter_two();\n";
    let lines: Vec<&str> = production_lines(text).into_iter().map(|(_, line)| line).collect();
    assert_eq!(lines, vec!["use std::fs;", "after_one();", "after_two();"]);
}

#[test]
fn a_combined_test_cfg_is_recognized_but_a_negated_one_is_not() {
    let text = "#[cfg(all(test, target_os = \"linux\"))]\nmod tests {\n    use std::fs;\n}\nkept();\n#[cfg(not(test))]\nuse std::fs::File;\n";
    let lines: Vec<&str> = production_lines(text).into_iter().map(|(_, line)| line).collect();
    assert_eq!(lines, vec!["kept();", "#[cfg(not(test))]", "use std::fs::File;"]);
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
        for (number, line) in production_lines(&text) {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if violation(&relative, line) {
                failures.push(format!("{relative}:{number}: {}\n  use {}", line.trim(), replacement(line)));
            }
        }
    }

    assert!(failures.is_empty(), "std calls outside the syscall layer:\n{}", failures.join("\n"));
}
