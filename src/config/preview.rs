//! Validated preview pane settings from the `[preview]` config section.

use crate::browser::geometry::WrapMode;

/// The default preview width in cells.
pub const PREVIEW_WIDTH_DEFAULT: u16 = 40;
/// The inclusive preview width range.
pub const PREVIEW_WIDTH_RANGE: (u16, u16) = (20, 80);

/// What the preview header shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InfoMode {
    /// The item name, a folder with a trailing slash.
    Name,
    /// The full location.
    Path,
    /// The name, then the parent path muted below it.
    Both,
    /// No header at all: the body gets every row.
    #[default]
    None,
}

impl InfoMode {
    /// Parse an info mode name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "name" => Some(Self::Name),
            "path" => Some(Self::Path),
            "both" => Some(Self::Both),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// The config name of this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Path => "path",
            Self::Both => "both",
            Self::None => "none",
        }
    }

    /// The label shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Path => "Path",
            Self::Both => "Name and path",
            Self::None => "None",
        }
    }
}

/// How a folder preview shows its entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FolderStyle {
    /// Branch glyphs, folders first, with child counts.
    #[default]
    Tree,
    /// The same entries as flat rows.
    List,
}

impl FolderStyle {
    /// Parse a folder style name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "tree" => Some(Self::Tree),
            "list" => Some(Self::List),
            _ => None,
        }
    }

    /// The config name of this style.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::List => "list",
        }
    }

    /// The label shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tree => "Tree",
            Self::List => "List",
        }
    }
}

/// How a Markdown preview is mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownStyle {
    /// The rendered document.
    #[default]
    Rendered,
    /// The same head as highlighted Markdown source.
    Source,
}

impl MarkdownStyle {
    /// Parse a Markdown style name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "rendered" => Some(Self::Rendered),
            "source" => Some(Self::Source),
            _ => None,
        }
    }

    /// The config name of this style.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rendered => "rendered",
            Self::Source => "source",
        }
    }

    /// The label shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rendered => "Rendered",
            Self::Source => "Source",
        }
    }
}

/// The branch connector dialect of a folder tree preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TreeStyle {
    /// Three cells: `├─`, `└─`, and `│  `.
    #[default]
    Line,
    /// Three cells: `╭─` first, `├─` middle, `╰─` last.
    Rounded,
    /// Four cells: `╭──` first, `├──` middle, `╰──` last.
    Hybrid,
    /// Four cells: `|--` first and middle, `` `-- `` last.
    Ascii,
}

impl TreeStyle {
    /// Parse a tree style name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "line" => Some(Self::Line),
            "rounded" => Some(Self::Rounded),
            "hybrid" => Some(Self::Hybrid),
            "ascii" => Some(Self::Ascii),
            _ => None,
        }
    }

    /// The config name of this style.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Rounded => "rounded",
            Self::Hybrid => "hybrid",
            Self::Ascii => "ascii",
        }
    }

    /// The label shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Rounded => "Rounded",
            Self::Hybrid => "Hybrid",
            Self::Ascii => "ASCII",
        }
    }
}

/// The validated preview pane presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is one independent preview setting")]
pub struct PreviewSettings {
    width: u16,
    enabled: bool,
    wrap: WrapMode,
    line_numbers: bool,
    markdown_style: MarkdownStyle,
    info: InfoMode,
    info_details: bool,
    divider: bool,
    folder_style: FolderStyle,
    folder_summary: bool,
    tree_style: TreeStyle,
    tree_connector_color: bool,
    folder_icons: bool,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            width: PREVIEW_WIDTH_DEFAULT,
            enabled: false,
            wrap: WrapMode::None,
            line_numbers: false,
            markdown_style: MarkdownStyle::Rendered,
            info: InfoMode::None,
            info_details: false,
            divider: false,
            folder_style: FolderStyle::Tree,
            folder_summary: false,
            tree_style: TreeStyle::Line,
            tree_connector_color: false,
            folder_icons: true,
        }
    }
}

impl PreviewSettings {
    /// Build one validated preview snapshot, clamping the width into range.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "one argument per preview setting keeps the snapshot explicit")]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent preview settings")]
    pub fn new(
        width: u16,
        enabled: bool,
        wrap: WrapMode,
        line_numbers: bool,
        markdown_style: MarkdownStyle,
        info: InfoMode,
        info_details: bool,
        divider: bool,
        folder_style: FolderStyle,
        folder_summary: bool,
        tree_style: TreeStyle,
        tree_connector_color: bool,
        folder_icons: bool,
    ) -> Self {
        Self {
            width: width.clamp(PREVIEW_WIDTH_RANGE.0, PREVIEW_WIDTH_RANGE.1),
            enabled,
            wrap,
            line_numbers,
            markdown_style,
            info,
            info_details,
            divider,
            folder_style,
            folder_summary,
            tree_style,
            tree_connector_color,
            folder_icons,
        }
    }

    /// The preview width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// Whether the preview pane starts open.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// How code and Markdown fences wrap.
    #[must_use]
    pub const fn wrap(self) -> WrapMode {
        self.wrap
    }

    /// Whether the code gutter is shown.
    #[must_use]
    pub const fn line_numbers(self) -> bool {
        self.line_numbers
    }

    /// How a Markdown preview is mounted.
    #[must_use]
    pub const fn markdown_style(self) -> MarkdownStyle {
        self.markdown_style
    }

    /// What the header shows.
    #[must_use]
    pub const fn info(self) -> InfoMode {
        self.info
    }

    /// Whether the muted kind, size, and modified line is shown.
    #[must_use]
    pub const fn info_details(self) -> bool {
        self.info_details
    }

    /// Whether the rule under the header is shown.
    #[must_use]
    pub const fn divider(self) -> bool {
        self.divider
    }

    /// How a folder preview shows its entries.
    #[must_use]
    pub const fn folder_style(self) -> FolderStyle {
        self.folder_style
    }

    /// Whether the counts above a folder tree are shown.
    #[must_use]
    pub const fn folder_summary(self) -> bool {
        self.folder_summary
    }

    /// The branch connector style of a folder tree.
    #[must_use]
    pub const fn tree_style(self) -> TreeStyle {
        self.tree_style
    }

    /// Whether folder tree branch connectors take their entry's color.
    #[must_use]
    pub const fn tree_connector_color(self) -> bool {
        self.tree_connector_color
    }

    /// Whether folder preview entries show their icon.
    #[must_use]
    pub const fn folder_icons(self) -> bool {
        self.folder_icons
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FolderStyle, InfoMode, MarkdownStyle, PREVIEW_WIDTH_DEFAULT, PREVIEW_WIDTH_RANGE, PreviewSettings, TreeStyle,
    };
    use crate::browser::geometry::WrapMode;

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = PreviewSettings::default();
        assert_eq!(settings.width(), PREVIEW_WIDTH_DEFAULT);
        assert_eq!(settings.width(), 40);
        assert!(!settings.enabled(), "the preview starts closed");
        assert_eq!(settings.wrap(), WrapMode::None);
        assert!(!settings.line_numbers(), "the gutter starts off");
        assert_eq!(settings.markdown_style(), MarkdownStyle::Rendered);
        assert_eq!(settings.info(), InfoMode::None);
        assert!(!settings.info_details());
        assert!(!settings.divider(), "the divider starts off");
        assert_eq!(settings.folder_style(), FolderStyle::Tree);
        assert!(!settings.folder_summary(), "the counts above a folder tree start off");
        assert_eq!(settings.tree_style(), TreeStyle::Line);
        assert!(!settings.tree_connector_color(), "branch connectors start muted");
        assert!(settings.folder_icons(), "entry icons start on");
        assert_eq!(
            crate::preview::header_rows(settings.info(), settings.info_details(), settings.divider()),
            0,
            "no header and no divider"
        );
    }

    #[test]
    fn the_width_clamps_into_range() {
        assert_eq!(preview(5).width(), PREVIEW_WIDTH_RANGE.0);
        assert_eq!(preview(99).width(), PREVIEW_WIDTH_RANGE.1);
    }

    #[test]
    fn info_none_leaves_the_body_every_row() {
        let settings = PreviewSettings::new(
            40,
            true,
            WrapMode::None,
            true,
            MarkdownStyle::Rendered,
            InfoMode::None,
            true,
            true,
            FolderStyle::Tree,
            false,
            TreeStyle::Line,
            false,
            true,
        );
        assert_eq!(crate::preview::header_rows(settings.info(), settings.info_details(), settings.divider()), 0);
    }

    #[test]
    fn every_info_mode_and_style_round_trips_its_name() {
        for mode in [InfoMode::Name, InfoMode::Path, InfoMode::Both, InfoMode::None] {
            assert_eq!(InfoMode::parse(mode.as_str()), Some(mode));
        }
        for style in [FolderStyle::Tree, FolderStyle::List] {
            assert_eq!(FolderStyle::parse(style.as_str()), Some(style));
        }
        for style in [MarkdownStyle::Rendered, MarkdownStyle::Source] {
            assert_eq!(MarkdownStyle::parse(style.as_str()), Some(style), "as_str round-trips");
            assert!(!style.label().is_empty(), "every Markdown style has a label");
        }
        for style in [TreeStyle::Line, TreeStyle::Rounded, TreeStyle::Hybrid, TreeStyle::Ascii] {
            assert_eq!(TreeStyle::parse(style.as_str()), Some(style), "as_str round-trips");
            assert!(!style.label().is_empty(), "every tree style has a label");
        }
        assert_eq!(InfoMode::parse("nope"), None);
        assert_eq!(FolderStyle::parse("nope"), None);
        assert_eq!(MarkdownStyle::parse("nope"), None);
        assert_eq!(TreeStyle::parse("nope"), None);
    }

    fn preview(width: u16) -> PreviewSettings {
        PreviewSettings::new(
            width,
            true,
            WrapMode::None,
            true,
            MarkdownStyle::Rendered,
            InfoMode::Name,
            false,
            true,
            FolderStyle::Tree,
            false,
            TreeStyle::Line,
            false,
            true,
        )
    }
}
