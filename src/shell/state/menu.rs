//! The floating Escape menu, its root cursor, header hovers, and accessors.
//!
//! States: an open root view with its cursor and the header button hover states.
//! Invariants: the root cursor always names an existing item, and closing the
//! menu restores its recorded target. Opening the global menu supersedes an
//! open toolbar first. Escape cannot open the menu from the focused terminal.

use super::OverlayPhase;
use super::lifecycle::{CloseStep, OverlayKind};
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

/// The focused part of the Settings panel, with the search field folded in.
///
/// ## States
///
/// - [`Self::Collapsed`] with a category or row column.
/// - [`Self::Open`] with a query and a cursor.
///
/// ## Invariants
///
/// - A focused search field always has a query, so [`SettingsCursor::Search`]
///   only exists under [`Self::Open`].
/// - A collapsed field has no query and no search cursor.
/// - While the field stays open the cursor may move to the columns, which keep
///   filtering by the same query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsFocus {
    /// The search field is collapsed.
    Collapsed(SettingsColumn),
    /// The search field is open and owns this query.
    Open {
        /// The typed query.
        query: String,
        /// Where the cursor sits while the field stays open.
        cursor: SettingsCursor,
    },
}

/// The focused column while the Settings search field is collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsColumn {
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
}

impl SettingsColumn {
    pub(crate) const fn category(selected: SettingsRowId) -> Self {
        Self::Category { selected }
    }

    pub(crate) const fn row(selected: SettingsRowId) -> Self {
        Self::Row { selected }
    }

    const fn selected(self) -> SettingsRowId {
        match self {
            Self::Category { selected } | Self::Row { selected } => selected,
        }
    }
}

/// The cursor while the Settings search field is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsCursor {
    /// The search field owns the cursor.
    Search {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The category column owns the cursor.
    Category {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The row column owns the cursor.
    Row {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The query matched no rows.
    NoResults,
}

impl SettingsCursor {
    const fn from_column(column: SettingsColumn) -> Self {
        match column {
            SettingsColumn::Category { selected } => Self::Category { selected },
            SettingsColumn::Row { selected } => Self::Row { selected },
        }
    }

    const fn selected(self) -> Option<SettingsRowId> {
        match self {
            Self::Search { selected } | Self::Category { selected } | Self::Row { selected } => Some(selected),
            Self::NoResults => None,
        }
    }
}

impl SettingsFocus {
    /// The query, or an empty string while collapsed.
    pub(crate) fn query(&self) -> &str {
        match self {
            Self::Collapsed(_) => "",
            Self::Open { query, .. } => query,
        }
    }

    /// Whether the field is expanded.
    pub(crate) const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    /// The selected visible row.
    pub(crate) const fn selected(&self) -> Option<SettingsRowId> {
        match self {
            Self::Collapsed(column) => Some(column.selected()),
            Self::Open { cursor, .. } => cursor.selected(),
        }
    }

    /// The place keys route to; a collapsed field maps to its column.
    pub(crate) const fn cursor(&self) -> SettingsCursor {
        match self {
            Self::Collapsed(SettingsColumn::Category { selected }) => SettingsCursor::Category { selected: *selected },
            Self::Collapsed(SettingsColumn::Row { selected }) => SettingsCursor::Row { selected: *selected },
            Self::Open { cursor, .. } => *cursor,
        }
    }

    /// Whether the row column owns the cursor.
    pub(crate) const fn is_row(&self) -> bool {
        matches!(self.cursor(), SettingsCursor::Row { .. })
    }

    /// Whether the category column owns the cursor.
    pub(crate) const fn is_category(&self) -> bool {
        matches!(self.cursor(), SettingsCursor::Category { .. })
    }

    /// Moves the cursor to one column, keeping the field state.
    pub(crate) fn focus_column(&mut self, column: SettingsColumn) {
        match self {
            Self::Collapsed(current) => *current = column,
            Self::Open { cursor, .. } => *cursor = SettingsCursor::from_column(column),
        }
    }

    /// Collapses the field onto one column.
    pub(crate) fn collapse(&mut self, column: SettingsColumn) {
        *self = Self::Collapsed(column);
    }

    /// Retargets the selected row, keeping the cursor's place.
    pub(crate) fn set_selected(&mut self, row: SettingsRowId) {
        match self {
            Self::Collapsed(column) => *column = column.retarget(row),
            Self::Open { cursor, .. } => {
                if let Some(next) = cursor.retarget(row) {
                    *cursor = next;
                }
            }
        }
    }
}

impl SettingsColumn {
    const fn retarget(self, row: SettingsRowId) -> Self {
        match self {
            Self::Category { .. } => Self::Category { selected: row },
            Self::Row { .. } => Self::Row { selected: row },
        }
    }
}

impl SettingsCursor {
    const fn retarget(self, row: SettingsRowId) -> Option<Self> {
        match self {
            Self::Search { .. } => Some(Self::Search { selected: row }),
            Self::Category { .. } => Some(Self::Category { selected: row }),
            Self::Row { .. } => Some(Self::Row { selected: row }),
            Self::NoResults => None,
        }
    }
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
        /// The focused Settings place and the search field state.
        focus: SettingsFocus,
        /// The category whose rows are shown when the search is empty.
        category: SettingsCategory,
    },
    /// The compact Help view.
    Help,
    /// The About panel and its active page selection.
    About {
        /// The active About page and selected row.
        view: AboutView,
    },
}

/// One actionable main-page About row, in presentation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AboutRow {
    /// The Credits drill-in row.
    Credits,
    /// The project website link.
    Website,
    /// The GitHub repository link.
    GitHub,
    /// The live update row.
    Update,
}

impl AboutRow {
    /// Every actionable main-page row in presentation order.
    pub(crate) const ALL: [Self; 4] = [Self::Credits, Self::Website, Self::GitHub, Self::Update];

    /// The trailing marker for this row.
    pub(crate) const fn marker(self) -> &'static str {
        match self {
            Self::Credits => "›",
            Self::Website | Self::GitHub => "↗",
            Self::Update => "",
        }
    }
}

/// One About page with its selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AboutView {
    /// The main page, selecting one actionable row.
    Main {
        /// The selected actionable row.
        selected: AboutRow,
    },
    /// The Credits detail page, selecting one credit row.
    Credits {
        /// The selected credit row.
        selected: CreditRow,
    },
}

/// One keyboard move inside the About panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AboutMove {
    /// Move to the previous selectable row.
    Previous,
    /// Move to the next selectable row.
    Next,
    /// Move to the first selectable row.
    First,
    /// Move to the last selectable row.
    Last,
}

/// The project links at the top of the Credits detail page.
pub(crate) const WEBSITE_URL: &str = "https://clarkarch.github.io/tfm-tui";
/// The project repository URL.
pub(crate) const GITHUB_URL: &str = "https://github.com/clarkarch/tfm-tui";

macro_rules! credit_rows {
    (
        $($project:ident => $plabel:literal, $pvalue:literal, $purl:literal, $pmarker:literal;)*
        @crates
        $($variant:ident => $package:literal;)*
    ) => {
        /// One row in the Credits detail list.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum CreditRow {
            /// The fixed Back row.
            Back,
            $($project,)*
            $($variant,)*
        }

        impl CreditRow {
            /// Every Credits row in presentation order.
            pub(crate) const ALL: &'static [Self] = &[Self::Back, $(Self::$project,)* $(Self::$variant,)*];

            /// The label cell text.
            pub(crate) const fn label(self) -> &'static str {
                match self {
                    Self::Back => "← About",
                    $(Self::$project => $plabel,)*
                    $(Self::$variant => $package,)*
                }
            }

            /// The value cell text.
            pub(crate) const fn value(self) -> &'static str {
                match self {
                    Self::Back => "",
                    $(Self::$project => $pvalue,)*
                    $(Self::$variant => "crates.io",)*
                }
            }

            /// The link destination, or `None` for Back.
            pub(crate) const fn url(self) -> Option<&'static str> {
                match self {
                    Self::Back => None,
                    $(Self::$project => Some($purl),)*
                    $(Self::$variant => Some(concat!("https://crates.io/crates/", $package)),)*
                }
            }

            /// The trailing marker.
            pub(crate) const fn marker(self) -> &'static str {
                match self {
                    Self::Back => "",
                    $(Self::$project => $pmarker,)*
                    $(Self::$variant => "↗",)*
                }
            }

            /// Whether this row names a Rust crate rather than a project.
            pub(crate) const fn is_crate(self) -> bool {
                match self {
                    Self::Back => false,
                    $(Self::$project => false,)*
                    $(Self::$variant => true,)*
                }
            }
        }
    };
}

credit_rows! {
    OpenTui => "OpenTUI", "opentui.com", "https://opentui.com", "↗";
    NerdFonts => "Nerd Fonts", "nerdfonts.com", "https://www.nerdfonts.com", "↗";
    Mdi => "MDI", "pictogrammers.com/library/mdi/", "https://pictogrammers.com/library/mdi/", "↗";
    OpenCode => "OpenCode", "themes, inspired", "https://github.com/anomalyco/opencode", "↗";
    Nautilus => "Nautilus", "inspired", "https://apps.gnome.org/Nautilus/", "↗";
    @crates
    OpenTuiFork => "opentui-fork";
    TreeSitterJson => "tree-sitter-json";
    TreeSitterTomlNg => "tree-sitter-toml-ng";
    TreeSitterYaml => "tree-sitter-yaml";
    TreeSitterBash => "tree-sitter-bash";
    TreeSitterPython => "tree-sitter-python";
    TreeSitterGo => "tree-sitter-go";
    TreeSitterC => "tree-sitter-c";
    TreeSitterCpp => "tree-sitter-cpp";
    TreeSitterJava => "tree-sitter-java";
    TreeSitterHtml => "tree-sitter-html";
    TreeSitterCss => "tree-sitter-css";
    TreeSitterLua => "tree-sitter-lua";
    TreeSitterXml => "tree-sitter-xml";
    TreeSitterRuby => "tree-sitter-ruby";
    TreeSitterPhp => "tree-sitter-php";
    TreeSitterIni => "tree-sitter-ini";
    TreeSitterMake => "tree-sitter-make";
    Fontdue => "fontdue";
    TinySkia => "tiny-skia";
    Toml => "toml";
    Rustix => "rustix";
    Rayon => "rayon";
    Image => "image";
    JpegDecoder => "jpeg-decoder";
    Base64 => "base64";
    Sha2 => "sha2";
    Hmac => "hmac";
    Jiff => "jiff";
    Tar => "tar";
    Flate2 => "flate2";
    Zstd => "zstd";
    Xz2 => "xz2";
    Bzip2 => "bzip2";
    Zip => "zip";
    SevenzRust2 => "sevenz-rust2";
    RarReader => "rar-reader";
    Resvg => "resvg";
    Zbus => "zbus";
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
            phase: OverlayPhase::Open,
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
        if let ShellMode::Menu { view, .. } = &mut self.mode {
            if source == MenuOpenSource::Help && *view != MenuView::Help {
                *view = MenuView::Help;
                return vec![ShellEffect::MenuChanged];
            }
            return Vec::new();
        }
        let return_to = self.capture_suspend_return();
        let closed = self.superseded_effect(super::workspace::Layer::Menu);
        self.enter_menu(return_to, view, settings);
        let mut effects = Vec::with_capacity(3);
        effects.extend(closed);
        effects.push(ShellEffect::MenuChanged);
        effects.push(ShellEffect::Focus(FocusTarget::Menu));
        effects
    }

    pub(super) fn close_header(&mut self) -> Vec<ShellEffect> {
        if self.menu_phase().is_some_and(OverlayPhase::is_closing) {
            return self.close_menu();
        }
        // On the Right-click editor the panel close returns to the category
        // column instead of dropping out of Settings entirely. With the
        // category column already focused, a second close leaves Settings.
        if self.context_page.is_some()
            && matches!(
                self.menu_view(),
                Some(MenuView::Settings { category: SettingsCategory::ContextMenu, focus, .. }) if !focus.is_category()
            )
        {
            return self.close_context_page();
        }
        self.close_menu()
    }

    pub(super) fn close_menu(&mut self) -> Vec<ShellEffect> {
        if self.close_step(OverlayKind::Menu) == CloseStep::Closing {
            return vec![ShellEffect::MenuChanged];
        }
        self.finish_close_menu()
    }

    /// Drop the menu after its exit settled or was skipped.
    pub(super) fn finish_close_menu(&mut self) -> Vec<ShellEffect> {
        // Leaving the menu ends the Right-click editor too: a surviving page
        // would keep its filter and swallow the next Escape.
        self.context_page = None;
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
                    focus: SettingsFocus::Collapsed(SettingsColumn::category(selected)),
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
                *view = MenuView::About { view: AboutView::Main { selected: AboutRow::Credits } };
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

#[cfg(test)]
mod tests {
    use super::{CreditRow, GITHUB_URL, WEBSITE_URL};
    use std::collections::BTreeSet;

    #[test]
    fn credits_list_every_direct_cargo_dependency_once_with_crates_io_links() {
        let manifest: toml::Table = include_str!("../../../Cargo.toml").parse().expect("Cargo.toml parses");
        let dependencies = manifest.get("dependencies").and_then(toml::Value::as_table).expect("dependencies table");
        let direct: BTreeSet<String> = dependencies
            .iter()
            .map(|(name, value)| {
                value
                    .as_table()
                    .and_then(|table| table.get("package"))
                    .and_then(toml::Value::as_str)
                    .map_or_else(|| name.clone(), str::to_owned)
            })
            .collect();
        assert_eq!(direct.len(), 39, "Cargo.toml lists 39 direct packages");

        let mut seen = BTreeSet::new();
        let mut crate_rows = 0_usize;
        for row in CreditRow::ALL.iter().copied().filter(|row| *row != CreditRow::Back) {
            let label = row.label();
            assert!(seen.insert(label.to_owned()), "duplicate credit row {label}");
            if label == "OpenTUI"
                || label == "Nerd Fonts"
                || label == "MDI"
                || label == "OpenCode"
                || label == "Nautilus"
            {
                continue;
            }
            crate_rows += 1;
            assert_eq!(row.value(), "crates.io");
            let expected = format!("https://crates.io/crates/{label}");
            assert_eq!(row.url(), Some(expected.as_str()));
            assert!(direct.contains(label), "stale crate credit {label} is not a direct dependency");
        }
        assert_eq!(crate_rows, 39, "one crate row per direct package");
        let credited: BTreeSet<String> = CreditRow::ALL
            .iter()
            .filter_map(|row| row.url())
            .filter_map(|url| url.strip_prefix("https://crates.io/crates/"))
            .map(str::to_owned)
            .collect();
        assert_eq!(credited, direct, "every direct dependency is credited and nothing stale remains");
        assert!(!credited.contains("bun") && !credited.contains("plugin-api"));
    }

    #[test]
    fn verified_project_links_and_old_stale_credits_stay_out() {
        assert_eq!(WEBSITE_URL, "https://clarkarch.github.io/tfm-tui");
        assert_eq!(GITHUB_URL, "https://github.com/clarkarch/tfm-tui");
        let labels: Vec<&str> = CreditRow::ALL.iter().map(|row| row.label()).collect();
        assert!(!labels.contains(&"Bun"));
        assert!(!labels.contains(&"Plugin API"));
        assert_eq!(CreditRow::OpenCode.label(), "OpenCode");
        assert_eq!(CreditRow::OpenCode.value(), "themes, inspired");
        assert_eq!(CreditRow::OpenCode.url(), Some("https://github.com/anomalyco/opencode"));
        assert_eq!(CreditRow::Nautilus.value(), "inspired");
    }
}
