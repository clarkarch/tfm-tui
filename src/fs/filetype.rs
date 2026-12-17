//! Filesystem-aware icon classification.
//!
//! This module owns the order that turns a filename into one icon recipe. It
//! does not inspect file contents or load the shared MIME database.

use crate::fs::listing::{EntryAccess, EntryKind, SymlinkKind};
use crate::icons::catalog::{Catalog, CatalogError, SemanticIcon};
use crate::icons::folder::{FolderKind, folder_role};
use crate::icons::{FileCategory, IconRecipe, IconStyle};

/// The role for an executable file whose name carries no more specific type.
///
/// The listing knows the execute bit but not the binary format, so the
/// platform's own program glyph is the honest choice.
const EXECUTABLE_ROLE: &str = if cfg!(target_os = "macos") {
    "apple-file"
} else if cfg!(target_os = "windows") {
    "windows-file"
} else {
    "linux-binary"
};

/// The known file categories and their semantic catalog IDs.
const CATEGORY_IDS: &[(FileCategory, &str)] = &[
    (FileCategory::Generic, "generic-file"),
    (FileCategory::Code, "code-file"),
    (FileCategory::Document, "document-file"),
    (FileCategory::Pdf, "pdf-file"),
    (FileCategory::Image, "image-file"),
    (FileCategory::Video, "video-file"),
    (FileCategory::Audio, "audio-file"),
    (FileCategory::Archive, "archive-file"),
    (FileCategory::Font, "font-file"),
    (FileCategory::Executable, "executable-file"),
    (FileCategory::Package, "package-file"),
    (FileCategory::Disk, "disk-file"),
    (FileCategory::Database, "database-file"),
    (FileCategory::Certificate, "certificate-file"),
    (FileCategory::Config, "config-file"),
    (FileCategory::EBook, "ebook-file"),
    (FileCategory::Model, "model-file"),
    (FileCategory::Email, "email-file"),
    (FileCategory::Torrent, "torrent-file"),
];

const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "tif", "tiff", "avif", "heic", "heif", "xcf", "jxl",
    "psd", "psb", "ai", "indd", "sketch", "fig", "kra", "afdesign", "afphoto", "cdr", "dng", "cr2", "nef", "arw",
    "raf", "orf", "rw2", "srw", "jpe", "jfif", "pjpeg", "cur", "exr", "hdr", "dds", "tga", "pgm", "ppm", "pbm", "xpm",
    "xbm", "wmf", "emf", "apng", "jp2", "j2k", "raw", "pef", "srf", "mrw", "x3f", "erf", "k25", "kdc",
];
const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "wmv", "flv", "m4v", "mpeg", "mpg", "ogv", "3gp", "mts", "m2ts", "vob", "rmvb",
    "divx", "f4v", "asf",
];
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "ogg", "oga", "m4a", "opus", "aac", "wma", "aiff", "mid", "aif", "midi", "mka", "amr", "au",
    "spx", "m3u", "m3u8", "ape", "wv", "alac", "tta",
];
const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "tar", "gz", "bz2", "xz", "zst", "7z", "rar", "cab", "jar", "war", "ear", "tgz", "tbz", "tbz2", "txz", "lz",
    "lz4", "br", "z", "lzma", "lzh", "lha", "arj", "ace", "zoo", "cpio", "ar", "rz", "sz", "whl", "egg", "gem",
    "crate", "nupkg", "vsix", "ipa", "xpi", "squashfs", "sfs",
];
const FONT_EXTENSIONS: &[&str] =
    &["ttf", "otf", "woff", "woff2", "ttc", "eot", "pfb", "pfm", "fnt", "fon", "otc", "dfont", "sfd"];
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "msi", "bat", "cmd", "com", "dll", "sys", "so", "o", "a", "class", "appimage", "elf", "out", "run", "dylib",
    "lib", "ko", "mach-o",
];
const PACKAGE_EXTENSIONS: &[&str] =
    &["deb", "rpm", "apk", "aab", "apks", "xapk", "pkg", "snap", "flatpak", "appx", "msix"];
const DISK_EXTENSIONS: &[&str] = &[
    "iso",
    "iso9660",
    "img",
    "bin",
    "cue",
    "mdf",
    "nrg",
    "cso",
    "dmg",
    "vhdx",
    "vdi",
    "qcow2",
    "vmdk",
    "vhd",
    "sparseimage",
    "toast",
];
const DATABASE_EXTENSIONS: &[&str] = &[
    "db", "sqlite", "sqlite3", "db3", "mdb", "accdb", "parquet", "duckdb", "h5", "hdf5", "avro", "orc", "feather",
    "arrow", "ldb", "sst",
];
const CERTIFICATE_EXTENSIONS: &[&str] =
    &["crt", "cer", "der", "pem", "key", "p12", "pfx", "csr", "pub", "gpg", "asc", "sig", "kdbx"];
const CONFIG_EXTENSIONS: &[&str] = &[
    "ini",
    "cfg",
    "conf",
    "properties",
    "env",
    "editorconfig",
    "desktop",
    "service",
    "socket",
    "timer",
    "rules",
    "plist",
    "reg",
    "inf",
    "json5",
    "jsonnet",
    "ron",
    "kdl",
    "rc",
    "lock",
];
const EBOOK_EXTENSIONS: &[&str] =
    &["epub", "mobi", "azw", "azw3", "fb2", "lit", "chm", "djvu", "cbz", "cbr", "cb7", "cbt", "ibooks"];
const MODEL_EXTENSIONS: &[&str] = &[
    "blend", "dwg", "obj", "stl", "fbx", "glb", "gltf", "3ds", "dae", "3mf", "step", "stp", "iges", "igs", "ply",
    "off", "usd", "usda", "usdc", "usdz", "max", "ma", "mb", "skp",
];
const EMAIL_EXTENSIONS: &[&str] = &["eml", "msg", "mbox", "emlx"];
const TORRENT_EXTENSIONS: &[&str] = &["torrent"];
const DOCUMENT_EXTENSIONS: &[&str] = &[
    "txt", "doc", "docx", "odt", "rtf", "log", "eps", "pages", "tex", "csv", "tsv", "ods", "xls", "xlsx", "ppt",
    "pptx", "odp", "odg", "rst", "adoc", "org", "ics", "vcf", "srt", "vtt", "ass", "ssa", "sub", "asciidoc", "pod",
    "man", "nfo", "text", "diff", "patch", "ott", "wpd", "abw", "odf",
];
const CODE_EXTENSIONS: &[&str] = &[
    "proto", "graphql", "gql", "rego", "asm", "s", "ino", "purs", "elm", "re", "res", "gleam", "move", "cairo", "vy",
    "v", "sv", "svh", "tcl", "awk", "sed", "mk", "meson", "ninja", "bazel", "star", "coffee", "odin", "roc", "vale",
    "d", "di", "pony", "factor", "forth", "f95", "f03", "for", "pas", "pp", "dpr", "lpr", "fs", "fsi", "fsx", "vb",
    "vbs", "bas", "pro", "qml", "ui", "glsl", "vert", "frag", "geom", "comp", "hlsl", "wgsl", "metal", "cu", "cuh",
    "cl", "hip", "spv",
];

/// Classifies filenames against one validated semantic catalog.
#[derive(Clone, Copy, Debug)]
pub struct FileClassifier<'a> {
    catalog: &'a Catalog,
}

impl<'a> FileClassifier<'a> {
    /// Create a classifier that uses one semantic catalog.
    #[must_use]
    pub const fn new(catalog: &'a Catalog) -> Self {
        Self { catalog }
    }

    /// Classify one filename into exactly one icon recipe.
    ///
    /// # Errors
    ///
    /// Return [`CatalogError`] when the catalog is missing a referenced role.
    #[allow(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "one classifier call carries the entry facts, the display toggles, and the artwork style"
    )]
    pub fn classify(
        &self,
        name: &str,
        kind: EntryKind,
        access: EntryAccess,
        hint: Option<FolderKind>,
        folder_icons: bool,
        style: IconStyle,
        executable: bool,
    ) -> Result<IconRecipe, CatalogError> {
        if matches!(kind, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory)) {
            let linked = matches!(kind, EntryKind::Symlink(SymlinkKind::Directory));
            let role_id = folder_role(hint.unwrap_or(FolderKind::Plain), access, linked, folder_icons);
            let role = self.catalog.role(role_id).or_else(|_| self.catalog.role("folder"))?.clone();
            return self.recipe_for_role(role, style);
        }

        let extension = extension_of(name);
        if let Some(extension) = extension.as_deref()
            && let Some(role) = self.catalog.role_for_extension(extension)
        {
            return self.recipe_for_role(role.clone(), style);
        }

        if let Some(role) = self.catalog.role_for_filename(base_name(name)) {
            return self.recipe_for_role(role.clone(), style);
        }

        if let Some(extension) = extension.as_deref()
            && let Some(category) = known_category(extension)
        {
            return self.recipe_for_category(category, style);
        }

        if executable {
            return self.recipe_for_role(self.catalog.role(EXECUTABLE_ROLE)?.clone(), style);
        }

        if let Some(extension) = extension.as_deref() {
            return Ok(IconRecipe::ProceduralFile { extension: extension.to_owned(), category: FileCategory::Generic });
        }

        self.recipe_for_role(self.catalog.role("generic-file")?.clone(), style)
    }

    fn recipe_for_role(self, role: SemanticIcon, style: IconStyle) -> Result<IconRecipe, CatalogError> {
        let codepoint = self.catalog.glyph(&role)?.codepoint(style);
        Ok(IconRecipe::Glyph { role, codepoint, style })
    }

    fn recipe_for_category(self, category: FileCategory, style: IconStyle) -> Result<IconRecipe, CatalogError> {
        let id = CATEGORY_IDS.iter().find(|(known, _)| *known == category).map(|(_, id)| *id).ok_or_else(|| {
            CatalogError::UnknownGlyph { path: "file categories".to_owned(), glyph: format!("{category:?}") }
        })?;
        let role = self.catalog.role(id)?.clone();
        self.recipe_for_role(role, style)
    }
}

/// Return a filename's lowercase extension without its dot.
///
/// Dotfiles and names ending in a dot have no extension.
#[must_use]
pub fn extension_of(name: &str) -> Option<String> {
    let base = base_name(name);
    let dot = base.rfind('.')?;
    if dot == 0 || dot + 1 == base.len() {
        return None;
    }
    Some(base[dot + 1..].to_ascii_lowercase())
}

/// Return the final path component without interpreting separators.
#[must_use]
pub fn base_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// The MIME-ish category label for an extension that the shared MIME database
/// does not register.
///
/// The props dialog uses this as its last fallback, so it reuses the icon
/// category table instead of a second extension list.
#[must_use]
pub fn mime_category(extension: &str) -> Option<&'static str> {
    let label = match known_category(&extension.to_ascii_lowercase())? {
        FileCategory::Image => "image/*",
        FileCategory::Video => "video/*",
        FileCategory::Audio => "audio/*",
        FileCategory::Archive => "archive",
        FileCategory::Pdf => "application/pdf",
        FileCategory::Code | FileCategory::Config => "code",
        FileCategory::Document | FileCategory::EBook | FileCategory::Email => "document",
        FileCategory::Font
        | FileCategory::Executable
        | FileCategory::Package
        | FileCategory::Disk
        | FileCategory::Database
        | FileCategory::Certificate
        | FileCategory::Model
        | FileCategory::Torrent
        | FileCategory::Generic => "data",
    };
    Some(label)
}

/// The known file category of one extension, case-insensitively.
///
/// This is the one extension table, shared by the icon classifier and the
/// preview's text-like decision so they never disagree.
#[must_use]
pub fn category_of(extension: &str) -> Option<FileCategory> {
    known_category(&extension.to_ascii_lowercase())
}

fn known_category(extension: &str) -> Option<FileCategory> {
    let category = if IMAGE_EXTENSIONS.contains(&extension) {
        FileCategory::Image
    } else if VIDEO_EXTENSIONS.contains(&extension) {
        FileCategory::Video
    } else if AUDIO_EXTENSIONS.contains(&extension) {
        FileCategory::Audio
    } else if ARCHIVE_EXTENSIONS.contains(&extension) {
        FileCategory::Archive
    } else if FONT_EXTENSIONS.contains(&extension) {
        FileCategory::Font
    } else if EXECUTABLE_EXTENSIONS.contains(&extension) {
        FileCategory::Executable
    } else if PACKAGE_EXTENSIONS.contains(&extension) {
        FileCategory::Package
    } else if DISK_EXTENSIONS.contains(&extension) {
        FileCategory::Disk
    } else if DATABASE_EXTENSIONS.contains(&extension) {
        FileCategory::Database
    } else if CERTIFICATE_EXTENSIONS.contains(&extension) {
        FileCategory::Certificate
    } else if CONFIG_EXTENSIONS.contains(&extension) {
        FileCategory::Config
    } else if EBOOK_EXTENSIONS.contains(&extension) {
        FileCategory::EBook
    } else if MODEL_EXTENSIONS.contains(&extension) {
        FileCategory::Model
    } else if EMAIL_EXTENSIONS.contains(&extension) {
        FileCategory::Email
    } else if TORRENT_EXTENSIONS.contains(&extension) {
        FileCategory::Torrent
    } else if extension == "pdf" {
        FileCategory::Pdf
    } else if DOCUMENT_EXTENSIONS.contains(&extension) {
        FileCategory::Document
    } else if CODE_EXTENSIONS.contains(&extension) {
        FileCategory::Code
    } else {
        return None;
    };
    Some(category)
}

#[cfg(test)]
mod tests {
    use super::{FileClassifier, extension_of, known_category};
    use crate::fs::listing::{EntryAccess, EntryKind, SymlinkKind};
    use crate::icons::catalog::Catalog;
    use crate::icons::{FileCategory, FolderKind, IconRecipe, IconStyle};

    #[test]
    fn extension_rules_handle_dotfiles_and_case() {
        assert_eq!(extension_of("main.RS").as_deref(), Some("rs"));
        assert_eq!(extension_of(".bashrc"), None);
        assert_eq!(extension_of("README"), None);
        assert_eq!(extension_of("trailing."), None);
    }

    #[test]
    fn every_category_array_resolves_its_representative_extension() {
        let arrays = [
            (super::IMAGE_EXTENSIONS, FileCategory::Image),
            (super::VIDEO_EXTENSIONS, FileCategory::Video),
            (super::AUDIO_EXTENSIONS, FileCategory::Audio),
            (super::ARCHIVE_EXTENSIONS, FileCategory::Archive),
            (super::FONT_EXTENSIONS, FileCategory::Font),
            (super::EXECUTABLE_EXTENSIONS, FileCategory::Executable),
            (super::PACKAGE_EXTENSIONS, FileCategory::Package),
            (super::DISK_EXTENSIONS, FileCategory::Disk),
            (super::DATABASE_EXTENSIONS, FileCategory::Database),
            (super::CERTIFICATE_EXTENSIONS, FileCategory::Certificate),
            (super::CONFIG_EXTENSIONS, FileCategory::Config),
            (super::EBOOK_EXTENSIONS, FileCategory::EBook),
            (super::MODEL_EXTENSIONS, FileCategory::Model),
            (super::EMAIL_EXTENSIONS, FileCategory::Email),
            (super::TORRENT_EXTENSIONS, FileCategory::Torrent),
            (super::DOCUMENT_EXTENSIONS, FileCategory::Document),
            (super::CODE_EXTENSIONS, FileCategory::Code),
        ];

        for (extensions, category) in arrays {
            let representative = extensions.first().expect("each category has extensions");
            assert_eq!(known_category(representative), Some(category), "{representative} should be {category:?}");
            for extension in extensions {
                assert!(known_category(extension).is_some(), "{extension} should belong to a category");
            }
        }
    }

    #[test]
    fn overlapping_extensions_follow_the_category_order() {
        assert_eq!(known_category("raw"), Some(FileCategory::Image), "the image check precedes the disk check");
        assert_eq!(known_category("bin"), Some(FileCategory::Disk));

        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        assert_eq!(
            catalog.role_for_extension("ts").map(crate::icons::catalog::SemanticIcon::as_str),
            Some("language-typescript"),
            "a manifest extension beats the category table"
        );
    }

    #[test]
    fn every_file_classification_returns_one_recipe() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        let recipes = [
            classifier.classify(
                "main.rs",
                EntryKind::File,
                EntryAccess::Writable,
                None,
                true,
                IconStyle::Filled,
                false,
            ),
            classifier.classify(
                "photo.png",
                EntryKind::File,
                EntryAccess::Writable,
                None,
                true,
                IconStyle::Filled,
                false,
            ),
            classifier.classify(
                "unknown.weirdext",
                EntryKind::File,
                EntryAccess::Writable,
                None,
                true,
                IconStyle::Filled,
                false,
            ),
            classifier.classify(
                ".bashrc",
                EntryKind::File,
                EntryAccess::Writable,
                None,
                true,
                IconStyle::Filled,
                false,
            ),
            classifier.classify(
                "folder",
                EntryKind::Directory,
                EntryAccess::Writable,
                None,
                true,
                IconStyle::Filled,
                false,
            ),
        ];

        assert!(recipes.iter().all(Result::is_ok));
    }

    #[test]
    fn unknown_extensions_use_a_procedural_badge() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        let recipe = classifier
            .classify("archive.weirdext", EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
            .expect("classification should succeed");

        assert_eq!(
            recipe,
            IconRecipe::ProceduralFile { extension: "weirdext".to_owned(), category: FileCategory::Generic }
        );
    }

    #[test]
    fn an_executable_with_no_known_type_uses_the_platform_program_glyph() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);
        let role = |name: &str, executable: bool| {
            classifier
                .classify(name, EntryKind::File, EntryAccess::Unknown, None, true, IconStyle::Filled, executable)
                .expect("classification should succeed")
                .role_id()
                .to_owned()
        };

        assert_eq!(role("browsh_1.8.0_linux_amd64", true), super::EXECUTABLE_ROLE);
        assert_eq!(role("plainfile", true), super::EXECUTABLE_ROLE, "an extensionless executable is a program");
        assert_eq!(role("browsh_1.8.0_linux_amd64", false), "procedural-file", "without the bit it is a badge");
        assert_eq!(role("photo.png", true), "png-file", "a known type beats the execute bit");
    }

    #[test]
    fn dotfiles_and_extensionless_files_use_a_generic_or_config_role() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        for (name, expected) in [(".bashrc", "config-file"), ("plainfile", "generic-file")] {
            let recipe = classifier
                .classify(name, EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("{name} should use a glyph recipe");
            };
            assert_eq!(role.as_str(), expected);
        }
    }

    #[test]
    fn extension_matching_is_case_insensitive() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        let lower = classifier
            .classify("main.rs", EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
            .expect("classification should succeed");
        let upper = classifier
            .classify("MAIN.RS", EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
            .expect("classification should succeed");
        assert_eq!(lower, upper);
    }

    #[test]
    fn manifest_filename_groups_reach_their_roles() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);
        let role = |name: &str| {
            let recipe = classifier
                .classify(name, EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("{name} should use a glyph recipe");
            };
            role.as_str().to_owned()
        };

        for name in ["README", "LICENSE", "CHANGELOG", "MANIFEST"] {
            assert_eq!(role(name), "document-file", "{name} is a document");
        }
        for name in ["Kbuild", "Vagrantfile", "Justfile"] {
            assert_eq!(role(name), "code-file", "{name} is a build file");
        }
        assert_eq!(role("configure"), "script-file", "configure is a shell script");
        for name in ["Rakefile", "Podfile"] {
            assert_eq!(role(name), "language-ruby", "{name} is Ruby");
        }
        assert_eq!(role("Gemfile"), "language-ruby", "the existing Gemfile entry keeps its role");
        assert_eq!(role("Pipfile"), "language-python");
        assert_eq!(role("gradlew"), "language-gradle");
        assert_eq!(role("mvnw"), "language-maven");
        for name in [".bash_history", ".Xresources", ".clang-format", ".gitkeep"] {
            assert_eq!(role(name), "config-file", "{name} is a configuration dotfile");
        }
        assert_eq!(role("hosts"), "network-file");
        assert_eq!(role("passwd"), "account-file");
        assert_eq!(role("sudoers"), "shield-key-file");
        assert_eq!(role("authorized_keys"), "key-file");
        for name in ["id_rsa", "id_ed25519"] {
            assert_eq!(role(name), "key-file", "{name} is a key");
        }
        assert!(catalog.role_for_filename(".DS_Store").is_none(), "the macOS metadata file stays generic");
    }

    #[test]
    fn new_language_glyphs_own_their_extensions_and_filenames() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);
        let role = |name: &str| {
            let recipe = classifier
                .classify(name, EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("{name} should use a glyph recipe");
            };
            role.as_str().to_owned()
        };

        for (name, expected) in [
            ("main.scala", "language-scala"),
            ("solver.f90", "language-fortran"),
            ("contract.sol", "language-solidity"),
            ("build.cmake", "language-cmake"),
            ("module.wasm", "language-wasm"),
            ("view.m", "language-objective-c"),
            ("interface.mm", "language-objective-c"),
            ("crystal.cr", "language-crystal"),
            ("app.vala", "language-vala"),
            ("app.vapi", "language-vala"),
            ("pipeline.groovy", "language-groovy"),
            ("main.tf", "language-terraform"),
            ("main.hcl", "language-terraform"),
            ("main.ads", "language-ada"),
            ("program.cob", "language-cobol"),
            ("init.lisp", "language-lisp"),
            ("default.nix", "language-nix"),
        ] {
            assert_eq!(role(name), expected, "{name} should map to {expected}");
        }
        for name in ["Makefile", "makefile", "GNUmakefile"] {
            assert_eq!(role(name), "language-makefile", "{name} has its own glyph");
        }
    }

    #[test]
    fn android_packages_use_the_android_glyph() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        for name in ["app.apk", "bundle.aab", "split.apks", "expanded.xapk"] {
            let recipe = classifier
                .classify(name, EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("{name} should use a glyph recipe");
            };
            assert_eq!(role.as_str(), "android-package", "{name} is an Android package");
        }
    }

    #[test]
    fn common_filenames_use_their_exact_manifest_role() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        let recipe = classifier
            .classify("Dockerfile", EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
            .expect("classification should succeed");
        let IconRecipe::Glyph { role, .. } = recipe else {
            panic!("a known filename should use a glyph recipe");
        };
        assert_eq!(role.as_str(), "language-docker");
    }

    #[test]
    fn common_document_image_and_dotfile_types_use_their_category_role() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        for (name, expected) in [
            ("art.psd", "image-file"),
            ("raw.nef", "image-file"),
            ("sheet.csv", "delimited-file"),
            ("subs.srt", "subtitle-file"),
            (".env", "config-file"),
            (".gitignore", "language-git"),
        ] {
            let recipe = classifier
                .classify(name, EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("{name} should use a glyph recipe");
            };
            assert_eq!(role.as_str(), expected, "{name} should map to {expected}");
        }
    }

    #[test]
    fn filename_overrides_follow_the_file_extension() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        for (name, expected) in [
            ("Cargo.toml", "language-toml"),
            ("package.json", "language-json"),
            ("composer.json", "language-json"),
            ("pnpm-lock.yaml", "language-yaml"),
            ("pom.xml", "language-xml"),
            ("build.gradle.kts", "language-kotlin"),
            ("requirements.txt", "language-python"),
        ] {
            let recipe = classifier
                .classify(name, EntryKind::File, EntryAccess::Writable, None, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("{name} should use a glyph recipe");
            };
            assert_eq!(role.as_str(), expected, "{name} should follow its extension");
        }
    }

    #[test]
    fn directories_use_the_folder_role() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        let recipe = classifier
            .classify("src", EntryKind::Directory, EntryAccess::Writable, None, true, IconStyle::Filled, false)
            .expect("classification should succeed");
        let IconRecipe::Glyph { role, .. } = recipe else {
            panic!("a directory should use a glyph recipe");
        };
        assert_eq!(role.as_str(), "folder");
    }

    #[test]
    fn a_missing_hint_role_falls_back_to_the_plain_folder() {
        let mut catalog = Catalog::embedded().expect("the embedded manifest should parse");
        catalog.remove_role("folder-desktop");
        let classifier = FileClassifier::new(&catalog);

        let recipe = classifier
            .classify(
                "Desktop",
                EntryKind::Directory,
                EntryAccess::Writable,
                Some(FolderKind::Desktop),
                true,
                IconStyle::Filled,
                false,
            )
            .expect("classification should succeed");
        let IconRecipe::Glyph { role, .. } = recipe else {
            panic!("a directory should use a glyph recipe");
        };
        assert_eq!(role.as_str(), "folder");
    }

    #[test]
    fn directories_follow_the_same_badge_precedence() {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let classifier = FileClassifier::new(&catalog);

        let role = |kind: EntryKind, access: EntryAccess, hint: Option<FolderKind>| {
            let recipe = classifier
                .classify("Desktop", kind, access, hint, true, IconStyle::Filled, false)
                .expect("classification should succeed");
            let IconRecipe::Glyph { role, .. } = recipe else {
                panic!("a directory should use a glyph recipe");
            };
            role.as_str().to_owned()
        };

        assert_eq!(role(EntryKind::Directory, EntryAccess::Writable, None), "folder");
        assert_eq!(role(EntryKind::Directory, EntryAccess::Writable, Some(FolderKind::Desktop)), "folder-desktop");
        assert_eq!(
            role(EntryKind::Symlink(SymlinkKind::Directory), EntryAccess::Writable, Some(FolderKind::Desktop)),
            "folder-link"
        );
        assert_eq!(role(EntryKind::Directory, EntryAccess::ReadOnly, Some(FolderKind::Desktop)), "folder-lock");
        assert_eq!(
            role(EntryKind::Symlink(SymlinkKind::Directory), EntryAccess::ReadOnly, Some(FolderKind::Desktop)),
            "folder-link"
        );
    }
}
