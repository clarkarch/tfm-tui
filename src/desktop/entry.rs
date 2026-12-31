//! Desktop integration paths, entry builders, and value escaping.
//!
//! ## States
//!
//! This module is pure and total: [`DesktopEnvironment`] resolves an injected
//! XDG snapshot into [`DesktopPaths`] or one [`DesktopPathError`]. Every
//! builder is a total function over one absolute executable path.
//!
//! ## Events
//!
//! [`DesktopEnvironment::resolve`] chooses an absolute `XDG_DATA_HOME`,
//! `XDG_STATE_HOME`, or `XDG_CONFIG_HOME` first and falls back to the home
//! directory. Escaping functions map one path or string value to one
//! desktop-entry field.
//!
//! ## Invariants
//!
//! - A relative or empty XDG base is ignored; an absolute base wins over home.
//! - Every path method is pure; this module never reads or writes a file.
//! - The icon bytes are the embedded `assets/icons/tfm.svg` bytes.
//! - Desktop string values escape `\`, newline, tab, and carriage return.
//! - Exec and D-Bus service arguments are double quoted and escape `\`, `"`,
//!   `$`, and a backtick. Exec also doubles `%` for field-code parsing.
//! - `XDG_CURRENT_DESKTOP` entries are split on `:` and lowercased for
//!   desktop-specific mimeapps filenames.

use super::filemanager1::{SERVICE_FILE_NAME, SERVICE_NAME};
use std::env;
use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The installed desktop entry filename.
pub const DESKTOP_ID: &str = "tfm.desktop";
/// The MIME type for folders.
pub const DIRECTORY_MIME: &str = "inode/directory";
/// The icon theme name used by the desktop entry.
pub const ICON_NAME: &str = "tfm.svg";
/// The ownership marker inside managed desktop and service files.
pub const OWNERSHIP_MARKER: &str = "X-Tfm-Managed=true";
/// The embedded brand icon bytes.
pub const ICON_BYTES: &[u8] = include_bytes!("../../assets/icons/tfm.svg");

/// An injected snapshot of the desktop environment.
///
/// Production reads the process environment; tests construct the snapshot so
/// no test touches the machine's real XDG tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopEnvironment {
    /// `$XDG_DATA_HOME`.
    pub xdg_data_home: Option<PathBuf>,
    /// `$XDG_STATE_HOME`.
    pub xdg_state_home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`.
    pub xdg_config_home: Option<PathBuf>,
    /// `$XDG_DATA_DIRS`, searched for installed desktop entries and caches.
    pub xdg_data_dirs: Option<OsString>,
    /// `$XDG_CONFIG_DIRS`, searched for explicit MIME defaults.
    pub xdg_config_dirs: Option<OsString>,
    /// `$XDG_CURRENT_DESKTOP`, split on `:` for desktop-specific mimeapps files.
    pub current_desktop: Option<OsString>,
    /// `$HOME`.
    pub home: Option<PathBuf>,
}

impl DesktopEnvironment {
    /// Read the current process environment.
    #[must_use]
    pub fn from_process() -> Self {
        let data_dirs = env::var_os("XDG_DATA_DIRS")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
        let config_dirs = env::var_os("XDG_CONFIG_DIRS")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| OsString::from("/etc/xdg"));
        Self {
            xdg_data_home: env::var_os("XDG_DATA_HOME").map(PathBuf::from),
            xdg_state_home: env::var_os("XDG_STATE_HOME").map(PathBuf::from),
            xdg_config_home: env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            xdg_data_dirs: Some(data_dirs),
            xdg_config_dirs: Some(config_dirs),
            current_desktop: env::var_os("XDG_CURRENT_DESKTOP"),
            home: env::var_os("HOME").map(PathBuf::from),
        }
    }

    /// Resolve the absolute data, state, and config bases.
    ///
    /// # Errors
    ///
    /// Return [`DesktopPathError::DataHomeUnavailable`],
    /// [`DesktopPathError::StateHomeUnavailable`], or
    /// [`DesktopPathError::ConfigHomeUnavailable`] when neither an absolute XDG
    /// base nor a home directory exists.
    pub fn resolve(&self) -> Result<DesktopPaths, DesktopPathError> {
        let data_home = resolve_base(self.xdg_data_home.as_deref(), self.home.as_deref(), ".local/share")
            .ok_or(DesktopPathError::DataHomeUnavailable)?;
        let state_home = resolve_base(self.xdg_state_home.as_deref(), self.home.as_deref(), ".local/state")
            .ok_or(DesktopPathError::StateHomeUnavailable)?;
        let config_home = resolve_base(self.xdg_config_home.as_deref(), self.home.as_deref(), ".config")
            .ok_or(DesktopPathError::ConfigHomeUnavailable)?;
        let data_dirs = split_absolute_dirs(self.xdg_data_dirs.as_deref());
        let config_dirs = {
            let configured = split_absolute_dirs(self.xdg_config_dirs.as_deref());
            if configured.is_empty() { vec![PathBuf::from("/etc/xdg")] } else { configured }
        };
        let desktops = self
            .current_desktop
            .as_deref()
            .map(|value| value.to_string_lossy())
            .map(|value| value.split(':').filter(|name| !name.is_empty()).map(str::to_ascii_lowercase).collect())
            .unwrap_or_default();
        Ok(DesktopPaths {
            data_home,
            state_home,
            config_home,
            home: self.home.clone(),
            data_dirs,
            config_dirs,
            desktops,
        })
    }
}

fn split_absolute_dirs(value: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    value
        .map(env::split_paths)
        .map(|paths| paths.filter(|path| path.is_absolute() && !path.as_os_str().is_empty()).collect())
        .unwrap_or_default()
}

/// Why the desktop bases could not be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopPathError {
    /// No absolute `XDG_DATA_HOME` or `$HOME` exists.
    DataHomeUnavailable,
    /// No absolute `XDG_STATE_HOME` or `$HOME` exists.
    StateHomeUnavailable,
    /// No absolute `XDG_CONFIG_HOME` or `$HOME` exists.
    ConfigHomeUnavailable,
}

impl fmt::Display for DesktopPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataHomeUnavailable => formatter.write_str("couldn't find a data folder: set HOME or XDG_DATA_HOME"),
            Self::StateHomeUnavailable => {
                formatter.write_str("couldn't find a state folder: set HOME or XDG_STATE_HOME")
            }
            Self::ConfigHomeUnavailable => {
                formatter.write_str("couldn't find a config folder: set HOME or XDG_CONFIG_HOME")
            }
        }
    }
}

impl std::error::Error for DesktopPathError {}

/// The resolved absolute desktop artifact paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopPaths {
    data_home: PathBuf,
    state_home: PathBuf,
    config_home: PathBuf,
    home: Option<PathBuf>,
    data_dirs: Vec<PathBuf>,
    config_dirs: Vec<PathBuf>,
    desktops: Vec<String>,
}

impl DesktopPaths {
    /// The absolute `$XDG_DATA_HOME`.
    #[must_use]
    pub fn data_home(&self) -> &Path {
        &self.data_home
    }

    /// The absolute `$XDG_STATE_HOME`.
    #[must_use]
    pub fn state_home(&self) -> &Path {
        &self.state_home
    }

    /// The absolute `$XDG_CONFIG_HOME`.
    #[must_use]
    pub fn config_home(&self) -> &Path {
        &self.config_home
    }

    /// The home directory, when one was present.
    #[must_use]
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// Absolute `XDG_DATA_DIRS` entries, in order.
    #[must_use]
    pub fn data_dirs(&self) -> &[PathBuf] {
        &self.data_dirs
    }

    /// Absolute `XDG_CONFIG_DIRS` entries, in order, defaulting to `/etc/xdg`.
    #[must_use]
    pub fn config_dirs(&self) -> &[PathBuf] {
        &self.config_dirs
    }

    /// Lowercase `XDG_CURRENT_DESKTOP` tokens, in order.
    #[must_use]
    pub fn desktops(&self) -> &[String] {
        &self.desktops
    }

    /// The user `mimeapps.list` path.
    #[must_use]
    pub fn mimeapps_list(&self) -> PathBuf {
        self.config_home.join("mimeapps.list")
    }

    /// The user applications directory.
    #[must_use]
    pub fn applications_dir(&self) -> PathBuf {
        self.data_home.join("applications")
    }

    /// The managed desktop entry path.
    #[must_use]
    pub fn desktop_entry(&self) -> PathBuf {
        self.applications_dir().join(DESKTOP_ID)
    }

    /// The hicolor scalable icon path.
    #[must_use]
    pub fn hicolor_icon(&self) -> PathBuf {
        self.data_home.join("icons").join("hicolor").join("scalable").join("apps").join(ICON_NAME)
    }

    /// The bare icon fallback path.
    #[must_use]
    pub fn bare_icon(&self) -> PathBuf {
        self.data_home.join("icons").join(ICON_NAME)
    }

    /// The icon theme directory refreshed after icon changes.
    #[must_use]
    pub fn icon_theme_dir(&self) -> PathBuf {
        self.data_home.join("icons").join("hicolor")
    }

    /// The `FileManager1` D-Bus activator path.
    #[must_use]
    pub fn service_file(&self) -> PathBuf {
        self.data_home.join("dbus-1").join("services").join(SERVICE_FILE_NAME)
    }

    /// The default-manager JSON record path.
    #[must_use]
    pub fn record_file(&self) -> PathBuf {
        self.state_home.join("tfm").join("default-manager.json")
    }

    /// The state directory holding the record and session.
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.state_home.join("tfm")
    }
}

fn resolve_base(xdg: Option<&Path>, home: Option<&Path>, fallback: &str) -> Option<PathBuf> {
    if let Some(base) = xdg.filter(|path| path.is_absolute() && !path.as_os_str().is_empty()) {
        return Some(base.to_path_buf());
    }
    home.filter(|path| !path.as_os_str().is_empty()).map(|home| home.join(fallback))
}

/// Escape one desktop-entry string value.
#[must_use]
pub fn escape_desktop_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn quoted_exec(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// Escape and quote one desktop-entry `Exec` argument.
///
/// The result is always double quoted. The desktop-entry string-value layer
/// consumes one escape level before `Exec` quoting does, so a literal
/// backslash needs four backslashes in the file. Literal `%` is doubled so
/// the launcher does not read it as a field code.
#[must_use]
pub fn escape_exec_arg(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            '%' => out.push_str("%%"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// Escape and quote one D-Bus service `Exec` argument.
///
/// `%` is literal in a D-Bus service file, so it is not doubled.
#[must_use]
pub fn escape_service_arg(value: &str) -> String {
    quoted_exec(value)
}

fn path_text(path: &Path) -> String {
    String::from_utf8_lossy(path.as_os_str().as_bytes()).into_owned()
}

/// Build the managed `tfm.desktop` entry for one absolute executable.
#[must_use]
pub fn build_desktop_entry(executable: &Path) -> String {
    let text = path_text(executable);
    let exec = escape_exec_arg(&text);
    let try_exec = escape_desktop_string(&text);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=tfm\n\
         GenericName=File Manager\n\
         Comment=Terminal file manager\n\
         Exec={exec} %u\n\
         TryExec={try_exec}\n\
         Icon=tfm\n\
         Terminal=true\n\
         Categories=System;FileTools;FileManager;\n\
         Keywords=files;folders;manager;\n\
         MimeType={DIRECTORY_MIME};\n\
         {OWNERSHIP_MARKER}\n"
    )
}

/// Build the managed `org.freedesktop.FileManager1.service` body.
#[must_use]
pub fn build_service_entry(executable: &Path) -> String {
    let text = path_text(executable);
    let exec = escape_service_arg(&text);
    format!(
        "[D-BUS Service]\n\
         Name={SERVICE_NAME}\n\
         Exec={exec} --filemanager-service\n\
         {OWNERSHIP_MARKER}\n"
    )
}

/// Whether `text` carries the managed marker in `section`.
#[must_use]
pub fn has_marker(text: &str, section: &str) -> bool {
    let mut in_section = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == section;
            continue;
        }
        if in_section && trimmed == OWNERSHIP_MARKER {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{
        DesktopEnvironment, DesktopPathError, DesktopPaths, build_desktop_entry, build_service_entry,
        escape_desktop_string, escape_exec_arg, escape_service_arg, has_marker,
    };
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn environment(data: Option<&str>, state: Option<&str>, home: Option<&str>) -> DesktopEnvironment {
        DesktopEnvironment {
            xdg_data_home: data.map(PathBuf::from),
            xdg_state_home: state.map(PathBuf::from),
            xdg_config_home: Some(PathBuf::from("/xdg/config")),
            xdg_data_dirs: Some(OsString::from("/opt/share:/usr/share")),
            xdg_config_dirs: Some(OsString::from("/etc/xdg:/opt/etc/xdg")),
            current_desktop: Some(OsString::from("GNOME:ubuntu")),
            home: home.map(PathBuf::from),
        }
    }

    #[test]
    fn absolute_xdg_bases_win_and_relative_or_empty_ones_fall_back() {
        let paths = environment(Some("/xdg/data"), Some("/xdg/state"), Some("/home/u"))
            .resolve()
            .expect("absolute bases resolve");
        assert_eq!(paths.data_home(), Path::new("/xdg/data"));
        assert_eq!(paths.state_home(), Path::new("/xdg/state"));
        assert_eq!(paths.config_home(), Path::new("/xdg/config"));
        assert_eq!(paths.desktop_entry(), PathBuf::from("/xdg/data/applications/tfm.desktop"));
        assert_eq!(paths.mimeapps_list(), PathBuf::from("/xdg/config/mimeapps.list"));
        assert_eq!(paths.config_dirs(), &[PathBuf::from("/etc/xdg"), PathBuf::from("/opt/etc/xdg")]);
        assert_eq!(paths.desktops(), &["gnome".to_owned(), "ubuntu".to_owned()]);

        let fallback =
            environment(Some("rel/data"), Some(""), Some("/home/u")).resolve().expect("home fallback resolves");
        assert_eq!(fallback.data_home(), Path::new("/home/u/.local/share"));
        assert_eq!(fallback.state_home(), Path::new("/home/u/.local/state"));
        assert_eq!(fallback.config_home(), Path::new("/xdg/config"));
        assert_eq!(fallback.record_file(), PathBuf::from("/home/u/.local/state/tfm/default-manager.json"));
    }

    #[test]
    fn relative_config_home_falls_back_to_home_and_defaults_config_dirs() {
        let paths = DesktopEnvironment {
            xdg_data_home: Some(PathBuf::from("/d")),
            xdg_state_home: Some(PathBuf::from("/s")),
            xdg_config_home: Some(PathBuf::from("rel/config")),
            xdg_data_dirs: None,
            xdg_config_dirs: None,
            current_desktop: None,
            home: Some(PathBuf::from("/home/u")),
        }
        .resolve()
        .expect("paths");
        assert_eq!(paths.config_home(), Path::new("/home/u/.config"));
        assert_eq!(paths.mimeapps_list(), PathBuf::from("/home/u/.config/mimeapps.list"));
        assert_eq!(paths.config_dirs(), &[PathBuf::from("/etc/xdg")]);
        assert_eq!(paths.desktops(), Vec::<String>::new());
    }

    #[test]
    fn no_absolute_base_and_no_home_is_an_error() {
        assert_eq!(
            environment(Some("rel"), Some("/xdg/state"), None).resolve(),
            Err(DesktopPathError::DataHomeUnavailable)
        );
        assert_eq!(
            environment(Some("/xdg/data"), Some("rel"), None).resolve(),
            Err(DesktopPathError::StateHomeUnavailable)
        );
        let no_config = DesktopEnvironment {
            xdg_data_home: Some(PathBuf::from("/xdg/data")),
            xdg_state_home: Some(PathBuf::from("/xdg/state")),
            xdg_config_home: Some(PathBuf::from("rel/config")),
            xdg_data_dirs: None,
            xdg_config_dirs: None,
            current_desktop: None,
            home: None,
        };
        assert_eq!(no_config.resolve(), Err(DesktopPathError::ConfigHomeUnavailable));
        assert_eq!(
            DesktopPathError::DataHomeUnavailable.to_string(),
            "couldn't find a data folder: set HOME or XDG_DATA_HOME"
        );
        assert_eq!(
            DesktopPathError::ConfigHomeUnavailable.to_string(),
            "couldn't find a config folder: set HOME or XDG_CONFIG_HOME"
        );
    }

    #[test]
    fn paths_cover_every_artifact() {
        let paths = environment(Some("/d"), Some("/s"), Some("/home/u")).resolve().expect("paths");
        assert_eq!(paths.hicolor_icon(), PathBuf::from("/d/icons/hicolor/scalable/apps/tfm.svg"));
        assert_eq!(paths.bare_icon(), PathBuf::from("/d/icons/tfm.svg"));
        assert_eq!(paths.service_file(), PathBuf::from("/d/dbus-1/services/org.freedesktop.FileManager1.service"));
        assert_eq!(paths.icon_theme_dir(), PathBuf::from("/d/icons/hicolor"));
        assert_eq!(paths.state_dir(), PathBuf::from("/s/tfm"));
    }

    #[test]
    fn data_dirs_keep_only_absolute_entries() {
        let paths: DesktopPaths = environment(Some("/d"), Some("/s"), Some("/h")).resolve().expect("paths");
        assert_eq!(paths.data_dirs(), &[PathBuf::from("/opt/share"), PathBuf::from("/usr/share")]);
    }

    #[test]
    fn desktop_entry_escaping_covers_reserved_characters_and_non_ascii() {
        let path = Path::new("/tmp/a b/\"q\"/back\\slash/$dollar/`tick`/100%/é");
        let entry = build_desktop_entry(path);
        let exec = entry.lines().find(|line| line.starts_with("Exec=")).expect("Exec line");
        assert_eq!(exec, "Exec=\"/tmp/a b/\\\"q\\\"/back\\\\\\\\slash/\\$dollar/\\`tick\\`/100%%/é\" %u");
        let try_exec = entry.lines().find(|line| line.starts_with("TryExec=")).expect("TryExec line");
        assert_eq!(try_exec, "TryExec=/tmp/a b/\"q\"/back\\\\slash/$dollar/`tick`/100%/é");
        assert!(has_marker(&entry, "[Desktop Entry]"));
        assert!(entry.contains("MimeType=inode/directory;\n"));
        assert!(entry.contains("Terminal=true\n"));
    }

    #[test]
    fn service_entry_quotes_but_keeps_percent_literal() {
        let service = build_service_entry(Path::new("/tmp/tfm %\"$`\\"));
        let exec = service.lines().find(|line| line.starts_with("Exec=")).expect("Exec line");
        assert_eq!(exec, "Exec=\"/tmp/tfm %\\\"\\$\\`\\\\\" --filemanager-service");
        assert!(has_marker(&service, "[D-BUS Service]"));
        assert!(service.contains("Name=org.freedesktop.FileManager1\n"));
    }

    #[test]
    fn string_escaping_handles_controls_and_preserves_unicode() {
        assert_eq!(escape_desktop_string("a\tb\nc\rd\\e"), "a\\tb\\nc\\rd\\\\e");
        assert_eq!(escape_exec_arg("é %"), "\"é %%\"");
        assert_eq!(escape_exec_arg("a\\b"), "\"a\\\\\\\\b\"");
        assert_eq!(escape_service_arg("é %"), "\"é %\"");
    }

    #[test]
    fn the_marker_must_sit_inside_the_named_section() {
        let text = "[Other]\nX-Tfm-Managed=true\n[Desktop Entry]\nName=tfm\n";
        assert!(!has_marker(text, "[Desktop Entry]"));
        assert!(has_marker(text, "[Other]"));
    }

    #[test]
    fn the_generated_entry_validates_when_desktop_file_validate_is_installed() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("tfm entry validate {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        let exe = root.join("tfm \"q\" \\ $ ` 100%");
        std::fs::write(&exe, b"#!/bin/sh\n").expect("exe");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let entry = root.join("tfm.desktop");
        std::fs::write(&entry, build_desktop_entry(&exe)).expect("entry");
        let status = std::process::Command::new("desktop-file-validate").arg(&entry).output();
        let _ = std::fs::remove_dir_all(&root);
        match status {
            Ok(output) => assert!(
                output.status.success(),
                "stdout: {} stderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("could not run desktop-file-validate: {error}"),
        }
    }
}
