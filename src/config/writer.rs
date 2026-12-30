//! Atomic persistence for supported TOML settings.

use super::path::{ConfigLocation, quoted_path};
use super::schema::{ConfigKey, SettingValue, validate};
use super::writer::render::{default_table, render_table, section_table_mut, spec_for, spec_section};

use crate::sys;
use crate::theme::ThemeOverrides;
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use rustix::process::{Gid, Uid};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::str::Utf8Error;
use std::sync::atomic::{AtomicU64, Ordering};

mod change;
mod normalize;
mod render;
pub use change::ConfigChange;
use toml::{Table, Value};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The owner of atomic config writes for one selected location.
#[derive(Debug)]
pub struct ConfigWriter {
    location: ConfigLocation,
    writes: AtomicU64,
}

impl Clone for ConfigWriter {
    fn clone(&self) -> Self {
        Self { location: self.location.clone(), writes: AtomicU64::new(self.writes.load(Ordering::Relaxed)) }
    }
}

impl PartialEq for ConfigWriter {
    fn eq(&self, other: &Self) -> bool {
        self.location == other.location
    }
}

impl Eq for ConfigWriter {}

impl ConfigWriter {
    /// Create a writer for the startup-selected config location.
    #[must_use]
    pub const fn new(location: ConfigLocation) -> Self {
        Self { location, writes: AtomicU64::new(0) }
    }

    /// The selected location, including the path that may be a symlink.
    #[must_use]
    pub const fn location(&self) -> &ConfigLocation {
        &self.location
    }

    /// Save one validated setting atomically.
    ///
    /// Existing TOML values outside the changed key survive. If the file
    /// became invalid after startup, it is left untouched.
    ///
    /// # Errors
    ///
    /// Return [`ConfigSaveError`] when the file cannot be read, parsed,
    /// rendered, written, or atomically replaced.
    pub fn save(&self, change: &ConfigChange) -> Result<(), ConfigSaveError> {
        self.save_all(&[change])
    }

    /// Save several validated settings in one read/patch/write cycle.
    ///
    /// Changes patch the same normalized table in order and the file is
    /// rendered, synced, and renamed once. Existing values outside the changed
    /// keys survive, and a batch is rejected whole when any change has no
    /// supported key.
    ///
    /// # Errors
    ///
    /// Return [`ConfigSaveError`] when the file cannot be read, parsed,
    /// rendered, written, or atomically replaced.
    pub fn save_all(&self, changes: &[&ConfigChange]) -> Result<(), ConfigSaveError> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        let path = resolve_write_path(&self.location.path)?;
        let mut table = Self::read_table(&path)?;
        normalize::normalize_legacy_sections(&mut table);
        for change in changes {
            patch_table(&path, &mut table, change)?;
        }
        Self::write_resolved(&path, &table)
    }

    /// The number of write cycles this writer performed. Test instrumentation.
    #[cfg_attr(not(test), allow(dead_code, reason = "only the tests read the counter"))]
    pub(crate) fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    /// Write a clean default config, regenerating every setting comment.
    ///
    /// # Errors
    ///
    /// Return [`ConfigSaveError`] when the file cannot be written or atomically
    /// replaced.
    pub(crate) fn reset(&self) -> Result<(), ConfigSaveError> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        let path = resolve_write_path(&self.location.path)?;
        Self::write_resolved(&path, &default_table())
    }

    fn write_resolved(path: &Path, table: &Table) -> Result<(), ConfigSaveError> {
        let rendered = render_table(table)?;
        let parent = parent_directory(path).unwrap_or_else(|| Path::new("."));
        let anchor = if parent.is_absolute() { Path::new("/") } else { Path::new(".") };
        let anchor_fd = sys::dir::open_dir(anchor).map_err(|source| ConfigSaveError::CreateDirectory {
            path: parent.to_owned(),
            source: io::Error::from(source),
        })?;
        // A user's config directory may itself be a symlink, so the parent walk
        // follows a linked component instead of refusing it.
        sys::dir::create_dir_all_at_following(&anchor_fd, parent).map_err(|source| {
            ConfigSaveError::CreateDirectory { path: parent.to_owned(), source: io::Error::from(source) }
        })?;

        let directory = sys::dir::open_dir(parent).map_err(|source| ConfigSaveError::CreateTemporary {
            path: parent.to_owned(),
            source: io::Error::from(source),
        })?;
        let file_name = path.file_name().unwrap_or_else(|| OsStr::new("config.toml"));
        let existing = ExistingFile::open(path);
        let mode = existing.as_ref().map(|file| file.mode);
        let mut temporary = write_temporary(
            &directory,
            parent,
            Path::new(file_name),
            file_name,
            rendered.as_bytes(),
            mode,
            existing.as_ref(),
        )?;
        temporary.persist();
        Ok(())
    }

    fn read_table(path: &Path) -> Result<Table, ConfigSaveError> {
        let fd = match sys::file::open_read(path) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(Table::new()),
            Err(source) => {
                return Err(ConfigSaveError::ReadExisting { path: path.to_owned(), source: io::Error::from(source) });
            }
        };
        let read = sys::file::read_capped(&fd, sys::file::CONFIG_READ_MAX).map_err(|source| {
            ConfigSaveError::ReadExisting { path: path.to_owned(), source: io::Error::from(source) }
        })?;
        if read.truncated {
            return Err(ConfigSaveError::TooLarge { path: path.to_owned(), cap: sys::file::CONFIG_READ_MAX });
        }
        let text = String::from_utf8(read.bytes)
            .map_err(|source| ConfigSaveError::Utf8Existing { path: path.to_owned(), source: source.utf8_error() })?;
        text.parse::<Table>().map_err(|source| ConfigSaveError::ParseExisting { path: path.to_owned(), source })
    }
}

/// Resolve a symlinked config path to the file that actually receives the
/// write. Relative link targets resolve against the link's parent. A chain is
/// followed until a non-link or a 40-hop bound.
///
/// A link that cannot be read is an error, never a fallback to the link path:
/// renaming over the link would replace it with a regular file.
fn resolve_write_path(path: &Path) -> Result<PathBuf, ConfigSaveError> {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        let stat = match sys::stat::lstat(&current) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(current),
            Err(source) => {
                return Err(ConfigSaveError::ResolveTarget { path: current, source: io::Error::from(source) });
            }
        };
        if !sys::stat::is_symlink(&stat) {
            return Ok(current);
        }
        let parent = parent_directory(&current).map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
        let Some(name) = current.file_name() else {
            return Ok(current);
        };
        let directory = sys::dir::open_dir(&parent).map_err(|source| ConfigSaveError::ResolveTarget {
            path: current.clone(),
            source: io::Error::from(source),
        })?;
        let target = sys::dir::readlinkat(&directory, Path::new(name)).map_err(|source| {
            ConfigSaveError::ResolveTarget { path: current.clone(), source: io::Error::from(source) }
        })?;
        let target = PathBuf::from(std::ffi::OsString::from_vec(target.into_bytes()));
        current = if target.is_absolute() { target } else { parent.join(target) };
    }
    Err(ConfigSaveError::ResolveTarget { path: current, source: io::Error::from(Errno::LOOP) })
}

/// The metadata of the existing target that a replacement keeps.
struct ExistingFile {
    fd: Option<OwnedFd>,
    mode: rustix::fs::Mode,
    owner: (u32, u32),
}

impl ExistingFile {
    fn open(path: &Path) -> Option<Self> {
        let fd = sys::file::open_read(path).ok();
        let stat = match &fd {
            Some(fd) => rustix::fs::fstat(fd).ok(),
            None => sys::stat::stat(path).ok(),
        }?;
        Some(Self { fd, mode: rustix::fs::Mode::from_raw_mode(stat.st_mode), owner: (stat.st_uid, stat.st_gid) })
    }
}

/// Copy every extended attribute, including a POSIX ACL, best effort.
fn copy_xattrs(source: &OwnedFd, target: &OwnedFd) {
    let Ok(names) = sys::file::flistxattr(source) else {
        return;
    };
    for name in names {
        let Ok(value) = sys::file::fgetxattr(source, &name) else {
            continue;
        };
        let _ = sys::file::fsetxattr(target, &name, &value);
    }
}

fn write_temporary(
    directory: &OwnedFd,
    parent: &Path,
    target_name: &Path,
    file_name: &OsStr,
    bytes: &[u8],
    mode: Option<rustix::fs::Mode>,
    existing: Option<&ExistingFile>,
) -> Result<TemporaryPath, ConfigSaveError> {
    for _ in 0..128 {
        let sequence = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("{}.tfm-tmp-{}-{sequence}", file_name.to_string_lossy(), sys::proc::pid());
        let name_path = Path::new(&name);
        let temp_path = parent.join(name_path);
        let file = match sys::file::create_exclusive_at(directory, name_path) {
            Ok(file) => file,
            Err(Errno::EXIST) => continue,
            Err(error) => {
                return Err(ConfigSaveError::CreateTemporary { path: temp_path, source: io::Error::from(error) });
            }
        };
        let temporary = TemporaryPath::new(temp_path.clone());
        if let Some(existing) = existing {
            // Ownership and ACLs are meaningful only where the process may set
            // them; a failure leaves the new file usable instead of failing
            // the save.
            let _ =
                rustix::fs::fchown(&file, Some(Uid::from_raw(existing.owner.0)), Some(Gid::from_raw(existing.owner.1)));
            if let Some(source) = &existing.fd {
                copy_xattrs(source, &file);
            }
        }
        if let Some(mode) = mode
            && let Err(source) = sys::file::fchmod(&file, mode)
        {
            return Err(ConfigSaveError::ChmodTemporary { path: temp_path, source: io::Error::from(source) });
        }
        if let Err(source) = sys::file::write_all(&file, bytes) {
            return Err(ConfigSaveError::WriteTemporary { path: temp_path, source: io::Error::from(source) });
        }
        if let Err(source) = sys::file::fsync(&file) {
            return Err(ConfigSaveError::SyncTemporary { path: temp_path, source: io::Error::from(source) });
        }
        drop(file);
        if let Err(source) = sys::dir::rename_at(directory, name_path, directory, target_name) {
            return Err(ConfigSaveError::ReplaceTarget {
                path: parent.join(target_name),
                source: io::Error::from(source),
            });
        }
        if let Err(source) = sys::file::fsync_dir(directory) {
            // The rename already landed, so this is not "the save failed": the
            // new settings are in place, but may not survive a crash.
            return Err(ConfigSaveError::SyncDirectoryAfterReplace {
                path: parent.to_owned(),
                source: io::Error::from(source),
            });
        }
        return Ok(temporary);
    }
    Err(ConfigSaveError::CreateTemporary {
        path: parent.to_owned(),
        source: io::Error::new(io::ErrorKind::AlreadyExists, "couldn't create a temporary settings file"),
    })
}

/// Explain why tfm could not save a setting.
#[derive(Debug)]
pub enum ConfigSaveError {
    /// The existing config file could not be read.
    ReadExisting {
        /// The config path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The existing config file is not valid UTF-8.
    Utf8Existing {
        /// The config path.
        path: PathBuf,
        /// The UTF-8 error.
        source: Utf8Error,
    },
    /// The existing config file is not valid TOML.
    ParseExisting {
        /// The config path.
        path: PathBuf,
        /// The TOML parser error.
        source: toml::de::Error,
    },
    /// The existing config file is larger than the read cap.
    TooLarge {
        /// The config path.
        path: PathBuf,
        /// The byte cap that stopped the read.
        cap: usize,
    },
    /// A config section cannot hold supported settings.
    InvalidSection {
        /// The section that could not be patched.
        section: String,
        /// The config path.
        path: PathBuf,
    },
    /// The config parent directory could not be created.
    CreateDirectory {
        /// The parent directory.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// A temporary config file could not be created.
    CreateTemporary {
        /// The intended temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary config file could not be written.
    WriteTemporary {
        /// The temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary config file could not be synced.
    SyncTemporary {
        /// The temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary config file could not take the target mode.
    ChmodTemporary {
        /// The temporary path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The temporary file could not replace the config file.
    ReplaceTarget {
        /// The config path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// A symlinked config path could not be resolved to the file it names.
    ResolveTarget {
        /// The link that failed to resolve.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The renamed config could not be made durable: the parent directory sync failed.
    ///
    /// The file already holds the new settings. Only crash durability is in
    /// doubt, so this is reported apart from a save that never landed.
    SyncDirectoryAfterReplace {
        /// The parent directory.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The config table could not be rendered as TOML.
    Serialize {
        /// The TOML serializer error.
        source: toml::ser::Error,
    },
}

impl fmt::Display for ConfigSaveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadExisting { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
            Self::Utf8Existing { path, source } => {
                write!(formatter, "couldn't read settings {}: invalid UTF-8: {source}", quoted_path(path))
            }
            Self::ParseExisting { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
            Self::TooLarge { path, cap } => {
                write!(formatter, "couldn't save settings to {}: over {cap} bytes", quoted_path(path))
            }
            Self::InvalidSection { section, path } => {
                write!(formatter, "couldn't save settings to {}: '[{section}]' must be a table", quoted_path(path))
            }
            Self::CreateDirectory { path, source } => {
                write!(formatter, "couldn't create the settings folder {}: {source}", quoted_path(path))
            }
            Self::CreateTemporary { path, source } => {
                write!(formatter, "couldn't create a temporary file at {}: {source}", quoted_path(path))
            }
            Self::WriteTemporary { path, source } => {
                write!(formatter, "couldn't write {}: {source}", quoted_path(path))
            }
            Self::SyncTemporary { path, source } => write!(formatter, "couldn't save {}: {source}", quoted_path(path)),
            Self::ChmodTemporary { path, source } => {
                write!(formatter, "couldn't set permissions on {}: {source}", quoted_path(path))
            }
            Self::ReplaceTarget { path, source } => {
                write!(formatter, "couldn't replace {}: {source}", quoted_path(path))
            }
            Self::ResolveTarget { path, source } => {
                write!(formatter, "couldn't resolve the settings link {}: {source}", quoted_path(path))
            }
            Self::SyncDirectoryAfterReplace { path, source } => write!(
                formatter,
                "settings were saved, but the settings folder {} couldn't be synced: {source}",
                quoted_path(path)
            ),
            Self::Serialize { source } => write!(formatter, "couldn't write the settings as TOML: {source}"),
        }
    }
}

impl std::error::Error for ConfigSaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ReadExisting { source, .. }
            | Self::CreateDirectory { source, .. }
            | Self::CreateTemporary { source, .. }
            | Self::WriteTemporary { source, .. }
            | Self::SyncTemporary { source, .. }
            | Self::ChmodTemporary { source, .. }
            | Self::ReplaceTarget { source, .. }
            | Self::ResolveTarget { source, .. }
            | Self::SyncDirectoryAfterReplace { source, .. } => Some(source),
            Self::Utf8Existing { source, .. } => Some(source),
            Self::ParseExisting { source, .. } => Some(source),
            Self::Serialize { source } => Some(source),
            Self::TooLarge { .. } | Self::InvalidSection { .. } => None,
        }
    }
}

/// A claimed temporary sibling, armed until the rename lands.
enum TemporaryPath {
    /// The temporary file exists and must be cleaned up on failure.
    Armed(PathBuf),
    /// The rename landed; nothing left to clean up.
    Persisted,
}

impl TemporaryPath {
    fn new(path: PathBuf) -> Self {
        Self::Armed(path)
    }

    fn persist(&mut self) {
        *self = Self::Persisted;
    }
}

impl Drop for TemporaryPath {
    fn drop(&mut self) {
        if let Self::Armed(path) = self {
            let (Some(parent), Some(name)) = (parent_directory(path), path.file_name()) else {
                return;
            };
            let Ok(directory) = sys::dir::open_dir(parent) else {
                return;
            };
            let _ = sys::dir::remove_file_at(&directory, Path::new(name));
        }
    }
}

fn parent_directory(path: &Path) -> Option<&Path> {
    path.parent().filter(|parent| !parent.as_os_str().is_empty())
}

fn patch_table(path: &Path, table: &mut Table, change: &ConfigChange) -> Result<(), ConfigSaveError> {
    let spec = spec_for(change.key()).ok_or_else(|| ConfigSaveError::InvalidSection {
        section: spec_section(change.key()),
        path: path.to_owned(),
    })?;
    match spec.section {
        "context-menu" => {
            let entry = table.entry("context-menu").or_insert_with(|| Value::Table(Table::new()));
            let Some(existing) = entry.as_table_mut() else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            if let ConfigChange::ContextMenuDocument(document) = change {
                merge_tables(existing, &document.to_toml());
            } else {
                existing.insert(spec.toml_key.to_owned(), change.toml_value());
            }
        }
        "appearance" => {
            let appearance = table.entry("appearance").or_insert_with(|| Value::Table(Table::new()));
            let Some(appearance) = appearance.as_table_mut() else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            if matches!(change.key(), ConfigKey::ThemeName | ConfigKey::ThemeMode) {
                remove_materialized_theme_palette(appearance);
            }
            appearance.insert(spec.toml_key.to_owned(), change.toml_value());
        }
        "sidebar" | "file-view" | "behavior" | "preview" | "terminal" | "status-bar" | "advanced" | "performance"
        | "notifications" | "keys" | "fun" => {
            let section = table.entry(spec.section).or_insert_with(|| Value::Table(Table::new()));
            let Some(section) = section.as_table_mut() else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            section.insert(spec.toml_key.to_owned(), change.toml_value());
        }
        section if section.starts_with("animations.") => {
            let value = change.toml_value();
            let Some(section) = section_table_mut(table, spec.section) else {
                return Err(ConfigSaveError::InvalidSection {
                    section: spec.section.to_owned(),
                    path: path.to_owned(),
                });
            };
            section.insert(spec.toml_key.to_owned(), value.clone());
            // The directory bar aliases the top-bar spec, so a save into one
            // updates an existing sibling too; otherwise the alias would win
            // on the next load and hide the change just saved.
            let alias = match spec.section {
                "animations.top-bar" => Some("animations.directory-bar"),
                "animations.directory-bar" => Some("animations.top-bar"),
                _ => None,
            };
            if let Some(alias) = alias
                && let Some(section) = existing_section_table_mut(table, alias)
            {
                section.insert(spec.toml_key.to_owned(), value);
            }
        }
        _ => return Err(ConfigSaveError::InvalidSection { section: spec.section.to_owned(), path: path.to_owned() }),
    }
    Ok(())
}

/// Resolve one existing dotted section path without creating missing tables.
fn existing_section_table_mut<'a>(table: &'a mut Table, section: &str) -> Option<&'a mut Table> {
    let mut current = table;
    for part in section.split('.') {
        current = current.get_mut(part)?.as_table_mut()?;
    }
    Some(current)
}

/// Merge a generated table into a live one. Nested tables merge, while scalars
/// and arrays the generated document owns replace the old value.
fn merge_tables(target: &mut Table, generated: &Table) {
    for (key, value) in generated {
        match (target.get_mut(key), value) {
            (Some(Value::Table(existing)), Value::Table(generated)) => merge_tables(existing, generated),
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

fn remove_materialized_theme_palette(theme: &mut Table) {
    let mut overrides = ThemeOverrides::default();
    for key in ThemeOverrides::keys() {
        let Some(value) = theme.get(key) else {
            return;
        };
        let Ok(SettingValue::Color(color)) = validate(ConfigKey::ThemeOverride(key), value) else {
            return;
        };
        if overrides.set(key, color).is_err() {
            return;
        }
    }
    if overrides.matching_builtin_palette().is_none() {
        return;
    }
    for key in ThemeOverrides::keys() {
        theme.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigChange, ConfigWriter};
    use crate::config::path::{ConfigEnvironment, ConfigLocation, ConfigOrigin};
    use crate::config::ui::{TransparentBg, UiStyle};
    use crate::icons::{IconMode, IconStyle};
    use crate::theme::{BUILT_INS, Color, ThemeMode, ThemeName, ThemeOverrides};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_PATH: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new(label: &str) -> Self {
            let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-writer-{label}-{}-{sequence}", std::process::id()));
            fs::create_dir_all(&path).expect("the test directory should be created");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn writer(path: PathBuf) -> ConfigWriter {
        ConfigWriter::new(ConfigLocation { path, origin: ConfigOrigin::Default })
    }

    fn append_overrides(contents: &mut String, overrides: &ThemeOverrides) {
        for key in ThemeOverrides::keys() {
            let color = overrides.get(key).expect("the test override should be present");
            contents.push_str(key);
            contents.push_str(" = \"");
            contents.push_str(&color.to_hex());
            contents.push_str("\"\n");
        }
    }

    fn tokyonight_overrides() -> ThemeOverrides {
        let preset =
            BUILT_INS.iter().find(|preset| preset.slug == "tokyonight").expect("the Tokyo Night preset should exist");
        ThemeOverrides::from_resolved_theme(&preset.dark)
    }

    #[test]
    fn a_missing_config_is_created_with_its_parent_directories() {
        let directory = TestDirectory::new("missing");
        let path = directory.path().join("nested").join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("[appearance]"));
        assert!(contents.contains("mode = \"light\""));
    }

    #[test]
    fn the_rendered_defaults_load_back_as_the_domain_defaults() {
        let directory = TestDirectory::new("defaults");
        let writer = writer(directory.path().join("config.toml"));

        writer.reset().expect("the defaults write");
        let loaded = crate::config::loader::load_selected(writer.location()).expect("the written defaults load");

        assert_eq!(
            loaded.config,
            crate::config::Config::default(),
            "every schema default_text still matches its domain default"
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn a_save_changes_only_the_selected_key_and_preserves_other_values() {
        let directory = TestDirectory::new("preserve");
        let path = directory.path().join("config.toml");
        fs::write(
            &path,
            "[appearance]\nname = \"github\"\nmode = \"dark\"\nbg = \"#010203\"\nnotAKey = true\n[file-view]\nanything = 42\n",
        )
        .expect("the config should be written");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::ThemeName(ThemeName::parse("dracula").expect("the theme should parse")))
            .expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("name = \"dracula\""));
        assert!(contents.contains("mode = \"dark\""));
        assert!(contents.contains("bg = \"#010203\""));
        assert!(contents.contains("notAKey = true"));
        assert!(contents.contains("[file-view]"));
        assert!(contents.contains("anything = 42"));
    }

    #[test]
    fn a_batch_save_lands_every_change_in_one_write() {
        let directory = TestDirectory::new("batch");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n[file-view]\nanything = 42\n")
            .expect("the config should be written");
        let writer = writer(path.clone());
        let mode = ConfigChange::ThemeMode(ThemeMode::Light);
        let width = ConfigChange::SidebarWidth(30);

        writer.save_all(&[&mode, &width]).expect("the batch should save");

        assert_eq!(writer.writes(), 1, "the whole batch rewrites the file once");
        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["mode"].as_str(), Some("light"));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(30));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["file-view"]["anything"].as_integer(), Some(42));
    }

    #[test]
    fn a_single_save_is_one_batch_write() {
        let directory = TestDirectory::new("single-batch");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the save should succeed");

        assert_eq!(writer.writes(), 1, "save delegates to one batch write");
        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("mode = \"light\""));
    }

    #[test]
    fn a_later_batch_change_wins_over_an_earlier_one() {
        let directory = TestDirectory::new("batch-order");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());
        let light = ConfigChange::ThemeMode(ThemeMode::Light);
        let dark = ConfigChange::ThemeMode(ThemeMode::Dark);

        writer.save_all(&[&light, &dark]).expect("the batch should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("mode = \"dark\""), "the last value wins: {contents}");
    }

    #[test]
    fn saving_a_theme_removes_a_materialized_builtin_palette() {
        let directory = TestDirectory::new("materialized-preset");
        let path = directory.path().join("config.toml");
        let mut contents = String::from("[appearance]\nname = \"tokyonight\"\n");
        append_overrides(&mut contents, &tokyonight_overrides());
        fs::write(&path, contents).expect("the config should be written");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::ThemeName(ThemeName::parse("aura").expect("the theme should parse")))
            .expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["name"].as_str(), Some("aura"));
        assert!(
            ThemeOverrides::keys().all(|key| table["appearance"].get(key).is_none()),
            "the materialized palette should be removed"
        );
    }

    #[test]
    fn saving_a_theme_preserves_a_complete_custom_palette() {
        let directory = TestDirectory::new("custom-palette");
        let path = directory.path().join("config.toml");
        let mut overrides = tokyonight_overrides();
        overrides.set("bg", Color::from_rgb(0x01, 0x02, 0x03)).expect("the background override should be known");
        let mut contents = String::from("[appearance]\nname = \"tokyonight\"\n");
        append_overrides(&mut contents, &overrides);
        fs::write(&path, contents).expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["mode"].as_str(), Some("light"));
        assert_eq!(table["appearance"]["bg"].as_str(), Some("#010203"), "the custom palette should remain intact");
        assert!(
            ThemeOverrides::keys().filter(|key| *key != "bg").all(|key| table["appearance"].get(key).is_some()),
            "the complete custom palette should remain intact"
        );
    }

    #[test]
    fn advanced_settings_save_under_the_advanced_section() {
        let directory = TestDirectory::new("advanced");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[advanced]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::DebugOverlay(true)).expect("the overlay toggle saves");
        writer
            .save(&ConfigChange::DebugOverlayCorner(crate::config::OverlayCorner::BottomRight))
            .expect("the corner saves");
        writer.save(&ConfigChange::LogLevel(crate::log::Level::Debug)).expect("the log level saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["advanced"]["debug-overlay"].as_bool(), Some(true));
        assert_eq!(table["advanced"]["debug-overlay-corner"].as_str(), Some("bottom-right"));
        assert_eq!(table["advanced"]["log-level"].as_str(), Some("debug"));
        assert_eq!(table["advanced"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Diagnostics and maintenance settings."));
        assert!(contents.contains("# Show frame statistics. Redraws once a second while idle."));
        assert!(contents.contains("# Choose where the panel sits."));
        assert!(contents.contains("# Write diagnostics to tfm.log: off, error, warn, info, or debug."));
    }

    #[test]
    fn fun_settings_save_under_the_fun_section() {
        use crate::config::{FunChange, PostEffect};

        let directory = TestDirectory::new("fun");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[fun]\nnotAKey = true\n[advanced]\ndebug-overlay = true\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::Fun(FunChange::PostProcessing(PostEffect::Sepia))).expect("the effect saves");
        writer.save(&ConfigChange::Fun(FunChange::AnimatedEffect(true))).expect("the mode saves");
        writer.save(&ConfigChange::Fun(FunChange::Intensity(70))).expect("the intensity saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["fun"]["post-processing"].as_str(), Some("sepia"), "an earlier Fun key survives");
        assert_eq!(table["fun"]["animated-effect"].as_bool(), Some(true));
        assert_eq!(table["fun"]["intensity"].as_integer(), Some(70));
        assert_eq!(table["fun"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["advanced"]["debug-overlay"].as_bool(), Some(true), "other sections survive");
        assert!(contents.contains("# Post-processing settings."));
        assert!(contents.contains("# Pick a post-processing effect, or none."));
    }

    #[test]
    fn icon_effect_settings_save_under_the_appearance_section() {
        use crate::config::{IconEffect, IconEffectChange, IconEffectDirection};

        let directory = TestDirectory::new("appearance-icon");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n[advanced]\ndebug-overlay = true\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::IconEffect(IconEffectChange::Effect(IconEffect::Shadow)))
            .expect("the icon effect saves");
        writer.save(&ConfigChange::IconEffect(IconEffectChange::Intensity(80))).expect("the icon intensity saves");
        writer
            .save(&ConfigChange::IconEffect(IconEffectChange::Direction(IconEffectDirection::UpLeft)))
            .expect("the icon direction saves");
        writer.save(&ConfigChange::IconEffect(IconEffectChange::Spread(45))).expect("the icon spread saves");
        writer.save(&ConfigChange::IconEffect(IconEffectChange::Block(6))).expect("the icon block saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["icon-effect"].as_str(), Some("shadow"));
        assert_eq!(table["appearance"]["icon-effect-intensity"].as_integer(), Some(80));
        assert_eq!(table["appearance"]["icon-effect-direction"].as_str(), Some("up-left"));
        assert_eq!(table["appearance"]["icon-effect-spread"].as_integer(), Some(45));
        assert_eq!(table["appearance"]["icon-effect-block"].as_integer(), Some(6));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["advanced"]["debug-overlay"].as_bool(), Some(true), "other sections survive");
        assert!(contents.contains("# Apply a baked effect to raster icons; glyphs and thumbnails stay plain."));
    }

    #[test]
    fn windowed_rendering_saves_under_the_performance_section() {
        let directory = TestDirectory::new("performance");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[performance]\nnotAKey = true\n[status-bar]\nenabled = false\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WindowedRendering(false)).expect("the toggle saves");
        writer.save(&ConfigChange::StreamedLoading(false)).expect("the streaming toggle saves");
        writer.save(&ConfigChange::SmoothScrolling(false)).expect("the smooth toggle saves");
        writer.save(&ConfigChange::SmoothScrollMs(240)).expect("the budget saves");
        writer.save(&ConfigChange::IconCache(crate::thumbs::CacheMode::Memory)).expect("the icon cache saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["performance"]["windowed-rendering"].as_bool(), Some(false));
        assert_eq!(table["performance"]["streamed-loading"].as_bool(), Some(false));
        assert_eq!(table["behavior"]["smooth-scrolling"].as_bool(), Some(false));
        assert_eq!(table["behavior"]["smooth-scroll-ms"].as_integer(), Some(240));
        assert_eq!(table["performance"]["icon-cache"].as_str(), Some("memory"));
        assert_eq!(table["performance"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["status-bar"]["enabled"].as_bool(), Some(false), "other sections survive");
        assert!(contents.contains("# Cache and rendering settings."));
        assert!(contents.contains("# Draw only the visible rows plus a few more."));
        assert!(contents.contains("# Off draws every file, which uses more memory in huge folders."));
        assert!(contents.contains("# Show files and search results page by page as they arrive."));
        assert!(contents.contains("# Off waits for the whole folder before the first item."));
        assert!(contents.contains("# Glide wheel notches and focus reveals instead of jumping."));
        assert!(contents.contains("# How long a scroll takes to settle, from 0 to 800; 0 is instant."));
    }

    #[test]
    fn notification_settings_save_under_the_notifications_section() {
        let directory = TestDirectory::new("notifications");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[notifications]\nnotAKey = true\n[file-view]\nfolder-icons = false\n")
            .expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::NotificationDurationMs(2500)).expect("the duration saves");
        writer
            .save(&ConfigChange::NotificationDesktop(crate::config::DesktopNoticePolicy::Off))
            .expect("the policy saves");
        writer.save(&ConfigChange::NotificationAnimation(false)).expect("the animation flag saves");
        writer
            .save(&ConfigChange::NotificationVerbosity(crate::config::notification::NotificationVerbosity::Errors))
            .expect("the verbosity saves");
        writer
            .save(&ConfigChange::NotificationPosition(crate::config::notification::ToastPosition::BottomLeft))
            .expect("the position saves");
        writer
            .save(&ConfigChange::NotificationBarStyle(crate::config::notification::BarStyle::Chevrons))
            .expect("the bar style saves");
        writer.save(&ConfigChange::NotificationShowIcons(true)).expect("the icon column saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["notifications"]["duration-ms"].as_integer(), Some(2500));
        assert_eq!(table["notifications"]["desktop"].as_str(), Some("off"));
        assert_eq!(table["notifications"]["animation"].as_bool(), Some(false));
        assert_eq!(table["notifications"]["verbosity"].as_str(), Some("errors"));
        assert_eq!(table["notifications"]["position"].as_str(), Some("bottom-left"));
        assert_eq!(table["notifications"]["bar-style"].as_str(), Some("chevrons"));
        assert_eq!(table["notifications"]["show-icons"].as_bool(), Some(true));
        assert_eq!(table["notifications"]["notAKey"].as_bool(), Some(true));
        assert_eq!(table["file-view"]["folder-icons"].as_bool(), Some(false), "other sections survive");
        assert!(contents.contains("# Notification settings."));
        assert!(contents.contains("# Milliseconds a toast stays, from 1000 to 10000."));
    }

    #[test]
    fn size_units_saves_under_appearance_and_migrates_the_old_status_format() {
        use crate::config::SizeUnits;

        let directory = TestDirectory::new("size-units");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[status-bar]\nsize-format = \"human\"\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::SizeUnits(SizeUnits::Binary)).expect("the units save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["size-units"].as_str(), Some("binary"));
        assert!(
            table.get("status-bar").and_then(toml::Value::as_table).is_none_or(|bar| !bar.contains_key("size-format")),
            "the old key moved"
        );
    }

    #[test]
    fn the_ui_style_saves_under_the_appearance_section() {
        let directory = TestDirectory::new("ui-style");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::UiStyle(UiStyle::Outline)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["ui-style"].as_str(), Some("outline"));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Choose solid or outlined surfaces."));
    }

    #[test]
    fn the_transparent_bg_saves_its_canonical_name_under_appearance() {
        let directory = TestDirectory::new("transparent-bg");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::TransparentBg(TransparentBg::Force)).expect("the mode should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["transparent-bg"].as_str(), Some("force"));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Show your terminal background behind the app; off keeps the set color."));
    }

    #[test]
    fn the_scrim_settings_save_under_appearance() {
        let directory = TestDirectory::new("scrim-settings");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nscrim = \"dim\"\nscrim-dim = 40\n").expect("the legacy config should be written");
        let writer = writer(path.clone());
        let style = ConfigChange::ScrimStyle(crate::config::ScrimStyle::None);
        let strength = ConfigChange::ScrimStrength(60);

        writer.save_all(&[&style, &strength]).expect("both scrim settings should save");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["scrim-style"].as_str(), Some("none"));
        assert_eq!(table["appearance"]["scrim-strength"].as_integer(), Some(60));
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn saving_normalizes_the_legacy_ui_transparent_bg() {
        let directory = TestDirectory::new("transparent-bg-legacy");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\ntransparent-bg = true\n").expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::TransparentBg(TransparentBg::Off)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["transparent-bg"].as_str(), Some("off"), "the changed value wins");
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn icon_settings_save_under_the_appearance_section() {
        let directory = TestDirectory::new("icon-settings");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::IconStyle(IconStyle::Outline)).expect("the icon style should save");
        writer.save(&ConfigChange::IconMode(IconMode::Glyph)).expect("the icon mode should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["icon-style"].as_str(), Some("outline"));
        assert_eq!(table["appearance"]["icon-mode"].as_str(), Some("glyph"));
        assert_eq!(table["appearance"]["notAKey"].as_bool(), Some(true));
    }

    #[test]
    fn the_file_view_folder_icons_flag_saves() {
        let directory = TestDirectory::new("folder-icons");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[file-view]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::FolderIcons(false)).expect("the folder icons flag should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["file-view"]["folder-icons"].as_bool(), Some(false));
        assert_eq!(table["file-view"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Show identity, lock, and link artwork on folder tiles."));
    }

    #[test]
    fn a_browser_preference_saves_under_its_file_view_key() {
        use crate::browser::BrowserPreferenceChange;

        let directory = TestDirectory::new("browser-preference");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[file-view]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::BrowserPreference(BrowserPreferenceChange::ShowHidden(true)))
            .expect("the hidden-file preference saves");
        writer
            .save(&ConfigChange::BrowserPreference(BrowserPreferenceChange::Zoom(2)))
            .expect("the zoom preference saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["file-view"]["show-hidden"].as_bool(), Some(true));
        assert_eq!(table["file-view"]["zoom"].as_integer(), Some(2));
        assert_eq!(table["file-view"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Show dotfiles in the file area."));
    }

    #[test]
    fn the_panel_enable_flags_save_under_their_sections() {
        let directory = TestDirectory::new("panel-enable");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[sidebar]\n\n[terminal]\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::SidebarEnabled(false)).expect("the sidebar flag should save");
        writer.save(&ConfigChange::TerminalEnabled(false)).expect("the terminal flag should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["sidebar"]["enabled"].as_bool(), Some(false));
        assert_eq!(table["terminal"]["enabled"].as_bool(), Some(false));
        assert!(contents.contains("# Show the places sidebar."));
        assert!(contents.contains("# Allow the terminal drawer to open."));
    }

    #[test]
    fn sidebar_flags_save_under_the_sidebar_section() {
        let directory = TestDirectory::new("sidebar-flags");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[sidebar]\nsidebar-width = 30\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::SidebarSectionTitles(true)).expect("the titles flag should save");
        writer
            .save(&ConfigChange::SidebarTitlePosition(crate::config::TitlePosition::Right))
            .expect("the title position should save");
        writer.save(&ConfigChange::SidebarTitle(crate::config::SidebarTitle::None)).expect("the title should save");
        writer.save(&ConfigChange::SidebarShowUserDirs(false)).expect("the user-dirs flag should save");
        writer.save(&ConfigChange::SidebarShowBookmarks(false)).expect("the bookmarks flag should save");
        writer.save(&ConfigChange::SidebarShowDevices(false)).expect("the devices flag should save");
        writer.save(&ConfigChange::SidebarFolderIcons(false)).expect("the folder icons flag should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["sidebar"]["section-titles"].as_bool(), Some(true));
        assert_eq!(table["sidebar"]["section-title-position"].as_str(), Some("right"));
        assert_eq!(table["sidebar"]["title"].as_str(), Some("none"));
        assert_eq!(table["sidebar"]["show-user-dirs"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["show-bookmarks"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["show-devices"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["folder-icons"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(30));
        assert_eq!(table["sidebar"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Name each sidebar group instead of using dividers."));
    }

    #[test]
    fn status_bar_settings_save_under_the_status_bar_section() {
        use crate::config::{Alignment, BarPosition, CountStyle, StatusClick, StatusSurface};

        let directory = TestDirectory::new("status-bar");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[status-bar]\nnotAKey = true\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::StatusBarAlign(Alignment::Right)).expect("the alignment saves");
        writer.save(&ConfigChange::StatusBarPadding(3)).expect("the padding saves");
        writer.save(&ConfigChange::StatusBarSurface(StatusSurface::Transparent)).expect("the surface saves");
        writer.save(&ConfigChange::StatusBarClick(StatusClick::InvertSelection)).expect("the click saves");
        writer.save(&ConfigChange::StatusBarCount(CountStyle::Selected)).expect("the count style saves");
        writer.save(&ConfigChange::StatusBarPosition(BarPosition::Top)).expect("the position saves");
        writer.save(&ConfigChange::StatusBarTransient(false)).expect("the transient toggle saves");
        writer.save(&ConfigChange::StatusBarTransientMs(4000)).expect("the timeout saves");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["status-bar"]["align"].as_str(), Some("right"));
        assert_eq!(table["status-bar"]["padding"].as_integer(), Some(3));
        assert_eq!(table["status-bar"]["surface"].as_str(), Some("transparent"));
        assert_eq!(table["status-bar"]["click-action"].as_str(), Some("invert-selection"));
        assert_eq!(table["status-bar"]["count"].as_str(), Some("selected"));
        assert_eq!(table["status-bar"]["position"].as_str(), Some("top"));
        assert_eq!(table["status-bar"]["transient"].as_bool(), Some(false));
        assert_eq!(table["status-bar"]["transient-ms"].as_integer(), Some(4000));
        assert_eq!(table["status-bar"]["notAKey"].as_bool(), Some(true));
        assert!(contents.contains("# Status bar settings."));
    }

    #[test]
    fn a_preset_save_leaves_explicit_search_preferences_untouched() {
        let directory = TestDirectory::new("search-flags");
        let path = directory.path().join("config.toml");
        fs::write(&path, "").expect("write");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::TypeToSearch(false)).expect("the flag should save");
        writer.save(&ConfigChange::SearchArrowNavigation(false)).expect("the flag should save");
        writer.save(&ConfigChange::RecursiveSearch(true)).expect("the flag should save");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["type-to-search"].as_bool(), Some(false));
        assert_eq!(table["file-view"]["navigate-during-search"].as_bool(), Some(false));
        assert_eq!(table["file-view"]["recursive-search"].as_bool(), Some(true));

        writer.save(&ConfigChange::KeymapPreset(crate::keys::presets::KeymapPreset::Yazi)).expect("the preset saves");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["keys"]["preset"].as_str(), Some("yazi"));
        assert_eq!(table["file-view"]["type-to-search"].as_bool(), Some(false), "the explicit value survives");

        writer.save(&ConfigChange::KeymapPreset(crate::keys::presets::KeymapPreset::Tfm)).expect("the preset saves");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["type-to-search"].as_bool(), Some(false), "still the explicit value");
    }

    #[test]
    fn saving_normalizes_renamed_legacy_sidebar_flags() {
        let directory = TestDirectory::new("sidebar-legacy-normalize");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nsidebar-section-titles = true\nsidebar-show-devices = false\n")
            .expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::SidebarWidth(28)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["sidebar"]["section-titles"].as_bool(), Some(true), "the renamed key lands correctly");
        assert_eq!(table["sidebar"]["show-devices"].as_bool(), Some(false));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(28));
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn saving_moves_a_key_out_of_its_current_section() {
        let directory = TestDirectory::new("current-section-move");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[appearance]\nthumbnail-fit = \"stretch\"\n").expect("the config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the unrelated save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["thumbnail-fit"].as_str(), Some("stretch"), "the key lands in file-view");
        assert!(table["appearance"].get("thumbnail-fit").is_none(), "the old location is gone");

        writer.save(&ConfigChange::ThumbnailFit(crate::config::ThumbnailFit::Crop)).expect("the fit should save");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["thumbnail-fit"].as_str(), Some("crop"), "a fit change writes to file-view");
    }

    #[test]
    fn an_unrelated_save_rewrites_legacy_spellings_canonically() {
        let directory = TestDirectory::new("legacy-canonical");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nsidebar-title = true\ntransparent-bg = \"on\"\nforced-glyphs = true\n")
            .expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the unrelated save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["sidebar"]["title"].as_str(), Some("tfm"), "the boolean title becomes its mode");
        assert_eq!(table["appearance"]["transparent-bg"].as_str(), Some("force"), "\"on\" becomes force");
        assert_eq!(table["appearance"]["icon-mode"].as_str(), Some("glyph"), "forced glyphs become glyph mode");
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn every_written_section_and_key_carries_its_help_comment() {
        use crate::config::schema::specs;

        let directory = TestDirectory::new("comment-coverage");
        let path = directory.path().join("config.toml");
        writer(path.clone()).reset().expect("the default document should save");
        let contents = fs::read_to_string(&path).expect("the config should exist");

        let mut section = String::new();
        let mut comments: Vec<String> = Vec::new();
        let mut previous = String::from("# (start)");
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                assert!(previous.starts_with("# "), "section {trimmed} needs a header comment");
                section = trimmed.trim_matches(['[', ']']).to_owned();
                comments.clear();
            } else if let Some(comment) = trimmed.strip_prefix("# ") {
                comments.push(comment.to_owned());
            } else if let Some((key, _)) = trimmed.split_once('=') {
                let key = key.trim().trim_matches('"');
                if let Some(spec) = specs().find(|spec| spec.section == section && spec.toml_key == key) {
                    assert!(
                        comments.iter().any(|comment| comment == spec.help),
                        "{section}.{key} should carry its help comment"
                    );
                }
                comments.clear();
            }
            previous = trimmed.to_owned();
        }
    }

    #[test]
    fn saving_keeps_the_surface_value_over_a_legacy_duplicate() {
        let directory = TestDirectory::new("duplicate-save");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[browser]\ntile-gap = 2\n[file-view]\ntile-gap = 4\n").expect("write");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WheelStep(3)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["tile-gap"].as_integer(), Some(4), "the live value survives");
        assert!(table.get("browser").is_none(), "the losing legacy duplicate is dropped");
    }

    #[test]
    fn normalize_leaves_non_table_legacy_sections_alone() {
        let directory = TestDirectory::new("non-table-legacy");
        let path = directory.path().join("config.toml");
        fs::write(&path, "browser = true\n[ui]\nsidebar-width = 32\n").expect("write");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WheelStep(2)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["browser"].as_bool(), Some(true), "unknown shapes survive untouched");
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(32));
        assert!(table.get("ui").is_none());
    }

    #[test]
    fn a_multiline_string_value_is_never_split_by_an_injected_comment() {
        let directory = TestDirectory::new("multiline-shell");
        let path = directory.path().join("config.toml");
        let shell = "bash -lc\n[file-view]\nsort = \"size\"\n";
        writer(path.clone()).save(&ConfigChange::TerminalShell(shell.to_owned())).expect("the shell should save");

        let contents = fs::read_to_string(&path).expect("read");
        let table: toml::Table = contents.parse().expect("the saved config stays valid TOML");
        assert_eq!(table["terminal"]["shell"].as_str(), Some(shell), "no comment lands inside the string");
    }

    fn load_at(path: &Path) -> crate::config::Config {
        let environment = ConfigEnvironment { xdg_config_home: None, home: None, tfm_config: Some(path.to_owned()) };
        crate::config::load_with_environment(None, &environment).expect("the config should load").config
    }

    #[test]
    fn a_save_keeps_the_duplicate_legacy_winner_the_loader_chose() {
        let directory = TestDirectory::new("legacy-precedence");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[browser]\nshow-hidden = true\n[theme]\nshow-hidden = false\n").expect("write");
        let before = load_at(&path).browser.show_hidden();

        writer(path.clone()).save(&ConfigChange::WheelStep(3)).expect("the save should succeed");

        assert_eq!(load_at(&path).browser.show_hidden(), before, "the save must not flip the winning duplicate");
    }

    #[test]
    fn normalize_keeps_a_legacy_value_when_the_target_is_invalid() {
        let directory = TestDirectory::new("legacy-invalid-target");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[file-view]\nshow-hidden = \"nope\"\n[browser]\nshow-hidden = true\n").expect("write");

        writer(path.clone()).save(&ConfigChange::WheelStep(3)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["browser"]["show-hidden"].as_bool(), Some(true), "the legacy value survives");
        assert!(load_at(&path).browser.show_hidden(), "the invalid current value does not shadow it");
    }

    #[test]
    fn saving_a_theme_removes_a_legacy_materialized_palette() {
        let directory = TestDirectory::new("legacy-materialized-save");
        let path = directory.path().join("config.toml");
        let mut contents = String::from("[theme]\nname = \"tokyonight\"\n");
        append_overrides(&mut contents, &tokyonight_overrides());
        fs::write(&path, contents).expect("write");
        let writer = writer(path.clone());

        writer
            .save(&ConfigChange::ThemeName(ThemeName::parse("aura").expect("the theme should parse")))
            .expect("the config should save");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["name"].as_str(), Some("aura"));
        assert!(
            ThemeOverrides::keys().all(|key| table["appearance"].get(key).is_none()),
            "the materialized palette should be gone"
        );
        assert!(table.get("theme").is_none());
    }

    #[test]
    fn saving_normalizes_legacy_sections_and_keeps_unknown_keys() {
        let directory = TestDirectory::new("normalize");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[browser]\ntile-gap = 2\ndouble-click-ms = 150\nnotAKey = true\n[ui]\nsidebar-width = 32\n")
            .expect("the legacy config should be written");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::WheelStep(3)).expect("the save should succeed");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["tile-gap"].as_integer(), Some(2));
        assert_eq!(table["behavior"]["double-click-ms"].as_integer(), Some(150));
        assert_eq!(table["behavior"]["wheel-step"].as_integer(), Some(3));
        assert_eq!(table["sidebar"]["sidebar-width"].as_integer(), Some(32));
        assert_eq!(table["browser"]["notAKey"].as_bool(), Some(true), "unknown keys stay where they were");
        assert!(table.get("ui").is_none(), "the emptied legacy section is gone");
    }

    #[test]
    fn a_non_table_ui_section_reports_a_typed_save_error() {
        let directory = TestDirectory::new("invalid-ui-section");
        let path = directory.path().join("config.toml");
        fs::write(&path, "appearance = true\n").expect("the config should be written");
        let writer = writer(path);

        let error =
            writer.save(&ConfigChange::UiStyle(UiStyle::Outline)).expect_err("a non-table UI section should fail");

        assert!(matches!(error, super::ConfigSaveError::InvalidSection { .. }));
    }

    #[test]
    fn every_integer_schema_default_parses() {
        use crate::config::schema::{SettingKind, specs};

        for spec in specs() {
            if spec.kind == SettingKind::Integer {
                assert!(
                    spec.default_text.parse::<i64>().is_ok(),
                    "{:?} default {:?} must parse, or the default table drops it",
                    spec.key,
                    spec.default_text
                );
            }
        }
    }

    #[test]
    fn generated_comments_describe_supported_settings() {
        let directory = TestDirectory::new("comments");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::System)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        assert!(contents.contains("# Choose dark or light, or let the terminal decide."));
        assert!(!contents.contains("# Applies now."));
    }

    #[test]
    fn invalid_existing_toml_is_not_overwritten() {
        let directory = TestDirectory::new("invalid");
        let path = directory.path().join("config.toml");
        let original = "[theme\nname = \"github\"\n";
        fs::write(&path, original).expect("the config should be written");
        let writer = writer(path.clone());

        let error = writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect_err("invalid TOML should fail");

        assert!(matches!(error, super::ConfigSaveError::ParseExisting { .. }));
        assert_eq!(fs::read_to_string(path).expect("the config should exist"), original);
    }

    #[test]
    fn a_successful_save_leaves_no_temporary_file() {
        let directory = TestDirectory::new("temporary");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let entries: Vec<_> = fs::read_dir(directory.path())
            .expect("the directory should be readable")
            .map(|entry| entry.expect("the entry should be readable").file_name())
            .collect();
        assert_eq!(entries, [path.file_name().expect("the config should have a file name")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_temporary_write_leaves_the_original_target_intact() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TestDirectory::new("failed-write");
        let path = directory.path().join("config.toml");
        let original = "[appearance]\nname = \"github\"\n";
        fs::write(&path, original).expect("the config should be written");
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o500))
            .expect("the directory permissions should change");
        if crate::sys::proc::uid() == 0 {
            // Root keeps directory write access regardless of permission bits.
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
                .expect("the directory permissions should be restored");
            return;
        }
        let writer = writer(path.clone());

        let error =
            writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect_err("the temporary write should fail");

        assert!(matches!(error, super::ConfigSaveError::CreateTemporary { .. }));
        assert_eq!(fs::read_to_string(path).expect("the config should exist"), original);
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
            .expect("the directory permissions should be restored");
    }

    #[test]
    fn the_saved_file_parses_back_to_the_expected_setting() {
        let directory = TestDirectory::new("round-trip");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("the config should save");

        let contents = fs::read_to_string(path).expect("the config should exist");
        let table = contents.parse::<toml::Table>().expect("the config should parse");
        assert_eq!(table["appearance"]["mode"].as_str(), Some("light"));
    }

    #[test]
    fn saving_a_top_bar_animation_updates_an_existing_directory_bar_alias() {
        use crate::config::animation::{AnimationField, AnimationSurface, AnimationValue};
        use crate::config::settings::{
            SettingDirection, SettingsContext, SettingsInputs, SettingsModel, SettingsRowId,
        };

        let directory = TestDirectory::new("animation-alias-write");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[animations.top-bar]\nfade = 20\nms = 300\n[animations.directory-bar]\nfade = 80\n")
            .expect("write");
        let writer = writer(path.clone());
        let mut animations = crate::config::AnimationSettings::default();
        animations.set(AnimationSurface::TopBar, AnimationValue::Enabled(true));
        let context = SettingsContext::new(SettingsInputs { animations, ..Default::default() });
        let model = SettingsModel::new(crate::theme::ThemeSettings::default());
        let row = SettingsRowId::Animation(AnimationSurface::TopBar, AnimationField::Fade);
        let adjustment = model.adjust(row, SettingDirection::Next, &context).expect("the Settings row adjusts");

        writer.save(&adjustment.change).expect("the animation change saves");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["animations"]["top-bar"]["fade"].as_integer(), Some(0));
        assert_eq!(table["animations"]["directory-bar"]["fade"].as_integer(), Some(0), "the alias follows");
        assert_eq!(table["animations"]["top-bar"]["ms"].as_integer(), Some(300), "other fields survive");
        assert_eq!(load_at(&path).animations.spec(AnimationSurface::TopBar).fade(), 0, "round-trip loads the change");
    }

    #[test]
    fn resetting_restores_default_animations_and_round_trips() {
        use crate::config::animation::{AnimationField, AnimationKey, AnimationSurface, AnimationValue};

        let directory = TestDirectory::new("animation-reset");
        let path = directory.path().join("config.toml");
        let writer = writer(path.clone());
        let key = AnimationKey::new(AnimationSurface::TopBar, AnimationField::Fade);
        writer.save(&ConfigChange::Animation(key, AnimationValue::Fade(40))).expect("the change saves");
        writer.reset().expect("the reset saves");

        let loaded = load_at(&path);
        assert_eq!(loaded, crate::config::Config::default(), "reset restores every default animation");
    }

    #[test]
    fn moved_current_section_values_keep_precedence_over_legacy_duplicates() {
        let directory = TestDirectory::new("moved-precedence");
        let path = directory.path().join("config.toml");
        fs::write(
            &path,
            "[appearance]\nthumbnail-fit = \"crop\"\nforced-glyphs = true\n[browser]\nthumbnail-fit = \"stretch\"\n[theme]\nforced-glyphs = false\n",
        )
        .expect("write");
        let before = load_at(&path);
        assert_eq!(before.browser.thumbnail_fit(), crate::config::ThumbnailFit::Crop);
        assert_eq!(before.icons.mode(), IconMode::Glyph);

        writer(path.clone()).save(&ConfigChange::WheelStep(3)).expect("the save succeeds");

        let after = load_at(&path);
        assert_eq!(after.browser.thumbnail_fit(), before.browser.thumbnail_fit(), "the winning moved value survives");
        assert_eq!(after.icons.mode(), before.icons.mode(), "the winning moved icon mode survives");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["file-view"]["thumbnail-fit"].as_str(), Some("crop"));
        assert_eq!(table["appearance"]["icon-mode"].as_str(), Some("glyph"));
    }

    #[test]
    fn follow_terminal_saves_as_a_theme_name_without_flipping_precedence() {
        let directory = TestDirectory::new("follow-terminal-save");
        let path = directory.path().join("config.toml");
        fs::write(&path, "[ui]\nfollow-terminal = true\n").expect("write");
        let config_writer = writer(path.clone());

        config_writer.save(&ConfigChange::WheelStep(3)).expect("the save succeeds");

        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["name"].as_str(), Some("system"));
        assert!(table.get("ui").is_none(), "the legacy section is gone");
        assert!(load_at(&path).theme.name().is_system(), "the save and load agree");

        let path = directory.path().join("explicit.toml");
        fs::write(&path, "[appearance]\nname = \"github\"\n[ui]\nfollow-terminal = true\n").expect("write");
        let before = load_at(&path);
        writer(path.clone()).save(&ConfigChange::WheelStep(3)).expect("the save succeeds");
        assert_eq!(before.theme.name().as_str(), "github");
        assert_eq!(load_at(&path).theme.name().as_str(), "github", "the explicit theme keeps winning");

        let path = directory.path().join("false.toml");
        fs::write(&path, "[ui]\nfollow-terminal = false\n").expect("write");
        writer(path.clone()).save(&ConfigChange::WheelStep(3)).expect("the save succeeds");
        let table: toml::Table = fs::read_to_string(&path).expect("read").parse().expect("parse");
        assert_eq!(table["appearance"]["name"].as_str(), Some(ThemeName::default().as_str()));
    }
}

#[cfg(test)]
mod review_tests {
    use super::{ConfigChange, ConfigWriter};
    use crate::config::ConfigLocation;
    use crate::config::ConfigOrigin;
    use crate::theme::ThemeMode;
    use std::fs;
    use std::path::Path;

    #[test]
    fn saving_keeps_a_symlinked_config_a_link() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-symlink-{}", std::process::id()));
        let target = directory.join("dotfiles.toml");
        let link = directory.join("config.toml");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        fs::write(&target, "[appearance]\nname = \"github\"\n").expect("target");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        let writer = ConfigWriter::new(ConfigLocation { path: link.clone(), origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");
        assert!(fs::symlink_metadata(&link).expect("link").file_type().is_symlink(), "the link stays a link");
        assert!(fs::read_to_string(&target).expect("target").contains("mode = \"light\""), "the target receives it");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_preserves_the_target_mode_through_a_relative_link() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = std::env::temp_dir().join(format!("tfm-writer-symlink-mode-{}", std::process::id()));
        let real = directory.join("real");
        let link = directory.join("config.toml");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&real).expect("directory");
        fs::write(real.join("dotfiles.toml"), "[appearance]\nname = \"github\"\n").expect("target");
        fs::set_permissions(real.join("dotfiles.toml"), fs::Permissions::from_mode(0o640)).expect("mode");
        symlink(Path::new("real/dotfiles.toml"), &link).expect("relative link");
        let writer = ConfigWriter::new(ConfigLocation { path: link, origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");
        let mode = fs::metadata(real.join("dotfiles.toml")).expect("target").permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "the target keeps its mode");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_symlink_loop_is_reported_instead_of_replacing_the_link() {
        use std::os::unix::fs::symlink;
        let directory = std::env::temp_dir().join(format!("tfm-writer-loop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let first = directory.join("first.toml");
        let second = directory.join("second.toml");
        symlink(&second, &first).expect("first link");
        symlink(&first, &second).expect("second link");
        let error = super::resolve_write_path(&first).expect_err("a loop cannot resolve");
        assert!(matches!(error, super::ConfigSaveError::ResolveTarget { .. }), "{error}");
        assert!(fs::symlink_metadata(&first).expect("link").file_type().is_symlink(), "the link stays a link");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_config_over_the_read_cap_reports_a_save_error() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-too-large-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let path = directory.join("config.toml");
        fs::write(&path, "x".repeat(crate::sys::file::CONFIG_READ_MAX + 1)).expect("large file");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });
        let error = writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect_err("too large");
        assert!(matches!(error, super::ConfigSaveError::TooLarge { .. }), "{error}");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_directory_sync_failure_reads_as_saved_but_not_durable() {
        let error = super::ConfigSaveError::SyncDirectoryAfterReplace {
            path: std::path::PathBuf::from("/tmp/tfm"),
            source: std::io::Error::other("denied"),
        };
        let text = error.to_string();
        assert!(text.contains("were saved"), "the write already landed: {text}");
        assert!(text.contains("couldn't be synced"), "the durability failure stays visible: {text}");
    }

    #[test]
    fn identical_keys_in_two_sections_each_get_their_comment() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-comments-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let path = directory.join("config.toml");
        fs::write(&path, "[status-bar]\nenabled = false\n[context-menu]\nenabled = true\n").expect("config");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::NotificationDurationMs(2500)).expect("save");
        let text = fs::read_to_string(&path).expect("config");
        let commented = text
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[1].starts_with("enabled =") && pair[0].starts_with("# "))
            .count();
        assert_eq!(commented, 2, "both sections keep their own enabled comment:\n{text}");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_through_a_symlinked_parent_directories_creates_the_target() {
        use std::os::unix::fs::symlink;

        let directory = std::env::temp_dir().join(format!("tfm-writer-parent-link-{}", std::process::id()));
        let real = directory.join("real");
        let link = directory.join("linked");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&real).expect("directory");
        symlink(&real, &link).expect("parent link");
        let writer = ConfigWriter::new(ConfigLocation {
            path: link.join("tfm").join("config.toml"),
            origin: ConfigOrigin::Default,
        });

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");

        assert!(fs::symlink_metadata(&link).expect("link").file_type().is_symlink(), "the parent link stays");
        let target = real.join("tfm").join("config.toml");
        assert!(fs::read_to_string(&target).expect("target").contains("mode = \"light\""));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_a_dangling_link_creates_its_target_and_keeps_the_link() {
        use std::os::unix::fs::symlink;
        let directory = std::env::temp_dir().join(format!("tfm-writer-dangling-{}", std::process::id()));
        let target = directory.join("missing").join("config.toml");
        let link = directory.join("config.toml");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        symlink(Path::new("missing/config.toml"), &link).expect("dangling link");
        let writer = ConfigWriter::new(ConfigLocation { path: link.clone(), origin: ConfigOrigin::Default });
        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");
        assert!(fs::symlink_metadata(&link).expect("link").file_type().is_symlink(), "the link stays");
        assert!(fs::read_to_string(&target).expect("target").contains("mode = \"light\""));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_preserves_mode_ownership_and_extended_attributes() {
        use std::ffi::CString;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let directory = std::env::temp_dir().join(format!("tfm-writer-xattr-{}", std::process::id()));
        let path = directory.join("config.toml");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        fs::write(&path, "[appearance]\nname = \"github\"\n").expect("target");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("mode");
        let before = fs::metadata(&path).expect("target metadata");
        let fd = crate::sys::file::open_read(&path).expect("open target");
        let name = CString::new("user.tfm-test").expect("xattr name");
        crate::sys::file::fsetxattr(&fd, &name, b"kept").expect("set xattr");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });

        writer.save(&ConfigChange::ThemeMode(ThemeMode::Light)).expect("save");

        let after = fs::metadata(&path).expect("target");
        assert_eq!(after.permissions().mode() & 0o777, 0o640, "the target keeps its mode");
        assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()), "the target keeps its owner");
        let fd = crate::sys::file::open_read(&path).expect("reopen target");
        assert_eq!(crate::sys::file::fgetxattr(&fd, &name).expect("xattr reads"), b"kept");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn saving_a_context_document_merges_and_keeps_unknown_keys() {
        let directory = std::env::temp_dir().join(format!("tfm-writer-context-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let path = directory.join("config.toml");
        fs::write(
            &path,
            "[context-menu]\nunknown-top = true\n\n[context-menu.layout]\nfiles = [\"open\"]\nunknown-surface = [\"x\"]\n\n[pick]\nfoo = 1\n",
        )
        .expect("config");
        let writer = ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default });
        let document = crate::config::ContextMenuSettings::default();
        writer.save(&ConfigChange::ContextMenuDocument(document)).expect("save");
        let table: toml::Table = fs::read_to_string(&path).expect("config").parse().expect("parse");
        assert_eq!(table["context-menu"]["unknown-top"].as_bool(), Some(true));
        assert_eq!(table["context-menu"]["layout"]["unknown-surface"][0].as_str(), Some("x"));
        assert_eq!(table["pick"]["foo"].as_integer(), Some(1));
        assert!(table["context-menu"]["layout"]["files"].as_array().is_some());
        let _ = fs::remove_dir_all(&directory);
    }
}
