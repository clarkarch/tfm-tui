//! The live domain and framework inputs for one top-bar sync pass.

use crate::browser::{SortDirection, SortMode};
use crate::config::{TransparentBg, UiStyle};
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::icons::runtime::IconRuntime;
use crate::shell::layout::{ShellLayout, ShellViewport};
use crate::shell::state::ToolbarMode;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::App;
use std::path::Path;

/// The live domain inputs for one top-bar sync pass.
pub(crate) struct TopBarModel<'a> {
    /// The current browser location.
    pub location: &'a Location,
    /// The injected home directory, when one is set.
    pub home: Option<&'a Path>,
    /// The injected root crumb label, when one is set.
    pub root_label: Option<&'a str>,
    /// The navigation history, read for its back and forward capability.
    pub history: &'a crate::browser::history::History,
    /// The active sort mode.
    pub sort: SortMode,
    /// The active sort direction.
    pub direction: SortDirection,
    /// The active toolbar control, when one owns focus.
    pub toolbar: Option<&'a ToolbarMode>,
    /// The open search query, when one is open.
    pub search: Option<&'a str>,
    /// The running interface style.
    pub ui_style: UiStyle,
    /// The running transparent-background mode.
    pub transparent_bg: TransparentBg,
    /// The terminal size.
    pub viewport: ShellViewport,
    /// The responsive shell layout.
    pub layout: ShellLayout,
    /// Whether the global notice row is visible.
    pub notice_visible: bool,
    /// Status rows sitting above the directory bar, zero unless the bar is at
    /// the top.
    pub above_bar_rows: u16,
}

/// The framework inputs for one top-bar sync pass.
pub(crate) struct TopBarPaint<'a> {
    /// The app that owns the widgets.
    pub app: &'a App,
    /// The shared icon engine.
    pub icon_runtime: &'a mut IconRuntime,
    /// The icon presentation settings.
    pub icons: IconSettings,
    /// The published theme.
    pub resolved: &'a ResolvedTheme,
    /// The surface resting icons flatten onto.
    pub resting_base: Color,
}
