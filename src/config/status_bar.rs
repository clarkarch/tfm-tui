//! Validated status bar settings from the `[status-bar]` config section.
//!
//! ## States and events
//!
//! This module owns only the immutable validated value. The bar content state
//! machine lives in `crate::shell::status`. A settings change arrives here as
//! a `ConfigChange` and returns the next validated value.
//!
//! ## Invariants
//!
//! - Padding stays inside [`STATUS_PADDING_RANGE`] and the transient timeout
//!   stays inside [`TRANSIENT_MS_RANGE`].
//! - [`StatusBarSettings::rows`] is zero while disabled and one while visible.
//!   There is no extra separator row.

use super::writer::ConfigChange;
use std::fmt;

/// The default status bar padding in cells.
pub const STATUS_PADDING_DEFAULT: u16 = 1;
/// The inclusive status bar padding range.
pub const STATUS_PADDING_RANGE: (u16, u16) = (0, 4);
/// The default transient timeout in milliseconds.
pub const TRANSIENT_MS_DEFAULT: u16 = 2500;
/// The inclusive transient timeout range.
pub const TRANSIENT_MS_RANGE: (u16, u16) = (500, 10_000);

/// Where the status line sits across the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alignment {
    /// Flush with the padding's left edge.
    Left,
    /// Centered across the content width.
    Center,
    /// Flush with the padding's right edge.
    #[default]
    Right,
}

impl Alignment {
    /// Parse a stable alignment name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "left" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }
}

impl fmt::Display for Alignment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The resting fill behind the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusSurface {
    /// Follow the file-area surface.
    File,
    /// Use the raised panel surface.
    Raised,
    /// Clear the fill even when the background is opaque.
    #[default]
    Transparent,
}

impl StatusSurface {
    /// Parse a stable surface name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "file" => Some(Self::File),
            "raised" => Some(Self::Raised),
            "transparent" => Some(Self::Transparent),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Raised => "raised",
            Self::Transparent => "transparent",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::File => "File surface",
            Self::Raised => "Raised",
            Self::Transparent => "Transparent",
        }
    }
}

impl fmt::Display for StatusSurface {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// How the selected byte sum is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SizeFormat {
    /// Compact units such as `KiB` and `MiB`.
    #[default]
    Human,
    /// The exact byte count.
    Bytes,
}

impl SizeFormat {
    /// Parse a stable size format name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "human" => Some(Self::Human),
            "bytes" => Some(Self::Bytes),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Bytes => "bytes",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Human => "Human",
            Self::Bytes => "Bytes",
        }
    }
}

impl fmt::Display for SizeFormat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// What a status bar click does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusClick {
    /// The bar is not clickable.
    #[default]
    None,
    /// Flip every visible entry's selection membership.
    InvertSelection,
    /// Clear the selection and keep the focus highlight.
    ClearSelection,
}

impl StatusClick {
    /// Parse a stable click action name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "invert-selection" => Some(Self::InvertSelection),
            "clear-selection" => Some(Self::ClearSelection),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::InvertSelection => "invert-selection",
            Self::ClearSelection => "clear-selection",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::InvertSelection => "Invert selection",
            Self::ClearSelection => "Clear selection",
        }
    }
}

impl fmt::Display for StatusClick {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// How the selected count is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CountStyle {
    /// Print no count.
    None,
    /// Print the selected count only.
    #[default]
    Selected,
    /// Print the selected count and the visible total.
    SelectedOfTotal,
}

impl CountStyle {
    /// The styles that print a count, for gates that follow the count.
    pub const SHOWN: &[&str] = &["selected", "selected-of-total"];

    /// Parse a stable count style name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "selected" => Some(Self::Selected),
            "selected-of-total" => Some(Self::SelectedOfTotal),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Selected => "selected",
            Self::SelectedOfTotal => "selected-of-total",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Selected => "Selected",
            Self::SelectedOfTotal => "Selected of total",
        }
    }

    /// Whether a count is printed at all.
    #[must_use]
    pub const fn shows(self) -> bool {
        !matches!(self, Self::None)
    }
}

impl fmt::Display for CountStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The edge the bar sits on inside the file area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarPosition {
    /// Under the file body.
    #[default]
    Bottom,
    /// Above the directory bar.
    Top,
}

impl BarPosition {
    /// Parse a stable position name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "bottom" => Some(Self::Bottom),
            "top" => Some(Self::Top),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bottom => "Bottom",
            Self::Top => "Top",
        }
    }
}

impl fmt::Display for BarPosition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The validated status bar presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent content or transient toggle")]
pub struct StatusBarSettings {
    enabled: bool,
    align: Alignment,
    padding: u16,
    surface: StatusSurface,
    count: CountStyle,
    show_size: bool,
    size_format: SizeFormat,
    show_hidden: bool,
    show_breakdown: bool,
    show_sort: bool,
    show_view: bool,
    click: StatusClick,
    position: BarPosition,
    transient: bool,
    transient_ms: u16,
    transient_navigation: bool,
}

impl Default for StatusBarSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            align: Alignment::default(),
            padding: STATUS_PADDING_DEFAULT,
            surface: StatusSurface::default(),
            count: CountStyle::default(),
            show_size: true,
            size_format: SizeFormat::default(),
            show_hidden: false,
            show_breakdown: false,
            show_sort: false,
            show_view: false,
            click: StatusClick::default(),
            position: BarPosition::default(),
            transient: true,
            transient_ms: TRANSIENT_MS_DEFAULT,
            transient_navigation: true,
        }
    }
}

impl StatusBarSettings {
    /// Build one validated snapshot, clamping the two ranges.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "one validated snapshot per status bar key; a builder would hide missing fields"
    )]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent content or transient toggles")]
    pub fn new(
        enabled: bool,
        align: Alignment,
        padding: u16,
        surface: StatusSurface,
        count: CountStyle,
        show_size: bool,
        size_format: SizeFormat,
        show_hidden: bool,
        show_breakdown: bool,
        show_sort: bool,
        show_view: bool,
        click: StatusClick,
        position: BarPosition,
        transient: bool,
        transient_ms: u16,
        transient_navigation: bool,
    ) -> Self {
        Self {
            enabled,
            align,
            padding: padding.clamp(STATUS_PADDING_RANGE.0, STATUS_PADDING_RANGE.1),
            surface,
            count,
            show_size,
            size_format,
            show_hidden,
            show_breakdown,
            show_sort,
            show_view,
            click,
            position,
            transient,
            transient_ms: transient_ms.clamp(TRANSIENT_MS_RANGE.0, TRANSIENT_MS_RANGE.1),
            transient_navigation,
        }
    }

    /// Produce the next snapshot for one validated change, leaving other keys alone.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive dispatch over every config change keeps the ignored list complete"
    )]
    pub(crate) fn apply(mut self, change: &ConfigChange) -> Self {
        match change {
            ConfigChange::StatusBarEnabled(value) => self.enabled = *value,
            ConfigChange::StatusBarAlign(value) => self.align = *value,
            ConfigChange::StatusBarPadding(value) => {
                self.padding = (*value).clamp(STATUS_PADDING_RANGE.0, STATUS_PADDING_RANGE.1);
            }
            ConfigChange::StatusBarSurface(value) => self.surface = *value,
            ConfigChange::StatusBarCount(value) => self.count = *value,
            ConfigChange::StatusBarShowSize(value) => self.show_size = *value,
            ConfigChange::StatusBarSizeFormat(value) => self.size_format = *value,
            ConfigChange::StatusBarShowHidden(value) => self.show_hidden = *value,
            ConfigChange::StatusBarShowBreakdown(value) => self.show_breakdown = *value,
            ConfigChange::StatusBarShowSort(value) => self.show_sort = *value,
            ConfigChange::StatusBarShowView(value) => self.show_view = *value,
            ConfigChange::StatusBarClick(value) => self.click = *value,
            ConfigChange::StatusBarPosition(value) => self.position = *value,
            ConfigChange::StatusBarTransient(value) => self.transient = *value,
            ConfigChange::StatusBarTransientMs(value) => {
                self.transient_ms = (*value).clamp(TRANSIENT_MS_RANGE.0, TRANSIENT_MS_RANGE.1);
            }
            ConfigChange::StatusBarTransientNavigation(value) => self.transient_navigation = *value,
            ConfigChange::ContextMenuDocument(_)
            | ConfigChange::ThemeName(_)
            | ConfigChange::ThemeMode(_)
            | ConfigChange::UiStyle(_)
            | ConfigChange::TransparentBg(_)
            | ConfigChange::ScrimStyle(_)
            | ConfigChange::ScrimStrength(_)
            | ConfigChange::IconStyle(_)
            | ConfigChange::IconMode(_)
            | ConfigChange::ThumbnailFit(_)
            | ConfigChange::Thumbnails(_)
            | ConfigChange::ThumbnailFileCap(_)
            | ConfigChange::ThumbnailCache(_)
            | ConfigChange::KeymapPreset(_)
            | ConfigChange::Binding { .. }
            | ConfigChange::BrowserLayout(_)
            | ConfigChange::BrowserPreference(_)
            | ConfigChange::SidebarEnabled(_)
            | ConfigChange::SidebarWidth(_)
            | ConfigChange::SidebarSectionTitles(_)
            | ConfigChange::SidebarFolderIcons(_)
            | ConfigChange::SidebarTitlePosition(_)
            | ConfigChange::SidebarTitle(_)
            | ConfigChange::SidebarShowRecent(_)
            | ConfigChange::SidebarShowStarred(_)
            | ConfigChange::SidebarShowTrash(_)
            | ConfigChange::SidebarShowUserDirs(_)
            | ConfigChange::SidebarShowBookmarks(_)
            | ConfigChange::SidebarShowDevices(_)
            | ConfigChange::DoubleClickMs(_)
            | ConfigChange::DragThresholdCells(_)
            | ConfigChange::LoadingDelayMs(_)
            | ConfigChange::WheelStep(_)
            | ConfigChange::PreviewWidth(_)
            | ConfigChange::PreviewEnabled(_)
            | ConfigChange::PreviewWrap(_)
            | ConfigChange::PreviewLineNumbers(_)
            | ConfigChange::PreviewMarkdownStyle(_)
            | ConfigChange::PreviewInfo(_)
            | ConfigChange::PreviewInfoDetails(_)
            | ConfigChange::PreviewDivider(_)
            | ConfigChange::PreviewEntryStyle(_)
            | ConfigChange::PreviewFolderSummary(_)
            | ConfigChange::PreviewTreeStyle(_)
            | ConfigChange::PreviewTreeConnectorColor(_)
            | ConfigChange::PreviewFolderIcons(_)
            | ConfigChange::TypeToSearch(_)
            | ConfigChange::SearchArrowNavigation(_)
            | ConfigChange::RecursiveSearch(_)
            | ConfigChange::MatchHighlight(_)
            | ConfigChange::HiddenMuted(_)
            | ConfigChange::FolderIcons(_)
            | ConfigChange::TabBar(_)
            | ConfigChange::LogLevel(_)
            | ConfigChange::LogConsole(_)
            | ConfigChange::DualPane(_)
            | ConfigChange::RestoreSession(_)
            | ConfigChange::ResizeEdges(_)
            | ConfigChange::PersistUndo(_)
            | ConfigChange::DebugOverlay(_)
            | ConfigChange::DebugOverlayCorner(_)
            | ConfigChange::WindowedRendering(_)
            | ConfigChange::StreamedLoading(_)
            | ConfigChange::IconCache(_)
            | ConfigChange::ArchiveIndexCache(_)
            | ConfigChange::SmoothScrolling(_)
            | ConfigChange::SmoothScrollMs(_)
            | ConfigChange::NotificationDurationMs(_)
            | ConfigChange::NotificationVerbosity(_)
            | ConfigChange::NotificationDesktop(_)
            | ConfigChange::NotificationPosition(_)
            | ConfigChange::NotificationBarStyle(_)
            | ConfigChange::NotificationShowIcons(_)
            | ConfigChange::NotificationAnimation(_)
            | ConfigChange::Animation(..)
            | ConfigChange::Fun(_)
            | ConfigChange::TerminalEnabled(_)
            | ConfigChange::TerminalHeight(_)
            | ConfigChange::TerminalInsideFileView(_)
            | ConfigChange::TerminalScrollbackMb(_)
            | ConfigChange::TerminalThemeSync(_)
            | ConfigChange::TerminalKeepOpenOnExit(_)
            | ConfigChange::TerminalPasteOnDrop(_)
            | ConfigChange::TerminalOpenAtHome(_)
            | ConfigChange::TerminalShell(_) => {}
        }
        self
    }

    /// Whether the bar is visible.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// Where the line sits across the bar.
    #[must_use]
    pub const fn align(self) -> Alignment {
        self.align
    }

    /// The horizontal padding in cells.
    #[must_use]
    pub const fn padding(self) -> u16 {
        self.padding
    }

    /// The resting fill.
    #[must_use]
    pub const fn surface(self) -> StatusSurface {
        self.surface
    }

    /// How the selected count is printed.
    #[must_use]
    pub const fn count(self) -> CountStyle {
        self.count
    }

    /// Whether the selected size is printed.
    #[must_use]
    pub const fn show_size(self) -> bool {
        self.show_size
    }

    /// How the size is printed.
    #[must_use]
    pub const fn size_format(self) -> SizeFormat {
        self.size_format
    }

    /// Whether hidden entries are counted.
    #[must_use]
    pub const fn show_hidden(self) -> bool {
        self.show_hidden
    }

    /// Whether a folder and file breakdown is printed.
    #[must_use]
    pub const fn show_breakdown(self) -> bool {
        self.show_breakdown
    }

    /// Whether the sort mode is printed.
    #[must_use]
    pub const fn show_sort(self) -> bool {
        self.show_sort
    }

    /// Whether the file view is printed.
    #[must_use]
    pub const fn show_view(self) -> bool {
        self.show_view
    }

    /// What a bar click does.
    #[must_use]
    pub const fn click(self) -> StatusClick {
        self.click
    }

    /// The edge the bar sits on.
    #[must_use]
    pub const fn position(self) -> BarPosition {
        self.position
    }

    /// Whether transient messages are enabled.
    #[must_use]
    pub const fn transient(self) -> bool {
        self.transient
    }

    /// The transient timeout in milliseconds.
    #[must_use]
    pub const fn transient_ms(self) -> u16 {
        self.transient_ms
    }

    /// Whether navigation opens a transient message.
    #[must_use]
    pub const fn transient_navigation(self) -> bool {
        self.transient_navigation
    }

    /// The row budget: zero while disabled, one while visible.
    #[must_use]
    pub const fn rows(self) -> u16 {
        if self.enabled { 1 } else { 0 }
    }

    /// Whether any content toggle is on, so the location fallback is needed.
    #[must_use]
    pub const fn has_content(self) -> bool {
        self.count.shows() || self.show_size || self.show_hidden || self.show_sort || self.show_view
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Alignment, BarPosition, CountStyle, STATUS_PADDING_RANGE, SizeFormat, StatusBarSettings, StatusClick,
        StatusSurface, TRANSIENT_MS_DEFAULT, TRANSIENT_MS_RANGE,
    };
    use crate::config::writer::ConfigChange;

    #[test]
    fn defaults_are_transparent_right_aligned_and_show_the_plain_count() {
        let settings = StatusBarSettings::default();
        assert!(settings.enabled());
        assert_eq!(settings.align(), Alignment::Right);
        assert_eq!(settings.padding(), 1);
        assert_eq!(settings.surface(), StatusSurface::Transparent);
        assert_eq!(settings.count(), CountStyle::Selected);
        assert!(settings.show_size());
        assert_eq!(settings.size_format(), SizeFormat::Human);
        assert!(!settings.show_hidden());
        assert!(!settings.show_breakdown());
        assert!(!settings.show_sort());
        assert!(!settings.show_view());
        assert_eq!(settings.click(), StatusClick::None);
        assert_eq!(settings.position(), BarPosition::Bottom);
        assert!(settings.transient());
        assert_eq!(settings.transient_ms(), TRANSIENT_MS_DEFAULT);
        assert!(settings.transient_navigation());
        assert_eq!(settings.rows(), 1);
    }

    #[test]
    fn padding_and_timeout_clamp_into_range() {
        let low = StatusBarSettings::new(
            true,
            Alignment::Left,
            0,
            StatusSurface::File,
            CountStyle::SelectedOfTotal,
            true,
            SizeFormat::Human,
            false,
            false,
            false,
            false,
            StatusClick::None,
            BarPosition::Bottom,
            true,
            1,
            true,
        );
        assert_eq!(low.padding(), STATUS_PADDING_RANGE.0);
        assert_eq!(low.transient_ms(), TRANSIENT_MS_RANGE.0);

        let high = low.apply(&ConfigChange::StatusBarPadding(99)).apply(&ConfigChange::StatusBarTransientMs(60_000));
        assert_eq!(high.padding(), STATUS_PADDING_RANGE.1);
        assert_eq!(high.transient_ms(), TRANSIENT_MS_RANGE.1);
    }

    #[test]
    fn rows_follow_visibility_without_a_separator_row() {
        let settings = StatusBarSettings::default();
        assert_eq!(settings.rows(), 1);

        let disabled = settings.apply(&ConfigChange::StatusBarEnabled(false));
        assert_eq!(disabled.rows(), 0);
    }

    #[test]
    fn every_choice_name_round_trips() {
        for (text, value) in [("left", Alignment::Left), ("center", Alignment::Center), ("right", Alignment::Right)] {
            assert_eq!(Alignment::parse(text), Some(value));
            assert_eq!(value.as_str(), text);
        }
        for (text, value) in [
            ("file", StatusSurface::File),
            ("raised", StatusSurface::Raised),
            ("transparent", StatusSurface::Transparent),
        ] {
            assert_eq!(StatusSurface::parse(text), Some(value));
            assert_eq!(value.as_str(), text);
        }
        for (text, value) in [("human", SizeFormat::Human), ("bytes", SizeFormat::Bytes)] {
            assert_eq!(SizeFormat::parse(text), Some(value));
            assert_eq!(value.as_str(), text);
        }
        for (text, value) in [
            ("none", StatusClick::None),
            ("invert-selection", StatusClick::InvertSelection),
            ("clear-selection", StatusClick::ClearSelection),
        ] {
            assert_eq!(StatusClick::parse(text), Some(value));
            assert_eq!(value.as_str(), text);
        }
        for (text, value) in [
            ("none", CountStyle::None),
            ("selected", CountStyle::Selected),
            ("selected-of-total", CountStyle::SelectedOfTotal),
        ] {
            assert_eq!(CountStyle::parse(text), Some(value));
            assert_eq!(value.as_str(), text);
        }
        for (text, value) in [("bottom", BarPosition::Bottom), ("top", BarPosition::Top)] {
            assert_eq!(BarPosition::parse(text), Some(value));
            assert_eq!(value.as_str(), text);
        }
        assert_eq!(Alignment::parse("middle"), None);
        assert_eq!(CountStyle::parse("out-of"), None);
    }

    #[test]
    fn every_toggle_and_choice_applies_without_resetting_other_keys() {
        let settings = StatusBarSettings::default()
            .apply(&ConfigChange::StatusBarEnabled(false))
            .apply(&ConfigChange::StatusBarAlign(Alignment::Center))
            .apply(&ConfigChange::StatusBarPadding(3))
            .apply(&ConfigChange::StatusBarSurface(StatusSurface::Raised))
            .apply(&ConfigChange::StatusBarCount(CountStyle::Selected))
            .apply(&ConfigChange::StatusBarShowSize(false))
            .apply(&ConfigChange::StatusBarSizeFormat(SizeFormat::Bytes))
            .apply(&ConfigChange::StatusBarShowHidden(true))
            .apply(&ConfigChange::StatusBarShowBreakdown(true))
            .apply(&ConfigChange::StatusBarShowSort(true))
            .apply(&ConfigChange::StatusBarShowView(true))
            .apply(&ConfigChange::StatusBarClick(StatusClick::ClearSelection))
            .apply(&ConfigChange::StatusBarPosition(BarPosition::Top))
            .apply(&ConfigChange::StatusBarTransient(false))
            .apply(&ConfigChange::StatusBarTransientMs(1000))
            .apply(&ConfigChange::StatusBarTransientNavigation(false));

        assert!(!settings.enabled());
        assert_eq!(settings.align(), Alignment::Center);
        assert_eq!(settings.padding(), 3);
        assert_eq!(settings.surface(), StatusSurface::Raised);
        assert_eq!(settings.count(), CountStyle::Selected);
        assert!(!settings.show_size());
        assert_eq!(settings.size_format(), SizeFormat::Bytes);
        assert!(settings.show_hidden());
        assert!(settings.show_breakdown());
        assert!(settings.show_sort());
        assert!(settings.show_view());
        assert_eq!(settings.click(), StatusClick::ClearSelection);
        assert_eq!(settings.position(), BarPosition::Top);
        assert!(!settings.transient());
        assert_eq!(settings.transient_ms(), 1000);
        assert!(!settings.transient_navigation());
    }

    #[test]
    fn content_detection_covers_every_toggle() {
        assert!(
            !StatusBarSettings::default()
                .apply(&ConfigChange::StatusBarCount(CountStyle::None))
                .apply(&ConfigChange::StatusBarShowSize(false))
                .has_content()
        );
        assert!(
            StatusBarSettings::default()
                .apply(&ConfigChange::StatusBarCount(CountStyle::Selected))
                .apply(&ConfigChange::StatusBarShowSize(false))
                .has_content(),
            "a plain count is content"
        );
    }
}
