//! The semantic icon manifest and its validation.

use super::{FolderKind, IconStyle, folder_role};
use crate::fs::listing::{Entry, EntryKind, SymlinkKind};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

type GlyphDefinitions = BTreeMap<String, GlyphDefinition>;
type SemanticRoles = BTreeMap<String, SemanticIcon>;

/// The embedded semantic icon manifest.
pub const EMBEDDED_MANIFEST: &str = include_str!("../../assets/icons/manifest.toml");

pub(crate) const REQUIRED_GLYPHS: &[&str] = &[
    "generic-file",
    INFORMATION_ROLE,
    CHECK_ROLE,
    ERROR_ROLE,
    CLOSE_ROLE,
    SETTINGS_ROLE,
    HELP_ROLE,
    ABOUT_ROLE,
    QUIT_ROLE,
    "folder",
    "place-desktop",
    "place-documents",
    "place-downloads",
    "place-music",
    "place-pictures",
    "place-videos",
    "folder-desktop",
    "folder-documents",
    "folder-downloads",
    "folder-music",
    "folder-pictures",
    "folder-videos",
    "folder-link",
    "folder-lock",
    "folder-account",
    HOME_ROLE,
    "bookmark",
    HARDDISK_ROLE,
    "usb",
    "clock",
    "star",
    "trash",
    CATEGORY_APPEARANCE_ROLE,
    CATEGORY_FILE_VIEW_ROLE,
    CATEGORY_SIDEBAR_ROLE,
    CATEGORY_PREVIEW_ROLE,
    CATEGORY_STATUS_BAR_ROLE,
    CATEGORY_BEHAVIOR_ROLE,
    CATEGORY_KEYS_ROLE,
    CATEGORY_OPTIMIZATION_ROLE,
    CATEGORY_ADVANCED_ROLE,
    CHEVRON_LEFT_ROLE,
    CHEVRON_RIGHT_ROLE,
    SORT_ROLE,
    SEARCH_ROLE,
    SORT_NAME_ROLE,
    SORT_SIZE_ROLE,
    SORT_MODIFIED_ROLE,
    SORT_TYPE_ROLE,
    "code-file",
    "document-file",
    "pdf-file",
    "image-file",
    "video-file",
    "audio-file",
    "archive-file",
    "font-file",
    "executable-file",
    "package-file",
    "disk-file",
    "database-file",
    "certificate-file",
    "config-file",
    "ebook-file",
    "model-file",
    "email-file",
    "torrent-file",
];

/// The stable semantic role for an information marker.
pub const INFORMATION_ROLE: &str = "information";
/// The stable semantic role for a completed outcome marker.
pub const CHECK_ROLE: &str = "check";
/// The stable semantic role for a failed outcome marker.
pub const ERROR_ROLE: &str = "error";
/// The stable semantic role for the floating-panel close button.
pub const CLOSE_ROLE: &str = "close";
/// The stable semantic role for the Settings menu item.
pub const SETTINGS_ROLE: &str = "settings";
/// The stable semantic role for the Help menu item.
pub const HELP_ROLE: &str = "help";
/// The stable semantic role for the About menu item.
pub const ABOUT_ROLE: &str = "about";
/// The stable semantic role for the Quit menu item.
pub const QUIT_ROLE: &str = "quit";
/// The stable semantic role for the Settings Appearance category.
pub const CATEGORY_APPEARANCE_ROLE: &str = "category-appearance";
/// The stable semantic role for the Settings File view category.
pub const CATEGORY_FILE_VIEW_ROLE: &str = "category-file-view";
/// The stable semantic role for the Settings Sidebar category.
pub const CATEGORY_SIDEBAR_ROLE: &str = "category-sidebar";
/// The stable semantic role for the Settings Preview category.
pub const CATEGORY_PREVIEW_ROLE: &str = "category-preview";
/// The stable semantic role for the Settings Status bar category.
pub const CATEGORY_STATUS_BAR_ROLE: &str = "category-status-bar";
/// The stable semantic role for the Settings Behavior category.
pub const CATEGORY_BEHAVIOR_ROLE: &str = "category-behavior";
/// The stable semantic role for the Settings Keys category.
pub const CATEGORY_KEYS_ROLE: &str = "category-keys";
/// The stable semantic role for the Settings Performance category.
pub const CATEGORY_OPTIMIZATION_ROLE: &str = "category-optimization";
/// The stable semantic role for the Settings Advanced category.
pub const CATEGORY_ADVANCED_ROLE: &str = "category-advanced";
/// The stable semantic role for the Settings Right-click menu category.
pub const CATEGORY_CONTEXT_MENU_ROLE: &str = "category-context-menu";
/// The stable role for the context-menu pointer.
pub const MOUSE_POINTER_ROLE: &str = "mouse-pointer";
/// The drag grip.
pub const GRIP_ROLE: &str = "grip";
/// Copy.
pub const CONTENT_COPY_ROLE: &str = "content-copy";
/// Cut.
pub const CONTENT_CUT_ROLE: &str = "content-cut";
/// Duplicate.
pub const CONTENT_DUPLICATE_ROLE: &str = "content-duplicate";
/// Paste.
pub const CONTENT_PASTE_ROLE: &str = "content-paste";
/// Rename.
pub const PENCIL_ROLE: &str = "pencil";
/// Select all.
pub const SELECT_ALL_ROLE: &str = "select-all";
/// An eye.
pub const EYE_ROLE: &str = "eye";
/// Play.
pub const PLAY_ROLE: &str = "play";
/// A terminal.
pub const TERMINAL_ROLE: &str = "terminal";
/// A plus.
pub const PLUS_ROLE: &str = "plus";
/// A folder plus.
pub const FOLDER_PLUS_ROLE: &str = "folder-plus";
/// A cog.
pub const COG_ROLE: &str = "cog";
/// A left rotate arrow.
pub const ROTATE_LEFT_ROLE: &str = "rotate-left";
/// The stable semantic role for the top-bar Back button.
pub const CHEVRON_LEFT_ROLE: &str = "chevron-left";
/// The stable semantic role for the top-bar Forward button.
pub const CHEVRON_RIGHT_ROLE: &str = "chevron-right";
/// The stable semantic role for the top-bar Sort control.
pub const SORT_ROLE: &str = "sort";
/// The stable semantic role for the top-bar Search control.
pub const SEARCH_ROLE: &str = "search";
/// The stable semantic role for the sort mode that orders by name.
pub const SORT_NAME_ROLE: &str = "sort-name";
/// The stable semantic role for the sort mode that orders by size.
pub const SORT_SIZE_ROLE: &str = "sort-size";
/// The stable semantic role for the sort mode that orders by modified time.
pub const SORT_MODIFIED_ROLE: &str = "sort-modified";
/// The stable semantic role for the sort mode that orders by file type.
pub const SORT_TYPE_ROLE: &str = "sort-type";
/// The stable semantic role for the Home crumb and the sidebar Home place.
pub const HOME_ROLE: &str = "home";
/// The stable semantic role for folders and the empty-folder state.
pub const FOLDER_ROLE: &str = "folder";
/// The stable semantic role for the Recent place and the empty-recent state.
pub const CLOCK_ROLE: &str = "clock";
/// The stable semantic role for the Starred place and the empty-starred state.
pub const STAR_ROLE: &str = "star";
/// The stable semantic role for the Trash place and the empty-trash state.
pub const TRASH_ROLE: &str = "trash";
/// The stable semantic role for the Root crumb and disk places.
pub const HARDDISK_ROLE: &str = "harddisk";

/// A stable semantic icon identity.
///
/// The manifest owns the mapping from this identity to font codepoints.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SemanticIcon {
    id: String,
}

impl SemanticIcon {
    fn new(id: String) -> Self {
        Self { id }
    }

    /// The stable semantic ID.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.id
    }
}

impl fmt::Display for SemanticIcon {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.id)
    }
}

/// The pinned source of the bundled icon font.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontSource {
    name: String,
    version: String,
    sha256: String,
    source_sha256: String,
}

impl FontSource {
    /// The font's human-readable name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The exact font release.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The SHA-256 digest of the bundled font file.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// The SHA-256 digest of the full source font.
    #[must_use]
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
}

/// One semantic role's font codepoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphDefinition {
    filled: char,
    outline: Option<char>,
}

impl GlyphDefinition {
    /// Resolve the requested style to one codepoint.
    ///
    /// A missing outline variant uses the filled codepoint.
    #[must_use]
    pub fn codepoint(self, style: IconStyle) -> char {
        match style {
            IconStyle::Filled => self.filled,
            IconStyle::Outline => self.outline.unwrap_or(self.filled),
        }
    }

    /// The filled codepoint.
    #[must_use]
    pub fn filled(self) -> char {
        self.filled
    }

    /// The optional outline codepoint.
    #[must_use]
    pub fn outline(self) -> Option<char> {
        self.outline
    }
}

/// A validated semantic icon catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    font: FontSource,
    glyphs: GlyphDefinitions,
    roles: SemanticRoles,
    extensions: BTreeMap<String, SemanticIcon>,
    filenames: BTreeMap<String, SemanticIcon>,
}

impl Catalog {
    /// Parse and validate the embedded manifest.
    ///
    /// # Errors
    ///
    /// Return [`CatalogError`] when the embedded manifest is malformed.
    pub fn embedded() -> Result<Self, CatalogError> {
        Self::parse(EMBEDDED_MANIFEST)
    }

    /// Parse and validate a semantic manifest.
    ///
    /// # Errors
    ///
    /// Return [`CatalogError`] when the manifest is malformed or contains an
    /// invalid reference.
    pub fn parse(text: &str) -> Result<Self, CatalogError> {
        let root = text.parse::<toml::Table>().map_err(|source| CatalogError::Parse { message: source.to_string() })?;

        reject_unknown_fields(&root, "manifest", &["font", "glyphs", "extensions", "filenames"])?;
        let font = parse_font(required_table(&root, "font", "manifest")?)?;
        let (glyphs, roles) = parse_glyphs(required_table(&root, "glyphs", "manifest")?)?;

        for required in REQUIRED_GLYPHS {
            if !glyphs.contains_key(*required) {
                return Err(CatalogError::MissingRequiredGlyph { glyph: (*required).to_owned() });
            }
        }

        let extensions = parse_references(root.get("extensions"), "extensions", "extension", &roles, |value| {
            normalize_extension(value)
        })?;
        let filenames =
            parse_references(root.get("filenames"), "filenames", "filename", &roles, |value| Ok(value.to_owned()))?;

        Ok(Self { font, glyphs, roles, extensions, filenames })
    }

    /// The pinned font source.
    #[must_use]
    pub fn font_source(&self) -> &FontSource {
        &self.font
    }

    /// Find one semantic role by ID.
    ///
    /// # Errors
    ///
    /// Return [`CatalogError::UnknownGlyph`] when the ID is not in the catalog.
    pub fn role(&self, id: &str) -> Result<&SemanticIcon, CatalogError> {
        self.roles
            .get(id)
            .ok_or_else(|| CatalogError::UnknownGlyph { path: "manifest".to_owned(), glyph: id.to_owned() })
    }

    /// Find the role assigned to a file extension.
    ///
    /// Extension matching is case-insensitive.
    #[must_use]
    pub fn role_for_extension(&self, extension: &str) -> Option<&SemanticIcon> {
        let normalized = extension.to_ascii_lowercase();
        self.extensions.get(&normalized)
    }

    /// Find the role assigned to an exact filename.
    #[must_use]
    pub fn role_for_filename(&self, filename: &str) -> Option<&SemanticIcon> {
        self.filenames.get(filename)
    }

    /// The semantic role ID for one directory entry.
    ///
    /// Directories and symlinks to directories resolve from their access, link
    /// state, optional XDG identity hint, and the folder-icon toggle, then fall
    /// back to `folder`. Other entries resolve by exact filename, then
    /// extension, then the generic document role.
    #[must_use]
    pub fn role_id_for_entry(&self, entry: &Entry, hint: Option<FolderKind>, folder_icons: bool) -> String {
        if entry.is_directory() {
            let linked = matches!(entry.kind, EntryKind::Symlink(SymlinkKind::Directory));
            let role = folder_role(hint.unwrap_or(FolderKind::Plain), entry.access, linked, folder_icons);
            return if self.role(role).is_ok() { role.to_owned() } else { "folder".to_owned() };
        }
        if let Some(name) = entry.name.to_str()
            && let Some(role) = self.role_for_filename(name)
        {
            return role.as_str().to_owned();
        }
        if let Some(extension) = entry.path.extension().and_then(|value| value.to_str())
            && let Some(role) = self.role_for_extension(extension)
        {
            return role.as_str().to_owned();
        }
        "generic-file".to_owned()
    }

    /// Resolve one role's codepoints.
    ///
    /// # Errors
    ///
    /// Return [`CatalogError::UnknownGlyph`] when the role is not in the catalog.
    pub fn glyph(&self, role: &SemanticIcon) -> Result<GlyphDefinition, CatalogError> {
        self.glyphs
            .get(role.as_str())
            .copied()
            .ok_or_else(|| CatalogError::UnknownGlyph { path: "manifest".to_owned(), glyph: role.as_str().to_owned() })
    }

    /// Visit every semantic role in stable ID order.
    pub fn roles(&self) -> impl Iterator<Item = &SemanticIcon> {
        self.roles.values()
    }

    /// Visit every extension override in stable order.
    pub fn extensions(&self) -> impl Iterator<Item = (&str, &SemanticIcon)> {
        self.extensions.iter().map(|(extension, role)| (extension.as_str(), role))
    }

    /// Visit every filename override in stable order.
    pub fn filenames(&self) -> impl Iterator<Item = (&str, &SemanticIcon)> {
        self.filenames.iter().map(|(filename, role)| (filename.as_str(), role))
    }
}

fn parse_font(table: &toml::Table) -> Result<FontSource, CatalogError> {
    reject_unknown_fields(table, "font", &["name", "version", "sha256", "source_sha256"])?;
    let name = required_string(table, "font", "name")?.to_owned();
    let version = required_string(table, "font", "version")?.to_owned();
    let sha256 = parse_sha256(table, "sha256")?;
    let source_sha256 = parse_sha256(table, "source_sha256")?;

    Ok(FontSource { name, version, sha256, source_sha256 })
}

fn parse_sha256(table: &toml::Table, field: &'static str) -> Result<String, CatalogError> {
    let value = required_string(table, "font", field)?.to_ascii_lowercase();
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CatalogError::InvalidFontSource { field });
    }
    Ok(value)
}

fn parse_glyphs(table: &toml::Table) -> Result<(GlyphDefinitions, SemanticRoles), CatalogError> {
    let mut definitions = BTreeMap::new();
    let mut roles = BTreeMap::new();
    let mut seen = BTreeSet::new();

    for (id, value) in table {
        let path = format!("glyphs.{id}");
        validate_semantic_id(id, &path)?;
        if !seen.insert(id.clone()) {
            return Err(CatalogError::DuplicateSemanticId { glyph: id.clone() });
        }

        let glyph_table =
            value.as_table().ok_or_else(|| CatalogError::InvalidType { path: path.clone(), expected: "a table" })?;
        reject_unknown_fields(glyph_table, &path, &["filled", "outline"])?;
        let filled = parse_codepoint(required_string(glyph_table, &path, "filled")?, &path, "filled")?;
        let outline = glyph_table
            .get("outline")
            .map(|value| {
                let text = value.as_str().ok_or_else(|| CatalogError::InvalidType {
                    path: format!("{path}.outline"),
                    expected: "a string",
                })?;
                parse_codepoint(text, &path, "outline")
            })
            .transpose()?;

        definitions.insert(id.clone(), GlyphDefinition { filled, outline });
        roles.insert(id.clone(), SemanticIcon::new(id.clone()));
    }

    Ok((definitions, roles))
}

fn parse_references(
    value: Option<&toml::Value>,
    section: &str,
    item_kind: &str,
    roles: &BTreeMap<String, SemanticIcon>,
    normalize: impl Fn(&str) -> Result<String, CatalogError>,
) -> Result<BTreeMap<String, SemanticIcon>, CatalogError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let table =
        value.as_table().ok_or_else(|| CatalogError::InvalidType { path: section.to_owned(), expected: "a table" })?;
    let mut references = BTreeMap::new();

    for (name, value) in table {
        let path = format!("{section}.{name}");
        let normalized = normalize(name)?;
        if normalized.is_empty() {
            return Err(CatalogError::InvalidReference { path, kind: item_kind.to_owned() });
        }

        let reference_table =
            value.as_table().ok_or_else(|| CatalogError::InvalidType { path: path.clone(), expected: "a table" })?;
        reject_unknown_fields(reference_table, &path, &["glyph"])?;
        let glyph = required_string(reference_table, &path, "glyph")?;
        let role = roles
            .get(glyph)
            .ok_or_else(|| CatalogError::UnknownGlyph { path: path.clone(), glyph: glyph.to_owned() })?;

        if references.insert(normalized, role.clone()).is_some() {
            return Err(CatalogError::DuplicateReference { path, kind: item_kind.to_owned() });
        }
    }

    Ok(references)
}

fn normalize_extension(value: &str) -> Result<String, CatalogError> {
    let normalized = value.to_ascii_lowercase();
    if normalized.is_empty()
        || !normalized.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(CatalogError::InvalidReference {
            path: format!("extensions.{value}"),
            kind: "extension".to_owned(),
        });
    }
    Ok(normalized)
}

fn validate_semantic_id(value: &str, path: &str) -> Result<(), CatalogError> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(CatalogError::InvalidSemanticId { path: path.to_owned() });
    }
    Ok(())
}

fn parse_codepoint(value: &str, path: &str, field: &str) -> Result<char, CatalogError> {
    let digits = value.strip_prefix("U+").or_else(|| value.strip_prefix("u+")).unwrap_or(value);
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CatalogError::InvalidCodepoint {
            path: path.to_owned(),
            field: field.to_owned(),
            value: value.to_owned(),
        });
    }
    let number = u32::from_str_radix(digits, 16).map_err(|_| CatalogError::InvalidCodepoint {
        path: path.to_owned(),
        field: field.to_owned(),
        value: value.to_owned(),
    })?;
    char::from_u32(number).ok_or_else(|| CatalogError::InvalidCodepoint {
        path: path.to_owned(),
        field: field.to_owned(),
        value: value.to_owned(),
    })
}

fn required_table<'a>(table: &'a toml::Table, name: &str, path: &str) -> Result<&'a toml::Table, CatalogError> {
    table
        .get(name)
        .ok_or_else(|| CatalogError::MissingSection { section: name.to_owned(), path: path.to_owned() })?
        .as_table()
        .ok_or_else(|| CatalogError::InvalidType { path: format!("{path}.{name}"), expected: "a table" })
}

fn required_string<'a>(table: &'a toml::Table, path: &str, field: &str) -> Result<&'a str, CatalogError> {
    let value = table
        .get(field)
        .ok_or_else(|| CatalogError::MissingField { path: path.to_owned(), field: field.to_owned() })?;
    value.as_str().ok_or_else(|| CatalogError::InvalidType { path: format!("{path}.{field}"), expected: "a string" })
}

fn reject_unknown_fields(table: &toml::Table, path: &str, allowed: &[&str]) -> Result<(), CatalogError> {
    for key in table.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(CatalogError::UnknownField { path: format!("{path}.{key}") });
        }
    }
    Ok(())
}

/// Explain why a semantic icon manifest is invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    /// The TOML document could not be parsed.
    Parse {
        /// The parser message.
        message: String,
    },
    /// A required table is missing.
    MissingSection {
        /// The missing table name.
        section: String,
        /// The path that expected the table.
        path: String,
    },
    /// A required field is missing.
    MissingField {
        /// The containing path.
        path: String,
        /// The missing field name.
        field: String,
    },
    /// A field has an unsupported TOML type.
    InvalidType {
        /// The field path.
        path: String,
        /// The expected type.
        expected: &'static str,
    },
    /// A field is not part of the manifest schema.
    UnknownField {
        /// The unexpected field path.
        path: String,
    },
    /// A semantic ID contains unsupported characters.
    InvalidSemanticId {
        /// The invalid semantic path.
        path: String,
    },
    /// A semantic ID appears more than once.
    DuplicateSemanticId {
        /// The duplicate semantic ID.
        glyph: String,
    },
    /// A codepoint is not a Unicode scalar value.
    InvalidCodepoint {
        /// The glyph path.
        path: String,
        /// The field name.
        field: String,
        /// The invalid value.
        value: String,
    },
    /// A reference points to a missing semantic glyph.
    UnknownGlyph {
        /// The reference path.
        path: String,
        /// The missing semantic ID.
        glyph: String,
    },
    /// A reference key has an unsupported shape.
    InvalidReference {
        /// The reference path.
        path: String,
        /// The reference kind.
        kind: String,
    },
    /// Two references resolve to the same normalized key.
    DuplicateReference {
        /// The duplicate reference path.
        path: String,
        /// The reference kind.
        kind: String,
    },
    /// A required base glyph is missing.
    MissingRequiredGlyph {
        /// The missing semantic ID.
        glyph: String,
    },
    /// The pinned font metadata is invalid.
    InvalidFontSource {
        /// The invalid field.
        field: &'static str,
    },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse { message } => write!(formatter, "cannot parse icon manifest: {message}"),
            Self::MissingSection { section, path } => write!(formatter, "{path} is missing the {section} table"),
            Self::MissingField { path, field } => write!(formatter, "{path} is missing {field}"),
            Self::InvalidType { path, expected } => write!(formatter, "{path} must be {expected}"),
            Self::UnknownField { path } => write!(formatter, "{path} is not a supported icon manifest field"),
            Self::InvalidSemanticId { path } => {
                write!(formatter, "{path} must use lowercase letters, digits, and hyphens")
            }
            Self::DuplicateSemanticId { glyph } => write!(formatter, "semantic glyph {glyph} is duplicated"),
            Self::InvalidCodepoint { path, field, value } => {
                write!(formatter, "{path}.{field} has invalid Unicode codepoint {value:?}")
            }
            Self::UnknownGlyph { path, glyph } => write!(formatter, "{path} references missing glyph {glyph}"),
            Self::InvalidReference { path, kind } => write!(formatter, "{path} is not a valid {kind}"),
            Self::DuplicateReference { path, kind } => write!(formatter, "{path} duplicates another {kind}"),
            Self::MissingRequiredGlyph { glyph } => write!(formatter, "required glyph {glyph} is missing"),
            Self::InvalidFontSource { field } => write!(formatter, "font {field} is invalid"),
        }
    }
}

impl Error for CatalogError {}

#[cfg(test)]
mod tests {
    use super::{
        ABOUT_ROLE, CATEGORY_SIDEBAR_ROLE, CATEGORY_STATUS_BAR_ROLE, Catalog, CatalogError, EMBEDDED_MANIFEST,
        HELP_ROLE, INFORMATION_ROLE, SETTINGS_ROLE,
    };

    #[test]
    fn the_embedded_manifest_parses_and_has_required_roles() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        assert!(catalog.role("generic-file").is_ok());
        assert!(catalog.role("language-rust").is_ok());
        assert!(catalog.glyph(catalog.role("folder").expect("folder should exist")).is_ok());
    }

    #[test]
    fn every_extension_and_filename_points_to_a_real_role() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        for (extension, role) in catalog.extensions() {
            assert!(catalog.role(role.as_str()).is_ok(), "extension {extension} has an invalid role");
        }
        for (filename, role) in catalog.filenames() {
            assert!(catalog.role(role.as_str()).is_ok(), "filename {filename} has an invalid role");
        }
    }

    #[test]
    fn a_missing_outline_variant_resolves_to_the_filled_glyph() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("pdf-file").expect("the PDF role should exist");
        let definition = catalog.glyph(role).expect("the PDF glyph should exist");

        assert_eq!(definition.outline(), None);
        assert_eq!(definition.codepoint(crate::icons::IconStyle::Outline), definition.filled());
    }

    #[test]
    fn the_information_role_has_a_distinct_outline_variant() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role(INFORMATION_ROLE).expect("the information role should exist");
        let definition = catalog.glyph(role).expect("the information glyph should exist");

        assert!(definition.outline().is_some());
        assert_ne!(definition.codepoint(crate::icons::IconStyle::Outline), definition.filled());
    }

    #[test]
    fn the_outcome_roles_have_distinct_outline_variants() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        for role_id in [INFORMATION_ROLE, super::CHECK_ROLE, super::ERROR_ROLE] {
            let role = catalog.role(role_id).expect("the outcome role should exist");
            let definition = catalog.glyph(role).expect("the outcome glyph should exist");
            assert!(definition.outline().is_some(), "{role_id} keeps an outline variant");
            assert_ne!(definition.codepoint(crate::icons::IconStyle::Outline), definition.filled());
        }
    }

    #[test]
    fn the_restyleable_escape_menu_roles_have_distinct_outline_variants() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        for role_id in [SETTINGS_ROLE, HELP_ROLE, ABOUT_ROLE] {
            let role = catalog.role(role_id).expect("the menu role should exist");
            let definition = catalog.glyph(role).expect("the menu glyph should exist");

            assert!(definition.outline().is_some(), "{role_id} should have an outline variant");
            assert_ne!(
                definition.codepoint(crate::icons::IconStyle::Outline),
                definition.filled(),
                "{role_id} should change when Outline is selected"
            );
        }
    }

    #[test]
    fn the_sidebar_category_uses_its_codicon_pair() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role(CATEGORY_SIDEBAR_ROLE).expect("the sidebar category role should exist");
        let definition = catalog.glyph(role).expect("the sidebar category glyph should exist");

        assert_eq!(definition.filled(), '\u{ebf3}');
        assert_eq!(definition.outline(), Some('\u{ec02}'));
    }

    #[test]
    fn the_status_bar_category_uses_its_codicon_pair() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role(CATEGORY_STATUS_BAR_ROLE).expect("the status bar category role should exist");
        let definition = catalog.glyph(role).expect("the status bar category glyph should exist");

        assert_eq!(definition.filled(), '\u{ebf5}');
        assert_eq!(definition.outline(), Some('\u{ec01}'));
    }

    #[test]
    fn the_sidebar_music_and_documents_roles_use_their_filled_codepoints() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        let music = catalog.role("place-music").expect("the music place should exist");
        let music = catalog.glyph(music).expect("the music glyph should exist");
        assert_eq!(music.filled(), '\u{f075a}');
        assert_eq!(music.outline(), None);

        let documents = catalog.role("place-documents").expect("the documents place should exist");
        let documents = catalog.glyph(documents).expect("the documents glyph should exist");
        assert_eq!(documents.filled(), '\u{f0219}');
        assert_eq!(documents.outline(), Some('\u{f09ee}'));
    }

    #[test]
    fn extensions_are_case_insensitive() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        assert_eq!(catalog.role_for_extension("RS"), catalog.role_for_extension("rs"));
        assert!(catalog.role_for_extension("RS").is_some());
    }

    #[test]
    fn a_missing_glyph_reference_is_rejected() {
        let source = EMBEDDED_MANIFEST.replace("glyph = \"language-rust\"", "glyph = \"language-missing\"");

        assert!(matches!(Catalog::parse(&source), Err(CatalogError::UnknownGlyph { .. })));
    }

    #[test]
    fn an_invalid_codepoint_is_rejected() {
        let source = EMBEDDED_MANIFEST.replace("filled = \"F0214\"", "filled = \"110000\"");

        assert!(matches!(Catalog::parse(&source), Err(CatalogError::InvalidCodepoint { .. })));
    }

    #[test]
    fn a_missing_required_role_is_rejected() {
        let source = EMBEDDED_MANIFEST.replace(
            "[glyphs.folder]\nfilled = \"F024B\" # md-folder\noutline = \"F0256\" # md-folder_outline\n\n",
            "",
        );

        assert!(matches!(Catalog::parse(&source), Err(CatalogError::MissingRequiredGlyph { .. })));
    }

    #[test]
    fn non_language_glyphs_are_material_design_artwork() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");

        for role in catalog.roles() {
            let definition = catalog.glyph(role).expect("every role should have a glyph");
            let codepoints = std::iter::once(Some(definition.filled())).chain(std::iter::once(definition.outline()));
            let language = role.as_str().starts_with("language-");
            // The Settings sidebar and status bar roles want codicon layout pairs,
            // which name their surfaces directly instead of a page split.
            let codicon = matches!(role.as_str(), CATEGORY_SIDEBAR_ROLE | CATEGORY_STATUS_BAR_ROLE);

            for codepoint in codepoints.flatten() {
                let scalar = u32::from(codepoint);
                let material = (0xF_0001..=0xF_1FFF).contains(&scalar);
                assert!(
                    material || ((language || codicon) && (0xE_000..=0xE_FFF).contains(&scalar)),
                    "{} uses U+{scalar:04X}, which is outside the Material Design range",
                    role.as_str()
                );
            }
        }
    }

    #[test]
    fn language_roles_without_material_design_artwork_use_one_named_glyph() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let tom = catalog.role("language-toml").expect("the TOML role should exist");
        let definition = catalog.glyph(tom).expect("the TOML glyph should exist");

        assert_eq!(definition.filled(), '\u{e6b2}');
        assert_eq!(definition.outline(), None);
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one assertion per role outcome")]
    fn entry_roles_follow_kind_access_hint_filename_and_extension() {
        use crate::fs::listing::{Entry, EntryAccess, EntryKind, SymlinkKind};
        use crate::icons::FolderKind;
        use std::ffi::OsString;
        use std::path::PathBuf;

        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let entry = |name: &str, kind: EntryKind, access: EntryAccess| Entry {
            path: PathBuf::from(name),
            name: OsString::from(name),
            kind,
            access,
            size: None,
            modified: None,
        };

        assert_eq!(
            catalog.role_id_for_entry(&entry("docs", EntryKind::Directory, EntryAccess::Writable), None, true),
            "folder"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Desktop", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::Desktop),
                true
            ),
            "folder-desktop"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Downloads", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::Downloads),
                true
            ),
            "folder-downloads"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("link", EntryKind::Symlink(SymlinkKind::Directory), EntryAccess::Writable),
                Some(FolderKind::Downloads),
                true
            ),
            "folder-link",
            "a link beats the identity"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Desktop", EntryKind::Directory, EntryAccess::ReadOnly),
                Some(FolderKind::Desktop),
                true
            ),
            "folder-lock",
            "a lock beats the identity"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("link", EntryKind::Symlink(SymlinkKind::Directory), EntryAccess::ReadOnly),
                Some(FolderKind::Videos),
                true
            ),
            "folder-link",
            "a link beats the lock"
        );
        assert_eq!(
            catalog.role_id_for_entry(&entry("main.rs", EntryKind::File, EntryAccess::Writable), None, true),
            "language-rust"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("link", EntryKind::Symlink(SymlinkKind::File), EntryAccess::Writable),
                None,
                true
            ),
            "generic-file"
        );
        assert_eq!(
            catalog.role_id_for_entry(&entry("notes.unknownext", EntryKind::File, EntryAccess::Writable), None, true),
            "generic-file"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Docs", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::Documents),
                true
            ),
            "folder-documents"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Pics", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::Pictures),
                true
            ),
            "folder-pictures"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Clips", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::Videos),
                true
            ),
            "folder-videos"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("Songs", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::Music),
                true
            ),
            "folder-music"
        );
        assert_eq!(
            catalog.role_id_for_entry(
                &entry("me", EntryKind::Directory, EntryAccess::Writable),
                Some(FolderKind::User),
                true
            ),
            "folder-account"
        );
    }

    #[test]
    fn a_disabled_toggle_returns_the_plain_folder() {
        use crate::fs::listing::{Entry, EntryAccess, EntryKind};
        use crate::icons::FolderKind;
        use std::ffi::OsString;
        use std::path::PathBuf;

        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let entry = Entry {
            path: PathBuf::from("Desktop"),
            name: OsString::from("Desktop"),
            kind: EntryKind::Directory,
            access: EntryAccess::ReadOnly,
            size: None,
            modified: None,
        };

        assert_eq!(catalog.role_id_for_entry(&entry, Some(FolderKind::Desktop), false), "folder");
    }

    #[test]
    fn a_missing_hint_role_falls_back_to_the_plain_folder() {
        use crate::fs::listing::{Entry, EntryAccess, EntryKind};
        use crate::icons::FolderKind;
        use std::ffi::OsString;
        use std::path::PathBuf;

        let mut catalog = Catalog::embedded().expect("the embedded manifest should parse");
        catalog.roles.remove("folder-desktop");
        catalog.glyphs.remove("folder-desktop");
        let entry = Entry {
            path: PathBuf::from("Desktop"),
            name: OsString::from("Desktop"),
            kind: EntryKind::Directory,
            access: EntryAccess::Writable,
            size: None,
            modified: None,
        };

        assert_eq!(catalog.role_id_for_entry(&entry, Some(FolderKind::Desktop), true), "folder");
    }
}
