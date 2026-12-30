//! The accepted value kind of one schema setting.

/// The kind of value a setting accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A theme name.
    ThemeName,
    /// A theme mode.
    ThemeMode,
    /// An interface style.
    UiStyle,
    /// A workspace background treatment.
    TransparentBg,
    /// A modal scrim style.
    ScrimStyle,
    /// An icon artwork variant.
    IconStyle,
    /// An icon presentation mode.
    IconMode,
    /// A thumbnail fit.
    ThumbnailFit,
    /// A thumbnail cache mode.
    CacheMode,
    /// A boolean setting.
    Boolean,
    /// An opaque color.
    Color,
    /// A signed integer setting.
    Integer,
    /// A browser view.
    BrowserView,
    /// A sort mode.
    SortMode,
    /// A sort direction.
    SortDirection,
    /// A label wrap mode.
    WrapMode,
    /// An ellipsis position.
    TruncatePosition,
    /// A sidebar section title position.
    TitlePosition,
    /// A sidebar title mode.
    SidebarTitle,
    /// A status bar alignment.
    Alignment,
    /// A status bar resting surface.
    StatusSurface,
    /// A global byte-size display format.
    SizeUnits,
    /// A status bar click action.
    StatusClick,
    /// A status bar count style.
    CountStyle,
    /// A status bar position.
    BarPosition,
    /// A desktop-notice policy.
    DesktopNoticePolicy,
    /// Which plain-toast levels are shown.
    NotificationVerbosity,
    /// The corner the toast stack is anchored to.
    ToastPosition,
    /// The progress bar glyph pair.
    BarStyle,
    /// An animation slide direction.
    AnimationSlideDir,
    /// An animation easing name.
    AnimationEase,
    /// A debug overlay corner.
    OverlayCorner,
    /// How much detail the diagnostic log keeps.
    LogLevel,
    /// What the preview header shows.
    InfoMode,
    /// How a multi-entry preview shows its entries.
    EntryStyle,
    /// The branch connector style of a folder tree.
    TreeStyle,
    /// How a Markdown preview is mounted.
    MarkdownStyle,
    /// A named keymap preset.
    KeymapPreset,
    /// A post-processing effect.
    PostEffect,
    /// An icon effect.
    IconEffect,
    /// An icon effect direction.
    IconEffectDirection,
    /// A list of shortcut strings.
    ShortcutList,
    /// Free text.
    Text,
}
