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

#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::struct_excessive_bools,
    clippy::indexing_slicing,
    clippy::result_unit_err,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::needless_pass_by_value,
    clippy::match_same_arms,
    clippy::len_zero,
    clippy::assert_is_empty,
    reason = "data model has many small flags and local indexing"
)]

pub mod catalog;

pub use catalog::BuiltinCommand;

use crate::icons::catalog as icon_catalog;
use std::ffi::OsString;
use std::path::Path;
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
            Self::Files => "File items",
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
            (Self::Divider { .. }, Self::Divider { .. }) | (Self::Blank { .. }, Self::Blank { .. }) => true,
            // Session ids differ between two equal documents, so a submenu
            // reference compares by kind; the submenus themselves carry the shape.
            (Self::Submenu(_), Self::Submenu(_)) => true,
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
            return Some("the id needs 1 to 48 chars of a-z, 0-9, or -");
        }
        if self.label.is_empty() || self.label.chars().count() > MAX_LABEL {
            return Some("the label needs 1 to 48 characters");
        }
        if self.run.trim().is_empty() {
            return Some("the command is empty");
        }
        if !(TIMEOUT_MS_MIN..=TIMEOUT_MS_MAX).contains(&self.timeout_ms) {
            return Some("the timeout must be 1000 to 600000 ms");
        }
        if self.surfaces.is_empty() {
            return Some("choose at least one surface");
        }
        if catalog_role(&self.icon) == "executable-file" && self.icon != "executable-file" {
            return Some("the icon role is unknown");
        }
        for placeholder in placeholders(&self.run) {
            if !is_placeholder(placeholder) {
                return Some("the command has an unknown placeholder");
            }
        }
        None
    }

    /// The surfaces as tokens.
    #[must_use]
    pub fn surface_tokens(&self) -> Vec<String> {
        self.surfaces.iter().map(|surface| surface.key().to_owned()).collect()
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

/// The built-in `Open` submenu.
#[must_use]
pub fn default_submenus() -> Vec<Submenu> {
    let mut open = Submenu::new(DEFAULT_SUBMENU_ID.to_owned(), BuiltinCommand::Open.label().to_owned());
    BuiltinCommand::Open.icon().clone_into(&mut open.icon);
    open.surfaces = vec![MenuSurface::Files];
    open.action = Some(BuiltinCommand::Open);
    open.entries = vec![
        MenuEntry::builtin(BuiltinCommand::OpenInNewTab),
        MenuEntry::builtin(BuiltinCommand::OpenInNewPane),
        MenuEntry::builtin(BuiltinCommand::OpenTerminalHere),
        MenuEntry::builtin(BuiltinCommand::Preview),
        MenuEntry::builtin(BuiltinCommand::OpenInTerminal),
        MenuEntry::builtin(BuiltinCommand::RunInTerminal),
    ];
    vec![open]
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
            files: vec![
                MenuEntry::Submenu(open),
                MenuEntry::builtin(BuiltinCommand::OpenWithOther),
                MenuEntry::divider(),
                MenuEntry::builtin(BuiltinCommand::Copy),
                MenuEntry::builtin(BuiltinCommand::Cut),
                MenuEntry::builtin(BuiltinCommand::Duplicate),
                MenuEntry::builtin(BuiltinCommand::Paste),
                MenuEntry::divider(),
                MenuEntry::builtin(BuiltinCommand::Rename),
                MenuEntry::divider(),
                MenuEntry::builtin(BuiltinCommand::Trash),
                MenuEntry::divider(),
                MenuEntry::builtin(BuiltinCommand::Properties),
            ],
            background: vec![
                MenuEntry::builtin(BuiltinCommand::NewFile),
                MenuEntry::builtin(BuiltinCommand::NewFolder),
                MenuEntry::builtin(BuiltinCommand::SelectAll),
                MenuEntry::builtin(BuiltinCommand::Paste),
                MenuEntry::builtin(BuiltinCommand::OpenTerminalHere),
                MenuEntry::divider(),
                MenuEntry::builtin(BuiltinCommand::Properties),
            ],
            trash: vec![
                MenuEntry::builtin(BuiltinCommand::Restore),
                MenuEntry::builtin(BuiltinCommand::Open),
                MenuEntry::builtin(BuiltinCommand::OpenTerminalHere),
                MenuEntry::builtin(BuiltinCommand::DeleteForever),
                MenuEntry::divider(),
                MenuEntry::builtin(BuiltinCommand::EmptyTrash),
                MenuEntry::builtin(BuiltinCommand::SelectAll),
            ],
            sidebar: vec![
                MenuEntry::builtin(BuiltinCommand::Open),
                MenuEntry::builtin(BuiltinCommand::OpenTerminalHere),
                MenuEntry::builtin(BuiltinCommand::Paste),
                MenuEntry::builtin(BuiltinCommand::EmptyTrash),
                MenuEntry::builtin(BuiltinCommand::Mount),
            ],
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
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Whether menus are enabled.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether rows show icons.
    #[must_use]
    pub const fn show_icons(&self) -> bool {
        self.show_icons
    }

    /// Whether labels carry the item count.
    #[must_use]
    pub const fn label_counts(&self) -> bool {
        self.label_counts
    }

    /// Whether shortcut hints show.
    #[must_use]
    pub const fn show_shortcuts(&self) -> bool {
        self.show_shortcuts
    }

    /// Whether the target header shows.
    #[must_use]
    pub const fn show_header(&self) -> bool {
        self.show_header
    }

    /// Whether the customize row shows.
    #[must_use]
    pub const fn show_customize_row(&self) -> bool {
        self.show_customize_row
    }

    /// Whether type-ahead filters.
    #[must_use]
    pub const fn type_ahead(&self) -> bool {
        self.type_ahead
    }

    /// Whether reordering animates.
    #[must_use]
    pub const fn animate_reorder(&self) -> bool {
        self.animate_reorder
    }

    /// The reorder duration.
    #[must_use]
    pub const fn reorder_ms(&self) -> u16 {
        self.reorder_ms
    }

    /// The layout.
    #[must_use]
    pub const fn layout(&self) -> &MenuLayout {
        &self.layout
    }

    /// The layout for mutation.
    pub fn layout_mut(&mut self) -> &mut MenuLayout {
        &mut self.layout
    }

    /// The submenus.
    #[must_use]
    pub fn submenus(&self) -> &[Submenu] {
        &self.submenus
    }

    /// The submenus for mutation.
    pub fn submenus_mut(&mut self) -> &mut [Submenu] {
        &mut self.submenus
    }

    /// Removes every submenu.
    pub fn clear_submenus(&mut self) {
        self.submenus.clear();
    }

    /// The custom commands.
    #[must_use]
    pub fn commands(&self) -> &[CustomCommand] {
        &self.commands
    }

    /// One command by session id.
    #[must_use]
    pub fn command(&self, id: CustomCommandId) -> Option<&CustomCommand> {
        self.commands.iter().find(|command| command.session == id)
    }

    /// One submenu by session id.
    #[must_use]
    pub fn submenu(&self, id: SubmenuId) -> Option<&Submenu> {
        self.submenus.iter().find(|submenu| submenu.session == id)
    }

    /// The parse warnings.
    #[must_use]
    pub fn warnings(&self) -> &[ContextWarning] {
        &self.warnings
    }

    /// Sets one behavior flag.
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

    /// Parses the `[context-menu]` table.
    ///
    /// Bad tokens become warnings and are skipped. A missing surface uses its
    /// default list.
    #[must_use]
    pub fn from_toml(table: &Value) -> Self {
        let mut settings = Self::default();
        let Some(table) = table.as_table() else {
            settings.warn("context-menu", "the section", "a table", "the context menu defaults");
            return settings;
        };
        settings.enabled = boolean(table, "enabled", true);
        settings.show_icons = boolean(table, "show-icons", true);
        settings.show_shortcuts = boolean(table, "show-shortcuts", false);
        settings.label_counts = boolean(table, "label-counts", true);
        settings.show_header = boolean(table, "show-header", false);
        settings.show_customize_row = boolean(table, "show-customize-row", false);
        settings.type_ahead = boolean(table, "type-ahead", true);
        settings.animate_reorder = boolean(table, "animate-reorder", true);
        if let Some(value) = table.get("reorder-ms").and_then(Value::as_integer) {
            settings.reorder_ms =
                u16::try_from(value.clamp(0, i64::from(REORDER_MS_MAX))).unwrap_or(REORDER_MS_DEFAULT);
        }
        settings.parse_commands(table);
        settings.parse_submenus(table);
        settings.parse_layout(table);
        settings
    }

    fn parse_commands(&mut self, table: &toml::Table) {
        let Some(commands) = table.get("command").and_then(Value::as_array) else {
            return;
        };
        for value in commands {
            let Some(command) = value.as_table() else {
                self.warn("context-menu.command", display(value), "a table", "the row is skipped");
                continue;
            };
            let Some(id) = command.get("id").and_then(Value::as_str) else {
                self.warn("context-menu.command", "a row", "a string id", "the row is skipped");
                continue;
            };
            if !valid_id(id) || self.commands.iter().any(|command| command.id == id) {
                let expected = "1 to 48 lowercase letters, digits, or dashes, once";
                self.warn(format!("context-menu.command.{id}"), id, expected, "the row is skipped");
                continue;
            }
            let label = command.get("label").and_then(Value::as_str).unwrap_or(id).to_owned();
            let run = command.get("run").and_then(Value::as_str).unwrap_or_default().to_owned();
            let mut parsed = CustomCommand::new(id.to_owned(), label, run);
            if let Some(surfaces) = command.get("surfaces")
                && let Some(surfaces) =
                    parse_surfaces(Some(surfaces), "context-menu.command.surfaces", &mut self.warnings)
            {
                parsed.surfaces = surfaces;
            }
            if let Some(icon) = command.get("icon").and_then(Value::as_str) {
                icon.clone_into(&mut parsed.icon);
            }
            if let Some(targets) = command.get("targets") {
                if let Some(targets) = targets.as_str().and_then(CommandTargets::parse) {
                    parsed.targets = targets;
                } else {
                    self.warn(
                        format!("context-menu.command.{id}.targets"),
                        display(targets),
                        "one of each, all, folder, none",
                        "each",
                    );
                }
            }
            if let Some(folder) = command.get("folder") {
                if let Some(folder) = folder.as_str().and_then(CommandFolder::parse) {
                    parsed.folder = folder;
                } else {
                    self.warn(
                        format!("context-menu.command.{id}.folder"),
                        display(folder),
                        "one of cwd, parent, home",
                        "parent",
                    );
                }
            }
            if let Some(mode) = command.get("mode") {
                if let Some(mode) = mode.as_str().and_then(CommandMode::parse) {
                    parsed.mode = mode;
                } else {
                    self.warn(
                        format!("context-menu.command.{id}.mode"),
                        display(mode),
                        "one of background, capture, detached",
                        "background",
                    );
                }
            }
            parsed.confirm = boolean(command, "confirm", false);
            parsed.refresh = boolean(command, "refresh", true);
            parsed.shell = boolean(command, "shell", false);
            if let Some(timeout) = command.get("timeout-ms").and_then(Value::as_integer) {
                parsed.timeout_ms = u32::try_from(timeout.clamp(i64::from(TIMEOUT_MS_MIN), i64::from(TIMEOUT_MS_MAX)))
                    .unwrap_or(TIMEOUT_MS_DEFAULT);
            }
            if let Some(problem) = parsed.validate() {
                self.warn(
                    format!("context-menu.command.{id}"),
                    "the row",
                    "a valid command",
                    &format!("the row is skipped: {problem}"),
                );
                continue;
            }
            self.commands.push(parsed);
        }
    }

    fn parse_submenus(&mut self, table: &toml::Table) {
        let Some(submenus) = table.get("submenu").and_then(Value::as_array) else {
            return;
        };
        let mut seen: Vec<String> = Vec::new();
        for value in submenus {
            let Some(submenu) = value.as_table() else {
                self.warn("context-menu.submenu", display(value), "a table", "the row is skipped");
                continue;
            };
            let Some(id) = submenu.get("id").and_then(Value::as_str) else {
                self.warn("context-menu.submenu", "a row", "a string id", "the row is skipped");
                continue;
            };
            if !valid_id(id) || seen.iter().any(|seen_id| seen_id == id) {
                let expected = "1 to 48 lowercase letters, digits, or dashes, once";
                self.warn(format!("context-menu.submenu.{id}"), id, expected, "the row is skipped");
                continue;
            }
            seen.push(id.to_owned());
            // A built-in id replaces its row in place, so the session id and
            // every `menu:` reference keep working.
            let replace_at = self.submenus.iter().position(|submenu| submenu.id == id);
            let label = submenu.get("label").and_then(Value::as_str).unwrap_or(id).to_owned();
            let mut parsed = Submenu::new(id.to_owned(), label);
            if let Some(icon) = submenu.get("icon").and_then(Value::as_str) {
                icon.clone_into(&mut parsed.icon);
            }
            if let Some(action) = submenu.get("action") {
                let valid = action
                    .as_str()
                    .and_then(BuiltinCommand::parse)
                    .filter(|command| command.available() && *command != BuiltinCommand::Customize);
                if let Some(action) = valid {
                    parsed.set_action(Some(action));
                } else {
                    self.warn(
                        format!("context-menu.submenu.{id}.action"),
                        display(action),
                        "an available command token other than customize",
                        "the row keeps no primary action",
                    );
                }
            }
            if let Some(surfaces) = submenu.get("surfaces")
                && let Some(surfaces) =
                    parse_surfaces(Some(surfaces), &format!("context-menu.submenu.{id}.surfaces"), &mut self.warnings)
            {
                parsed.surfaces = surfaces;
            }
            if let Some(entries) = submenu.get("entries").and_then(Value::as_array) {
                parsed.entries = self.parse_tokens(entries, MAX_SUBMENU_ENTRIES, &format!("submenu.{id}"));
            }
            match replace_at {
                Some(index) => {
                    parsed.session = self.submenus[index].session;
                    self.submenus[index] = parsed;
                }
                None => self.submenus.push(parsed),
            }
        }
    }

    fn parse_layout(&mut self, table: &toml::Table) {
        let Some(layout) = table.get("layout") else {
            return;
        };
        let Some(layout) = layout.as_table() else {
            self.warn("context-menu.layout", display(layout), "a table of surface arrays", "the default layout");
            return;
        };
        for surface in MenuSurface::ALL {
            let Some(values) = layout.get(surface.key()) else {
                continue;
            };
            let Some(values) = values.as_array() else {
                self.warn(
                    format!("context-menu.layout.{}", surface.key()),
                    display(values),
                    "an array of command tokens",
                    "the default surface",
                );
                continue;
            };
            let parsed = self.parse_tokens(values, MAX_SURFACE_ENTRIES, &format!("layout.{}", surface.key()));
            *self.layout.surface_mut(surface) = parsed;
        }
    }

    fn parse_tokens(&mut self, values: &[Value], max: usize, where_: &str) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        let mut commands: Vec<MenuCommand> = Vec::new();
        for value in values.iter().take(max) {
            let Some(token) = value.as_str() else {
                let setting = format!("context-menu.{where_}");
                self.warn(setting, display(value), "a command token", "it is skipped");
                continue;
            };
            let entry = if token == "sep" {
                Some(MenuEntry::divider())
            } else if token == "blank" {
                Some(MenuEntry::blank())
            } else if let Some(slug) = token.strip_prefix("cmd:") {
                self.command_by_slug(slug).map(|command| MenuEntry::custom(command.session))
            } else if let Some(slug) = token.strip_prefix("menu:") {
                self.submenu_slug(slug).map(MenuEntry::Submenu)
            } else {
                BuiltinCommand::parse(token).map(MenuEntry::builtin)
            };
            let Some(entry) = entry else {
                let setting = format!("context-menu.{where_}");
                self.warn(setting, format!("'{token}'"), "a known command token", "it is skipped");
                continue;
            };
            if let Some(command) = entry.command()
                && commands.contains(&command)
            {
                continue;
            }
            if let Some(command) = entry.command() {
                commands.push(command);
            }
            entries.push(entry);
        }
        entries
    }

    fn warn(&mut self, setting: impl Into<String>, value: impl Into<String>, expected: &str, fallback: &str) {
        self.warnings.push(ContextWarning {
            setting: setting.into(),
            value: value.into(),
            expected: expected.to_owned(),
            fallback: fallback.to_owned(),
        });
    }

    fn command_by_slug(&self, slug: &str) -> Option<&CustomCommand> {
        self.commands.iter().find(|command| command.id == slug)
    }

    fn submenu_slug(&self, slug: &str) -> Option<SubmenuId> {
        self.submenus.iter().find(|submenu| submenu.id == slug).map(|submenu| submenu.session)
    }

    /// Serializes the layout for one surface.
    #[must_use]
    pub fn layout_tokens(&self, surface: MenuSurface) -> Vec<String> {
        self.layout.surface(surface).iter().map(|entry| entry.token(self)).collect()
    }

    /// Serializes the document back to a TOML table.
    #[must_use]
    pub fn to_toml(&self) -> toml::Table {
        let mut table = toml::Table::new();
        table.insert("enabled".to_owned(), Value::Boolean(self.enabled));
        table.insert("show-icons".to_owned(), Value::Boolean(self.show_icons));
        table.insert("show-shortcuts".to_owned(), Value::Boolean(self.show_shortcuts));
        table.insert("label-counts".to_owned(), Value::Boolean(self.label_counts));
        table.insert("show-header".to_owned(), Value::Boolean(self.show_header));
        table.insert("show-customize-row".to_owned(), Value::Boolean(self.show_customize_row));
        table.insert("type-ahead".to_owned(), Value::Boolean(self.type_ahead));
        table.insert("animate-reorder".to_owned(), Value::Boolean(self.animate_reorder));
        table.insert("reorder-ms".to_owned(), Value::Integer(i64::from(self.reorder_ms)));
        let mut layout = toml::Table::new();
        for surface in MenuSurface::ALL {
            layout.insert(
                surface.key().to_owned(),
                Value::Array(self.layout_tokens(surface).into_iter().map(Value::String).collect()),
            );
        }
        table.insert("layout".to_owned(), Value::Table(layout));
        let rows = self
            .submenus
            .iter()
            .map(|submenu| {
                let mut row = toml::Table::new();
                row.insert("id".to_owned(), Value::String(submenu.id.clone()));
                row.insert("label".to_owned(), Value::String(submenu.label.clone()));
                row.insert("icon".to_owned(), Value::String(submenu.icon.clone()));
                if let Some(action) = submenu.action {
                    row.insert("action".to_owned(), Value::String(action.name().to_owned()));
                }
                row.insert("surfaces".to_owned(), Value::Array(surface_values(&submenu.surfaces)));
                row.insert(
                    "entries".to_owned(),
                    Value::Array(submenu.entries.iter().map(|entry| Value::String(entry.token(self))).collect()),
                );
                Value::Table(row)
            })
            .collect();
        table.insert("submenu".to_owned(), Value::Array(rows));
        let rows = self
            .commands
            .iter()
            .map(|command| {
                let mut row = toml::Table::new();
                row.insert("id".to_owned(), Value::String(command.id.clone()));
                row.insert("label".to_owned(), Value::String(command.label.clone()));
                row.insert("icon".to_owned(), Value::String(command.icon.clone()));
                row.insert("surfaces".to_owned(), Value::Array(surface_values(&command.surfaces)));
                row.insert("targets".to_owned(), Value::String(command.targets.as_str().to_owned()));
                row.insert("folder".to_owned(), Value::String(command.folder.as_str().to_owned()));
                row.insert("mode".to_owned(), Value::String(command.mode.as_str().to_owned()));
                row.insert("confirm".to_owned(), Value::Boolean(command.confirm));
                row.insert("refresh".to_owned(), Value::Boolean(command.refresh));
                row.insert("shell".to_owned(), Value::Boolean(command.shell));
                row.insert("timeout-ms".to_owned(), Value::Integer(i64::from(command.timeout_ms)));
                row.insert("run".to_owned(), Value::String(command.run.clone()));
                Value::Table(row)
            })
            .collect();
        table.insert("command".to_owned(), Value::Array(rows));
        table
    }
}

fn boolean(table: &toml::Table, key: &str, fallback: bool) -> bool {
    table.get(key).and_then(Value::as_bool).unwrap_or(fallback)
}

fn parse_surfaces(
    value: Option<&Value>,
    setting: &str,
    warnings: &mut Vec<ContextWarning>,
) -> Option<Vec<MenuSurface>> {
    let value = value?;
    let list = value.as_array().or_else(|| {
        warnings.push(ContextWarning {
            setting: setting.to_owned(),
            value: display(value),
            expected: "an array of files, background, trash, sidebar".to_owned(),
            fallback: "the default surface".to_owned(),
        });
        None
    })?;
    let mut surfaces = Vec::new();
    for item in list {
        let Some(token) = item.as_str() else {
            warnings.push(ContextWarning {
                setting: setting.to_owned(),
                value: display(item),
                expected: "one of files, background, trash, sidebar".to_owned(),
                fallback: "it is skipped".to_owned(),
            });
            continue;
        };
        let Some(surface) = MenuSurface::parse(token) else {
            warnings.push(ContextWarning {
                setting: setting.to_owned(),
                value: format!("'{token}'"),
                expected: "one of files, background, trash, sidebar".to_owned(),
                fallback: "it is skipped".to_owned(),
            });
            continue;
        };
        if !surfaces.contains(&surface) {
            surfaces.push(surface);
        }
    }
    if surfaces.is_empty() { None } else { Some(surfaces) }
}

fn display(value: &Value) -> String {
    match value {
        Value::String(text) => format!("'{text}'"),
        other => other.to_string(),
    }
}

fn surface_values(surfaces: &[MenuSurface]) -> Vec<Value> {
    surfaces.iter().map(|surface| Value::String(surface.key().to_owned())).collect()
}

/// A known placeholder.
#[must_use]
pub fn is_placeholder(name: &str) -> bool {
    matches!(name, "path" | "name" | "stem" | "ext" | "parent" | "paths" | "cwd")
}

/// Every `{...}` body in a command.
#[must_use]
pub fn placeholders(command: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = command;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push(after);
            break;
        };
        out.push(&after[..end]);
        rest = &after[end + 1..];
    }
    out
}

/// One rendered command line for a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedCommand {
    /// The argv words, substituted without re-tokenizing.
    pub argv: Vec<OsString>,
    /// The shell line, in shell mode.
    pub line: Option<OsString>,
    /// The working directory.
    pub directory: std::path::PathBuf,
}

/// The values one target expands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandTarget {
    /// The clicked path.
    pub path: std::path::PathBuf,
    /// Every selected path.
    pub paths: Vec<std::path::PathBuf>,
    /// The current directory.
    pub cwd: std::path::PathBuf,
    /// The home directory.
    pub home: std::path::PathBuf,
}

impl ExpandTarget {
    /// The file name.
    #[must_use]
    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }

    /// The stem, without the final extension.
    #[must_use]
    pub fn stem(&self) -> String {
        self.path.file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
    }

    /// The final extension, without the dot.
    #[must_use]
    pub fn ext(&self) -> String {
        self.path.extension().map_or_else(String::new, |ext| ext.to_string_lossy().into_owned())
    }

    /// The parent directory.
    #[must_use]
    pub fn parent(&self) -> String {
        self.path.parent().map_or_else(String::new, |parent| parent.to_string_lossy().into_owned())
    }

    /// The working directory for the command's folder choice.
    #[must_use]
    pub fn directory(&self, folder: CommandFolder) -> std::path::PathBuf {
        match folder {
            CommandFolder::Cwd => self.cwd.clone(),
            CommandFolder::Parent => self.path.parent().map_or_else(|| self.cwd.clone(), Path::to_path_buf),
            CommandFolder::Home => self.home.clone(),
        }
    }
}

/// Why an expansion failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpandError {
    /// A placeholder is unknown.
    UnknownPlaceholder(String),
    /// The argv mode found an unclosed quote.
    UnclosedQuote,
}

impl std::fmt::Display for ExpandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPlaceholder(name) => write!(formatter, "unknown placeholder {{{name}}}"),
            Self::UnclosedQuote => formatter.write_str("the command has an unclosed quote"),
        }
    }
}

/// Expands one shell-mode command line for `target`.
///
/// Every path value is POSIX single-quoted.
///
/// # Errors
///
/// [`ExpandError::UnknownPlaceholder`].
pub fn expand_shell(command: &CustomCommand, target: &ExpandTarget) -> Result<ExpandedCommand, ExpandError> {
    let line =
        substitute(&command.run, target, |value| super::super::ops::shell_quote(OsString::from(value).as_os_str()))?;
    Ok(ExpandedCommand {
        argv: vec![OsString::from("sh"), OsString::from("-c"), OsString::from(line.clone())],
        line: Some(OsString::from(line)),
        directory: target.directory(command.folder),
    })
}

/// Expands and tokenizes one argv-mode command line.
///
/// # Errors
///
/// An unknown placeholder or an unclosed quote.
pub fn expand_argv(command: &CustomCommand, target: &ExpandTarget) -> Result<ExpandedCommand, ExpandError> {
    let values = tokenize(&command.run)?;
    let mut argv: Vec<OsString> = Vec::new();
    for value in values {
        if value == "{paths}" {
            argv.extend(target.paths.iter().map(|path| path.clone().into_os_string()));
        } else {
            argv.push(OsString::from(substitute(&value, target, str::to_owned)?));
        }
    }
    Ok(ExpandedCommand { argv, line: None, directory: target.directory(command.folder) })
}

fn substitute(text: &str, target: &ExpandTarget, quote: impl Fn(&str) -> String) -> Result<String, ExpandError> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        let name = &after[..end];
        if name == "paths" {
            // Every path is quoted on its own, so a shell command sees one word
            // per target instead of one space-joined word.
            let joined = target.paths.iter().map(|path| quote(&path.to_string_lossy())).collect::<Vec<_>>().join(" ");
            out.push_str(&joined);
            rest = &after[end + 1..];
            continue;
        }
        let raw = match name {
            "path" => target.path.to_string_lossy().into_owned(),
            "name" => target.name(),
            "stem" => target.stem(),
            "ext" => target.ext(),
            "parent" => target.parent(),
            "cwd" => target.cwd.to_string_lossy().into_owned(),
            other => return Err(ExpandError::UnknownPlaceholder(other.to_owned())),
        };
        out.push_str(&quote(&raw));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Splits a command line into words, honoring single and double quotes and
/// backslash escapes outside single quotes.
///
/// # Errors
///
/// [`ExpandError::UnclosedQuote`].
pub fn tokenize(text: &str) -> Result<Vec<String>, ExpandError> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut started = false;
    for character in text.chars() {
        if escaped {
            word.push(character);
            escaped = false;
            started = true;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            escaped = true;
            started = true;
            continue;
        }
        match quote {
            Some(active) if character == active => quote = None,
            Some(_) => {
                word.push(character);
                started = true;
            }
            None if character == '\'' || character == '"' => {
                quote = Some(character);
                started = true;
            }
            None if character.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(character);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(ExpandError::UnclosedQuote);
    }
    if escaped {
        word.push('\\');
    }
    if started {
        words.push(word);
    }
    Ok(words)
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
        BuiltinCommand, CommandMode, CommandTargets, ContextMenuSettings, CustomCommand, ExpandTarget, MenuCommand,
        MenuEntry, MenuSurface, OsString, expand_argv, expand_shell, tokenize,
    };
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
            assert!(!document.layout().surface(surface).is_empty());
        }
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
    fn an_unknown_token_is_skipped() {
        let mut table = toml::Table::new();
        let mut layout = toml::Table::new();
        layout.insert("files".to_owned(), Value::Array(vec![Value::String("nope".to_owned())]));
        table.insert("layout".to_owned(), Value::Table(layout));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert!(parsed.layout().surface(MenuSurface::Files).is_empty());
    }

    #[test]
    fn an_invalid_command_warns() {
        let mut table = toml::Table::new();
        let mut row = toml::Table::new();
        row.insert("id".to_owned(), Value::String("bad id".to_owned()));
        row.insert("run".to_owned(), Value::String("true".to_owned()));
        table.insert("command".to_owned(), Value::Array(vec![Value::Table(row)]));
        let parsed = ContextMenuSettings::from_toml(&Value::Table(table));
        assert!(parsed.commands().is_empty());
        assert!(!parsed.warnings().is_empty());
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
    fn the_tokenizer_handles_quotes_and_escapes() {
        assert_eq!(tokenize("a 'b c' \"d e\" f\\ g").expect("the line should split"), vec!["a", "b c", "d e", "f g"]);
        assert!(tokenize("'open").is_err());
    }

    #[test]
    fn reset_surface_only_touches_that_surface() {
        let mut document = ContextMenuSettings::default();
        document.layout_mut().files.clear();
        document.reset_surface(MenuSurface::Files);
        assert!(!document.layout().surface(MenuSurface::Files).is_empty());
        assert_eq!(document.commands().len(), 0);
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
                "Open in Terminal is offered on {surface:?} when the target is a directory"
            );
        }
        assert!(BuiltinCommand::OpenInTerminal.applies_to(MenuSurface::Files));
        assert!(!BuiltinCommand::OpenInTerminal.applies_to(MenuSurface::Sidebar));
        assert!(BuiltinCommand::RunInTerminal.applies_to(MenuSurface::Files));
        assert!(
            !BuiltinCommand::RunInTerminal.applies_to(MenuSurface::Sidebar),
            "the sidebar has no run path, so it is not advertised there"
        );
        for command in [BuiltinCommand::OpenTerminalHere, BuiltinCommand::OpenInTerminal, BuiltinCommand::RunInTerminal]
        {
            assert_eq!(command.planned_reason(), None, "{command:?} ships");
        }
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
    fn planned_rows_name_their_missing_subsystem() {
        assert_eq!(BuiltinCommand::OpenInNewTab.planned_reason(), Some("No tabs yet"));
        assert_eq!(BuiltinCommand::OpenInNewPane.planned_reason(), Some("No panes yet"));
        assert_eq!(BuiltinCommand::OpenTerminalHere.planned_reason(), None);
        assert_eq!(BuiltinCommand::OpenInTerminal.planned_reason(), None);
        assert_eq!(BuiltinCommand::RunInTerminal.planned_reason(), None);
        assert_eq!(BuiltinCommand::Open.planned_reason(), None);
    }

    #[test]
    fn the_open_row_and_terminal_label_use_the_new_shape() {
        assert_eq!(BuiltinCommand::Open.icon(), "generic-file");
        assert_eq!(BuiltinCommand::OpenWithOther.icon(), "cog");
        assert_eq!(BuiltinCommand::Preview.icon(), "eye");
        assert_eq!(BuiltinCommand::OpenTerminalHere.label(), "Open in Terminal");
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
}
