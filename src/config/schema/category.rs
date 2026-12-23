//! The Settings panel categories and their labels and icon roles.
//!
//! Split out of the schema root so the category list keeps one home as rows
//! grow.

/// A category shown in the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    /// Palette and appearance choices.
    Appearance,
    /// Sizes and spacing of the file views.
    FileView,
    /// The places sidebar.
    Sidebar,
    /// The preview pane.
    Preview,
    /// The embedded terminal drawer.
    Terminal,
    /// Status bar content and layout.
    StatusBar,
    /// Interaction thresholds and behavior.
    Behavior,
    /// Toast and desktop-notice presentation.
    Notifications,
    /// Entrance and exit motion per surface.
    Animations,
    /// Keybindings and presets.
    Keys,
    /// The right-click menu layout and commands.
    ContextMenu,
    /// Caches and work skipping.
    Performance,
    /// App-level maintenance and diagnostics actions.
    Advanced,
    /// Post-processing effects.
    Fun,
}

impl SettingsCategory {
    /// The category label shown in the Settings panel.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::FileView => "File view",
            Self::Sidebar => "Sidebar",
            Self::Preview => "Preview",
            Self::Terminal => "Terminal",
            Self::StatusBar => "Status bar",
            Self::Behavior => "Behavior",
            Self::Notifications => "Notifications",
            Self::Animations => "Animations",
            Self::Keys => "Keys",
            Self::ContextMenu => "Right-click",
            Self::Performance => "Optimization",
            Self::Advanced => "Advanced",
            Self::Fun => "Fun",
        }
    }

    /// The stable semantic role used for this category's runtime icon.
    #[must_use]
    pub const fn icon_role(self) -> &'static str {
        match self {
            Self::Appearance | Self::Fun => crate::icons::catalog::CATEGORY_APPEARANCE_ROLE,
            Self::FileView => crate::icons::catalog::CATEGORY_FILE_VIEW_ROLE,
            Self::Sidebar => crate::icons::catalog::CATEGORY_SIDEBAR_ROLE,
            Self::Preview => crate::icons::catalog::CATEGORY_PREVIEW_ROLE,
            Self::Terminal => crate::icons::catalog::TERMINAL_ROLE,
            Self::StatusBar => crate::icons::catalog::CATEGORY_STATUS_BAR_ROLE,
            Self::Behavior | Self::Animations => crate::icons::catalog::CATEGORY_BEHAVIOR_ROLE,
            Self::Notifications => crate::icons::catalog::CATEGORY_NOTIFICATIONS_ROLE,
            Self::Keys => crate::icons::catalog::CATEGORY_KEYS_ROLE,
            Self::ContextMenu => crate::icons::catalog::CATEGORY_CONTEXT_MENU_ROLE,
            Self::Performance => crate::icons::catalog::CATEGORY_OPTIMIZATION_ROLE,
            Self::Advanced => crate::icons::catalog::CATEGORY_ADVANCED_ROLE,
        }
    }
}
