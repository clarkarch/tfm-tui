//! Pure layout rules for the app shell.
//!
//! Floating profiles own the preferred dimensions and the style-dependent
//! chrome calculation. The view layer uses the returned content dimensions
//! instead of repeating border and padding arithmetic.

use crate::config::UiStyle;
use crate::panes::layout::PaneSide;

/// The narrowest a file pane may paint before the split collapses visually.
pub(crate) const MIN_PANE_WIDTH: u16 = 24;
/// The cells between two file panes.
pub(crate) const PANE_GUTTER: u16 = 1;

/// The terminal size used by the shell layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShellViewport {
    /// The terminal width in cells.
    pub(crate) width: u16,
    /// The terminal height in cells.
    pub(crate) height: u16,
}

/// The width at which the sidebar appears.
const SIDEBAR_BREAKPOINT: u16 = 60;
/// The width at which the preview appears.
const PREVIEW_BREAKPOINT: u16 = 100;
/// The optional notice row reserved outside the workspace.
const GLOBAL_CHROME_ROWS: u16 = 1;

/// The terminal drawer height in cells for a viewport and a configured height.
///
/// The configured height wins unless the viewport is too short: the drawer
/// never takes more than the viewport minus three rows, so a workspace and its
/// chrome always remain, and it never drops below one row.
fn drawer_height(viewport_height: u16, configured: u16) -> u16 {
    configured.min(viewport_height.saturating_sub(3)).max(1)
}

/// Where the open terminal drawer takes its rows from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalSpace {
    /// The drawer is closed.
    Closed,
    /// The drawer is a workspace sibling, so the sidebar loses rows too.
    WorkspaceDrawer,
    /// The drawer lives in the file column, so only the files lose rows.
    InsideFileView,
}

impl TerminalSpace {
    /// Whether the drawer reserves rows outside the file region.
    const fn takes_workspace_rows(self) -> bool {
        matches!(self, Self::WorkspaceDrawer)
    }
}

/// How the file region is divided between the panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneColumns {
    /// One pane takes the whole file region.
    Single {
        /// The file region width in cells.
        width: u16,
    },
    /// Two panes with one gutter between them.
    Split {
        /// The left pane width in cells.
        left: u16,
        /// The right pane width in cells.
        right: u16,
    },
}

impl PaneColumns {
    /// Divide one content width. The split survives only when both panes keep
    /// the minimum width and the gutter fits; the remainder always goes to the
    /// right pane so the left width is stable as the terminal resizes by one.
    pub(crate) const fn resolve(content: u16, split: bool) -> Self {
        if split && content >= MIN_PANE_WIDTH * 2 + PANE_GUTTER {
            let left = (content - PANE_GUTTER) / 2;
            Self::Split { left, right: content - PANE_GUTTER - left }
        } else {
            Self::Single { width: content }
        }
    }

    /// The width of one pane. A single column gives the whole width to the
    /// first pane and nothing to the hidden second one.
    pub(crate) const fn width(self, side: PaneSide) -> u16 {
        match self {
            Self::Single { width } => width,
            Self::Split { left, right } => match side {
                PaneSide::First => left,
                PaneSide::Second => right,
            },
        }
    }
}

/// Whether a region is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionVisibility {
    /// The region is hidden.
    Hidden,
    /// The region is visible.
    Visible,
}

/// The visible regions and sizes for one terminal size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShellLayout {
    sidebar: RegionVisibility,
    preview: RegionVisibility,
    sidebar_width: u16,
    preview_width: u16,
    terminal_height: u16,
}

impl ShellLayout {
    /// Derive the shell layout for a terminal size and sidebar state.
    #[must_use]
    #[allow(
        clippy::fn_params_excessive_bools,
        reason = "sidebar_enabled and preview_open are independent region facts"
    )]
    pub(crate) fn calculate(
        viewport: ShellViewport,
        sidebar_enabled: bool,
        sidebar_width: u16,
        preview_open: bool,
        preview_width: u16,
        terminal_height: u16,
    ) -> Self {
        let terminal_height = drawer_height(viewport.height, terminal_height);

        Self {
            sidebar: if sidebar_enabled && Self::sidebar_fits(viewport) {
                RegionVisibility::Visible
            } else {
                RegionVisibility::Hidden
            },
            preview: if preview_open && Self::preview_fits(viewport) {
                RegionVisibility::Visible
            } else {
                RegionVisibility::Hidden
            },
            sidebar_width,
            preview_width,
            terminal_height,
        }
    }

    /// Whether the viewport is wide enough to show the sidebar.
    #[must_use]
    pub(crate) const fn sidebar_fits(viewport: ShellViewport) -> bool {
        viewport.width >= SIDEBAR_BREAKPOINT
    }

    /// Whether the viewport is wide enough to show the preview.
    #[must_use]
    pub(crate) const fn preview_fits(viewport: ShellViewport) -> bool {
        viewport.width >= PREVIEW_BREAKPOINT
    }

    /// Whether the sidebar is visible.
    #[must_use]
    pub(crate) const fn shows_sidebar(self) -> bool {
        matches!(self.sidebar, RegionVisibility::Visible)
    }

    /// Whether the preview is visible.
    #[must_use]
    pub(crate) const fn shows_preview(self) -> bool {
        matches!(self.preview, RegionVisibility::Visible)
    }

    /// The sidebar width in cells.
    #[must_use]
    pub(crate) const fn sidebar_width(self) -> u16 {
        self.sidebar_width
    }

    /// The preview width in cells.
    #[must_use]
    pub(crate) const fn preview_width(self) -> u16 {
        self.preview_width
    }

    /// The terminal drawer height in cells.
    #[must_use]
    pub(crate) const fn terminal_height(self) -> u16 {
        self.terminal_height
    }

    /// The usable sidebar content size for place rows.
    ///
    /// Subtracts the Outline border and the title block's rows. The notice
    /// row and terminal drawer stay reserved as in [`Self::calculate`]. Row
    /// padding is handled inside each row, not here.
    #[must_use]
    pub(crate) fn sidebar_content_size(
        self,
        viewport: ShellViewport,
        terminal: TerminalSpace,
        ui_style: UiStyle,
        title: crate::config::SidebarTitle,
    ) -> (u16, u16) {
        self.sidebar_content_size_with_notice(viewport, terminal, ui_style, title, GLOBAL_CHROME_ROWS)
    }

    /// The sidebar body size with the live notice row count.
    ///
    /// A hidden notice gives its row back to the sidebar; the default
    /// [`Self::sidebar_content_size`] keeps one reserved row for callers that
    /// predate the notice count.
    #[must_use]
    pub(crate) fn sidebar_content_size_with_notice(
        self,
        viewport: ShellViewport,
        terminal: TerminalSpace,
        ui_style: UiStyle,
        title: crate::config::SidebarTitle,
        notice_rows: u16,
    ) -> (u16, u16) {
        let (horizontal_chrome, vertical_chrome) = match ui_style {
            UiStyle::Solid => (0, 0),
            UiStyle::Outline => (2, 2),
        };
        let width = self.sidebar_width.saturating_sub(horizontal_chrome);
        // A drawer inside the file column takes its rows from the files only;
        // the sidebar keeps the whole workspace height.
        let terminal_rows = if terminal.takes_workspace_rows() { self.terminal_height } else { 0 };
        let height = viewport
            .height
            .saturating_sub(notice_rows)
            .saturating_sub(terminal_rows)
            .saturating_sub(title.height())
            .saturating_sub(vertical_chrome);
        (width, height)
    }

    /// The usable file-browser content size for grid and list geometry.
    ///
    /// Subtracts the visible side regions, the directory and status bars, the
    /// body padding, and the Outline border. The notice row stays reserved as
    /// in [`Self::calculate`]. A visible scrollbar may take one more column;
    /// page moves treat this size as the page estimate.
    #[must_use]
    pub(crate) fn file_content_size(
        self,
        viewport: ShellViewport,
        terminal_open: bool,
        ui_style: UiStyle,
        status_rows: u16,
        tab_rows: u16,
    ) -> (u16, u16) {
        self.pane_content_size(viewport, false, PaneSide::First, terminal_open, ui_style, status_rows, tab_rows)
    }

    /// The file region divided between the panes after the side regions.
    #[must_use]
    pub(crate) fn file_columns(self, viewport: ShellViewport, split: bool) -> PaneColumns {
        let mut content = viewport.width;
        if self.shows_sidebar() {
            content = content.saturating_sub(self.sidebar_width);
        }
        if self.shows_preview() {
            content = content.saturating_sub(self.preview_width);
        }
        PaneColumns::resolve(content, split)
    }

    /// The usable content size of one file pane.
    ///
    /// The width comes from [`Self::file_columns`] for the requested side; the
    /// height and chrome are shared, only the width differs per pane.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "one geometry formula, each input a distinct layout fact")]
    #[allow(clippy::fn_params_excessive_bools, reason = "terminal_open and split are independent layout facts")]
    pub(crate) fn pane_content_size(
        self,
        viewport: ShellViewport,
        split: bool,
        side: PaneSide,
        terminal_open: bool,
        ui_style: UiStyle,
        status_rows: u16,
        tab_rows: u16,
    ) -> (u16, u16) {
        self.pane_content_size_with_notice(
            viewport,
            split,
            side,
            terminal_open,
            ui_style,
            status_rows,
            tab_rows,
            GLOBAL_CHROME_ROWS,
        )
    }

    /// The file body size with the live notice row count.
    ///
    /// The row arithmetic subtracts the actual notice rows, the directory bar,
    /// the status and tab rows, the drawer, and the style border.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "one geometry formula, each input a distinct layout fact")]
    #[allow(clippy::fn_params_excessive_bools, reason = "terminal_open and split are independent layout facts")]
    pub(crate) fn pane_content_size_with_notice(
        self,
        viewport: ShellViewport,
        split: bool,
        side: PaneSide,
        terminal_open: bool,
        ui_style: UiStyle,
        status_rows: u16,
        tab_rows: u16,
        notice_rows: u16,
    ) -> (u16, u16) {
        let (horizontal_chrome, vertical_chrome) = match ui_style {
            UiStyle::Solid => (2, 0),
            UiStyle::Outline => (4, 2),
        };
        let width = self.file_columns(viewport, split).width(side).saturating_sub(horizontal_chrome);
        let height = viewport
            .height
            .saturating_sub(notice_rows)
            .saturating_sub(if terminal_open { self.terminal_height } else { 0 })
            .saturating_sub(1)
            .saturating_sub(status_rows)
            .saturating_sub(tab_rows)
            .saturating_sub(vertical_chrome);
        (width, height)
    }

    /// The usable preview content size for the body after the header.
    ///
    /// Subtracts the region chrome, a workspace-wide terminal drawer, and the
    /// live header row count, so a details line or a hidden header changes the
    /// body exactly as the plan says.
    #[must_use]
    pub(crate) fn preview_content_size(
        self,
        viewport: ShellViewport,
        terminal: TerminalSpace,
        ui_style: UiStyle,
        header_rows: u16,
        notice_rows: u16,
    ) -> (u16, u16) {
        let (horizontal_chrome, vertical_chrome) = match ui_style {
            UiStyle::Solid => (2, 0),
            UiStyle::Outline => (4, 2),
        };
        let terminal_rows = if terminal.takes_workspace_rows() { self.terminal_height } else { 0 };
        let width = self.preview_width.saturating_sub(horizontal_chrome);
        let height = viewport
            .height
            .saturating_sub(notice_rows)
            .saturating_sub(terminal_rows)
            .saturating_sub(vertical_chrome)
            .saturating_sub(header_rows);
        (width, height)
    }

    /// The status bar's usable text width for one padding.
    ///
    /// The bar spans the file area inside its border but outside its padding,
    /// so text never paints under a pad or past the region.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn status_content_width(self, viewport: ShellViewport, ui_style: UiStyle, padding: u16) -> u16 {
        self.pane_status_content_width(viewport, false, PaneSide::First, ui_style, padding)
    }

    /// The status bar's usable text width inside one pane.
    ///
    /// The bar spans its own pane, so a split gives each side half the file
    /// region minus the gutter and its own border and padding.
    #[must_use]
    pub(crate) fn pane_status_content_width(
        self,
        viewport: ShellViewport,
        split: bool,
        side: PaneSide,
        ui_style: UiStyle,
        padding: u16,
    ) -> u16 {
        let border = match ui_style {
            UiStyle::Solid => 0,
            UiStyle::Outline => 2,
        };
        self.file_columns(viewport, split).width(side).saturating_sub(border).saturating_sub(padding.saturating_mul(2))
    }
}

/// The content shown in one floating panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatingPanelKind {
    /// The compact Escape menu.
    Root,
    /// The two-pane Settings panel.
    Settings,
    /// The wide scrollable Help poster.
    Help,
    /// The compact About panel.
    About,
}

/// The geometry profile used by one floating panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatingLayoutProfile {
    /// A fixed preferred width with a content-derived height.
    Portrait,
    /// A fixed preferred height with a viewport-derived width.
    Landscape,
    /// A wide poster with a viewport-adaptive width and bounded height.
    Poster,
}

/// The Help poster's preferred width.
const HELP_PREFERRED_WIDTH: u16 = 120;
/// The Help poster's narrowest preferred width before the viewport clamp.
const HELP_MIN_WIDTH: u16 = 48;
/// The Help poster's combined side margin when the viewport has room.
const HELP_SIDE_MARGIN: u16 = 4;
/// The Help poster's outer top and bottom margin when the viewport has room.
const HELP_OUTER_MARGIN_ROWS: u16 = 2;
/// The Help poster body's floor in rows.
const HELP_BODY_FLOOR_ROWS: u16 = 8;
/// The Help poster's fixed rows: header, blank row, and pinned footer.
const HELP_FIXED_ROWS: u16 = 3;

/// The Help poster body height inside the panel content area.
#[must_use]
pub(crate) fn help_body_height(content_height: u16) -> u16 {
    content_height.saturating_sub(HELP_FIXED_ROWS)
}

/// The complete geometry for one floating panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FloatingPanelLayout {
    /// The left edge in terminal cells.
    pub(crate) left: u16,
    /// The top edge in terminal cells.
    pub(crate) top: u16,
    /// The panel width in terminal cells.
    pub(crate) width: u16,
    /// The panel height in terminal cells.
    pub(crate) height: u16,
    /// The usable content width after panel chrome.
    pub(crate) content_width: u16,
    /// The usable content height after panel chrome.
    pub(crate) content_height: u16,
    /// The profile used to derive the geometry.
    pub(crate) profile: FloatingLayoutProfile,
}

enum FloatingPanelSpec {
    Portrait { preferred_width: u16, content_height: u16 },
    Landscape { preferred_height: u16, min_width: u16, max_width: u16 },
    Poster { preferred_width: u16, min_width: u16, side_margin: u16, outer_margin_rows: u16, body_floor_rows: u16 },
}

impl FloatingPanelSpec {
    fn for_kind(kind: FloatingPanelKind) -> Self {
        match kind {
            FloatingPanelKind::Root => Self::Portrait { preferred_width: 36, content_height: 7 },
            FloatingPanelKind::Settings => Self::Landscape { preferred_height: 22, min_width: 64, max_width: 80 },
            FloatingPanelKind::Help => Self::Poster {
                preferred_width: HELP_PREFERRED_WIDTH,
                min_width: HELP_MIN_WIDTH,
                side_margin: HELP_SIDE_MARGIN,
                outer_margin_rows: HELP_OUTER_MARGIN_ROWS,
                body_floor_rows: HELP_BODY_FLOOR_ROWS,
            },
            FloatingPanelKind::About => Self::Portrait { preferred_width: 46, content_height: 18 },
        }
    }
}

/// Derive the floating-panel geometry for a terminal size.
#[must_use]
pub(crate) fn floating_panel_layout(
    viewport: ShellViewport,
    kind: FloatingPanelKind,
    ui_style: UiStyle,
) -> FloatingPanelLayout {
    let (horizontal_chrome, vertical_chrome) = match ui_style {
        UiStyle::Solid => (0, 2),
        UiStyle::Outline => (2, 4),
    };
    let (profile, width, height) = match FloatingPanelSpec::for_kind(kind) {
        FloatingPanelSpec::Portrait { preferred_width, content_height } => (
            FloatingLayoutProfile::Portrait,
            preferred_width.min(viewport.width),
            content_height.saturating_add(vertical_chrome).min(viewport.height),
        ),
        FloatingPanelSpec::Landscape { preferred_height, min_width, max_width } => {
            let desired_width = viewport.width.saturating_sub(4);
            let width = desired_width.clamp(min_width, max_width).min(viewport.width);
            (FloatingLayoutProfile::Landscape, width, preferred_height.min(viewport.height))
        }
        FloatingPanelSpec::Poster { preferred_width, min_width, side_margin, outer_margin_rows, body_floor_rows } => {
            let desired_width = viewport.width.saturating_sub(side_margin).max(min_width);
            let width = preferred_width.min(desired_width).min(viewport.width);
            let floor_height = body_floor_rows.saturating_add(HELP_FIXED_ROWS).saturating_add(vertical_chrome);
            let desired_height = viewport.height.saturating_sub(outer_margin_rows.saturating_mul(2));
            let height = desired_height.max(floor_height).min(viewport.height);
            (FloatingLayoutProfile::Poster, width, height)
        }
    };
    FloatingPanelLayout {
        left: viewport.width.saturating_sub(width) / 2,
        top: viewport.height.saturating_sub(height) / 2,
        width,
        height,
        content_width: width.saturating_sub(horizontal_chrome),
        content_height: height.saturating_sub(vertical_chrome),
        profile,
    }
}

/// The fixed width of one back or forward navigation button.
pub(crate) const NAV_BUTTON_WIDTH: u16 = 2;
/// The gap after each navigation button.
const NAV_GAP: u16 = 1;
/// The back and forward block width, gaps included.
pub(crate) const NAV_BLOCK: u16 = NAV_BUTTON_WIDTH * 2 + NAV_GAP * 2;
/// The icon-only sort control width. The sort control never shows a label.
pub(crate) const SORT_ICON_WIDTH: u16 = 2;
/// The gap before the sort control.
const SORT_GAP: u16 = 1;
/// The icon-only search control width.
pub(crate) const SEARCH_ICON_WIDTH: u16 = 2;
/// The gap before the tools block.
const TOOLS_GAP: u16 = 1;
/// The tools block: search, sort, and their gaps.
pub(crate) const TOOLS_BLOCK: u16 = TOOLS_GAP + SEARCH_ICON_WIDTH + SORT_GAP + SORT_ICON_WIDTH;
/// The width of the ` > ` crumb separator.
pub(crate) const CRUMB_SEPARATOR_WIDTH: u16 = 3;
/// The width of the leading ellipsis glyph.
const ELLIPSIS_WIDTH: u16 = 1;

/// Whether a leading ellipsis stands in for omitted older crumbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ellipsis {
    /// One leading ellipsis is shown.
    Leading,
    /// No ellipsis is shown.
    None,
}

impl Ellipsis {
    /// Whether the ellipsis is shown.
    #[must_use]
    pub(crate) const fn is_present(self) -> bool {
        matches!(self, Self::Leading)
    }
}

/// The responsive one-row top-bar layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TopBarLayout {
    /// The visible crumb indices, in ascending order.
    pub(crate) visible: Vec<usize>,
    /// Whether a leading ellipsis stands in for omitted older crumbs.
    pub(crate) ellipsis: Ellipsis,
    /// The cell width the current crumb may use, truncated when it must be.
    pub(crate) current_width: u16,
}

impl TopBarLayout {
    /// The crumb area width this layout consumes, separators and ellipsis included.
    #[must_use]
    pub(crate) fn crumb_span(&self, crumb_widths: &[u16]) -> u16 {
        let mut span = 0u16;
        let mut items = 0u16;
        if self.ellipsis.is_present() {
            span = span.saturating_add(ELLIPSIS_WIDTH);
            items = items.saturating_add(1);
        }
        for index in &self.visible {
            let width = crumb_widths.get(*index).copied().unwrap_or(0);
            let width =
                if Some(*index) == crumb_widths.len().checked_sub(1) { self.current_width.min(width) } else { width };
            span = span.saturating_add(width);
            items = items.saturating_add(1);
        }
        if items > 1 {
            span = span.saturating_add(CRUMB_SEPARATOR_WIDTH.saturating_mul(items.saturating_sub(1)));
        }
        span
    }
}

/// Compute the one-row top-bar layout for an available bar width.
///
/// Back and forward keep fixed hit areas, and the sort control is always the
/// icon-only slot. The current crumb is always preferred, the base crumb is
/// kept when it fits, and trailing crumbs are added from the current location
/// backward while they fit. Omitted older crumbs earn one leading ellipsis,
/// and an overlong current crumb is right-truncated. The computed widths never
/// exceed the available bar width.
#[must_use]
pub(crate) fn top_bar_layout(bar_width: u16, crumb_widths: &[u16]) -> TopBarLayout {
    let budget = bar_width.saturating_sub(NAV_BLOCK + TOOLS_BLOCK);

    let Some((&current_width, older)) = crumb_widths.split_last() else {
        return TopBarLayout { visible: Vec::new(), ellipsis: Ellipsis::None, current_width: 0 };
    };
    let current_index = older.len();
    if budget == 0 {
        return TopBarLayout { visible: Vec::new(), ellipsis: Ellipsis::None, current_width: 0 };
    }
    if current_width > budget {
        return TopBarLayout { visible: vec![current_index], ellipsis: Ellipsis::None, current_width: budget };
    }

    let mut remaining = budget.saturating_sub(current_width);
    let mut visible = vec![current_index];
    if older.is_empty() {
        return TopBarLayout { visible, ellipsis: Ellipsis::None, current_width };
    }

    // When every older crumb fits, keep them all with no ellipsis.
    let older_total: u16 = older.iter().copied().fold(0, u16::saturating_add);
    let needed_all = older_total
        .saturating_add(CRUMB_SEPARATOR_WIDTH.saturating_mul(u16::try_from(older.len()).unwrap_or(u16::MAX)));
    if needed_all <= remaining {
        visible = (0..=current_index).collect();
        return TopBarLayout { visible, ellipsis: Ellipsis::None, current_width };
    }

    // Some older crumbs must be omitted. Reserve the leading ellipsis when it
    // fits, then keep the base crumb and as many trailing crumbs as fit.
    if remaining < ELLIPSIS_WIDTH + CRUMB_SEPARATOR_WIDTH {
        return TopBarLayout { visible, ellipsis: Ellipsis::None, current_width };
    }
    let ellipsis = Ellipsis::Leading;
    remaining = remaining.saturating_sub(ELLIPSIS_WIDTH + CRUMB_SEPARATOR_WIDTH);

    // The base crumb is kept when it fits, ahead of middle crumbs.
    let mut base_kept = false;
    if let Some(&base_width) = older.first()
        && base_width.saturating_add(CRUMB_SEPARATOR_WIDTH) <= remaining
    {
        remaining = remaining.saturating_sub(base_width.saturating_add(CRUMB_SEPARATOR_WIDTH));
        visible.push(0);
        base_kept = true;
    }

    // Trailing crumbs are added from the current location backward while they fit.
    let start = usize::from(base_kept);
    let mut index = older.len().saturating_sub(1);
    while index >= start {
        let Some(&width) = older.get(index) else {
            break;
        };
        let cost = width.saturating_add(CRUMB_SEPARATOR_WIDTH);
        if cost > remaining {
            break;
        }
        remaining = remaining.saturating_sub(cost);
        visible.push(index);
        if index == 0 {
            break;
        }
        index = index.saturating_sub(1);
    }
    visible.sort_unstable();
    TopBarLayout { visible, ellipsis, current_width }
}

/// The top-bar content origin and width inside the file region.
///
/// Returns `(x, y, width)` in terminal cells. The bar keeps its one-row height
/// in every layout; only its horizontal room changes.
#[must_use]
pub(crate) fn file_bar_geometry(
    viewport: ShellViewport,
    layout: ShellLayout,
    ui_style: UiStyle,
    notice_visible: bool,
    above_bar_rows: u16,
) -> (u16, u16, u16) {
    let border = u16::from(matches!(ui_style, UiStyle::Outline));
    let sidebar_left = if layout.shows_sidebar() { layout.sidebar_width() } else { 0 };
    let x = sidebar_left.saturating_add(border).saturating_add(1);
    let y = u16::from(notice_visible).saturating_add(border).saturating_add(above_bar_rows);
    let width = layout.file_content_size(viewport, false, ui_style, 0, 0).0;
    (x, y, width)
}

/// The anchored sort-popup position, clamped to the viewport.
///
/// The popup sits below the sort control when there is room, otherwise above
/// it, and shifts horizontally to stay inside the viewport. `search_box_width`
/// is the open search field at the right edge (zero while it is closed); the
/// sort control always sits left of it. It never changes the file-area
/// geometry.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "a pure geometry call: the viewport, layout, style, notice, control, box, and popup sizes"
)]
pub(crate) fn sort_popup_position(
    viewport: ShellViewport,
    layout: ShellLayout,
    ui_style: UiStyle,
    notice_visible: bool,
    above_bar_rows: u16,
    sort_width: u16,
    search_box_width: u16,
    popup_width: u16,
    popup_height: u16,
) -> (u16, u16) {
    let (x, y, bar_width) = file_bar_geometry(viewport, layout, ui_style, notice_visible, above_bar_rows);
    // The search control is the rightmost tool, so the sort control sits one
    // gap and one icon slot in from the right edge, plus the search box while
    // it is open.
    let sort_x = x
        .saturating_add(bar_width)
        .saturating_sub(search_box_width)
        .saturating_sub(SEARCH_ICON_WIDTH)
        .saturating_sub(SORT_GAP)
        .saturating_sub(sort_width);
    let left = sort_x.min(viewport.width.saturating_sub(popup_width));
    let below = y.saturating_add(1);
    let top =
        if below.saturating_add(popup_height) <= viewport.height { below } else { y.saturating_sub(popup_height) };
    let top = top.min(viewport.height.saturating_sub(popup_height));
    (left, top)
}

/// Whether one cell sits inside a laid-out rectangle.
pub(crate) fn point_inside(rect: opentui::prelude::Rect, column: u16, row: u16) -> bool {
    let column = f64::from(column);
    let row = f64::from(row);
    column >= rect.screen_x
        && column < rect.screen_x + f64::from(rect.width)
        && row >= rect.screen_y
        && row < rect.screen_y + f64::from(rect.height)
}

/// One laid-out screen coordinate as a non-negative cell.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "screen cell coordinates are small, finite, and non-negative"
)]
pub(crate) fn screen_cell(value: f64) -> u16 {
    u16::try_from(value.max(0.0).round() as u64).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::{
        FloatingLayoutProfile, FloatingPanelKind, MIN_PANE_WIDTH, PANE_GUTTER, PaneColumns, ShellLayout, ShellViewport,
        TerminalSpace, floating_panel_layout,
    };
    use crate::config::UiStyle;
    use crate::panes::layout::PaneSide;
    #[test]
    fn portrait_panels_keep_their_width_and_follow_their_content_height() {
        let viewport = ShellViewport { width: 100, height: 30 };
        let solid = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Solid);
        let outline = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Outline);

        assert_eq!(solid.profile, FloatingLayoutProfile::Portrait);
        assert_eq!(solid.width, 36);
        assert_eq!(solid.height, 9);
        assert_eq!(solid.content_width, 36);
        assert_eq!(solid.content_height, 7);
        assert_eq!(outline.width, 36);
        assert_eq!(outline.height, 11, "the Outline border needs two more rows");
        assert_eq!(outline.content_width, 34, "the Outline border needs two fewer columns");
        assert_eq!(outline.content_height, 7, "both styles keep the same content height");
    }

    #[test]
    fn about_matches_the_properties_width_with_eighteen_row_content_height() {
        let viewport = ShellViewport { width: 100, height: 30 };
        let about = floating_panel_layout(viewport, FloatingPanelKind::About, UiStyle::Solid);
        let outlined_about = floating_panel_layout(viewport, FloatingPanelKind::About, UiStyle::Outline);

        assert_eq!(about.profile, FloatingLayoutProfile::Portrait);
        assert_eq!(about.width, 46);
        assert_eq!(about.content_height, 18);
        assert_eq!(about.height, 20);
        assert_eq!(outlined_about.width, 46);
        assert_eq!(outlined_about.content_height, 18);
        assert_eq!(outlined_about.height, 22);
        let short =
            floating_panel_layout(ShellViewport { width: 30, height: 12 }, FloatingPanelKind::About, UiStyle::Solid);
        assert_eq!(short.width, 30, "the width clamps to the viewport");
        assert_eq!(short.height, 12, "the height clamps to the viewport");
    }

    #[test]
    fn help_uses_the_wide_poster_width_and_bounded_height() {
        let tall =
            floating_panel_layout(ShellViewport { width: 200, height: 100 }, FloatingPanelKind::Help, UiStyle::Solid);
        assert_eq!(tall.profile, FloatingLayoutProfile::Poster);
        assert_eq!(tall.width, 120, "the poster prefers 120 columns");
        assert_eq!(tall.height, 96, "the poster keeps a two-row outer margin");
        assert_eq!(tall.content_width, 120);
        assert_eq!(tall.content_height, 94);
        assert_eq!(super::help_body_height(tall.content_height), 91);

        let standard =
            floating_panel_layout(ShellViewport { width: 120, height: 24 }, FloatingPanelKind::Help, UiStyle::Solid);
        assert_eq!(standard.width, 116, "the poster keeps its four-cell side margin");
        assert_eq!(standard.height, 20);
        assert_eq!(standard.content_width, 116);
        assert_eq!(standard.content_height, 18);
        assert_eq!(super::help_body_height(standard.content_height), 15);

        let outlined =
            floating_panel_layout(ShellViewport { width: 120, height: 24 }, FloatingPanelKind::Help, UiStyle::Outline);
        assert_eq!(outlined.width, 116);
        assert_eq!(outlined.height, 20);
        assert_eq!(outlined.content_width, 114);
        assert_eq!(outlined.content_height, 16);
        assert_eq!(super::help_body_height(outlined.content_height), 13);

        let floor =
            floating_panel_layout(ShellViewport { width: 52, height: 24 }, FloatingPanelKind::Help, UiStyle::Solid);
        assert_eq!(floor.width, 48, "the poster floors at 48 columns");
        assert_eq!(
            floating_panel_layout(ShellViewport { width: 60, height: 24 }, FloatingPanelKind::Help, UiStyle::Solid)
                .width,
            56,
            "a mid-size viewport keeps a four-cell side margin"
        );

        let clamped =
            floating_panel_layout(ShellViewport { width: 40, height: 10 }, FloatingPanelKind::Help, UiStyle::Outline);
        assert_eq!(clamped.width, 40, "the poster clamps to the viewport width");
        assert_eq!(clamped.height, 10, "the poster clamps to the viewport height");
        assert!(clamped.left + clamped.width <= 40);
        assert!(clamped.top + clamped.height <= 10);

        let short =
            floating_panel_layout(ShellViewport { width: 120, height: 16 }, FloatingPanelKind::Help, UiStyle::Solid);
        assert_eq!(short.height, 13, "the body floor raises the poster when space allows");
        assert_eq!(super::help_body_height(short.content_height), 8);
        assert_eq!(short.top, 1);
    }

    #[test]
    fn landscape_settings_keep_their_height_and_follow_the_viewport_width() {
        let wide = floating_panel_layout(
            ShellViewport { width: 120, height: 30 },
            FloatingPanelKind::Settings,
            UiStyle::Solid,
        );
        let medium =
            floating_panel_layout(ShellViewport { width: 70, height: 30 }, FloatingPanelKind::Settings, UiStyle::Solid);
        let outline = floating_panel_layout(
            ShellViewport { width: 120, height: 30 },
            FloatingPanelKind::Settings,
            UiStyle::Outline,
        );

        assert_eq!(wide.profile, FloatingLayoutProfile::Landscape);
        assert_eq!(wide.height, 22, "the Settings panel keeps its preferred height");
        assert_eq!(wide.width, 80);
        assert_eq!(wide.content_width, 80);
        assert_eq!(wide.content_height, 20);
        assert_eq!(medium.width, 66);
        assert_eq!(outline.width, 80);
        assert_eq!(outline.content_width, 78);
        assert_eq!(outline.content_height, 18);
    }

    #[test]
    fn floating_panels_clamp_to_short_and_narrow_viewports() {
        let viewport = ShellViewport { width: 20, height: 5 };
        let root = floating_panel_layout(viewport, FloatingPanelKind::Root, UiStyle::Solid);
        let settings = floating_panel_layout(viewport, FloatingPanelKind::Settings, UiStyle::Solid);

        assert_eq!(root.width, 20);
        assert_eq!(root.height, 5);
        assert_eq!(settings.width, 20);
        assert_eq!(settings.height, 5);
        assert!(root.left + root.width <= viewport.width);
        assert!(root.top + root.height <= viewport.height);
        assert!(settings.left + settings.width <= viewport.width);
        assert!(settings.top + settings.height <= viewport.height);
    }

    #[test]
    fn a_split_divides_the_content_with_a_gutter_and_the_remainder_on_the_right() {
        let breakpoint = MIN_PANE_WIDTH * 2 + PANE_GUTTER;
        assert_eq!(
            PaneColumns::resolve(breakpoint, true),
            PaneColumns::Split { left: MIN_PANE_WIDTH, right: MIN_PANE_WIDTH },
            "the exact breakpoint splits evenly"
        );
        assert_eq!(
            PaneColumns::resolve(breakpoint - 1, true),
            PaneColumns::Single { width: breakpoint - 1 },
            "one cell under the breakpoint is a single pane"
        );
        assert_eq!(PaneColumns::resolve(50, true), PaneColumns::Split { left: 24, right: 25 }, "odd width, right");
        assert_eq!(PaneColumns::resolve(51, true), PaneColumns::Split { left: 25, right: 25 }, "odd width, even");
        assert_eq!(PaneColumns::resolve(100, true), PaneColumns::Split { left: 49, right: 50 });
        let split = PaneColumns::resolve(51, true);
        assert_eq!(split.width(PaneSide::First) + split.width(PaneSide::Second) + PANE_GUTTER, 51);
    }

    #[test]
    fn a_collapsed_split_paints_one_pane_and_ignores_the_second() {
        let single = PaneColumns::resolve(40, true);
        assert_eq!(single, PaneColumns::Single { width: 40 });
        assert_eq!(single.width(PaneSide::First), 40);
        assert_eq!(single.width(PaneSide::Second), 40);
        assert_eq!(PaneColumns::resolve(40, false), PaneColumns::Single { width: 40 }, "split off stays single");
    }

    #[test]
    fn the_file_columns_follow_the_visible_side_regions() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        let content = 120 - crate::config::SIDEBAR_WIDTH_DEFAULT - crate::config::PREVIEW_WIDTH_DEFAULT;
        assert_eq!(layout.file_columns(viewport, true), PaneColumns::resolve(content, true));
    }

    #[test]
    fn the_file_area_stays_visible_at_narrow_widths() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 20, height: 8 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        assert!(!layout.shows_sidebar());
        assert!(!layout.shows_preview());
    }

    #[test]
    fn the_sidebar_appears_at_its_breakpoint() {
        let narrow = ShellLayout::calculate(
            ShellViewport { width: 59, height: 24 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        let visible = ShellLayout::calculate(
            ShellViewport { width: 60, height: 24 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        assert!(!narrow.shows_sidebar());
        assert!(visible.shows_sidebar());
    }

    #[test]
    fn a_disabled_sidebar_hides_even_on_a_wide_viewport() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            false,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        assert!(!layout.shows_sidebar(), "the enabled flag gates the breakpoint");
        assert_eq!(
            layout.file_columns(viewport, false).width(PaneSide::First),
            viewport.width,
            "the file area takes the whole width"
        );
    }

    #[test]
    fn a_closed_preview_stays_hidden_at_wide_widths() {
        let layout = ShellLayout::calculate(
            ShellViewport { width: 120, height: 24 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        assert!(!layout.shows_preview(), "the preview starts closed");
    }

    #[test]
    fn the_preview_appears_at_its_breakpoint() {
        let narrow = ShellLayout::calculate(
            ShellViewport { width: 99, height: 24 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        let visible = ShellLayout::calculate(
            ShellViewport { width: 100, height: 24 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        assert!(!narrow.shows_preview());
        assert!(visible.shows_preview());
    }

    fn drawer_height_at(height: u16) -> u16 {
        ShellLayout::calculate(
            ShellViewport { width: 80, height },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        )
        .terminal_height()
    }

    #[test]
    fn the_terminal_drawer_uses_the_configured_height() {
        assert_eq!(drawer_height_at(24), crate::config::TERMINAL_HEIGHT_DEFAULT);
        assert_eq!(drawer_height_at(100), crate::config::TERMINAL_HEIGHT_DEFAULT);
    }

    #[test]
    fn a_short_viewport_clamps_the_terminal_drawer() {
        assert_eq!(drawer_height_at(5), 2, "five rows keep three for the workspace");
        assert_eq!(drawer_height_at(4), 1);
        assert_eq!(drawer_height_at(1), 1);
        let tall = ShellLayout::calculate(
            ShellViewport { width: 80, height: 40 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            30,
        );
        assert_eq!(tall.terminal_height(), 30, "a configured height under the clamp is kept");
        let short = ShellLayout::calculate(
            ShellViewport { width: 80, height: 10 },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            30,
        );
        assert_eq!(short.terminal_height(), 7);
    }

    #[test]
    fn sidebar_content_subtracts_the_header_and_outline_border() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        let (width, height) = layout.sidebar_content_size(
            viewport,
            TerminalSpace::Closed,
            UiStyle::Solid,
            crate::config::SidebarTitle::Tfm,
        );
        assert_eq!(width, 24);
        assert_eq!(height, 24 - 1 - 5, "the notice row and the five-row title block");

        let (outline_width, outline_height) = layout.sidebar_content_size(
            viewport,
            TerminalSpace::Closed,
            UiStyle::Outline,
            crate::config::SidebarTitle::Tfm,
        );
        assert_eq!(outline_width, 22);
        assert_eq!(outline_height, height - 2);

        let (_, files_height) = layout.sidebar_content_size(
            viewport,
            TerminalSpace::Closed,
            UiStyle::Solid,
            crate::config::SidebarTitle::Files,
        );
        assert_eq!(files_height, height + 1, "the Files title drops the tagline row");
        let (_, none_height) = layout.sidebar_content_size(
            viewport,
            TerminalSpace::Closed,
            UiStyle::Solid,
            crate::config::SidebarTitle::None,
        );
        assert_eq!(none_height, height + 5, "the None title drops the whole block");

        let (_, with_terminal) = layout.sidebar_content_size(
            viewport,
            TerminalSpace::WorkspaceDrawer,
            UiStyle::Solid,
            crate::config::SidebarTitle::Tfm,
        );
        assert_eq!(with_terminal, height - layout.terminal_height());
        let (_, inside_file_view) = layout.sidebar_content_size(
            viewport,
            TerminalSpace::InsideFileView,
            UiStyle::Solid,
            crate::config::SidebarTitle::Tfm,
        );
        assert_eq!(inside_file_view, height, "an inside drawer leaves the sidebar every row");
    }

    #[test]
    fn file_content_subtracts_regions_bars_and_chrome() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        let (width, height) = layout.file_content_size(viewport, false, UiStyle::Solid, 0, 0);
        assert_eq!(width, 120 - 24 - 40 - 2);
        assert_eq!(height, 24 - 1 - 1);

        let (outline_width, outline_height) = layout.file_content_size(viewport, false, UiStyle::Outline, 0, 0);
        assert_eq!(outline_width, width - 2);
        assert_eq!(outline_height, height - 2);

        let (_, with_terminal) = layout.file_content_size(viewport, true, UiStyle::Solid, 0, 0);
        assert_eq!(with_terminal, height - layout.terminal_height());
    }

    #[test]
    fn preview_content_subtracts_chrome_header_and_a_workspace_drawer() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        let (width, height) = layout.preview_content_size(viewport, TerminalSpace::Closed, UiStyle::Solid, 2, 1);
        assert_eq!(width, 40 - 2, "the pane padding");
        assert_eq!(height, 24 - 1 - 2, "the notice row and the header");

        let (outline_width, outline_height) =
            layout.preview_content_size(viewport, TerminalSpace::Closed, UiStyle::Outline, 2, 1);
        assert_eq!(outline_width, width - 2, "the Outline border");
        assert_eq!(outline_height, height - 2);

        let (_, with_terminal) =
            layout.preview_content_size(viewport, TerminalSpace::WorkspaceDrawer, UiStyle::Solid, 2, 1);
        assert_eq!(with_terminal, height - layout.terminal_height());

        let (_, inside) = layout.preview_content_size(viewport, TerminalSpace::InsideFileView, UiStyle::Solid, 2, 1);
        assert_eq!(inside, height, "an inside drawer takes no preview rows");

        let (_, bare) = layout.preview_content_size(viewport, TerminalSpace::Closed, UiStyle::Solid, 0, 1);
        assert_eq!(bare, height + 2, "a hidden header gives its rows to the body");
    }

    #[test]
    fn a_hidden_notice_gives_its_row_back_to_the_sidebar_and_file_body() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, 12);
        let (_, sidebar_hidden) = layout.sidebar_content_size_with_notice(
            viewport,
            TerminalSpace::Closed,
            UiStyle::Solid,
            crate::config::SidebarTitle::Tfm,
            0,
        );
        let (_, sidebar_shown) = layout.sidebar_content_size_with_notice(
            viewport,
            TerminalSpace::Closed,
            UiStyle::Solid,
            crate::config::SidebarTitle::Tfm,
            1,
        );
        assert_eq!(sidebar_hidden, sidebar_shown + 1, "only a visible notice costs a sidebar row");
        let (_, files_hidden) =
            layout.pane_content_size_with_notice(viewport, false, PaneSide::First, false, UiStyle::Solid, 0, 0, 0);
        let (_, files_shown) =
            layout.pane_content_size_with_notice(viewport, false, PaneSide::First, false, UiStyle::Solid, 0, 0, 1);
        assert_eq!(files_hidden, files_shown + 1, "only a visible notice costs a file row");
    }

    #[test]
    fn the_tab_strip_takes_one_row_from_the_file_body_and_pushes_the_bar_down() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, crate::config::TERMINAL_HEIGHT_DEFAULT);
        let without = layout.file_content_size(viewport, false, UiStyle::Solid, 0, 0);
        let with = layout.file_content_size(viewport, false, UiStyle::Solid, 0, 1);
        assert_eq!(with.1.saturating_add(1), without.1, "one strip row comes out of the body");

        let (_, bar_y, _) = file_bar_geometry(viewport, layout, UiStyle::Solid, false, 0);
        let (_, strip_y, _) = file_bar_geometry(viewport, layout, UiStyle::Solid, false, 1);
        assert_eq!(strip_y, bar_y.saturating_add(1), "the bar follows the strip down");
    }

    #[test]
    fn file_content_subtracts_the_status_row() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        let without = layout.file_content_size(viewport, false, UiStyle::Solid, 0, 0);
        let without = without.1;
        let with_status = layout.file_content_size(viewport, false, UiStyle::Solid, 1, 0);
        assert_eq!(with_status.1 + 1, without);
    }

    #[test]
    fn a_split_gives_each_pane_its_own_status_width() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        let content = 120 - crate::config::SIDEBAR_WIDTH_DEFAULT;
        let left = layout.pane_status_content_width(viewport, true, PaneSide::First, UiStyle::Solid, 1);
        let right = layout.pane_status_content_width(viewport, true, PaneSide::Second, UiStyle::Solid, 1);
        assert_eq!(left, (content - PANE_GUTTER) / 2 - 2);
        assert_eq!(right, content - PANE_GUTTER - (content - PANE_GUTTER) / 2 - 2);
        assert!(left < layout.status_content_width(viewport, UiStyle::Solid, 1), "the split is narrower");
    }

    #[test]
    fn status_content_width_never_includes_padding_or_chrome() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        assert_eq!(layout.status_content_width(viewport, UiStyle::Solid, 1), 120 - 24 - 40 - 2);
        assert_eq!(layout.status_content_width(viewport, UiStyle::Solid, 4), 120 - 24 - 40 - 8);
        assert_eq!(layout.status_content_width(viewport, UiStyle::Outline, 0), 120 - 24 - 40 - 2);
    }

    #[test]
    fn file_content_stays_safe_at_tiny_sizes() {
        let viewport = ShellViewport { width: 10, height: 3 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );

        let (width, height) = layout.file_content_size(viewport, true, UiStyle::Outline, 0, 0);
        assert_eq!(width, 10 - 4);
        assert_eq!(height, 0);
    }

    use super::{TopBarLayout, file_bar_geometry, sort_popup_position, top_bar_layout};

    fn span(layout: &TopBarLayout, widths: &[u16]) -> u16 {
        layout.crumb_span(widths)
    }

    #[test]
    fn wide_mode_keeps_every_crumb_with_an_icon_only_sort() {
        let widths = [4, 4, 7];
        let layout = top_bar_layout(80, &widths);
        assert_eq!(layout.visible, vec![0, 1, 2]);
        assert!(!layout.ellipsis.is_present());
        assert_eq!(layout.current_width, 7);
        assert!(6 + super::TOOLS_BLOCK + span(&layout, &widths) <= 80);
    }

    #[test]
    fn the_sort_control_is_icon_only_at_every_width() {
        // The sort budget is the two-cell icon slot at every bar width; a
        // labeled control would steal five more cells from the crumbs.
        for bar_width in [12u16, 20, 34, 80, 400] {
            let layout = top_bar_layout(bar_width, &[4, 7]);
            let total = 6 + super::TOOLS_BLOCK + span(&layout, &[4, 7]);
            assert!(total <= bar_width, "bar {bar_width} overflowed to {total}");
        }
        let narrow = top_bar_layout(30, &[4, 7]);
        assert_eq!(narrow.visible, vec![0, 1], "the icon-only budget keeps both crumbs at width 30");
        assert!(!narrow.ellipsis.is_present());
    }

    #[test]
    fn the_current_crumb_survives_overflow() {
        let widths = [4, 4, 4, 4, 9];
        let layout = top_bar_layout(24, &widths);
        assert!(layout.visible.contains(&4), "the current crumb stays visible");
        assert!(6 + super::TOOLS_BLOCK + span(&layout, &widths) <= 24);
    }

    #[test]
    fn middle_omission_produces_one_leading_ellipsis() {
        let widths = [4, 4, 4, 4, 4, 4];
        let layout = top_bar_layout(34, &widths);
        assert!(layout.ellipsis.is_present());
        assert!(layout.visible.contains(&0), "the base crumb is kept");
        assert!(layout.visible.contains(&5), "the current crumb is kept");
        assert!(layout.visible.len() < widths.len(), "some middle crumbs are omitted");
        assert!(6 + super::TOOLS_BLOCK + span(&layout, &widths) <= 34);
    }

    #[test]
    fn an_overlong_current_crumb_is_truncated() {
        let widths = [4, 40];
        let layout = top_bar_layout(24, &widths);
        assert_eq!(layout.visible, vec![1]);
        assert!(!layout.ellipsis.is_present());
        assert!(layout.current_width < 40);
        assert!(layout.current_width > 0);
        assert!(6 + super::TOOLS_BLOCK + span(&layout, &widths) <= 24);
    }

    #[test]
    fn computed_widths_never_exceed_the_available_bar_width() {
        for bar_width in [0u16, 1, 6, 7, 8, 12, 20, 34, 60, 120, 400] {
            for widths in [vec![4u16], vec![4, 4, 4, 4, 4], vec![4, 40], vec![20, 20, 20, 20]] {
                let layout = top_bar_layout(bar_width, &widths);
                let total = 6 + super::TOOLS_BLOCK + span(&layout, &widths);
                assert!(total <= bar_width.max(6 + super::TOOLS_BLOCK), "bar {bar_width} widths {widths:?}");
                if bar_width >= 6 + super::TOOLS_BLOCK {
                    assert!(total <= bar_width, "bar {bar_width} widths {widths:?} overflowed to {total}");
                }
            }
        }
    }

    #[test]
    fn a_single_crumb_needs_no_separator_or_ellipsis() {
        let widths = [6];
        let layout = top_bar_layout(60, &widths);
        assert_eq!(layout.visible, vec![0]);
        assert!(!layout.ellipsis.is_present());
        assert_eq!(span(&layout, &widths), 6);
    }

    #[test]
    fn the_sort_popup_anchors_below_and_clamps_to_the_viewport() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, crate::config::TERMINAL_HEIGHT_DEFAULT);
        let (left, top) = sort_popup_position(viewport, layout, UiStyle::Solid, false, 0, 2, 0, 14, 4);
        assert_eq!(top, 1, "the popup sits below the one-row bar");
        assert!(left + 14 <= 120);

        // Four mode rows fit below the bar even in a short viewport; a
        // viewport shorter than that clamps the popup to the top edge.
        let short = ShellViewport { width: 120, height: 5 };
        let (_, top_below) = sort_popup_position(short, layout, UiStyle::Solid, false, 0, 2, 0, 14, 4);
        assert_eq!(top_below, 1, "the four-row popup still fits below the bar");
        let tiny = ShellViewport { width: 120, height: 4 };
        let (_, top_clamped) = sort_popup_position(tiny, layout, UiStyle::Solid, false, 0, 2, 0, 14, 4);
        assert!(top_clamped + 4 <= 4, "the popup clamps into a tiny viewport");

        let narrow = ShellViewport { width: 30, height: 24 };
        let narrow_layout = ShellLayout::calculate(narrow, true, 24, false, 40, crate::config::TERMINAL_HEIGHT_DEFAULT);
        let (left_narrow, _) = sort_popup_position(narrow, narrow_layout, UiStyle::Solid, false, 0, 2, 0, 14, 4);
        assert!(left_narrow + 14 <= 30, "the popup shifts left to stay inside");
    }

    #[test]
    fn a_top_status_bar_pushes_the_bar_and_popup_down() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, crate::config::TERMINAL_HEIGHT_DEFAULT);

        let (_, bar_y, _) = file_bar_geometry(viewport, layout, UiStyle::Solid, false, 1);
        assert_eq!(bar_y, 1, "the top status bar sits above the directory bar");

        let (_, top) = sort_popup_position(viewport, layout, UiStyle::Solid, false, 1, 2, 0, 14, 4);
        assert_eq!(top, 2, "the popup follows the directory bar down");
    }

    #[test]
    fn the_sort_popup_follows_its_control_left_of_an_open_search_box() {
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, crate::config::TERMINAL_HEIGHT_DEFAULT);
        // A narrow popup keeps the viewport clamp out of the way so the
        // anchor itself is measured.
        let (closed, _) = sort_popup_position(viewport, layout, UiStyle::Solid, false, 0, 2, 0, 4, 4);
        let (open, _) = sort_popup_position(viewport, layout, UiStyle::Solid, false, 0, 2, 16, 4, 4);

        // The box owns the right edge, so the sort control (and its popup)
        // move left by exactly the box width.
        assert_eq!(closed.saturating_sub(open), 16, "the anchor follows the control");
        assert!(open + 4 <= 120, "the popup still fits the viewport");
    }
}
