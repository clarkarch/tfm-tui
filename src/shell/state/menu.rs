//! The floating Escape menu, its root cursor, header hovers, and accessors.
//!
//! States: an open root view with its cursor and the header button hover states.
//! Invariants: the root cursor always names an existing item, and closing the
//! menu restores its recorded target. Opening the global menu supersedes an
//! open toolbar first. Escape cannot open the menu from the focused terminal.

use super::{FocusTarget, RestoreFocus, ShellEffect, ShellMode, ShellState};
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingsModel, SettingsRowId};
use crate::icons::catalog::{ABOUT_ROLE, HELP_ROLE, QUIT_ROLE, SEARCH_ROLE, SETTINGS_ROLE};
use crate::theme::ThemeSettings;

/// The hover state of one floating-panel header button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderButtonState {
    /// The pointer is outside the button.
    Resting,
    /// The pointer is over the button.
    Hovered,
}

/// Whether the Settings search field is expanded.
///
/// The field only carries a query while it is open. Collapsing drops the
/// query, so a closed field can never keep filtering rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsSearch {
    /// The header field is collapsed.
    Collapsed,
    /// The header field is open and owns the query.
    Open {
        /// The typed query.
        query: String,
    },
}

impl SettingsSearch {
    /// The query, or an empty string while collapsed.
    pub(crate) fn query(&self) -> &str {
        match self {
            Self::Collapsed => "",
            Self::Open { query } => query,
        }
    }

    /// Whether the field is expanded.
    pub(crate) const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }
}

/// A root item in the floating Escape menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootMenuItem {
    /// Open the Settings panel.
    Settings,
    /// Open the command palette.
    Commands,
    /// Open the compact Help view.
    Help,
    /// Open the compact About view.
    About,
    /// Quit tfm.
    Quit,
}

impl RootMenuItem {
    /// Every root item in presentation order.
    pub(crate) const ALL: [Self; 5] = [Self::Settings, Self::Commands, Self::Help, Self::About, Self::Quit];

    /// The visible label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Commands => "Commands",
            Self::Help => "Help",
            Self::About => "About",
            Self::Quit => "Quit",
        }
    }

    /// The stable semantic role used for this item's runtime icon.
    pub(crate) const fn icon_role(self) -> &'static str {
        match self {
            Self::Settings => SETTINGS_ROLE,
            // The search glyph already exists, so one menu row does not need a
            // new manifest role and font glyph.
            Self::Commands => SEARCH_ROLE,
            Self::Help => HELP_ROLE,
            Self::About => ABOUT_ROLE,
            Self::Quit => QUIT_ROLE,
        }
    }
}

/// The direction of a menu cursor movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuDirection {
    /// Move toward the first item.
    Previous,
    /// Move toward the last item.
    Next,
}

/// Why the floating menu opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuOpenSource {
    /// The user pressed Escape in the workspace.
    Escape,
    /// The user asked for Help directly.
    Help,
}
/// The focused part of the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsPane {
    /// The search field owns focus.
    Search {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The category column owns focus.
    Category {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The row column owns focus.
    Row {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The search has no matching rows.
    NoResults,
}

/// The content currently shown in the floating menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MenuView {
    /// The compact root menu.
    Root {
        /// The selected root item, when one exists.
        selected: Option<RootMenuItem>,
    },
    /// The Settings panel.
    Settings {
        /// The focused Settings pane.
        pane: SettingsPane,
        /// The search field presentation and its query.
        search: SettingsSearch,
        /// The category whose rows are shown when the search is empty.
        category: SettingsCategory,
    },
    /// The compact Help view.
    Help,
    /// The compact About view.
    About,
}

impl ShellState {
    /// The current floating menu view.
    #[must_use]
    pub(crate) fn menu_view(&self) -> Option<&MenuView> {
        match &self.mode {
            ShellMode::Menu { view, .. } => Some(view),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    /// The current Settings model while the menu is open.
    #[must_use]
    pub(crate) fn menu_settings(&self) -> Option<&SettingsModel> {
        match &self.mode {
            ShellMode::Menu { settings, .. } => Some(settings),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    /// The current close-button hover state.
    #[must_use]
    pub(crate) fn close_button_state(&self) -> HeaderButtonState {
        match &self.mode {
            ShellMode::Menu { close_button, .. } => *close_button,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => HeaderButtonState::Resting,
        }
    }

    /// The current Settings search-button hover state.
    #[must_use]
    pub(crate) fn search_button_state(&self) -> HeaderButtonState {
        match &self.mode {
            ShellMode::Menu { search_button, .. } => *search_button,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => HeaderButtonState::Resting,
        }
    }

    /// The Settings category under the pointer, if any.
    #[must_use]
    pub(crate) fn hovered_category(&self) -> Option<SettingsCategory> {
        match &self.mode {
            ShellMode::Menu { category_hover, .. } => *category_hover,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }
    /// Switch to an open menu that later restores `return_to`.
    fn enter_menu(&mut self, return_to: RestoreFocus, view: MenuView, settings: ThemeSettings) {
        self.mode = ShellMode::Menu {
            capture: crate::keys::capture::CaptureState::Idle,
            return_to,
            view,
            settings: SettingsModel::new(settings),
            close_button: HeaderButtonState::Resting,
            search_button: HeaderButtonState::Resting,
            category_hover: None,
        };
    }

    pub(super) fn open_menu(&mut self, source: MenuOpenSource, settings: ThemeSettings) -> Vec<ShellEffect> {
        if source == MenuOpenSource::Escape && matches!(self.mode, ShellMode::Terminal { .. }) {
            return Vec::new();
        }
        let view = match source {
            MenuOpenSource::Escape => MenuView::Root { selected: None },
            MenuOpenSource::Help => MenuView::Help,
        };
        let closed = match &self.mode {
            ShellMode::Menu { .. } => return Vec::new(),
            ShellMode::Dialog { return_to, .. } => {
                let return_to = return_to.clone();
                self.enter_menu(return_to, view, settings);
                Some(ShellEffect::DialogClosed)
            }
            ShellMode::InlineEdit { return_to, .. } => {
                let return_to = return_to.clone();
                self.enter_menu(return_to, view, settings);
                Some(ShellEffect::InlineEditClosed)
            }
            ShellMode::ContextMenu { return_to, .. } => {
                let return_to = return_to.clone();
                self.enter_menu(return_to, view, settings);
                Some(ShellEffect::ContextMenuClosed)
            }
            ShellMode::Toolbar { return_to, .. } => {
                // The global menu supersedes the toolbar and restores the
                // toolbar's own captured target when it later closes.
                let return_to = return_to.clone();
                self.enter_menu(return_to, view, settings);
                Some(ShellEffect::ToolbarChanged)
            }
            ShellMode::Workspace { focus, terminal } => {
                let return_to = RestoreFocus::Workspace { region: *focus, terminal: *terminal };
                self.enter_menu(return_to, view, settings);
                None
            }
            ShellMode::Terminal { return_to } => {
                self.enter_menu(RestoreFocus::Terminal { return_to: *return_to }, view, settings);
                None
            }
        };
        let mut effects = Vec::with_capacity(3);
        effects.extend(closed);
        effects.push(ShellEffect::MenuChanged);
        effects.push(ShellEffect::Focus(FocusTarget::Menu));
        effects
    }

    pub(super) fn close_header(&mut self) -> Vec<ShellEffect> {
        // On the Right-click editor the panel close returns to the category
        // column instead of dropping out of Settings entirely. With the
        // category column already focused, a second close leaves Settings.
        if self.context_page.is_some()
            && matches!(
                self.mode,
                ShellMode::Menu {
                    view: MenuView::Settings {
                        category: SettingsCategory::ContextMenu,
                        pane: SettingsPane::Search { .. } | SettingsPane::Row { .. } | SettingsPane::NoResults,
                        ..
                    },
                    ..
                }
            )
        {
            return self.close_context_page();
        }
        self.close_menu()
    }

    pub(super) fn close_menu(&mut self) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::Menu { return_to, .. } => return_to.clone(),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => {
                return Vec::new();
            }
        };
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::MenuChanged, ShellEffect::Focus(focus)]
    }
    pub(super) fn move_root(&mut self, direction: MenuDirection) -> Vec<ShellEffect> {
        let ShellMode::Menu { view, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Root { selected } = view else {
            return Vec::new();
        };
        let current = selected.and_then(|item| RootMenuItem::ALL.iter().position(|candidate| *candidate == item));
        let next = match (current, direction) {
            (None, MenuDirection::Previous) => RootMenuItem::ALL.len().saturating_sub(1),
            (None, MenuDirection::Next) => 0,
            (Some(index), MenuDirection::Previous) => index.checked_sub(1).unwrap_or(RootMenuItem::ALL.len() - 1),
            (Some(index), MenuDirection::Next) => (index + 1) % RootMenuItem::ALL.len(),
        };
        let Some(item) = RootMenuItem::ALL.get(next).copied() else {
            return Vec::new();
        };
        *selected = Some(item);
        vec![ShellEffect::MenuChanged]
    }
    pub(super) fn activate_root(&mut self, item: RootMenuItem) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        match item {
            RootMenuItem::Settings => {
                let selected = settings
                    .rows("", &context, Some(SettingsCategory::Appearance))
                    .first()
                    .map_or(SettingsRowId::ThemeName, |row| row.id);
                *view = MenuView::Settings {
                    pane: SettingsPane::Category { selected },
                    search: SettingsSearch::Collapsed,
                    category: SettingsCategory::Appearance,
                };
                vec![ShellEffect::MenuChanged]
            }
            RootMenuItem::Help => {
                *view = MenuView::Help;
                vec![ShellEffect::MenuChanged]
            }
            RootMenuItem::Commands => {
                let palette = crate::shell::palette::Palette::new(&context.keys().binding_table());
                let mut effects = self.close_menu();
                effects.push(ShellEffect::OpenDialog(crate::shell::dialog::Dialog::with_palette(palette)));
                effects
            }
            RootMenuItem::About => {
                *view = MenuView::About;
                vec![ShellEffect::MenuChanged]
            }
            RootMenuItem::Quit => {
                let mut effects = self.close_menu();
                effects.push(ShellEffect::Quit);
                effects
            }
        }
    }

    pub(super) fn hover_root(&mut self, item: RootMenuItem) -> Vec<ShellEffect> {
        let ShellMode::Menu { view, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Root { selected } = view else {
            return Vec::new();
        };
        if *selected == Some(item) {
            return Vec::new();
        }
        *selected = Some(item);
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn hover_close(&mut self, state: HeaderButtonState) -> Vec<ShellEffect> {
        let ShellMode::Menu { close_button, .. } = &mut self.mode else {
            return Vec::new();
        };
        if *close_button == state {
            return Vec::new();
        }
        *close_button = state;
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn hover_search(&mut self, state: HeaderButtonState) -> Vec<ShellEffect> {
        let ShellMode::Menu { search_button, .. } = &mut self.mode else {
            return Vec::new();
        };
        if *search_button == state {
            return Vec::new();
        }
        *search_button = state;
        vec![ShellEffect::MenuChanged]
    }

    pub(super) fn hover_category(&mut self, category: SettingsCategory, hovered: bool) -> Vec<ShellEffect> {
        let ShellMode::Menu { view, category_hover, .. } = &mut self.mode else {
            return Vec::new();
        };
        if !matches!(view, MenuView::Settings { .. }) {
            return Vec::new();
        }
        // A leave for a category whose entry already lost the pointer must not
        // clear the category that replaced it.
        let next = if hovered { Some(category) } else { category_hover.filter(|current| *current != category) };
        if *category_hover == next {
            return Vec::new();
        }
        *category_hover = next;
        vec![ShellEffect::MenuChanged]
    }
}
