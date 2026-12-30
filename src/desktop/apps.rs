//! Application discovery and launch parsing.
//!
//! This module is pure over injected command output. It never spawns a process
//! and never reads a directory; [`apps_for`] takes a `run` closure and a
//! directory environment, so the runtime owns the process and the shell owns
//! the paths.
//!
//! ## Invariants
//!
//! - The default handler is first and every id appears once.
//! - A `.desktop` id resolves in application-directory order, first hit wins.
//! - A missing `.desktop` file is skipped rather than listed.
//! - [`launch_argv`] is exactly `gio launch <desktop file> <path>`.

use crate::desktop::mime;
use crate::fs::filetype::extension_of;
use crate::sys::file::read_to_string_capped;
use crate::sys::stat::stat;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// Cap for one `.desktop` read.
pub const DESKTOP_READ_MAX: usize = 64 * 1024;

/// The application directories, in resolution order.
#[derive(Debug, Clone, Copy)]
pub struct AppDirs<'a> {
    /// `$XDG_DATA_HOME`.
    pub data_home: &'a Path,
    /// The process home.
    pub home: &'a Path,
}

impl AppDirs<'_> {
    /// Every application directory in order.
    #[must_use]
    pub fn list(self) -> [PathBuf; 5] {
        [
            self.data_home.join("applications"),
            PathBuf::from("/usr/local/share/applications"),
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/var/lib/flatpak/exports/share/applications"),
            self.home.join(".local/share/flatpak/exports/share/applications"),
        ]
    }

    /// Every application directory in order, with extra XDG data homes.
    ///
    /// When `data_dirs` is non-empty, it replaces the built-in system list so
    /// an injected `XDG_DATA_DIRS` is authoritative.
    #[must_use]
    pub fn list_with_data_dirs(self, data_dirs: &[PathBuf]) -> Vec<PathBuf> {
        if data_dirs.is_empty() {
            return self.list().to_vec();
        }
        let mut directories = vec![self.data_home.join("applications")];
        directories.extend(data_dirs.iter().map(|base| base.join("applications")));
        directories
    }
}

/// One desktop application id, for example `org.gnome.TextEditor.desktop`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AppId(String);

impl AppId {
    /// Wraps one id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The id without its `.desktop` suffix.
    #[must_use]
    pub fn stem(&self) -> &str {
        self.0.strip_suffix(".desktop").unwrap_or(&self.0)
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Why discovery failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppError {
    /// `gio` is missing or could not start.
    Unavailable,
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("gio is not available"),
        }
    }
}

/// One launchable handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppChoice {
    /// The desktop id.
    pub id: AppId,
    /// The `Name=` field, or the id stem.
    pub name: String,
    /// The absolute `.desktop` path.
    pub file: PathBuf,
    /// Whether `gio` named it the default.
    pub default: bool,
}

/// Splits a `gio mime` listing into the default id and the registered ids.
///
/// The default is first and every id is unique.
#[must_use]
pub fn parse_gio_mime(output: &str) -> (Option<AppId>, Vec<AppId>) {
    let mut default = None;
    let mut ids: Vec<AppId> = Vec::new();
    let mut registered = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // The default line is recognized wherever it appears: `gio` does not
        // promise an order between it and the registered section.
        if trimmed.starts_with("Default application for") {
            if default.is_none()
                && let Some(id) = desktop_id_in(trimmed)
            {
                default = Some(AppId::new(id));
            }
            continue;
        }
        if trimmed.starts_with("Registered applications:") {
            registered = true;
            continue;
        }
        if trimmed.ends_with(':') && !trimmed.contains(' ') {
            registered = false;
            continue;
        }
        let Some(id) = desktop_id_in(trimmed) else {
            continue;
        };
        let id = AppId::new(id);
        if registered && !ids.contains(&id) {
            ids.push(id);
        }
    }
    if let Some(default) = &default {
        ids.retain(|id| id != default);
        ids.insert(0, default.clone());
    }
    (default, ids)
}

fn desktop_id_in(line: &str) -> Option<String> {
    line.split_whitespace().find_map(|word| {
        let start = word.find(|character: char| character.is_ascii_alphanumeric())?;
        let word = word.get(start..)?;
        let end = word.find(".desktop")? + ".desktop".len();
        let candidate = word.get(..end)?;
        candidate.bytes().all(desktop_id_byte).then(|| candidate.to_owned())
    })
}

fn desktop_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-')
}

/// Resolves a desktop id in application-directory order.
#[must_use]
pub fn desktop_path(dirs: AppDirs<'_>, id: &AppId) -> Option<PathBuf> {
    desktop_path_in(dirs.list(), id)
}

/// Resolves a desktop id across application directories plus extra XDG data homes.
#[must_use]
pub fn desktop_path_with_data_dirs(dirs: AppDirs<'_>, id: &AppId, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    desktop_path_in(dirs.list_with_data_dirs(data_dirs), id)
}

fn desktop_path_in(directories: impl IntoIterator<Item = PathBuf>, id: &AppId) -> Option<PathBuf> {
    if id.as_str().is_empty() || id.as_str().contains('/') {
        return None;
    }
    directories
        .into_iter()
        .map(|directory| directory.join(id.as_str()))
        .find(|path| stat(path).is_ok_and(|stat| crate::sys::stat::is_file(&stat)))
}

/// The first non-localized `Name=` inside `[Desktop Entry]`.
#[must_use]
pub fn desktop_name(text: &str) -> Option<&str> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if in_entry && let Some(name) = line.strip_prefix("Name=") {
            let name = name.trim();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn desktop_name_for(dirs: AppDirs<'_>, id: &AppId) -> String {
    let Some(path) = desktop_path(dirs, id) else {
        return id.stem().to_owned();
    };
    let Ok(fd) = crate::sys::file::open_read(&path) else {
        return id.stem().to_owned();
    };
    let Ok(text) = read_to_string_capped(&fd, DESKTOP_READ_MAX) else {
        return id.stem().to_owned();
    };
    desktop_name(&text.text).map_or_else(|| id.stem().to_owned(), str::to_owned)
}

/// The argv that launches `app` on `path` through `gio`.
#[must_use]
pub fn launch_argv(app: &AppChoice, path: &Path) -> Vec<OsString> {
    vec![
        OsString::from("gio"),
        OsString::from("launch"),
        app.file.clone().into_os_string(),
        path.as_os_str().to_owned(),
    ]
}

/// Lists the launchable handlers for `path`.
///
/// The content probe runs first; a failed or empty probe falls back to the
/// extension table. `run` returns `None` when the command could not start.
///
/// # Errors
///
/// [`AppError::Unavailable`] when `gio` could not start for any mime type.
pub fn apps_for(path: &Path, run: impl FnMut(&[OsString]) -> Option<String>) -> Result<Vec<AppChoice>, AppError> {
    apps_for_with(path, run, mime::mime_for_extension, dirs_from_environment())
}

fn dirs_from_environment() -> AppDirs<'static> {
    // The two roots live for the whole process.
    static ROOTS: std::sync::OnceLock<(PathBuf, PathBuf)> = std::sync::OnceLock::new();
    let (data_home, home) = ROOTS.get_or_init(|| {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let data_home = std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
        (data_home, home)
    });
    AppDirs { data_home, home }
}

/// [`apps_for`] with an injected extension table, for tests.
///
/// # Errors
///
/// [`AppError::Unavailable`] when `gio` could not start for any mime type.
pub fn apps_for_with(
    path: &Path,
    mut run: impl FnMut(&[OsString]) -> Option<String>,
    mime_for_extension: impl Fn(&str) -> Option<String>,
    dirs: AppDirs<'_>,
) -> Result<Vec<AppChoice>, AppError> {
    let probed = run(&[
        OsString::from("gio"),
        OsString::from("info"),
        OsString::from("-a"),
        OsString::from("standard::content-type"),
        path.as_os_str().to_owned(),
    ])
    .and_then(|output| content_type(&output));
    let mut tried_any = false;
    if let Some(probed) = probed.as_deref() {
        match collect(probed, &mut run, dirs) {
            Ok(apps) if !apps.is_empty() => return Ok(apps),
            Ok(_) => tried_any = true,
            Err(error) => return Err(error),
        }
    }
    let extension = path.file_name().and_then(|name| name.to_str()).and_then(extension_of);
    if let Some(mime) = extension.as_deref().and_then(&mime_for_extension)
        && probed.as_deref() != Some(mime.as_str())
    {
        return collect(&mime, &mut run, dirs);
    }
    if tried_any { Ok(Vec::new()) } else { Err(AppError::Unavailable) }
}

fn collect(
    mime: &str,
    run: &mut impl FnMut(&[OsString]) -> Option<String>,
    dirs: AppDirs<'_>,
) -> Result<Vec<AppChoice>, AppError> {
    let output =
        run(&[OsString::from("gio"), OsString::from("mime"), OsString::from(mime)]).ok_or(AppError::Unavailable)?;
    let (default, ids) = parse_gio_mime(&output);
    let mut choices = Vec::new();
    for id in ids {
        let Some(file) = desktop_path(dirs, &id) else {
            continue;
        };
        let name = desktop_name_for(dirs, &id);
        choices.push(AppChoice { default: default.as_ref() == Some(&id), id, name, file });
    }
    Ok(choices)
}

fn content_type(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let mime = line.trim().strip_prefix("standard::content-type:")?.trim();
        (!mime.is_empty() && mime.contains('/')).then(|| mime.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::{AppDirs, AppId, apps_for_with, desktop_name, desktop_path, launch_argv, parse_gio_mime};
    use std::path::{Path, PathBuf};

    fn dirs() -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("tfm-apps-{}", std::process::id()));
        let data = base.join("data");
        let home = base.join("home");
        let _ = std::fs::create_dir_all(data.join("applications"));
        let _ = std::fs::create_dir_all(home.join(".local/share/flatpak/exports/share/applications"));
        (data, home)
    }

    fn write_desktop(directory: &Path, id: &str, name: &str) {
        let body = format!("[Desktop Entry]\nName={name}\nExec=true %f\nType=Application\n");
        let _ = std::fs::write(directory.join(id), body);
    }

    #[test]
    fn a_gio_listing_puts_the_default_first_and_dedupes() {
        let output = "Default application for “text/plain”: org.gnome.TextEditor.desktop\n\
                      Registered applications:\n\
                      \torg.gnome.TextEditor.desktop\n\
                      \torg.kde.kate.desktop\n\
                      \torg.kde.kate.desktop\n";
        let (default, ids) = parse_gio_mime(output);
        assert_eq!(default, Some(AppId::new("org.gnome.TextEditor.desktop")));
        let names: Vec<&str> = ids.iter().map(AppId::as_str).collect();
        assert_eq!(names, ["org.gnome.TextEditor.desktop", "org.kde.kate.desktop"]);
    }

    #[test]
    fn a_listing_without_a_default_keeps_registered_order() {
        let output = "Registered applications:\n\tb.App.desktop\n\ta.App.desktop\n";
        let (default, ids) = parse_gio_mime(output);
        assert_eq!(default, None);
        assert_eq!(ids.first().map(AppId::as_str), Some("b.App.desktop"));
    }

    #[test]
    fn a_directory_named_like_a_desktop_file_is_not_an_app() {
        let (data, home) = dirs();
        let dirs = AppDirs { data_home: &data, home: &home };
        std::fs::create_dir_all(data.join("applications/fake.App.desktop")).expect("the fake app directory");
        assert_eq!(desktop_path(dirs, &AppId::new("fake.App.desktop")), None, "only a file is an app");
    }

    #[test]
    fn the_default_is_read_even_after_the_registered_section() {
        let output = "Registered applications:\n\ta.App.desktop\nDefault application for “text/plain”: b.App.desktop\n";
        let (default, ids) = parse_gio_mime(output);
        assert_eq!(default, Some(AppId::new("b.App.desktop")));
        assert_eq!(ids.first().map(AppId::as_str), Some("b.App.desktop"), "the default is still first");
    }

    #[test]
    fn ids_resolve_in_directory_order_and_a_missing_file_is_skipped() {
        let (data, home) = dirs();
        let dirs = AppDirs { data_home: &data, home: &home };
        write_desktop(&data.join("applications"), "first.App.desktop", "First");
        let _ = std::fs::write(
            home.join(".local/share/flatpak/exports/share/applications/second.App.desktop"),
            b"[Desktop Entry]\nName=Second\n",
        );
        assert_eq!(
            desktop_path(dirs, &AppId::new("first.App.desktop")),
            Some(data.join("applications/first.App.desktop"))
        );
        let second = AppId::new("second.App.desktop");
        assert!(desktop_path(dirs, &second).is_some_and(|path| path.starts_with(&home)));
        assert_eq!(desktop_path(dirs, &AppId::new("missing.App.desktop")), None);
    }

    #[test]
    fn a_desktop_name_is_the_first_plain_name_field() {
        let text = "[Desktop Entry]\nName=Plain\nName[de]=Deutsch\nName=Second\n\n[Other]\nName=Nope\n";
        assert_eq!(desktop_name(text), Some("Plain"));
        assert_eq!(desktop_name("[Desktop Entry]\nName[de]=Deutsch\n"), None);
    }

    #[test]
    fn launch_argv_is_gio_launch_with_both_paths() {
        let id = AppId::new("a.App.desktop");
        let app = super::AppChoice {
            id: id.clone(),
            name: "A".to_owned(),
            file: PathBuf::from("/apps/a.App.desktop"),
            default: true,
        };
        let argv = launch_argv(&app, Path::new("/tmp/file"));
        let words: Vec<String> = argv.iter().map(|word| word.to_string_lossy().into_owned()).collect();
        assert_eq!(words, ["gio", "launch", "/apps/a.App.desktop", "/tmp/file"]);
    }

    #[test]
    fn a_failing_content_probe_falls_back_to_the_extension() {
        let (data, home) = dirs();
        let dirs = AppDirs { data_home: &data, home: &home };
        write_desktop(&data.join("applications"), "image.App.desktop", "Image");
        let path = Path::new("/root/locked.png");
        let mut calls = 0;
        let apps = apps_for_with(
            path,
            |argv| {
                calls += 1;
                let words: Vec<String> = argv.iter().map(|word| word.to_string_lossy().into_owned()).collect();
                match words.get(1).map(String::as_str) {
                    Some("info") => None,
                    Some("mime") if words.get(2).map(String::as_str) == Some("image/png") => {
                        Some("Registered applications:\n\timage.App.desktop\n".to_owned())
                    }
                    _ => Some(String::new()),
                }
            },
            |extension| (extension == "png").then(|| "image/png".to_owned()),
            dirs,
        )
        .expect("the fallback lists");
        assert_eq!(calls, 2, "info, then mime once for the extension");
        assert_eq!(apps.first().map(|app| app.id.as_str()), Some("image.App.desktop"));
        assert!(apps.first().is_some_and(|app| !app.default));
    }

    #[test]
    fn an_empty_content_probe_falls_back_to_the_extension() {
        let (data, home) = dirs();
        let dirs = AppDirs { data_home: &data, home: &home };
        write_desktop(&data.join("applications"), "text.App.desktop", "Text");
        let apps = apps_for_with(
            Path::new("/tmp/empty.txt"),
            |argv| {
                let words: Vec<String> = argv.iter().map(|word| word.to_string_lossy().into_owned()).collect();
                match words.get(1).map(String::as_str) {
                    Some("info") => Some("standard::content-type: inode/x-empty\n".to_owned()),
                    Some("mime") if words.get(2).map(String::as_str) == Some("text/plain") => {
                        Some("Registered applications:\n\ttext.App.desktop\n".to_owned())
                    }
                    _ => Some(String::new()),
                }
            },
            |extension| (extension == "txt").then(|| "text/plain".to_owned()),
            dirs,
        )
        .expect("the fallback lists");
        assert_eq!(apps.first().map(|app| app.id.as_str()), Some("text.App.desktop"));
    }

    #[test]
    fn a_missing_gio_is_unavailable() {
        let (data, home) = dirs();
        let dirs = AppDirs { data_home: &data, home: &home };
        let result =
            apps_for_with(Path::new("/tmp/a.bin"), |_| None, |_| Some("application/octet-stream".to_owned()), dirs);
        assert_eq!(result, Err(super::AppError::Unavailable));
    }
}
