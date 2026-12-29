//! Workspace focus, regions, terminal drawer, preview, overlay, and resize.
//!
//! States: a focused workspace region, an open or closed terminal drawer, and
//! any restore target suspended by a menu, toolbar, dialog, or inline editor.
//! Invariants: focus never points to a hidden region after a completed resize,
//! and closing the terminal restores the region that had focus before it opened.
//! A drag resize never takes focus; only a collapse repairs it.
//! A workspace region can take focus while the terminal stays open. After every
//! applied change the App overlay corner equals `overlay.corner()` and its
//! visibility equals `overlay.visible()`. The memory sampler exists exactly
//! while the overlay is `Visible` and is canceled exactly once on hide; a
//! failed sampler read keeps the last figures. An app-level toggle behind a
//! modal edits the workspace the modal will restore to and never steals focus:
//! Preview flips, and the terminal may only close because opening it would need
//! the focus the modal owns.

use super::{
    FocusTarget, MenuView, OverlayPhase, RestoreFocus, ShellEffect, ShellMode, ShellNotice, ShellState, SuspendedMenu,
    TerminalDrawer, ToolbarMode, WorkspaceRegion,
};
use crate::config::schema::SettingsCategory;
use crate::config::writer::ConfigChange;
use crate::panes::layout::{PaneSide, PaneStops};
use crate::shell::layout::{ShellLayout, ShellViewport};
use crate::shell::overlay::OverlayState;
use crate::theme::ThemeSettings;

/// Whether a restore target sits on an open terminal.
fn restore_has_terminal(target: &RestoreFocus) -> bool {
    match target {
        RestoreFocus::Workspace { terminal, .. } => matches!(terminal, TerminalDrawer::Open { .. }),
        RestoreFocus::Terminal { .. } => true,
        RestoreFocus::Menu(menu) => restore_has_terminal(menu.return_to.as_ref()),
    }
}

/// Rewrite one restore chain so a closed terminal is not reopened when the
/// suspended layer unwinds.
fn close_restore(target: &mut RestoreFocus) {
    match target {
        RestoreFocus::Workspace { terminal, .. } => *terminal = TerminalDrawer::Closed,
        RestoreFocus::Terminal { return_to } => {
            *target = RestoreFocus::Workspace { region: *return_to, terminal: TerminalDrawer::Closed };
        }
        RestoreFocus::Menu(menu) => close_restore(menu.return_to.as_mut()),
    }
}

/// Whether a restore chain lands on the Right-click Settings page.
pub(super) fn restore_is_context_menu(target: &RestoreFocus) -> bool {
    match target {
        RestoreFocus::Menu(menu) => {
            matches!(&menu.view, MenuView::Settings { category: SettingsCategory::ContextMenu, .. })
                || restore_is_context_menu(&menu.return_to)
        }
        RestoreFocus::Workspace { .. } | RestoreFocus::Terminal { .. } => false,
    }
}

/// The layer a new mode is about to replace on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Layer {
    Menu,
    ContextMenu,
    Dialog,
    InlineEdit,
}

impl ShellState {
    /// The one running shell layout, built from live region state.
    #[must_use]
    pub(crate) fn layout(&self) -> ShellLayout {
        ShellLayout::calculate(
            self.viewport,
            self.sidebar.enabled(),
            self.sidebar.width(),
            self.preview_open,
            self.preview_width,
            self.terminal.height(),
        )
    }

    /// Whether the terminal drawer is visible.
    #[must_use]
    pub(crate) fn terminal_open(&self) -> bool {
        match &self.mode {
            ShellMode::Workspace { terminal, .. } => matches!(terminal, TerminalDrawer::Open { .. }),
            ShellMode::Terminal { .. } => true,
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => restore_has_terminal(return_to),
        }
    }
    /// The current shell notice.
    #[must_use]
    pub(crate) const fn notice(&self) -> Option<&ShellNotice> {
        self.notice.as_ref()
    }

    /// The current terminal size.
    #[must_use]
    pub(crate) const fn viewport(&self) -> ShellViewport {
        self.viewport
    }

    /// Where the drawer takes its rows from, for the content-size rules.
    #[must_use]
    pub(crate) fn terminal_space(&self) -> crate::shell::layout::TerminalSpace {
        use crate::shell::layout::TerminalSpace;
        match (self.terminal_open(), self.terminal.inside_file_view()) {
            (false, _) => TerminalSpace::Closed,
            (true, true) => TerminalSpace::InsideFileView,
            (true, false) => TerminalSpace::WorkspaceDrawer,
        }
    }
    /// Whether the preview pane is open.
    #[must_use]
    pub(crate) const fn preview_open(&self) -> bool {
        self.preview_open
    }

    /// The preview pane width in cells.
    #[must_use]
    pub(crate) const fn preview_width(&self) -> u16 {
        self.preview_width
    }

    /// The header rows the preview body must leave.
    #[must_use]
    pub(crate) const fn preview_header_rows(&self) -> u16 {
        crate::preview::header_rows(self.preview_info, self.preview_info_details, self.preview_divider)
    }
    /// The debug overlay state.
    #[must_use]
    pub(crate) const fn overlay(&self) -> &OverlayState {
        &self.overlay
    }
    pub(super) fn focus_next(&mut self, stops: PaneStops) -> Vec<ShellEffect> {
        self.cycle_focus(true, stops)
    }

    pub(super) fn focus_previous(&mut self, stops: PaneStops) -> Vec<ShellEffect> {
        self.cycle_focus(false, stops)
    }

    pub(super) fn cycle_focus(&mut self, forward: bool, stops: PaneStops) -> Vec<ShellEffect> {
        // Tab is structural inside the toolbar: it closes the control and
        // restores file focus instead of cycling workspace regions.
        if matches!(self.mode, ShellMode::Toolbar { .. }) {
            return self.close_toolbar();
        }
        if matches!(self.mode, ShellMode::ContextMenu { .. }) {
            let _ = self.close_context_menu_for_focus();
        }
        if let ShellMode::Terminal { return_to } = self.mode {
            self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Open { return_to } };
            return vec![ShellEffect::Focus(FocusTarget::Workspace(return_to))];
        }

        let ShellMode::Workspace { focus, terminal } = self.mode else {
            return Vec::new();
        };
        let layout = self.layout();
        let order = focus_order(layout, stops);
        let current = order.iter().position(|stop| stop.is_at(focus, stops.active()));
        let next = match current {
            Some(index) => {
                let length = order.len();
                let offset = if forward { 1 } else { length.saturating_sub(1) };
                order.get((index + offset) % length).copied()
            }
            None => Some(FocusStop::Files(PaneSide::First)),
        };
        let Some(next) = next else {
            return Vec::new();
        };

        let region = next.region();
        let mut effects = Vec::new();
        if region != focus {
            self.mode = ShellMode::Workspace { focus: region, terminal };
            effects.push(ShellEffect::Focus(FocusTarget::Workspace(region)));
        }
        if stops.split()
            && let Some(side) = next.pane()
            && side != stops.active()
        {
            // A keyboard pane switch clears the selection of the pane being
            // left. A pointer press goes through FocusPane instead and keeps it.
            effects.push(ShellEffect::ClearPaneSelection(stops.active()));
            effects.push(ShellEffect::ActivatePane(side));
        }
        effects
    }

    pub(super) fn focus_pane(&mut self, side: PaneSide) -> Vec<ShellEffect> {
        let mut effects = self.focus_region(WorkspaceRegion::Files);
        let search_owns_toolbar = matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::Search, .. });
        if self.focus_target() == FocusTarget::Workspace(WorkspaceRegion::Files) || search_owns_toolbar {
            effects.push(ShellEffect::ActivatePane(side));
        }
        effects
    }

    pub(super) fn focus_region(&mut self, region: WorkspaceRegion) -> Vec<ShellEffect> {
        let layout = self.layout();
        if !region_is_visible(region, layout) {
            return Vec::new();
        }

        // Clicking another region closes an open toolbar control first. The
        // file area is the search box's own surface, so a click there keeps the
        // box open and the keyboard with it.
        let search_open = matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::Search, .. });
        let mut effects =
            if region == WorkspaceRegion::Files && search_open { Vec::new() } else { self.close_toolbar() };
        if matches!(self.mode, ShellMode::ContextMenu { .. }) {
            effects.extend(self.close_context_menu_for_focus());
        }
        if search_open && region == WorkspaceRegion::Files {
            return effects;
        }
        let terminal = match self.mode {
            ShellMode::Workspace { terminal, .. } => terminal,
            ShellMode::Terminal { return_to } => TerminalDrawer::Open { return_to },
            ShellMode::Menu { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => return effects,
        };
        if self.focus_target() == FocusTarget::Workspace(region) {
            return effects;
        }

        self.mode = ShellMode::Workspace { focus: region, terminal };
        effects.push(ShellEffect::Focus(FocusTarget::Workspace(region)));
        effects
    }

    /// Close an open context menu and finish any running exit so focus can move.
    fn close_context_menu_for_focus(&mut self) -> Vec<ShellEffect> {
        let mut effects = self.close_context_menu();
        if matches!(self.mode, ShellMode::ContextMenu { .. }) {
            effects.extend(self.finish_close_context_menu());
        }
        effects
    }

    pub(super) fn focus_terminal(&mut self) -> Vec<ShellEffect> {
        let mut effects = self.close_toolbar();
        if let ShellMode::Workspace { terminal: TerminalDrawer::Open { return_to }, .. } = self.mode {
            self.mode = ShellMode::Terminal { return_to };
            effects.push(ShellEffect::Focus(FocusTarget::Terminal));
        }
        effects
    }

    /// Close the drawer wherever its visibility is recorded, including behind
    /// a suspended menu. A focused terminal restores the region it came from.
    pub(super) fn close_terminal(&mut self) -> Vec<ShellEffect> {
        if !self.terminal_open() {
            return Vec::new();
        }
        let mut restore = None;
        match &mut self.mode {
            ShellMode::Workspace { terminal, .. } => *terminal = TerminalDrawer::Closed,
            ShellMode::Terminal { return_to } => {
                let region = *return_to;
                self.mode = ShellMode::Workspace { focus: region, terminal: TerminalDrawer::Closed };
                restore = Some(region);
            }
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => close_restore(return_to),
        }
        let mut effects = vec![ShellEffect::TerminalVisibility(false)];
        if let Some(region) = restore {
            effects.push(ShellEffect::Focus(FocusTarget::Workspace(region)));
        }
        effects
    }

    /// Flip the master sidebar toggle from a key action, without saving.
    pub(super) fn toggle_sidebar(&mut self) -> Vec<ShellEffect> {
        let enabled = !self.sidebar.enabled();
        self.apply_sidebar_change(&ConfigChange::SidebarEnabled(enabled));
        let mut effects = vec![ShellEffect::Layout];
        if !enabled {
            effects.extend(self.repair_hidden_regions());
        }
        effects.extend(self.revalidate_settings_after_layout());
        effects
    }

    pub(super) fn toggle_preview(&mut self) -> Vec<ShellEffect> {
        self.preview_open = !self.preview_open;
        let mut effects = self.close_toolbar();
        effects.push(ShellEffect::Layout);
        if !self.preview_open {
            effects.extend(self.repair_hidden_regions());
        }
        effects.extend(self.revalidate_settings_after_layout());
        effects
    }

    /// Keep the Settings cursor on a visible row and repaint the panel after a
    /// layout toggle changed row visibility.
    fn revalidate_settings_after_layout(&mut self) -> Vec<ShellEffect> {
        self.revalidate_suspended_settings();
        if !matches!(self.menu_view(), Some(MenuView::Settings { .. })) {
            return Vec::new();
        }
        self.revalidate_settings_focus();
        vec![ShellEffect::MenuChanged]
    }

    /// Revalidate Settings cursors in menus suspended behind a dialog, context
    /// menu, or inline editor after a layout toggle or reload.
    pub(super) fn revalidate_suspended_settings(&mut self) {
        let context = self.settings_context();
        match &mut self.mode {
            ShellMode::Dialog { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => {
                revalidate_restore_settings(return_to, &context);
            }
            ShellMode::Menu { .. }
            | ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. } => {}
        }
    }

    pub(super) fn toggle_debug_overlay(&mut self) -> Vec<ShellEffect> {
        vec![self.overlay.toggle()]
    }

    pub(super) fn toggle_terminal(&mut self) -> Vec<ShellEffect> {
        let mut effects = self.close_toolbar();
        if !self.terminal.enabled() {
            effects.extend(self.close_terminal());
            return effects;
        }
        match self.mode {
            ShellMode::Workspace { focus, terminal: TerminalDrawer::Closed } => {
                self.mode = ShellMode::Terminal { return_to: focus };
                effects.push(ShellEffect::TerminalVisibility(true));
                effects.push(ShellEffect::Focus(FocusTarget::Terminal));
            }
            ShellMode::Workspace { focus, terminal: TerminalDrawer::Open { return_to } } => {
                self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Closed };
                effects.push(ShellEffect::TerminalVisibility(false));
                if focus != return_to {
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(return_to)));
                }
            }
            ShellMode::Terminal { return_to } => {
                self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Closed };
                effects.push(ShellEffect::TerminalVisibility(false));
                effects.push(ShellEffect::Focus(FocusTarget::Workspace(return_to)));
            }
            ShellMode::Menu { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => {
                // One policy for app-level toggles behind a modal: edit the
                // workspace the modal will restore to, never steal focus.
                // Preview flips freely; the terminal may only close, because
                // opening it would need the focus the modal owns.
                if self.terminal_open() {
                    effects.extend(self.close_terminal());
                }
            }
        }
        effects
    }
    /// Restore one captured focus target into the shell mode.
    pub(super) fn apply_restore(&mut self, return_to: RestoreFocus) -> FocusTarget {
        match return_to {
            RestoreFocus::Workspace { region, terminal } => {
                self.mode = ShellMode::Workspace { focus: region, terminal };
                FocusTarget::Workspace(region)
            }
            RestoreFocus::Terminal { return_to } => {
                self.mode = ShellMode::Terminal { return_to };
                FocusTarget::Terminal
            }
            RestoreFocus::Menu(menu) => {
                self.mode = ShellMode::Menu {
                    return_to: *menu.return_to,
                    view: menu.view,
                    settings: menu.settings,
                    close_button: menu.close_button,
                    search_button: menu.search_button,
                    category_hover: menu.category_hover,
                    capture: menu.capture,
                    phase: OverlayPhase::Open,
                };
                FocusTarget::Menu
            }
        }
    }
    /// Replace the theme settings in every suspended menu so a later restore
    /// never shows a stale model.
    pub(super) fn replace_suspended_theme(&mut self, settings: &ThemeSettings) {
        match &mut self.mode {
            ShellMode::Menu { .. }
            | ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. } => {}
            ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => replace_restore_theme(return_to, settings),
        }
    }

    /// Capture the current mode as a restore target, suspending an open menu whole.
    pub(super) fn capture_suspend_return(&self) -> RestoreFocus {
        match &self.mode {
            ShellMode::Workspace { focus, terminal } => RestoreFocus::Workspace { region: *focus, terminal: *terminal },
            ShellMode::Terminal { return_to } => RestoreFocus::Terminal { return_to: *return_to },
            ShellMode::Menu {
                return_to, view, settings, close_button, search_button, category_hover, capture, ..
            } => RestoreFocus::Menu(Box::new(SuspendedMenu {
                return_to: Box::new(return_to.clone()),
                view: view.clone(),
                settings: settings.clone(),
                close_button: *close_button,
                search_button: *search_button,
                category_hover: *category_hover,
                capture: capture.clone(),
            })),
            ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => return_to.clone(),
        }
    }

    /// The effect that hides the layer a new mode supersedes.
    ///
    /// Replacing a layer with the same layer needs no hide, because its own
    /// changed effect repaints it. Replacing a different one without this
    /// effect leaves the old view painted and, for the toolbar, keeps the
    /// browser search box open behind a dialog or context menu.
    pub(super) fn superseded_effect(&self, incoming: Layer) -> Option<ShellEffect> {
        match (&self.mode, incoming) {
            (ShellMode::Workspace { .. } | ShellMode::Terminal { .. }, _)
            | (ShellMode::Menu { .. }, Layer::Menu)
            | (ShellMode::ContextMenu { .. }, Layer::ContextMenu)
            | (ShellMode::Dialog { .. }, Layer::Dialog)
            | (ShellMode::InlineEdit { .. }, Layer::InlineEdit) => None,
            (ShellMode::Menu { .. }, _) => Some(ShellEffect::MenuChanged),
            (ShellMode::Toolbar { .. }, _) => Some(ShellEffect::ToolbarChanged),
            (ShellMode::ContextMenu { .. }, _) => Some(ShellEffect::ContextMenuClosed),
            (ShellMode::Dialog { .. }, _) => Some(ShellEffect::DialogClosed),
            (ShellMode::InlineEdit { .. }, _) => Some(ShellEffect::InlineEditClosed),
        }
    }

    /// Capture the current workspace focus and drawer state as a restore target.
    pub(super) fn capture_workspace_return(&self) -> Option<RestoreFocus> {
        match &self.mode {
            ShellMode::Workspace { focus, terminal } => {
                Some(RestoreFocus::Workspace { region: *focus, terminal: *terminal })
            }
            ShellMode::Terminal { return_to } => Some(RestoreFocus::Terminal { return_to: *return_to }),
            ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. } => Some(return_to.clone()),
            ShellMode::Menu { .. } | ShellMode::Toolbar { .. } => None,
        }
    }
    pub(super) fn resize(&mut self, width: u16, height: u16) -> Vec<ShellEffect> {
        let viewport = ShellViewport { width, height };
        if viewport == self.viewport {
            return Vec::new();
        }
        self.viewport = viewport;

        let layout = self.layout();
        let mut effects = vec![ShellEffect::Layout];
        match &mut self.mode {
            ShellMode::Workspace { focus, terminal } => {
                let next_focus = if region_is_visible(*focus, layout) { *focus } else { WorkspaceRegion::Files };
                if next_focus != *focus {
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(next_focus)));
                }

                let next_terminal = match *terminal {
                    TerminalDrawer::Closed => TerminalDrawer::Closed,
                    TerminalDrawer::Open { return_to } if !region_is_visible(return_to, layout) => {
                        TerminalDrawer::Open { return_to: WorkspaceRegion::Files }
                    }
                    TerminalDrawer::Open { return_to } => TerminalDrawer::Open { return_to },
                };
                self.mode = ShellMode::Workspace { focus: next_focus, terminal: next_terminal };
            }
            ShellMode::Terminal { return_to } => {
                if !region_is_visible(*return_to, layout) {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => {
                repair_restore(return_to, layout);
            }
            ShellMode::ContextMenu { return_to, menu, .. } => {
                repair_restore(return_to, layout);
                let (column, row) = menu.anchor();
                menu.set_anchor(column, row, (width, height));
            }
        }
        effects
    }

    /// Move a focused hidden preview back to Files after a live disable, and
    /// repair every suspended restore target. Mirrors the toggle path.
    pub(super) fn repair_hidden_preview_focus(&mut self) -> Vec<ShellEffect> {
        self.repair_hidden_regions()
    }

    /// Keep every suspended restore target visible after a layout-affecting
    /// settings change. Invariant: no repair target points at a hidden region.
    pub(super) fn repair_hidden_restore_targets(&mut self) {
        self.repair_hidden_regions();
    }

    /// Move a focused hidden workspace back to Files and repair every suspended
    /// restore target. Returns the focus effect for a reset visible focus.
    pub(super) fn repair_hidden_regions(&mut self) -> Vec<ShellEffect> {
        let layout = self.layout();
        let mut effects = Vec::new();
        match &mut self.mode {
            ShellMode::Workspace { focus, terminal } => {
                if !region_is_visible(*focus, layout) {
                    *focus = WorkspaceRegion::Files;
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files)));
                }
                if let TerminalDrawer::Open { return_to } = terminal
                    && !region_is_visible(*return_to, layout)
                {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Terminal { return_to } => {
                if !region_is_visible(*return_to, layout) {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => repair_restore(return_to, layout),
        }
        effects
    }
}

/// Repair every restore target hidden by `layout` without unwrapping the
/// suspended menu chain. States: a workspace region, a terminal target, and any
/// nested menu. Invariant: after repair every restored region is visible.
fn repair_restore(return_to: &mut RestoreFocus, layout: ShellLayout) {
    match return_to {
        RestoreFocus::Workspace { region, terminal } => {
            if !region_is_visible(*region, layout) {
                *region = WorkspaceRegion::Files;
            }
            if let TerminalDrawer::Open { return_to: target } = terminal
                && !region_is_visible(*target, layout)
            {
                *target = WorkspaceRegion::Files;
            }
        }
        RestoreFocus::Terminal { return_to } => {
            if !region_is_visible(*return_to, layout) {
                *return_to = WorkspaceRegion::Files;
            }
        }
        RestoreFocus::Menu(menu) => repair_restore(&mut menu.return_to, layout),
    }
}

fn replace_restore_theme(target: &mut RestoreFocus, settings: &ThemeSettings) {
    if let RestoreFocus::Menu(menu) = target {
        menu.settings.replace_theme_settings(settings.clone());
        replace_restore_theme(&mut menu.return_to, settings);
    }
}

fn revalidate_restore_settings(target: &mut RestoreFocus, context: &crate::config::settings::SettingsContext) {
    if let RestoreFocus::Menu(menu) = target {
        if let MenuView::Settings { focus, category } = &mut menu.view {
            let query = focus.query().to_owned();
            let filter = if query.trim().is_empty() { Some(*category) } else { None };
            let rows = menu.settings.rows(&query, context, filter);
            let selected = focus
                .selected()
                .filter(|selected| rows.iter().any(|row| row.id == *selected))
                .or_else(|| rows.first().map(|row| row.id));
            match selected {
                Some(row) => focus.set_selected(row),
                None => {
                    if let super::SettingsFocus::Open { cursor, .. } = focus {
                        *cursor = super::SettingsCursor::NoResults;
                    }
                }
            }
        }
        revalidate_restore_settings(&mut menu.return_to, context);
    }
}

fn region_is_visible(region: WorkspaceRegion, layout: ShellLayout) -> bool {
    match region {
        WorkspaceRegion::Sidebar => layout.shows_sidebar(),
        WorkspaceRegion::Files => true,
        WorkspaceRegion::Preview => layout.shows_preview(),
    }
}

/// One stop in the workspace focus cycle. The file region is one stop per
/// visible pane, so the active side never needs a second copy in `ShellState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusStop {
    Sidebar,
    Files(PaneSide),
    Preview,
}

impl FocusStop {
    const fn region(self) -> WorkspaceRegion {
        match self {
            Self::Sidebar => WorkspaceRegion::Sidebar,
            Self::Files(_) => WorkspaceRegion::Files,
            Self::Preview => WorkspaceRegion::Preview,
        }
    }

    const fn pane(self) -> Option<PaneSide> {
        match self {
            Self::Files(side) => Some(side),
            Self::Sidebar | Self::Preview => None,
        }
    }

    fn is_at(self, region: WorkspaceRegion, active: PaneSide) -> bool {
        self.region() == region && self.pane().is_none_or(|side| side == active)
    }
}

/// The focus stops in forward order for the visible regions and the pane fact.
fn focus_order(layout: ShellLayout, stops: PaneStops) -> Vec<FocusStop> {
    let mut order = Vec::new();
    if layout.shows_sidebar() {
        order.push(FocusStop::Sidebar);
    }
    if stops.split() {
        order.push(FocusStop::Files(PaneSide::First));
        order.push(FocusStop::Files(PaneSide::Second));
    } else {
        order.push(FocusStop::Files(PaneSide::First));
    }
    if layout.shows_preview() {
        order.push(FocusStop::Preview);
    }
    order
}
