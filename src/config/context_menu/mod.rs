//! The right-click menu document shared by config, browser, and shell.
//!
//! This leaf module owns the surfaces, the built-in command catalog, the tagged
//! entry list, custom commands, token parsing and writing, validation, and
//! command expansion. It never imports `shell`.
//!
//! ## Invariants
//!
//! - A layout store holds at most [`MAX_SURFACE_ENTRIES`] entries; a submenu
//!   holds at most [`MAX_SUBMENU_ENTRIES`].
//! - Duplicate commands collapse to the first occurrence.
//! - A missing surface uses its default list.
//! - Unknown tokens and unknown command slugs warn and are skipped.
//! - A custom command stays defined even when every layout that named it is
//!   missing.
//! - Ids are session-local; config stores stable slugs.
//! - Every entry id a builder creates is unique.

pub mod catalog;

pub use catalog::BuiltinCommand;

mod access;
mod expand;
mod parse;
mod serialize;
mod submenus;
pub use expand::{
    ExpandError, ExpandTarget, ExpandedCommand, expand_argv, expand_shell, is_placeholder, placeholders, tokenize,
};
pub use submenus::default_submenus;

use crate::icons::catalog as icon_catalog;
use std::sync::atomic::{AtomicU64, Ordering};
use toml::Value;

/// The most entries one surface layout may store.
pub const MAX_SURFACE_ENTRIES: usize = 64;

/// The most entries one submenu may store.
pub const MAX_SUBMENU_ENTRIES: usize = 32;

/// The longest custom command id.
pub const MAX_ID: usize = 48;

/// The longest label.
pub const MAX_LABEL: usize = 48;

/// The shortest command timeout.
pub const TIMEOUT_MS_MIN: u32 = 1_000;

/// The longest command timeout.
pub const TIMEOUT_MS_MAX: u32 = 600_000;

/// The default command timeout.
pub const TIMEOUT_MS_DEFAULT: u32 = 60_000;

/// The longest reorder animation.
pub const REORDER_MS_MAX: u16 = 400;

/// The default reorder animation.
pub const REORDER_MS_DEFAULT: u16 = 120;

/// One menu surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MenuSurface {
    /// A file item.
    Files,
    /// Empty file-area background.
    Background,
    /// A Trash item or the Trash background.
    Trash,
    /// A sidebar place.
    Sidebar,
}

impl MenuSurface {
    /// Every surface in selector order.
    pub const ALL: [Self; 4] = [Self::Files, Self::Background, Self::Trash, Self::Sidebar];

    /// The surface label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Background => "Background",
            Self::Trash => "Trash",
            Self::Sidebar => "Sidebar",
        }
    }

    /// The layout table key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Background => "background",
            Self::Trash => "trash",
            Self::Sidebar => "sidebar",
        }
    }

    /// Parses a layout table key.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|surface| surface.key() == text)
    }
}

/// A session-local entry id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(u64);

/// A session-local custom command id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CustomCommandId(u64);

/// A session-local submenu id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SubmenuId(u64);

impl SubmenuId {
    /// An id that never names a real submenu.
    #[must_use]
    pub const fn stray() -> Self {
        Self(0)
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// A command an entry runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    /// A built-in command.
    Builtin(BuiltinCommand),
    /// A user command.
    Custom(CustomCommandId),
}

/// One stored layout entry.
#[derive(Debug, Clone, Copy)]
pub enum MenuEntry {
    /// A runnable command.
    Action(MenuCommand),
    /// A divider.
    Divider {
        /// The entry id.
        id: EntryId,
    },
    /// A blank row.
    Blank {
        /// The entry id.
        id: EntryId,
    },
    /// A one-level submenu.
    Submenu(SubmenuId),
}

impl PartialEq for MenuEntry {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Action(left), Self::Action(right)) => left == right,
            // Session ids differ between two equal documents, so a submenu
            // reference compares by kind; the submenus themselves carry the shape.
            (Self::Divider { .. }, Self::Divider { .. })
            | (Self::Blank { .. }, Self::Blank { .. })
            | (Self::Submenu(_), Self::Submenu(_)) => true,
            _ => false,
        }
    }
}

impl Eq for MenuEntry {}

impl MenuEntry {
    /// Builds a built-in action.
    #[must_use]
    pub const fn builtin(command: BuiltinCommand) -> Self {
        Self::Action(MenuCommand::Builtin(command))
    }

    /// Builds a custom action.
    #[must_use]
    pub const fn custom(id: CustomCommandId) -> Self {
        Self::Action(MenuCommand::Custom(id))
    }

    /// Builds a divider.
    #[must_use]
    pub fn divider() -> Self {
        Self::Divider { id: EntryId(next_id()) }
    }

    /// Builds a blank row.
    #[must_use]
    pub fn blank() -> Self {
        Self::Blank { id: EntryId(next_id()) }
    }

    /// The command this entry runs, when it is an action.
    #[must_use]
    pub const fn command(self) -> Option<MenuCommand> {
        match self {
            Self::Action(command) => Some(command),
            Self::Divider { .. } | Self::Blank { .. } | Self::Submenu(_) => None,
        }
    }

    /// The entry id for divider and blank rows.
    #[must_use]
    pub const fn entry_id(self) -> Option<EntryId> {
        match self {
            Self::Divider { id } | Self::Blank { id } => Some(id),
            Self::Action(_) | Self::Submenu(_) => None,
        }
    }

    /// The config token.
    #[must_use]
    pub fn token(self, document: &ContextMenuSettings) -> String {
        match self {
            Self::Action(MenuCommand::Builtin(command)) => command.name().to_owned(),
            Self::Action(MenuCommand::Custom(id)) => {
                document.command(id).map_or_else(|| format!("cmd:{}", id.0), |command| format!("cmd:{}", command.id))
            }
            Self::Divider { .. } => "sep".to_owned(),
            Self::Blank { .. } => "blank".to_owned(),
            Self::Submenu(id) => {
                document.submenu(id).map_or_else(|| format!("menu:{}", id.0), |submenu| format!("menu:{}", submenu.id))
            }
        }
    }
}

/// What a custom command runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandTargets {
    /// Every target separately.
    Each,
    /// Every target in one run.
    All,
    /// The containing folder of the clicked target.
    Folder,
    /// No target.
    None,
}

impl CommandTargets {
    /// The token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Each => "each",
            Self::All => "all",
            Self::Folder => "folder",
            Self::None => "none",
        }
    }

    /// Parses the token.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Each, Self::All, Self::Folder, Self::None].into_iter().find(|value| value.as_str() == text)
    }
}

/// The working directory of a custom command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandFolder {
    /// The current directory.
    Cwd,
    /// The clicked target's parent.
    Parent,
    /// The home directory.
    Home,
}

impl CommandFolder {
    /// The token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cwd => "cwd",
            Self::Parent => "parent",
            Self::Home => "home",
        }
    }

    /// Parses the token.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Cwd, Self::Parent, Self::Home].into_iter().find(|value| value.as_str() == text)
    }
}

/// How a custom command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMode {
    /// Wait for the exit and report it.
    Background,
    /// Wait, capture, and show output.
    Capture,
    /// Start and do not wait.
    Detached,
}

impl CommandMode {
    /// The token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Capture => "capture",
            Self::Detached => "detached",
        }
    }

    /// Parses the token.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Background, Self::Capture, Self::Detached].into_iter().find(|value| value.as_str() == text)
    }
}

/// One user command.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "three independent run flags, not a state machine")]
pub struct CustomCommand {
    /// The stable slug.
    pub id: String,
    /// The session id.
    pub session: CustomCommandId,
    /// The visible label.
    pub label: String,
    /// The icon role.
    pub icon: String,
    /// The surfaces that offer it.
    pub surfaces: Vec<MenuSurface>,
    /// What it runs on.
    pub targets: CommandTargets,
    /// Its working directory.
    pub folder: CommandFolder,
    /// Its run mode.
    pub mode: CommandMode,
    /// Whether to confirm the expansion first.
    pub confirm: bool,
    /// Whether to refresh after success.
    pub refresh: bool,
    /// Whether to run through `sh -c`.
    pub shell: bool,
    /// Its timeout in milliseconds.
    pub timeout_ms: u32,
    /// The command line.
    pub run: String,
}

impl CustomCommand {
    /// Builds a command with defaults.
    #[must_use]
    pub fn new(id: String, label: String, run: String) -> Self {
        Self {
            id,
            session: CustomCommandId(next_id()),
            label,
            icon: "executable-file".to_owned(),
            surfaces: vec![MenuSurface::Files],
            targets: CommandTargets::Each,
            folder: CommandFolder::Parent,
            mode: CommandMode::Background,
            confirm: false,
            refresh: true,
            shell: false,
            timeout_ms: TIMEOUT_MS_DEFAULT,
            run,
        }
    }

    /// The first validation failure.
    #[must_use]
    pub fn validate(&self) -> Option<&'static str> {
        if !valid_id(&self.id) {
            return Some("The id needs 1 to 48 lowercase letters, digits, or dashes.");
        }
        if self.label.is_empty() || self.label.chars().count() > MAX_LABEL {
            return Some("The label needs 1 to 48 characters.");
        }
        if self.run.trim().is_empty() {
            return Some("The command is empty.");
        }
        if !(TIMEOUT_MS_MIN..=TIMEOUT_MS_MAX).contains(&self.timeout_ms) {
            return Some("The timeout must be 1000 to 600000 ms.");
        }
        if self.surfaces.is_empty() {
            return Some("Choose at least one surface.");
        }
        if catalog_role(&self.icon) == "executable-file" && self.icon != "executable-file" {
            return Some("The icon is unknown.");
        }
        if expand::has_unclosed(&self.run) {
            return Some("The command has an unclosed placeholder.");
        }
        if !self.shell {
            match tokenize(&self.run) {
                Err(_) => return Some("The command has an unclosed quote."),
                Ok(words) if words.first().is_none_or(String::is_empty) => {
                    return Some("The command is empty.");
                }
                Ok(_) => {}
            }
        }
        for placeholder in placeholders(&self.run) {
            if !is_placeholder(placeholder) {
                return Some("The command has an unknown field.");
            }
        }
        None
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The stable slug of the built-in `Open` submenu.
pub const DEFAULT_SUBMENU_ID: &str = "open";

/// One submenu.
#[derive(Debug, Clone)]
pub struct Submenu {
    /// The stable slug.
    pub id: String,
    /// The session id.
    pub session: SubmenuId,
    /// The visible label.
    pub label: String,
    /// The icon role.
    pub icon: String,
    /// The surfaces that offer it.
    pub surfaces: Vec<MenuSurface>,
    /// The primary action, run by a left click or Enter on the row.
    pub action: Option<BuiltinCommand>,
    /// Its entries.
    pub entries: Vec<MenuEntry>,
}

impl PartialEq for Submenu {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.label == other.label
            && self.icon == other.icon
            && self.surfaces == other.surfaces
            && self.action == other.action
            && self.entries == other.entries
    }
}

impl Eq for Submenu {}

impl Submenu {
    /// Builds a submenu.
    #[must_use]
    pub fn new(id: String, label: String) -> Self {
        Self {
            id,
            session: SubmenuId(next_id()),
            label,
            icon: "folder".to_owned(),
            surfaces: vec![MenuSurface::Files],
            action: None,
            entries: Vec::new(),
        }
    }

    /// Sets the primary action.
    pub fn set_action(&mut self, action: Option<BuiltinCommand>) {
        self.action = action;
    }
}

/// The layout for every surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuLayout {
    /// The file-item layout.
    pub files: Vec<MenuEntry>,
    /// The empty-background layout.
    pub background: Vec<MenuEntry>,
    /// The Trash layout.
    pub trash: Vec<MenuEntry>,
    /// The sidebar layout.
    pub sidebar: Vec<MenuEntry>,
}

impl MenuLayout {
    /// A layout holding the defaults, wired to the `open` submenu.
    #[must_use]
    pub fn defaults(open: SubmenuId) -> Self {
        Self {
            files: grouped(&[
                &[MenuEntry::Submenu(open), MenuEntry::builtin(BuiltinCommand::OpenWithOther)],
                &[
                    MenuEntry::builtin(BuiltinCommand::Copy),
                    MenuEntry::builtin(BuiltinCommand::Cut),
                    MenuEntry::builtin(BuiltinCommand::Duplicate),
                    MenuEntry::builtin(BuiltinCommand::Paste),
                ],
                &[
                    MenuEntry::builtin(BuiltinCommand::Rename),
                    MenuEntry::builtin(BuiltinCommand::Run),
                    MenuEntry::builtin(BuiltinCommand::Bookmark),
                ],
                &[MenuEntry::builtin(BuiltinCommand::Compress), MenuEntry::builtin(BuiltinCommand::Extract)],
                &[MenuEntry::builtin(BuiltinCommand::Trash)],
                &[MenuEntry::builtin(BuiltinCommand::Properties)],
            ]),
            background: grouped(&[
                &[MenuEntry::builtin(BuiltinCommand::NewFile), MenuEntry::builtin(BuiltinCommand::NewFolder)],
                &[MenuEntry::builtin(BuiltinCommand::SelectAll), MenuEntry::builtin(BuiltinCommand::Paste)],
                &[
                    MenuEntry::builtin(BuiltinCommand::OpenTerminalHere),
                    MenuEntry::builtin(BuiltinCommand::Refresh),
                    MenuEntry::builtin(BuiltinCommand::Help),
                ],
                &[MenuEntry::builtin(BuiltinCommand::Properties)],
            ]),
            trash: grouped(&[
                &[MenuEntry::builtin(BuiltinCommand::Restore), MenuEntry::builtin(BuiltinCommand::Open)],
                &[MenuEntry::builtin(BuiltinCommand::OpenTerminalHere)],
                &[MenuEntry::builtin(BuiltinCommand::DeleteForever), MenuEntry::builtin(BuiltinCommand::EmptyTrash)],
                &[MenuEntry::builtin(BuiltinCommand::SelectAll)],
            ]),
            sidebar: grouped(&[
                &[MenuEntry::builtin(BuiltinCommand::Open), MenuEntry::builtin(BuiltinCommand::OpenTerminalHere)],
                &[MenuEntry::builtin(BuiltinCommand::Paste)],
                &[MenuEntry::builtin(BuiltinCommand::Mount)],
                &[MenuEntry::builtin(BuiltinCommand::EmptyTrash)],
            ]),
        }
    }

    /// One surface's list.
    #[must_use]
    pub fn surface(&self, surface: MenuSurface) -> &[MenuEntry] {
        match surface {
            MenuSurface::Files => &self.files,
            MenuSurface::Background => &self.background,
            MenuSurface::Trash => &self.trash,
            MenuSurface::Sidebar => &self.sidebar,
        }
    }

    /// One surface's list for mutation.
    pub fn surface_mut(&mut self, surface: MenuSurface) -> &mut Vec<MenuEntry> {
        match surface {
            MenuSurface::Files => &mut self.files,
            MenuSurface::Background => &mut self.background,
            MenuSurface::Trash => &mut self.trash,
            MenuSurface::Sidebar => &mut self.sidebar,
        }
    }
}

/// Flattens non-empty default groups with one divider between neighbours.
fn grouped(groups: &[&[MenuEntry]]) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    for group in groups.iter().filter(|group| !group.is_empty()) {
        if !entries.is_empty() {
            entries.push(MenuEntry::divider());
        }
        entries.extend_from_slice(group);
    }
    entries
}

/// One document parse warning with the setting path and the fallback used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextWarning {
    /// The dotted setting path.
    pub setting: String,
    /// The invalid value text.
    pub value: String,
    /// The expected form.
    pub expected: String,
    /// What was used instead.
    pub fallback: String,
}

/// The complete context-menu document.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools, reason = "one flag per independent menu behavior, not a state machine")]
pub struct ContextMenuSettings {
    enabled: bool,
    show_icons: bool,
    show_shortcuts: bool,
    label_counts: bool,
    show_header: bool,
    show_customize_row: bool,
    type_ahead: bool,
    animate_reorder: bool,
    reorder_ms: u16,
    layout: MenuLayout,
    submenus: Vec<Submenu>,
    commands: Vec<CustomCommand>,
    warnings: Vec<ContextWarning>,
}

impl PartialEq for ContextMenuSettings {
    /// Two documents are equal when they would serialize to the same config.
    ///
    /// Session ids and parse warnings are not part of a document's identity:
    /// a reparse mints new ids and may collect warnings, yet the same settings
    /// must compare equal so a reload is not applied again. Comparing the
    /// serialized form also compares submenu references by their slug, so a
    /// reorder inside a submenu is a real difference.
    fn eq(&self, other: &Self) -> bool {
        self.to_toml() == other.to_toml()
    }
}

impl Eq for ContextMenuSettings {}

impl Default for ContextMenuSettings {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl ContextMenuSettings {
    /// A fresh document with defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn with_defaults() -> Self {
        let submenus = default_submenus();
        let open = submenus.first().map_or_else(SubmenuId::stray, |submenu| submenu.session);
        Self {
            enabled: true,
            show_icons: true,
            show_shortcuts: false,
            label_counts: true,
            show_header: false,
            show_customize_row: false,
            type_ahead: true,
            animate_reorder: true,
            reorder_ms: REORDER_MS_DEFAULT,
            layout: MenuLayout::defaults(open),
            submenus,
            commands: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Sets the enabled flag.
    pub fn set_enabled(&mut self, value: bool) {
        self.enabled = value;
    }

    /// Sets the icon flag.
    pub fn set_show_icons(&mut self, value: bool) {
        self.show_icons = value;
    }

    /// Sets the shortcut flag.
    pub fn set_show_shortcuts(&mut self, value: bool) {
        self.show_shortcuts = value;
    }

    /// Sets the label count flag.
    pub fn set_label_counts(&mut self, value: bool) {
        self.label_counts = value;
    }

    /// Sets the header flag.
    pub fn set_show_header(&mut self, value: bool) {
        self.show_header = value;
    }

    /// Sets the customize flag.
    pub fn set_show_customize_row(&mut self, value: bool) {
        self.show_customize_row = value;
    }

    /// Sets the type-ahead flag.
    pub fn set_type_ahead(&mut self, value: bool) {
        self.type_ahead = value;
    }

    /// Sets the animate flag.
    pub fn set_animate_reorder(&mut self, value: bool) {
        self.animate_reorder = value;
    }

    /// Sets the reorder duration, clamped to the range.
    pub fn set_reorder_ms(&mut self, value: u16) {
        self.reorder_ms = value.min(REORDER_MS_MAX);
    }

    /// Replaces the layout with the defaults.
    ///
    /// The built-in submenu is restored first when a parse dropped it, so the
    /// default `menu:open` row never dangles. Custom submenus stay.
    pub fn reset_layout(&mut self) {
        let open = self.ensure_default_submenu();
        self.layout = MenuLayout::defaults(open);
    }

    /// Replaces one surface with its default list.
    pub fn reset_surface(&mut self, surface: MenuSurface) {
        let open = self.ensure_default_submenu();
        self.layout.surface_mut(surface).clone_from(MenuLayout::defaults(open).surface_mut(surface));
    }

    /// Removes every custom command and submenu and restores every layout.
    pub fn reset_all(&mut self) {
        self.submenus = default_submenus();
        self.commands.clear();
        self.reset_layout();
    }

    /// The session id of the built-in `open` submenu, adding it when missing.
    fn ensure_default_submenu(&mut self) -> SubmenuId {
        if let Some(submenu) = self.submenus.iter().find(|submenu| submenu.id == DEFAULT_SUBMENU_ID) {
            return submenu.session;
        }
        let default = default_submenus();
        let Some(submenu) = default.first() else {
            return SubmenuId::stray();
        };
        let session = submenu.session;
        self.submenus.push(submenu.clone());
        session
    }

    /// Adds a submenu.
    pub fn add_submenu(&mut self, submenu: Submenu) {
        self.submenus.push(submenu);
    }

    /// Adds a command, replacing one with the same slug.
    pub fn upsert_command(&mut self, command: CustomCommand) {
        if let Some(existing) = self.commands.iter_mut().find(|existing| existing.id == command.id) {
            let session = existing.session;
            *existing = command;
            existing.session = session;
        } else {
            self.commands.push(command);
        }
    }

    /// Removes a command and every layout reference to it.
    ///
    /// Returns whether it existed.
    pub fn delete_command(&mut self, id: CustomCommandId) -> bool {
        let Some(index) = self.commands.iter().position(|command| command.session == id) else {
            return false;
        };
        let _ = self.commands.remove(index);
        for surface in MenuSurface::ALL {
            self.layout.surface_mut(surface).retain(|entry| entry.command() != Some(MenuCommand::Custom(id)));
        }
        for submenu in &mut self.submenus {
            submenu.entries.retain(|entry| entry.command() != Some(MenuCommand::Custom(id)));
        }
        true
    }
}

fn display(value: &Value) -> String {
    crate::config::fallback::display_value(value)
}

fn quoted(text: &str) -> String {
    format!("'{}'", crate::config::fallback::escape_display_text(text))
}

fn path_part(text: &str) -> String {
    crate::config::fallback::escape_display_text(text)
}

/// The icon role of a file menu entry.
#[must_use]
pub fn catalog_role(role: &str) -> &str {
    let known = icon_catalog::Catalog::embedded().is_ok_and(|catalog| catalog.role(role).is_ok());
    if known { role } else { "executable-file" }
}

#[cfg(test)]
mod tests {
    use super::{
        BuiltinCommand, CommandMode, CommandTargets, ContextMenuSettings, CustomCommand, ExpandTarget,
        MAX_SURFACE_ENTRIES, MenuCommand, MenuEntry, MenuSurface, Submenu, expand_argv, expand_shell, tokenize,
    };
    use std::ffi::OsString;
    use toml::Value;

    fn target() -> ExpandTarget {
        ExpandTarget {
            path: std::path::PathBuf::from("/home/me/a b.png"),
            cwd: std::path::PathBuf::from("/home/me"),
            home: std::path::PathBuf::from("/home/me"),
            paths: vec![std::path::PathBuf::from("/home/me/a b.png")],
        }
    }

    #[test]
    fn menus_are_on_by_default_and_in_a_missing_table() {
        assert!(ContextMenuSettings::default().enabled());
        let parsed = ContextMenuSettings::from_toml(&Value::Table(toml::Table::new()));
        assert!(parsed.enabled());
    }

    #[test]
    fn defaults_cover_every_surface() {
        let document = ContextMenuSettings::default();
        for surface in MenuSurface::ALL {
            assert_ne!(document.layout().surface(surface), []);
        }
    }

    #[test]
    fn defaults_group_each_surface_in_order() {
        let document = ContextMenuSettings::default();
        let expected = |surface: MenuSurface| match surface {
            MenuSurface::Files => vec![
                vec!["menu:open", "open-with-other"],
                vec!["copy", "cut", "duplicate", "paste"],
                vec!["rename", "run", "bookmark"],
                vec!["compress", "extract"],
                vec!["trash"],
                vec!["properties"],
            ],
            MenuSurface::Background => vec![
                vec!["new-file", "new-folder"],
                vec!["select-all", "paste"],
                vec!["open-terminal-here", "refresh", "help"],
                vec!["properties"],
            ],
            MenuSurface::Trash => {
                vec![
                    vec!["restore", "open"],
                    vec!["open-terminal-here"],
                    vec!["delete-forever", "empty-trash"],
                    vec!["select-all"],
                ]
            }
            MenuSurface::Sidebar => {
                vec![vec!["open", "open-terminal-here"], vec!["paste"], vec!["mount"], vec!["empty-trash"]]
            }
        };
        for surface in MenuSurface::ALL {
            let mut tokens: Vec<String> = Vec::new();
            for (index, group) in expected(surface).into_iter().enumerate() {
                if index > 0 {
                    tokens.push("sep".to_owned());
                }
                tokens.extend(group.into_iter().map(str::to_owned));
            }
            assert_eq!(document.layout_tokens(surface), tokens, "{surface:?}");
        }
    }

    #[test]
    fn resetting_a_surface_or_all_restores_the_grouped_defaults() {
        let defaults = ContextMenuSettings::default();
        let mut document = defaults.clone();
        for surface in MenuSurface::ALL {
            document.layout_mut().surface_mut(surface).clear();
        }
        for surface in MenuSurface::ALL {
            document.reset_surface(surface);
            assert_eq!(document.layout_tokens(surface), defaults.layout_tokens(surface), "{surface:?}");
        }
        for surface in MenuSurface::ALL {
            document.layout_mut().surface_mut(surface).clear();
        }
        document.reset_all();
        for surface in MenuSurface::ALL {
            assert_eq!(document.layout_tokens(surface), defaults.layout_tokens(surface), "{surface:?}");
        }
    }

    #[test]
    fn an_explicit_user_layout_stays_until_reset() {
        let mut table = toml::Table::new();
        let mut layout = toml::Table::new();
        layout.insert(
            "background".to_owned(),
            Value::Array(vec![
                Value::String("new-file".to_owned()),
                Value::String("sep".to_owned()),
                Value::String("select-all".to_owned()),
            ]),
        );
        table.insert("layout".to_owned(), Value::Table(layout));
        let mut document = ContextMenuSettings::from_toml(&Value::Table(table));
        assert_eq!(document.layout_tokens(MenuSurface::Background), ["new-file", "sep", "select-all"]);
        document.reset_surface(MenuSurface::Background);
        assert_eq!(
            document.layout_tokens(MenuSurface::Background),
            ContextMenuSettings::default().layout_tokens(MenuSurface::Background)
        );
    }

    #[test]
    fn tokens_round_trip() {
        let mut document = ContextMenuSettings::default();
        let mut command = CustomCommand::new("webp".to_owned(), "WebP".to_owned(), "magick {path}".to_owned());
        command.shell = true;
        document.upsert_command(command);
        let tokens = document.layout_tokens(MenuSurface::Files);
        let mut table = toml::Table::new();
        table.insert(
            "layout".to_owned(),
            Value::Table({
                let mut layout = toml::Table::new();
                layout.insert("files".to_owned(), Value::Array(tokens.into_iter().map(Value::String).collect()));
                layout
            }),
        );
        table.insert(
            "command".to_owned(),
            Value::Array(vec![Value::Table(
                document.to_toml()["command"]
                    .as_array()
                    .and_then(|rows| rows.first())
                    .and_then(Value::as_table)
                    .cloned()
                    .unwrap_or_default(),
            )]),
        );
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert_eq!(parsed.commands().len(), 1);
    }

    #[test]
    fn a_reparsed_document_equals_its_source() {
        let mut document = ContextMenuSettings::default();
        let mut command = CustomCommand::new("webp".to_owned(), "WebP".to_owned(), "magick {path}".to_owned());
        command.shell = true;
        document.upsert_command(command);

        let parsed = ContextMenuSettings::from_toml(&Value::Table(document.to_toml()));

        assert_eq!(parsed, document, "new session ids and empty warnings are not identity");
    }

    #[test]
    fn parse_warnings_are_not_part_of_identity() {
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String("bad id".to_owned()));
        row.insert("run".to_owned(), Value::String("true".to_owned()));
        let mut table = toml::Table::new();
        table.insert("command".to_owned(), Value::Array(vec![Value::Table(row)]));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert_ne!(parsed.warnings(), []);
        assert_eq!(parsed, ContextMenuSettings::default());
    }

    #[test]
    fn reordering_submenu_entries_is_a_real_difference() {
        let mut document = ContextMenuSettings::default();
        let first = Submenu::new("first".to_owned(), "First".to_owned());
        let second = Submenu::new("second".to_owned(), "Second".to_owned());
        let (first_id, second_id) = (first.session, second.session);
        document.add_submenu(first);
        document.add_submenu(second);
        document.layout_mut().files.push(MenuEntry::Submenu(first_id));
        document.layout_mut().files.push(MenuEntry::Submenu(second_id));

        let mut reordered = document.clone();
        let entries = &mut reordered.layout_mut().files;
        let last = entries.len().saturating_sub(1);
        entries.swap(last, last.saturating_sub(1));

        assert_ne!(reordered, document, "a swapped submenu reference must be saved");
    }

    #[test]
    fn duplicate_commands_collapse() {
        let mut table = toml::Table::new();
        let mut layout = toml::Table::new();
        layout.insert(
            "files".to_owned(),
            Value::Array(vec![Value::String("copy".to_owned()), Value::String("copy".to_owned())]),
        );
        table.insert("layout".to_owned(), Value::Table(layout));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        let copies = parsed
            .layout()
            .surface(MenuSurface::Files)
            .iter()
            .filter(|entry| entry.command() == Some(MenuCommand::Builtin(BuiltinCommand::Copy)))
            .count();
        assert_eq!(copies, 1);
    }

    #[test]
    fn the_layout_cap_counts_accepted_rows_not_raw_tokens() {
        let mut tokens: Vec<Value> =
            (0..MAX_SURFACE_ENTRIES).map(|_| Value::String("not-a-token".to_owned())).collect();
        tokens.push(Value::String("open".to_owned()));
        let mut layout = toml::Table::new();
        layout.insert("files".to_owned(), Value::Array(tokens));
        let mut table = toml::Table::new();
        table.insert("layout".to_owned(), Value::Table(layout));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert!(
            parsed.layout().surface(MenuSurface::Files).contains(&MenuEntry::builtin(BuiltinCommand::Open)),
            "unknown tokens do not consume the row cap"
        );
    }

    #[test]
    fn an_unknown_token_is_skipped() {
        let mut table = toml::Table::new();
        let mut layout = toml::Table::new();
        layout.insert("files".to_owned(), Value::Array(vec![Value::String("nope".to_owned())]));
        table.insert("layout".to_owned(), Value::Table(layout));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert_eq!(parsed.layout().surface(MenuSurface::Files), []);
    }

    #[test]
    fn an_invalid_command_warns() {
        let mut table = toml::Table::new();
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String("bad id".to_owned()));
        row.insert("run".to_owned(), Value::String("true".to_owned()));
        table.insert("command".to_owned(), Value::Array(vec![Value::Table(row)]));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert_eq!(parsed.commands(), []);
        assert_ne!(parsed.warnings(), []);
    }

    #[test]
    fn a_truncated_layout_warns() {
        let tokens: Vec<Value> = (0..=MAX_SURFACE_ENTRIES).map(|_| Value::String("sep".to_owned())).collect();
        let mut layout = toml::Table::new();
        layout.insert("files".to_owned(), Value::Array(tokens));
        let mut table = toml::Table::new();
        table.insert("layout".to_owned(), Value::Table(layout));

        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));

        assert_eq!(parsed.layout().surface(MenuSurface::Files).len(), MAX_SURFACE_ENTRIES);
        assert!(
            parsed.warnings().iter().any(
                |warning| warning.setting == "context-menu.layout.files" && warning.fallback == "the extra entries"
            ),
            "{:?}",
            parsed.warnings()
        );
    }

    #[test]
    fn nested_typos_and_wrong_types_warn() {
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String("x".to_owned()));
        row.insert("run".to_owned(), Value::String("true".to_owned()));
        row.insert("label".to_owned(), Value::Integer(3));
        row.insert("typo".to_owned(), Value::Boolean(true));
        let mut layout = toml::Table::new();
        layout.insert("filse".to_owned(), Value::Array(vec![Value::String("open".to_owned())]));
        let mut table = toml::Table::new();
        table.insert("command".to_owned(), Value::Array(vec![Value::Table(row)]));
        table.insert("layout".to_owned(), Value::Table(layout));

        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));

        let settings: Vec<&str> = parsed.warnings().iter().map(|warning| warning.setting.as_str()).collect();
        assert!(settings.iter().any(|setting| setting.rsplit('.').next() == Some("label")), "{settings:?}");
        assert!(settings.iter().any(|setting| setting.rsplit('.').next() == Some("typo")), "{settings:?}");
        assert!(settings.contains(&"context-menu.layout.filse"), "{settings:?}");
    }

    #[test]
    fn an_empty_surfaces_list_warns() {
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String("x".to_owned()));
        row.insert("run".to_owned(), Value::String("true".to_owned()));
        row.insert("surfaces".to_owned(), Value::Array(Vec::new()));
        let mut table = toml::Table::new();
        table.insert("command".to_owned(), Value::Array(vec![Value::Table(row)]));

        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));

        assert!(
            parsed.warnings().iter().any(|warning| warning.setting.ends_with(".surfaces")),
            "{:?}",
            parsed.warnings()
        );
    }

    #[test]
    fn reorder_ms_round_trips_through_toml() {
        let mut document = ContextMenuSettings::default();
        document.set_reorder_ms(250);

        let parsed = ContextMenuSettings::from_toml(&Value::Table(document.to_toml()));

        assert_eq!(parsed.reorder_ms(), 250);
    }

    #[test]
    fn an_out_of_range_command_timeout_warns_and_falls_back() {
        let mut table = toml::Table::new();
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String("slow".to_owned()));
        row.insert("run".to_owned(), Value::String("true".to_owned()));
        row.insert("timeout-ms".to_owned(), Value::Integer(999_999));
        table.insert("command".to_owned(), Value::Array(vec![Value::Table(row)]));

        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        let command = parsed.commands().first().expect("the command still loads");
        assert_eq!(command.timeout_ms, super::TIMEOUT_MS_DEFAULT);
        assert!(
            parsed.warnings().iter().any(|warning| warning.setting.ends_with(".timeout-ms")),
            "the clamp is reported instead of silent: {:?}",
            parsed.warnings()
        );
    }

    #[test]
    fn deleting_a_command_removes_every_reference() {
        let mut document = ContextMenuSettings::default();
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "true".to_owned());
        let session = command.session;
        document.upsert_command(command);
        document.layout_mut().files.push(MenuEntry::custom(session));
        assert!(document.delete_command(session));
        assert!(!document.layout().files.iter().any(|entry| entry.command() == Some(MenuCommand::Custom(session))));
    }

    #[test]
    fn shell_expansion_quotes_paths() {
        let mut command = CustomCommand::new("x".to_owned(), "X".to_owned(), "magick {path} {stem}.webp".to_owned());
        command.shell = true;
        let expanded = expand_shell(&command, &target()).expect("the command should expand");
        assert_eq!(expanded.line.as_deref(), Some(std::ffi::OsStr::new("magick '/home/me/a b.png' 'a b'.webp")));
    }

    #[test]
    fn argv_expansion_splits_words() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "cp {path} {name}.bak".to_owned());
        let expanded = expand_argv(&command, &target()).expect("the command should expand");
        assert_eq!(
            expanded.argv,
            vec![OsString::from("cp"), OsString::from("/home/me/a b.png"), OsString::from("a b.png.bak")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn argv_expansion_keeps_a_non_utf8_path() {
        use std::os::unix::ffi::OsStringExt;

        let path = OsString::from_vec(b"/home/me/\xff.txt".to_vec());
        let mut target = target();
        target.path = std::path::PathBuf::from(&path);
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "cp {path}".to_owned());
        let expanded = expand_argv(&command, &target).expect("expand");
        assert_eq!(expanded.argv, vec![OsString::from("cp"), path]);
    }

    #[test]
    fn all_targets_join_every_path() {
        let mut command = CustomCommand::new("x".to_owned(), "X".to_owned(), "echo {paths}".to_owned());
        command.targets = CommandTargets::All;
        let mut target = target();
        target.paths = vec![std::path::PathBuf::from("/a b"), std::path::PathBuf::from("/c")];
        let expanded = expand_argv(&command, &target).expect("expand");
        assert_eq!(expanded.argv, vec![OsString::from("echo"), OsString::from("/a b"), OsString::from("/c")]);
    }

    #[test]
    fn a_path_with_spaces_and_a_quote_stays_one_argument() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "say {name}".to_owned());
        let mut target = target();
        target.path = std::path::PathBuf::from("/home/me/a 'b' c.txt");
        let expanded = expand_argv(&command, &target).expect("expand");
        assert_eq!(expanded.argv, vec![OsString::from("say"), OsString::from("a 'b' c.txt")]);
    }

    #[test]
    fn shell_paths_expand_to_one_quoted_word_each() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "printf %s {paths}".to_owned());
        let mut target = target();
        target.paths = vec![std::path::PathBuf::from("/a b"), std::path::PathBuf::from("/c")];
        let expanded = expand_shell(&command, &target).expect("expand");
        assert_eq!(expanded.argv.get(2).map(OsString::as_os_str), Some(std::ffi::OsStr::new("printf %s '/a b' '/c'")));
    }

    #[test]
    fn unknown_placeholders_fail() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "echo {nope}".to_owned());
        assert!(expand_argv(&command, &target()).is_err());
    }

    #[test]
    fn doubled_braces_stay_literal() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "awk '{{print $1}}'".to_owned());
        assert!(command.validate().is_none(), "escaped braces are not placeholders");

        let expanded = expand_argv(&command, &target()).expect("the escaped braces expand");
        assert_eq!(expanded.argv, vec![OsString::from("awk"), OsString::from("{print $1}")]);

        let mut shell = command;
        shell.shell = true;
        let expanded = expand_shell(&shell, &target()).expect("the escaped braces expand in shell mode");
        assert_eq!(expanded.line.as_deref(), Some(std::ffi::OsStr::new("awk '{print $1}'")));
    }

    #[test]
    fn an_unknown_single_brace_placeholder_still_fails() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "awk '{print $1}'".to_owned());
        assert!(command.validate().is_some(), "one bare brace pair is still a placeholder");
        assert!(matches!(expand_argv(&command, &target()), Err(super::ExpandError::UnknownPlaceholder(_))));
    }

    #[test]
    fn an_unclosed_placeholder_brace_fails() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "echo {path".to_owned());
        assert!(matches!(expand_argv(&command, &target()), Err(super::ExpandError::UnclosedPlaceholder)));
        let mut shell = command;
        shell.shell = true;
        assert!(matches!(expand_shell(&shell, &target()), Err(super::ExpandError::UnclosedPlaceholder)));
    }

    #[test]
    fn the_tokenizer_handles_quotes_and_escapes() {
        assert_eq!(tokenize("a 'b c' \"d e\" f\\ g").expect("the line should split"), vec!["a", "b c", "d e", "f g"]);
        assert!(tokenize("'open").is_err());
    }

    #[test]
    fn reset_surface_only_touches_that_surface() {
        let mut document = ContextMenuSettings::default();
        document.layout_mut().files.clear();
        document.reset_surface(MenuSurface::Files);
        assert_ne!(document.layout().surface(MenuSurface::Files), []);
        assert_eq!(document.commands(), []);
    }

    #[test]
    fn validation_names_the_bad_field() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "true".to_owned());
        assert!(command.validate().is_none());
        let mut bad = command.clone();
        bad.targets = CommandTargets::None;
        bad.mode = CommandMode::Capture;
        assert!(bad.validate().is_none());
    }

    #[test]
    fn the_files_default_opens_with_the_flyout_and_ends_with_properties() {
        let document = ContextMenuSettings::default();
        let tokens = document.layout_tokens(MenuSurface::Files);
        assert!(tokens.first().is_some_and(|token| token.starts_with("menu:")), "{tokens:?}");
        assert_eq!(tokens.get(1).map(String::as_str), Some("open-with-other"), "{tokens:?}");
        assert_eq!(tokens.last().map(String::as_str), Some("properties"), "{tokens:?}");
        let background = document.layout_tokens(MenuSurface::Background);
        assert_eq!(background.last().map(String::as_str), Some("properties"), "{background:?}");
        assert_eq!(background.get(background.len().saturating_sub(2)).map(String::as_str), Some("sep"));
    }

    #[test]
    fn the_open_submenu_is_built_in_with_the_open_action() {
        let document = ContextMenuSettings::default();
        assert_eq!(document.submenus().len(), 1);
        let submenu = document.submenus().first().expect("the built-in submenu");
        assert_eq!(submenu.id, super::DEFAULT_SUBMENU_ID);
        assert_eq!(submenu.action, Some(BuiltinCommand::Open));
        assert_eq!(submenu.label, "Open");
        assert_eq!(submenu.surfaces, vec![MenuSurface::Files]);
        let entries: Vec<MenuCommand> = submenu.entries.iter().filter_map(|entry| entry.command()).collect();
        assert_eq!(
            entries,
            vec![
                MenuCommand::Builtin(BuiltinCommand::OpenWithDefault),
                MenuCommand::Builtin(BuiltinCommand::OpenInNewTab),
                MenuCommand::Builtin(BuiltinCommand::OpenInNewPane),
                MenuCommand::Builtin(BuiltinCommand::OpenTerminalHere),
                MenuCommand::Builtin(BuiltinCommand::Preview),
                MenuCommand::Builtin(BuiltinCommand::OpenInTerminal),
                MenuCommand::Builtin(BuiltinCommand::RunInTerminal),
            ]
        );
    }

    #[test]
    fn the_rows_that_ship_report_available_for_their_surfaces() {
        for command in [
            BuiltinCommand::OpenWithDefault,
            BuiltinCommand::OpenWithOther,
            BuiltinCommand::Properties,
            BuiltinCommand::Preview,
            BuiltinCommand::OpenInNewTab,
            BuiltinCommand::OpenInNewPane,
            BuiltinCommand::OpenTerminalHere,
            BuiltinCommand::OpenInTerminal,
            BuiltinCommand::RunInTerminal,
        ] {
            assert!(command.available(), "{command:?} ships as a row");
        }
        assert!(BuiltinCommand::OpenWithOther.applies_to(MenuSurface::Files));
        assert!(!BuiltinCommand::OpenWithOther.applies_to(MenuSurface::Background));
        assert!(BuiltinCommand::Properties.applies_to(MenuSurface::Files));
        assert!(BuiltinCommand::Properties.applies_to(MenuSurface::Background));
        assert!(!BuiltinCommand::Preview.applies_to(MenuSurface::Sidebar));
    }

    #[test]
    fn the_terminal_commands_apply_to_exactly_the_surfaces_they_can_reach() {
        for surface in [MenuSurface::Files, MenuSurface::Background, MenuSurface::Trash, MenuSurface::Sidebar] {
            assert!(
                BuiltinCommand::OpenTerminalHere.applies_to(surface),
                "Open Terminal Here is offered on {surface:?} when the target is a directory"
            );
        }
        assert!(BuiltinCommand::OpenInTerminal.applies_to(MenuSurface::Files));
        assert!(!BuiltinCommand::OpenInTerminal.applies_to(MenuSurface::Sidebar));
        assert!(BuiltinCommand::RunInTerminal.applies_to(MenuSurface::Files));
        assert!(
            !BuiltinCommand::RunInTerminal.applies_to(MenuSurface::Sidebar),
            "the sidebar has no run path, so it is not advertised there"
        );
    }

    #[test]
    fn every_default_layout_row_is_applicable_on_its_surface() {
        let document = ContextMenuSettings::default();
        for surface in MenuSurface::ALL {
            for entry in document.layout().surface(surface) {
                match entry {
                    MenuEntry::Action(MenuCommand::Builtin(command)) => assert!(
                        command.applies_to(surface),
                        "{command:?} sits in the default {surface:?} layout but is not applicable there"
                    ),
                    MenuEntry::Submenu(id) => {
                        let submenu = document.submenu(*id).expect("the default submenu exists");
                        assert!(
                            submenu.surfaces.contains(&surface),
                            "the submenu in the {surface:?} layout offers itself on {:?}",
                            submenu.surfaces
                        );
                    }
                    MenuEntry::Action(MenuCommand::Custom(_)) | MenuEntry::Divider { .. } | MenuEntry::Blank { .. } => {
                    }
                }
            }
        }
    }

    #[test]
    fn the_open_row_and_terminal_label_use_the_new_shape() {
        assert_eq!(BuiltinCommand::Open.icon(), "generic-file");
        assert_eq!(BuiltinCommand::OpenWithOther.icon(), "cog");
        assert_eq!(BuiltinCommand::Preview.icon(), "eye");
        assert_eq!(BuiltinCommand::OpenTerminalHere.label(), "Open Terminal Here");
        assert_eq!(BuiltinCommand::OpenTerminalHere.icon(), "terminal");
    }

    fn submenu_table(action: Option<&str>) -> toml::Table {
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String(super::DEFAULT_SUBMENU_ID.to_owned()));
        row.insert("label".to_owned(), Value::String("Ouvrir".to_owned()));
        row.insert("entries".to_owned(), Value::Array(vec![Value::String("preview".to_owned())]));
        if let Some(action) = action {
            row.insert("action".to_owned(), Value::String(action.to_owned()));
        }
        let mut table = toml::Table::new();
        table.insert("submenu".to_owned(), Value::Array(vec![Value::Table(row)]));
        table
    }

    #[test]
    fn a_submenu_action_round_trips() {
        let parsed = ContextMenuSettings::from_toml(&Value::Table(submenu_table(Some("preview"))));
        let submenu = parsed.submenus().first().expect("the parsed submenu");
        assert_eq!(submenu.action, Some(BuiltinCommand::Preview));
        let written = parsed.to_toml();
        let rows = written["submenu"].as_array().expect("the submenu rows");
        let action = rows.first().and_then(|row| row.get("action")).and_then(Value::as_str);
        assert_eq!(action, Some("preview"));
    }

    #[test]
    fn an_unknown_submenu_action_warns_and_clears() {
        for token in ["nope", "customize"] {
            let parsed = ContextMenuSettings::from_toml(&Value::Table(submenu_table(Some(token))));
            let submenu = parsed.submenus().first().expect("the parsed submenu");
            assert_eq!(submenu.action, None, "{token}");
            assert!(
                parsed.warnings().iter().any(|warning| warning.setting.ends_with(".action")),
                "{token} should warn"
            );
        }
    }

    #[test]
    fn a_parsed_builtin_submenu_replaces_it_in_place() {
        let parsed = ContextMenuSettings::from_toml(&Value::Table(submenu_table(Some("open"))));
        assert_eq!(parsed.submenus().len(), 1, "the built-in is replaced, not duplicated");
        let submenu = parsed.submenus().first().expect("the parsed submenu");
        let listed = parsed.layout().surface(MenuSurface::Files).first().and_then(|entry| entry_id(*entry));
        assert_eq!(Some(submenu.session), listed, "the layout reference keeps targeting it");
        assert_eq!(submenu.label, "Ouvrir");
        assert_eq!(submenu.entries.len(), 1);
    }

    #[test]
    fn a_submenu_entry_may_reference_a_later_submenu() {
        let row = |id: &str, entries: Vec<Value>| {
            let mut row = toml::Table::new();
            row.insert("id".to_owned(), Value::String(id.to_owned()));
            row.insert("entries".to_owned(), Value::Array(entries));
            Value::Table(row)
        };
        let mut table = toml::Table::new();
        table.insert(
            "submenu".to_owned(),
            Value::Array(vec![
                row("first", vec![Value::String("menu:second".to_owned())]),
                row("second", vec![Value::String("preview".to_owned())]),
            ]),
        );

        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        let first = parsed.submenus().iter().find(|submenu| submenu.id == "first").expect("first submenu");
        let second = parsed.submenus().iter().find(|submenu| submenu.id == "second").expect("second submenu");
        assert_eq!(entry_id(*first.entries.first().expect("the forward entry")), Some(second.session));
        assert!(parsed.warnings().is_empty(), "{:?}", parsed.warnings());
    }

    fn entry_id(entry: MenuEntry) -> Option<super::SubmenuId> {
        match entry {
            MenuEntry::Submenu(id) => Some(id),
            _ => None,
        }
    }

    #[test]
    fn reset_all_keeps_the_open_row_resolvable() {
        let mut document = ContextMenuSettings::default();
        document.clear_submenus();
        document.reset_all();
        for token in document.layout_tokens(MenuSurface::Files) {
            if let Some(slug) = token.strip_prefix("menu:") {
                assert!(document.submenus().iter().any(|submenu| submenu.id == slug), "{token} dangles");
            }
        }
    }

    #[test]
    fn resetting_one_surface_restores_the_open_row() {
        let mut document = ContextMenuSettings::default();
        document.clear_submenus();
        document.reset_surface(MenuSurface::Files);
        let tokens = document.layout_tokens(MenuSurface::Files);
        assert!(tokens.first().is_some_and(|token| token.starts_with("menu:")), "{tokens:?}");
    }

    #[test]
    fn validation_rejects_unclosed_placeholders_even_when_the_name_is_known() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "echo {path".to_owned());
        assert!(command.validate().is_some(), "an unclosed known placeholder is invalid");
        assert!(matches!(expand_argv(&command, &target()), Err(super::ExpandError::UnclosedPlaceholder)));
    }

    #[test]
    fn validation_rejects_an_unclosed_quote_in_argv_mode() {
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "echo \"unterminated".to_owned());
        assert_eq!(command.validate(), Some("The command has an unclosed quote."));
        let mut shell = command.clone();
        shell.shell = true;
        assert!(shell.validate().is_none(), "shell mode lets the shell parse its own quotes");
        let empty = CustomCommand::new("x".to_owned(), "X".to_owned(), "''".to_owned());
        assert_eq!(empty.validate(), Some("The command is empty."));
    }

    #[test]
    fn wrong_type_command_and_submenu_tables_warn() {
        let mut table = toml::Table::new();
        table.insert("command".to_owned(), Value::String("true".to_owned()));
        table.insert("submenu".to_owned(), Value::Boolean(true));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        let settings: Vec<&str> = parsed.warnings().iter().map(|warning| warning.setting.as_str()).collect();
        assert!(settings.contains(&"context-menu.command"), "{settings:?}");
        assert!(settings.contains(&"context-menu.submenu"), "{settings:?}");
    }

    #[test]
    fn context_menu_warnings_escape_control_characters() {
        let mut table = toml::Table::new();
        let mut layout = toml::Table::new();
        layout.insert("files".to_owned(), Value::Array(vec![Value::String("bad\ntoken".to_owned())]));
        table.insert("layout".to_owned(), Value::Table(layout));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        let warning = parsed
            .warnings()
            .iter()
            .find(|warning| warning.setting == "context-menu.layout.files")
            .expect("the token warns");
        assert_eq!(warning.value, "'bad\\ntoken'");
        assert!(!warning.value.contains('\n'));
    }

    #[cfg(unix)]
    #[test]
    fn shell_expansion_keeps_a_non_utf8_path_without_lossy_replacement() {
        use std::os::unix::ffi::OsStringExt;

        let path = OsString::from_vec(b"/home/me/\xff.txt".to_vec());
        let mut target = target();
        target.path = std::path::PathBuf::from(&path);
        let command = CustomCommand::new("x".to_owned(), "X".to_owned(), "cp {path}".to_owned());
        let expanded = expand_shell(&command, &target).expect("expand");
        let line = expanded.line.expect("shell line");
        let text = line.to_string_lossy();
        assert!(!text.contains('\u{fffd}'), "no replacement character: {text:?}");
        assert_eq!(text, format!("cp {}", crate::ops::shell_quote(&path)));
        assert_eq!(expanded.argv.get(2).map(OsString::as_os_str), Some(line.as_os_str()));
    }
}
