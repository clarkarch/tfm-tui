//! `OpenTUI` widgets for the app shell.

mod build;
mod focus;
mod pointer;
mod resize;
mod status;

use build::{build_files, build_sidebar, terminal_close_background, terminal_close_highlight};
pub(crate) use focus::ShellFocusAdapter;
pub(crate) use status::StatusMotion;

use super::layout::ShellLayout;
use super::preview_view::PreviewView;
use super::runtime::RuntimeEvent;
use super::sidebar_title::SidebarTitleView;
use super::state::{FocusTarget, ShellEvent, ShellNotice, WorkspaceRegion};
use super::status::StatusTone;
use super::tab_strip_view::TAB_STRIP_PAD_X;
use crate::config::status_bar::{BarPosition, StatusBarSettings};
use crate::config::{SidebarTitle, TransparentBg, UiStyle};
use crate::icons::IconSettings;
use crate::icons::catalog::CLOSE_ROLE;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::launch::Target;
use crate::panes::layout::PaneSide;
use crate::theme::{Color, ResolvedTheme};
use opentui::native::EmbeddedTerminalOptions;
use opentui::prelude::{
    Align, Alignment, App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Justify, Length, MousePointer,
    ScrollBox, Sides, TerminalView, Text, Theme, View, Widget, WrapMode,
};
use std::cell::Cell;
use std::rc::Rc;

/// The empty-state icon slot: the size the centered placeholder paints.
const MESSAGE_ICON_SLOT: IconSlotSize = IconSlotSize::new(16, 8);
/// The terminal header close-button slot.
const TERMINAL_CLOSE_SLOT: IconSlotSize = IconSlotSize::new(2, 1);

/// The widgets mounted in the places sidebar.
struct SidebarWidgets {
    root: View,
    header: View,
    body: View,
    title: SidebarTitleView,
}

/// The widgets mounted in one file pane.
struct FileWidgets {
    root: View,
    /// This pane's slot side, shared with its pointer closures.
    ///
    /// The widgets travel between slots on a split close, so the closures read
    /// the cell at event time instead of the side captured at build time.
    side: Rc<Cell<PaneSide>>,
    tab_strip: View,
    directory_bar: View,
    body: View,
    /// The border-only rubber-band marquee, painted over the rows.
    band: View,
    title: Text,
    message: MessageWidgets,
    grid: Option<ScrollBox>,
    list: Option<ScrollBox>,
    status: View,
    status_text: Text,
    /// The one-item entrance over the status text.
    status_animation: Rc<std::cell::RefCell<status::StatusEntrance>>,
    /// The current status text tone for this pane.
    status_tone: StatusTone,
}

/// One centered file-area state.
pub(crate) struct FileMessage<'a> {
    /// The semantic icon role in the slot above the caption.
    pub role: &'static str,
    /// The main muted line.
    pub caption: &'a str,
    /// The optional faint second line.
    pub detail: Option<&'a str>,
    /// Whether the caption uses the danger color.
    pub danger: bool,
}

/// The framework inputs for one centered state repaint.
pub(crate) struct FileMessagePaint<'a> {
    /// The shared icon engine.
    pub icon_runtime: &'a mut IconRuntime,
    /// The icon presentation settings.
    pub icons: IconSettings,
    /// The published theme.
    pub resolved: &'a ResolvedTheme,
    /// The surface the icon flattens onto.
    pub resting_base: Color,
}

/// The mounted centered state and its last icon presentation.
struct MessageWidgets {
    root: View,
    icon: IconView,
    caption: Text,
    detail: Text,
    mounted: Option<MessageMounted>,
}

/// What the state icon slot was last presented with.
struct MessageMounted {
    role: &'static str,
    tint: Color,
    flatten: Color,
    generation: u64,
}

/// The mounted widgets that make up the app shell.
pub(crate) struct ShellView {
    root: View,
    /// The full-screen post-processing layer under the shell content.
    post_layer: View,
    notice: View,
    notice_text: Text,
    workspace: View,
    sidebar: SidebarWidgets,
    /// One mounted file area per pane.
    files: [FileWidgets; 2],
    /// The one-cell separator that takes the split gutter.
    divider: View,
    preview: PreviewView,
    terminal: View,
    terminal_header: View,
    terminal_title: Text,
    terminal_close: View,
    terminal_close_icon: IconView,
    terminal_view: TerminalView,
    /// Whether the drawer is mounted inside the file-area column.
    terminal_inside: bool,
    /// The workspace content opacity last published by the scrim.
    content_opacity: f32,
    /// The pane whose file column carries the drawer.
    terminal_side: PaneSide,
    theme: Theme,
    resolved: ResolvedTheme,
    ui_style: UiStyle,
    transparent_bg: TransparentBg,
    status: StatusBarSettings,
    status_text_color: OpenColor,
    status_muted_color: OpenColor,
    focus_adapter: ShellFocusAdapter,
    ghost: super::drag_ghost::DragGhost,
    resize: resize::ResizeHandles,
    /// The live layout inputs, so style changes move the resize handles too.
    last_layout: Cell<Option<(ShellLayout, crate::shell::layout::ShellViewport, bool)>>,
}

impl ShellView {
    /// One pane's mounted widgets.
    #[allow(clippy::indexing_slicing, reason = "PaneSide has exactly two variants")]
    fn file_area(&self, side: PaneSide) -> &FileWidgets {
        &self.files[side.index()]
    }

    /// One pane's mounted widgets, mutably.
    #[allow(clippy::indexing_slicing, reason = "PaneSide has exactly two variants")]
    fn file_area_mut(&mut self, side: PaneSide) -> &mut FileWidgets {
        &mut self.files[side.index()]
    }

    /// Build the shell widget tree and attach it to the app root.
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "one constructor mounts every shell region in order"
    )]
    pub(crate) fn new(
        app: &App,
        target: &Target,
        proxy: &AppProxy,
        ui_style: UiStyle,
        transparent_bg: TransparentBg,
        resolved: ResolvedTheme,
        status: StatusBarSettings,
        terminal: &crate::config::TerminalSettings,
    ) -> Self {
        let theme = app.theme();
        let root = app.root();
        root.clear();
        root.column().bg(theme.background);

        // The post-processing layer sits first so its backing only shows
        // through transparent cells, while its filter still covers every
        // widget painted over its full-screen area after it.
        let post_layer = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .fill(false)
            .visible(false);

        let notice_text = Text::new(app, "").fg(theme.warning).truncate(true).selectable(false);
        let notice =
            View::new(app).row().height(1).bg(theme.background).padding_x(1).visible(false).child(&notice_text);

        let sidebar = build_sidebar(app, &theme, &resolved);
        let files = [
            build_files(app, target, &theme, &resolved, proxy, PaneSide::First),
            build_files(app, target, &theme, &resolved, proxy, PaneSide::Second),
        ];

        let preview = PreviewView::new(app, theme, resolved);

        // The split gutter is one real column, not blank canvas: the divider
        // takes it so the two panes read as separate surfaces in every style.
        let divider = View::new(app).width(0).bg(theme.border).visible(false);

        let workspace = View::new(app)
            .row()
            .grow(1.0)
            .bg(theme.background)
            .child(&sidebar.root)
            .child(&files[0].root)
            .child(&divider)
            .child(&files[1].root)
            .child(preview.root());

        let terminal_title = Text::new(app, "Terminal").fg(theme.muted).selectable(false).grow(1.0);
        let mut terminal_close_icon = IconView::new(app, TERMINAL_CLOSE_SLOT.width(), TERMINAL_CLOSE_SLOT.height());
        terminal_close_icon.exempt_from_dim();
        let terminal_close = View::new(app)
            .row()
            .width(TERMINAL_CLOSE_SLOT.width())
            .height(TERMINAL_CLOSE_SLOT.height())
            .justify(Justify::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(terminal_close_icon.slot());
        let close_proxy = proxy.clone();
        terminal_close.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = close_proxy.send(RuntimeEvent::State(ShellEvent::CloseTerminal));
        });
        // The tint underlay for the close slot. It sits below the close button,
        // which has no fill of its own, so the X highlights with the row.
        let terminal_tint = View::new(app)
            .absolute()
            .position(Edge::Right, 0u32)
            .position(Edge::Top, 0u32)
            .size(TERMINAL_CLOSE_SLOT.width(), 1u32)
            .bg(OpenColor::TRANSPARENT);
        let terminal_header =
            View::new(app).row().height(1).child(&terminal_title).child(&terminal_tint).child(&terminal_close);
        let terminal_inside = terminal.inside_file_view();
        let options = EmbeddedTerminalOptions {
            max_scrollback: terminal.scrollback_bytes(),
            ..EmbeddedTerminalOptions::default()
        };
        let terminal_view = TerminalView::with_options(app, options).grow(1.0);
        let terminal = View::new(app)
            .column()
            .height(8)
            .min_height(1)
            .bg(theme.surface)
            .padding_x(1)
            .visible(false)
            .child(&terminal_header)
            .child(&terminal_view);

        let ghost = super::drag_ghost::DragGhost::new(app, &theme);
        let resize = resize::ResizeHandles::new(app, proxy, &terminal_tint);
        resize.attach_workspace(&workspace);

        root.add(&post_layer);
        root.add(&notice);
        root.add(&workspace);
        if terminal_inside {
            files[0].root.add(&terminal);
        } else {
            root.add(&terminal);
        }
        resize.attach_root(&root);
        root.add(ghost.widget());

        pointer::attach_click_handlers(&sidebar.root, [&files[0], &files[1]], preview.root(), &terminal, proxy);

        let mut view = Self {
            root,
            post_layer,
            notice,
            notice_text,
            workspace,
            sidebar,
            files,
            divider,
            preview,
            terminal,
            terminal_header,
            terminal_title,
            terminal_close,
            terminal_close_icon,
            terminal_view,
            terminal_inside,
            content_opacity: 1.0,
            terminal_side: PaneSide::First,
            theme,
            resolved,
            ui_style,
            transparent_bg,
            status,
            status_text_color: theme.foreground,
            status_muted_color: theme.muted,
            focus_adapter: ShellFocusAdapter::new(),
            ghost,
            resize,
            last_layout: Cell::new(None),
        };
        view.apply_ui_style(ui_style);
        let file_surface = if transparent_bg == TransparentBg::Force {
            OpenColor::TRANSPARENT
        } else {
            match ui_style {
                UiStyle::Solid => theme.background,
                UiStyle::Outline => OpenColor::TRANSPARENT,
            }
        };
        view.apply_status(status, file_surface);
        view
    }

    /// Apply the current `OpenTUI` theme to every mounted shell widget.
    pub(crate) fn apply_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.root.bg(theme.background);
        self.notice.bg(theme.background);
        self.workspace.bg(theme.background);

        self.sidebar.title.apply_theme(&self.resolved);
        self.notice_text.fg(theme.warning);
        for files in &self.files {
            files.title.fg(theme.muted);
            files.band.border_color(super::theme_adapter::to_open_color(self.resolved.accent));
            files.message.caption.fg(theme.muted);
            files.message.detail.fg(theme.muted);
        }
        self.ghost.apply_theme(&theme);
        self.resize.apply_theme(&self.resolved);
        self.preview.set_resolved_theme(self.resolved);
        self.preview.apply_theme(theme);
        self.terminal_title.fg(theme.muted);
        self.apply_status_style();
        self.apply_surface_style();
    }

    /// Apply the live interface style to every workspace surface.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        self.apply_surface_style();
        if let Some((layout, viewport, split)) = self.last_layout.get() {
            self.apply_resize_layout(layout, viewport, split);
        }
    }

    /// Apply the live background mode to every workspace surface.
    ///
    /// The caller republishes the theme alongside this so the root,
    /// workspace, and notice rows follow the mode-aware canvas base.
    pub(crate) fn apply_transparent_bg(&mut self, transparent_bg: TransparentBg) {
        self.transparent_bg = transparent_bg;
        self.apply_surface_style();
    }

    /// Fade the workspace content for the `dim` scrim style.
    ///
    /// The floating menu and every dialog are siblings of the workspace on the
    /// app root, so fading the root would fade the modal too. The embedded
    /// terminal follows the workspace when it sits in the file column, and is
    /// faded directly only when it is mounted at the root, so it never dims
    /// twice. The drag ghost stays exempt as a transient interaction overlay.
    pub(crate) fn set_content_opacity(&mut self, opacity: f32) {
        self.content_opacity = opacity;
        self.workspace.opacity(opacity);
        self.notice.opacity(opacity);
        self.terminal.opacity(if self.terminal_inside { 1.0 } else { opacity });
    }

    fn apply_surface_style(&mut self) {
        // Force clears every chrome rest fill in both styles; borders stay
        // as the style dictates. Floating panels keep their own treatment.
        let force = self.transparent_bg == TransparentBg::Force;
        let chrome = if force {
            OpenColor::TRANSPARENT
        } else {
            match self.ui_style {
                UiStyle::Solid => self.theme.surface,
                UiStyle::Outline => OpenColor::TRANSPARENT,
            }
        };
        let file_surface = if force {
            OpenColor::TRANSPARENT
        } else {
            match self.ui_style {
                UiStyle::Solid => self.theme.background,
                UiStyle::Outline => OpenColor::TRANSPARENT,
            }
        };
        let border_sides = match self.ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        };

        self.sidebar
            .root
            .bg(chrome)
            .border_color(self.theme.border)
            .border(BorderStyle::Rounded)
            .border_sides(border_sides);
        self.sidebar.header.bg(chrome);
        self.sidebar.body.bg(chrome);
        for files in &self.files {
            files
                .root
                .bg(file_surface)
                .border_color(self.theme.border)
                .border(BorderStyle::Rounded)
                .border_sides(border_sides);
            files.directory_bar.bg(file_surface);
            files.body.bg(file_surface);
        }
        self.apply_status_style();
        self.divider.bg(self.theme.border);
        self.preview.apply_surface(chrome, self.theme.border, border_sides);
        self.terminal
            .bg(chrome)
            .border_color(self.theme.border)
            .border(BorderStyle::Rounded)
            .border_sides(border_sides);
        self.terminal_header.bg(chrome);
        // Transparent, so the header tint shows under the close glyph.
        self.terminal_close.bg(OpenColor::TRANSPARENT);
    }

    /// Paint the sidebar title mode with the published palette.
    pub(crate) fn show_sidebar_title(&mut self, mode: SidebarTitle) {
        self.sidebar.title.show(mode, &self.resolved);
    }

    /// Apply responsive region sizes and visibility.
    pub(crate) fn apply_layout(&self, layout: ShellLayout, viewport: crate::shell::layout::ShellViewport, split: bool) {
        self.sidebar.root.visible(layout.shows_sidebar()).width(layout.sidebar_width());
        self.preview.root().visible(layout.shows_preview()).width(layout.preview_width());
        self.terminal.height(layout.terminal_height());
        let columns = layout.file_columns(viewport, split);
        // The resolved columns are the real split: a requested split that no
        // longer fits collapses to one pane and must not reserve a gutter.
        let split_columns = matches!(columns, super::layout::PaneColumns::Split { .. });
        for (index, files) in self.files.iter().enumerate() {
            let side = if index == 0 { PaneSide::First } else { PaneSide::Second };
            let visible = side == PaneSide::First || split;
            // The divider owns the gutter cell between the panes, so neither
            // pane carries a margin and the reserved cell is never doubled.
            // An explicit width must not also grow: the free cell left by the
            // divider would be handed to the left pane and unbalance the split.
            files
                .root
                .visible(visible)
                .grow(if split { 0.0 } else { 1.0 })
                .width(columns.width(side))
                .margin_edge(Edge::Right, 0);
        }
        self.divider.visible(split_columns).width(if split_columns { super::layout::PANE_GUTTER } else { 0 });
        self.apply_resize_layout(layout, viewport, split);
    }

    /// The pane whose file column carries the terminal drawer.
    pub(crate) fn terminal_side(&self) -> PaneSide {
        self.terminal_side
    }

    /// Which file area currently holds native focus, for a mounted test.
    #[cfg(test)]
    pub(crate) fn focused_file_side(&self) -> Option<PaneSide> {
        [PaneSide::First, PaneSide::Second].into_iter().find(|side| self.file_area(*side).root.is_focused())
    }

    /// One handle's painted rectangle, for a mounted test.
    #[cfg(test)]
    pub(crate) fn resize_handle_rect(&self, edge: crate::shell::resize::ResizeEdge) -> opentui::prelude::Rect {
        self.resize.handle(edge).rect()
    }

    /// The terminal drawer's effective opacity, for a mounted test.
    #[cfg(test)]
    pub(crate) fn terminal_opacity_tested(&self) -> f32 {
        if self.terminal_inside { 1.0 } else { self.content_opacity }
    }

    /// The terminal close button's painted rectangle, for a mounted test.
    #[cfg(test)]
    pub(crate) fn terminal_close_rect(&self) -> opentui::prelude::Rect {
        self.terminal_close.rect()
    }

    /// Show or hide the terminal drawer.
    pub(crate) fn set_terminal_visible(&self, visible: bool) {
        self.terminal.visible(visible);
    }

    /// Move the mounted drawer between the file column and the workspace row.
    ///
    /// A reparent keeps the same widget, so the live terminal session and its
    /// PTY survive the change.
    pub(crate) fn set_terminal_placement(&mut self, inside_file_view: bool) {
        if self.terminal_inside == inside_file_view {
            return;
        }
        self.terminal_inside = inside_file_view;
        self.terminal.opacity(if inside_file_view { 1.0 } else { self.content_opacity });
        self.apply_status_order(self.status.position());
        if !inside_file_view {
            // After the post layer, notice, and workspace; before the drag ghost.
            self.root.insert(3, &self.terminal);
        }
    }

    /// The post-processing layer widget, for its filter owner.
    pub(crate) fn post_layer_widget(&self) -> View {
        self.post_layer.clone()
    }

    /// Show or hide the unfilled post-processing layer.
    ///
    /// The layer's filter paints transparent cells with its backing tint
    /// directly, so no view fill blends the tint with the terminal backdrop.
    pub(crate) fn set_post_layer(&self, active: bool) {
        self.post_layer.visible(active).fill(false);
    }

    /// Present the terminal header's semantic close icon.
    pub(crate) fn sync_terminal_close(&mut self, icons: &mut IconRuntime, settings: IconSettings) {
        // A flattened raster ignores the fill's alpha, so the highlight is an
        // opaque tint over the resting fill instead of a transparent one.
        let background = if self.resize.terminal_tinted() {
            terminal_close_highlight(
                self.transparent_bg,
                self.ui_style,
                self.resolved.surface_raised,
                self.resolved.accent,
            )
        } else {
            terminal_close_background(self.transparent_bg, self.ui_style, self.resolved.surface_raised)
        };
        let _ = icons.present_semantic(
            &mut self.terminal_close_icon,
            IconSemanticRequest::new(
                CLOSE_ROLE,
                TERMINAL_CLOSE_SLOT,
                settings,
                self.resolved.text_muted,
                background,
                false,
            ),
        );
    }

    /// The mounted terminal widget, for the runtime's terminal adapter.
    pub(crate) fn terminal_view(&self) -> TerminalView {
        self.terminal_view.clone()
    }

    /// Replace the drawer header text.
    pub(crate) fn set_terminal_title(&self, title: &str) {
        self.terminal_title.set_text(title.to_owned());
    }

    /// Swap the two mounted file areas.
    ///
    /// Each pane's widgets travel with its runtime, and the workspace row is
    /// reordered so the left-to-right paint order still follows the sides.
    pub(crate) fn swap_file_areas(&mut self) {
        self.files.swap(0, 1);
        // The mounted widgets travelled with their pane, so their shared side
        // cells follow the slot they now paint in.
        self.files[0].side.set(PaneSide::First);
        self.files[1].side.set(PaneSide::Second);
        self.terminal_side = self.terminal_side.other();
        self.reorder_workspace();
        self.apply_status_order(self.status.position());
    }

    /// Re-add the workspace children in side order.
    fn reorder_workspace(&self) {
        self.workspace.clear();
        self.workspace.add(&self.sidebar.root);
        self.workspace.add(&self.files[0].root);
        self.workspace.add(&self.divider);
        self.workspace.add(&self.files[1].root);
        self.workspace.add(self.preview.root());
        self.resize.attach_workspace(&self.workspace);
    }

    /// Mount the sidebar body in place of the placeholder region.
    pub(crate) fn mount_sidebar(&mut self, scroll: &ScrollBox) {
        self.sidebar.body.clear();
        self.sidebar.body.add(scroll);
    }

    /// Mount the grid and list containers in place of the file-region placeholder.
    pub(crate) fn mount_file_area(&mut self, side: PaneSide, grid: &ScrollBox, list: &ScrollBox) {
        let files = self.file_area_mut(side);
        files.body.clear();
        files.body.add(&files.message.root);
        files.body.add(grid);
        files.body.add(list);
        // Last, so it paints over every row.
        files.body.add(&files.band);
        files.grid = Some(grid.clone());
        files.list = Some(list.clone());
    }

    /// Paint the floating drag label, or hide it for `None`.
    pub(crate) fn set_drag_ghost(&self, ghost: Option<((u16, u16), u32)>) {
        self.ghost.set(ghost, &self.root);
    }

    /// Show the rubber-band marquee, or hide it for `None`.
    ///
    /// The rectangle arrives in screen cells; it is clamped to the file body
    /// and translated into body-relative coordinates. A non-empty rectangle
    /// always paints at least one cell.
    pub(crate) fn set_band(&self, side: PaneSide, rect: Option<(u16, u16, u16, u16)>) {
        let files = self.file_area(side);
        let Some((left, top, right, bottom)) = rect else {
            files.band.visible(false);
            return;
        };
        let body = files.body.rect();
        if body.width < 1.0 || body.height < 1.0 {
            files.band.visible(false);
            return;
        }
        let body_left = super::layout::screen_cell(body.screen_x);
        let body_top = super::layout::screen_cell(body.screen_y);
        let body_right = body_left.saturating_add(super::layout::screen_cell(f64::from(body.width))).saturating_sub(1);
        let body_bottom = body_top.saturating_add(super::layout::screen_cell(f64::from(body.height))).saturating_sub(1);
        let left = left.clamp(body_left, body_right.max(body_left));
        let top = top.clamp(body_top, body_bottom.max(body_top));
        let right = right.clamp(left, body_right.max(left));
        let bottom = bottom.clamp(top, body_bottom.max(top));
        let width = right.saturating_sub(left).saturating_add(1);
        let height = bottom.saturating_sub(top).saturating_add(1);
        files
            .band
            .position(Edge::Left, u32::from(left.saturating_sub(body_left)))
            .position(Edge::Top, u32::from(top.saturating_sub(body_top)))
            .size(u32::from(width), u32::from(height))
            .visible(true);
    }

    /// Show one pane's active file view and hide the other.
    pub(crate) fn set_active_view(&self, side: PaneSide, mode: crate::browser::ViewMode) {
        let files = self.file_area(side);
        if let Some(grid) = &files.grid {
            grid.visible(mode == crate::browser::ViewMode::Grid);
        }
        if let Some(list) = &files.list {
            list.visible(mode == crate::browser::ViewMode::List);
        }
    }

    /// Show a centered state instead of the file views.
    pub(crate) fn set_file_message(
        &mut self,
        side: PaneSide,
        state: Option<FileMessage<'_>>,
        paint: &mut FileMessagePaint<'_>,
    ) {
        let files = self.file_area_mut(side);
        let Some(state) = state else {
            files.message.root.visible(false);
            files.message.mounted = None;
            return;
        };
        files.message.root.visible(true);
        if let Some(grid) = &files.grid {
            grid.visible(false);
        }
        if let Some(list) = &files.list {
            list.visible(false);
        }
        files.message.caption.set_text(state.caption.to_owned());
        let caption_color = if state.danger { paint.resolved.text_danger } else { paint.resolved.text_muted };
        files.message.caption.fg(crate::shell::theme_adapter::to_open_color(caption_color));
        files.message.detail.set_text(state.detail.unwrap_or_default().to_owned());
        files.message.detail.visible(state.detail.is_some());
        files.message.detail.fg(crate::shell::theme_adapter::to_open_color(paint.resolved.text_faint));

        let tint = caption_color;
        let flatten = paint.resting_base;
        let generation = paint.icon_runtime.generation();
        let needs_present = files.message.icon.is_pending()
            || files.message.mounted.as_ref().is_none_or(|mounted| {
                mounted.role != state.role
                    || mounted.tint != tint
                    || mounted.flatten != flatten
                    || mounted.generation != generation
            });
        if needs_present {
            let request = IconSemanticRequest::new(state.role, MESSAGE_ICON_SLOT, paint.icons, tint, flatten, false);
            if paint.icon_runtime.present_semantic(&mut files.message.icon, request).is_ok() {
                files.message.mounted = Some(MessageMounted { role: state.role, tint, flatten, generation });
            } else {
                files.message.mounted = None;
            }
        }
    }

    /// The centered-state icon presentation, for tests.
    #[cfg(test)]
    pub(crate) fn message_icon_presentation(&self, side: PaneSide) -> crate::icons::view::IconSlotPresentation {
        self.file_area(side).message.icon.presentation()
    }

    /// The mounted preview pane, for body and image changes.
    pub(crate) fn preview_mut(&mut self) -> &mut PreviewView {
        &mut self.preview
    }

    /// Mount the top-bar widgets inside the directory bar.
    pub(crate) fn mount_top_bar(&mut self, side: PaneSide, bar: &View) {
        let files = self.file_area_mut(side);
        files.directory_bar.clear();
        files.directory_bar.add(bar);
    }

    /// Mount the tab strip above the directory bar.
    pub(crate) fn mount_tab_strip(&mut self, side: PaneSide, strip: &View) {
        let files = self.file_area_mut(side);
        files.tab_strip.clear();
        files.tab_strip.add(strip);
    }

    /// Show or hide one pane's tab-strip row.
    ///
    /// The mounted strip hides its own contents; the row container is what
    /// reserves the cell, so it follows the same decision.
    pub(crate) fn set_tab_strip_visible(&self, side: PaneSide, visible: bool) {
        self.file_area(side).tab_strip.visible(visible);
    }

    /// Store the published resolved theme used for status contrast repair.
    pub(crate) fn set_resolved_theme(&mut self, resolved: ResolvedTheme) {
        self.resolved = resolved;
    }

    /// Show or clear the shell notice.
    pub(crate) fn set_notice(&mut self, notice: Option<&ShellNotice>) {
        match notice {
            Some(notice) => {
                self.notice_text.set_text(notice.message.clone());
                self.notice.visible(true);
            }
            None => {
                self.notice.visible(false);
            }
        }
        self.preview.set_notice_rows(self.notice_rows());
    }

    /// The rows the notice takes right now: one while it shows, none otherwise.
    ///
    /// The layout math subtracts a notice row, so the preview region asks for
    /// the real count to fill the workspace when the row is hidden.
    pub(crate) fn notice_rows(&self) -> u16 {
        u16::from(self.notice.is_shown())
    }

    /// Move native focus and update the focus adapter.
    ///
    /// Region focus has no color cue: the workspace reads as one surface.
    /// The adapter and native focus still drive input routing.
    pub(crate) fn set_focus(&mut self, target: FocusTarget, active: PaneSide) {
        self.focus_adapter.set(target);
        match target {
            FocusTarget::Workspace(WorkspaceRegion::Sidebar) => self.sidebar.root.focus(),
            FocusTarget::Workspace(WorkspaceRegion::Files) => self.file_area(active).root.focus(),
            FocusTarget::Workspace(WorkspaceRegion::Preview) => self.preview.root().focus(),
            FocusTarget::Terminal
            | FocusTarget::Menu
            | FocusTarget::Toolbar
            | FocusTarget::ContextMenu
            | FocusTarget::Dialog
            | FocusTarget::InlineEdit => {}
        }
    }

    /// The adapter used by global input routing.
    pub(crate) fn focus_adapter(&self) -> ShellFocusAdapter {
        self.focus_adapter.clone()
    }

    /// Mark or unmark the terminal as the live drop target.
    pub(crate) fn set_terminal_drop(&self, dropping: bool) {
        if dropping {
            self.terminal.border_color(super::theme_adapter::to_open_color(self.resolved.accent));
            self.terminal_title.fg(super::theme_adapter::to_open_color(self.resolved.accent));
        } else {
            self.terminal.border_color(self.theme.border);
            self.terminal_title.fg(self.theme.muted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ShellView;
    use crate::config::status_bar::StatusBarSettings;
    use crate::config::{SidebarTitle, TransparentBg, UiStyle};
    use crate::launch::Target;
    use crate::shell::layout::{ShellLayout, ShellViewport};
    use crate::theme::{Color, ResolvedTheme, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::Widget;
    use opentui::testing::TestApp;
    use std::path::PathBuf;

    fn build(app: &TestApp) -> ShellView {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme resolves");
        let target = Target { directory: PathBuf::from("/"), selected: None, explicit: false };
        ShellView::new(
            app,
            &target,
            &app.proxy(),
            UiStyle::Solid,
            TransparentBg::Off,
            *resolution.theme(),
            StatusBarSettings::default(),
            &crate::config::TerminalSettings::default(),
        )
    }

    fn resolved_theme() -> ResolvedTheme {
        *resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme resolves").theme()
    }

    /// The first wordmark cell inside the sidebar, and its foreground.
    fn wordmark_cell(frame: &opentui::testing::Capture) -> (u32, opentui::prelude::Color) {
        (0..24)
            .find_map(|x| frame.cell(x, 1).filter(|cell| cell.symbol == "█").map(|cell| (x, cell.fg)))
            .expect("the wordmark paints a glyph on the second block row")
    }

    fn sidebar_text(frame: &opentui::testing::Capture, row: u32) -> String {
        frame.row(row).chars().take(24).collect()
    }

    fn pointer(app: &TestApp, kind: opentui::prelude::MouseEventKind, at: (u16, u16)) {
        app.event(opentui::prelude::Event::Mouse(opentui::prelude::MouseEvent {
            kind,
            x: at.0,
            y: at.1,
            modifiers: opentui::prelude::Modifiers::NONE,
        }));
    }

    fn handle_cell(view: &ShellView, edge: crate::shell::resize::ResizeEdge) -> (u16, u16) {
        let rect = view.resize_handle_rect(edge);
        (crate::shell::layout::screen_cell(rect.screen_x), crate::shell::layout::screen_cell(rect.screen_y))
    }

    #[test]
    fn each_handle_sits_on_its_edge_shown_and_hidden() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        view.set_terminal_visible(true);
        let layout = ShellLayout::calculate(viewport, true, 24, true, 40, 12);
        view.apply_layout(layout, viewport, false);
        let _ = app.render();

        assert_eq!(handle_cell(&view, ResizeEdge::Sidebar), (23, 0));
        assert_eq!(handle_cell(&view, ResizeEdge::Preview), (80, 0));
        let terminal = handle_cell(&view, ResizeEdge::Terminal);
        assert_eq!(terminal.1, 24 - 12, "the terminal grip sits on the drawer's top row");

        let hidden = ShellLayout::calculate(viewport, false, 24, false, 40, 12);
        view.apply_layout(hidden, viewport, false);
        let _ = app.render();
        assert_eq!(handle_cell(&view, ResizeEdge::Sidebar), (0, 0), "a hidden sidebar keeps a grip at column zero");
        assert_eq!(handle_cell(&view, ResizeEdge::Preview), (119, 0), "a hidden preview grips the right edge");
    }

    #[test]
    fn a_style_change_moves_the_terminal_grip_inside_the_border() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        view.set_terminal_visible(true);
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, 12);
        view.apply_layout(layout, viewport, false);
        let _ = app.render();
        let solid = view.resize_handle_rect(ResizeEdge::Terminal);

        view.apply_ui_style(UiStyle::Outline);
        let _ = app.render();
        let outline = view.resize_handle_rect(ResizeEdge::Terminal);
        assert_eq!(
            crate::shell::layout::screen_cell(outline.screen_x),
            crate::shell::layout::screen_cell(solid.screen_x) + 1,
            "the Outline border moves the grip one cell right: {solid:?} vs {outline:?}"
        );
        assert!(
            crate::shell::layout::screen_cell(f64::from(outline.width)) + 2
                == crate::shell::layout::screen_cell(f64::from(solid.width)),
            "the grip gives back both Outline border cells: {solid:?} vs {outline:?}"
        );
    }

    #[test]
    fn the_terminal_grip_leaves_the_close_button_clickable() {
        let app = TestApp::new(120, 24);
        let view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        view.set_terminal_visible(true);
        let layout = ShellLayout::calculate(viewport, true, 24, false, 40, 12);
        view.apply_layout(layout, viewport, false);
        let _ = app.render();

        let grip = view.resize_handle_rect(crate::shell::resize::ResizeEdge::Terminal);
        let close = view.terminal_close.rect();
        let grip_right =
            crate::shell::layout::screen_cell(grip.screen_x) + crate::shell::layout::screen_cell(f64::from(grip.width));
        assert!(
            grip_right <= crate::shell::layout::screen_cell(close.screen_x),
            "the grip stops before the close slot: grip {grip:?}, close {close:?}"
        );
    }

    #[test]
    fn a_handle_asks_for_its_resize_cursor_through_the_whole_drag() {
        use crate::shell::resize::ResizeEdge;
        use opentui::prelude::{MouseButton, MouseEventKind, MousePointer};

        let app = TestApp::new(120, 24);
        let view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, true, 40, 12);
        view.apply_layout(layout, viewport, false);
        let _ = app.render();

        let (column, row) = handle_cell(&view, ResizeEdge::Sidebar);
        pointer(&app, MouseEventKind::Moved, (column, row));
        assert_eq!(app.mouse_pointer(), MousePointer::EW_RESIZE, "the sidebar edge asks for a horizontal shape");

        pointer(&app, MouseEventKind::Down(MouseButton::Left), (column, row));
        pointer(&app, MouseEventKind::Drag(MouseButton::Left), (column.saturating_add(5), row));
        assert_eq!(app.mouse_pointer(), MousePointer::EW_RESIZE, "the captured handle keeps its shape off the cell");
        pointer(&app, MouseEventKind::Up(MouseButton::Left), (column.saturating_add(5), row));
        assert_eq!(app.mouse_pointer(), MousePointer::DEFAULT, "the release re-targets hover");

        let (column, row) = handle_cell(&view, ResizeEdge::Terminal);
        pointer(&app, MouseEventKind::Moved, (column, row));
        assert_eq!(app.mouse_pointer(), MousePointer::NS_RESIZE, "the terminal edge asks for a vertical shape");
    }

    #[test]
    fn the_terminal_close_highlights_opaque_over_its_resting_fill() {
        let surface = Color::from_rgb(0x16, 0x16, 0x1e);
        let accent = Color::from_rgb(0x7a, 0xa2, 0xf7);
        assert_eq!(
            super::terminal_close_background(TransparentBg::Off, UiStyle::Solid, surface),
            surface,
            "the resting fill is the raised surface"
        );
        let highlight = super::terminal_close_highlight(TransparentBg::Off, UiStyle::Solid, surface, accent);
        assert!(highlight.is_opaque(), "a flattened glyph needs an opaque fill");
        assert_ne!(highlight, surface, "the highlight is visibly different");
        assert!(
            super::terminal_close_highlight(TransparentBg::Off, UiStyle::Outline, surface, accent).is_opaque(),
            "a transparent resting fill still highlights opaquely"
        );
    }

    #[test]
    fn the_terminal_edge_highlights_the_close_slot_too() {
        use crate::shell::resize::ResizeEdge;
        use opentui::prelude::MouseEventKind;

        let app = TestApp::new(120, 24);
        let view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        view.set_terminal_visible(true);
        view.apply_layout(ShellLayout::calculate(viewport, true, 24, false, 40, 12), viewport, false);
        let _ = app.render();

        let close = view.terminal_close.rect();
        let x = u32::from(crate::shell::layout::screen_cell(close.screen_x));
        let y = u32::from(crate::shell::layout::screen_cell(close.screen_y));
        let before = app.render().cell(x, y).map(|cell| cell.bg);

        let grip = view.resize_handle_rect(ResizeEdge::Terminal);
        let at = (crate::shell::layout::screen_cell(grip.screen_x), crate::shell::layout::screen_cell(grip.screen_y));
        pointer(&app, MouseEventKind::Moved, at);
        let after = app.render().cell(x, y).map(|cell| cell.bg);

        assert_ne!(before, after, "the close slot tints with the header edge");
    }

    #[test]
    fn the_terminal_grip_stays_reachable_when_the_drawer_is_a_workspace_sibling() {
        use crate::shell::resize::ResizeEdge;
        use opentui::prelude::{MouseEventKind, MousePointer};

        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.set_terminal_placement(false);
        view.set_terminal_visible(true);
        let viewport = ShellViewport { width: 120, height: 24 };
        view.apply_layout(ShellLayout::calculate(viewport, true, 24, false, 40, 12), viewport, false);
        let _ = app.render();

        let (column, row) = handle_cell(&view, ResizeEdge::Terminal);
        pointer(&app, MouseEventKind::Moved, (column, row));
        assert_eq!(app.mouse_pointer(), MousePointer::NS_RESIZE, "a workspace drawer's top edge is still a target");
    }

    #[test]
    fn a_mounted_tab_strip_chip_resolves() {
        use crate::panes::layout::PaneSide;
        use crate::shell::tab_strip_view::{TabStripModel, TabStripPaint, TabStripView};

        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.apply_layout(layout_for(24), ShellViewport { width: 120, height: 24 }, false);
        let mut strip = TabStripView::new(&app, &app.proxy(), PaneSide::First);
        view.mount_tab_strip(PaneSide::First, strip.widget());
        view.set_tab_strip_visible(PaneSide::First, true);
        let titles = vec!["a".to_owned(), "b".to_owned()];
        let resolved = resolved_theme();
        let mut icons = crate::icons::runtime::IconRuntime::new();
        strip.sync(
            &TabStripModel { titles: &titles, active: 0, forced: false, hovered: None, avail: 80 },
            &mut TabStripPaint {
                app: &app,
                resolved: &resolved,
                icons: crate::icons::IconSettings::default(),
                icon_runtime: &mut icons,
                background: resolved.surface_base.bumped(),
            },
        );
        let _ = app.render();
        let rect = strip.widget().rect();
        assert!(rect.width > 0.0, "the mounted strip has a width: {rect:?}");
        assert!(strip.chip_at(crate::shell::layout::screen_cell(rect.screen_x), 0).is_some());
    }

    #[test]
    fn the_tab_strip_takes_its_row_when_shown() {
        let app = TestApp::new(120, 24);
        let view = build(&app);
        view.apply_layout(layout_for(24), ShellViewport { width: 80, height: 24 }, false);
        view.files[0].tab_strip.visible(true);
        let _ = app.render();
        let rect = view.files[0].tab_strip.rect();
        assert_eq!(rect.height, 1.0, "the strip keeps its row: {rect:?}");
        assert!(rect.width > 0.0, "the strip spans the pane: {rect:?}");
    }

    #[test]
    fn a_split_mounts_two_panes_with_a_gutter_before_the_preview() {
        use crate::browser::geometry::{GridGeometry, tile_metrics};
        use crate::panes::layout::PaneSide;
        use crate::shell::layout::{MIN_PANE_WIDTH, PANE_GUTTER, screen_cell};

        let app = TestApp::new(120, 24);
        let view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        view.apply_layout(layout, viewport, true);
        let _ = app.render();

        let columns = layout.file_columns(viewport, true);
        let left = view.files[0].root.rect();
        let right = view.files[1].root.rect();
        assert_eq!(screen_cell(f64::from(left.width)), columns.width(PaneSide::First));
        assert_eq!(screen_cell(f64::from(right.width)), columns.width(PaneSide::Second));
        assert_eq!(
            screen_cell(right.screen_x),
            screen_cell(left.screen_x) + screen_cell(f64::from(left.width)) + PANE_GUTTER,
            "the gutter separates the pane rects"
        );
        let divider = view.divider.rect();
        assert!(view.divider.is_shown(), "the divider is visible in a split");
        assert_eq!(
            screen_cell(divider.screen_x),
            screen_cell(left.screen_x) + screen_cell(f64::from(left.width)),
            "the divider takes exactly the reserved gutter column"
        );
        assert_eq!(divider.width, 1.0, "the divider is one cell wide");
        assert_eq!(divider.height, view.workspace.rect().height, "the divider spans the workspace height");
        assert_eq!(
            screen_cell(view.preview.root().rect().screen_x),
            screen_cell(right.screen_x) + screen_cell(f64::from(right.width)),
            "the preview starts after the right pane"
        );

        for side in [PaneSide::First, PaneSide::Second] {
            let (width, height) = layout.pane_content_size(viewport, true, side, false, UiStyle::Solid, 0, 0);
            assert!(width >= MIN_PANE_WIDTH - 2, "each pane keeps its minimum body width");
            let metrics = tile_metrics(crate::browser::geometry::BrowserLayout::default(), 0);
            let columns =
                GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), 1).columns();
            assert!(columns * metrics.width() <= width, "grid columns fit inside the pane");
        }
    }

    #[test]
    fn a_single_pane_hides_the_divider() {
        let app = TestApp::new(120, 24);
        let view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        view.apply_layout(layout, viewport, false);
        let _ = app.render();

        assert!(!view.divider.is_shown(), "no split, no divider");
        assert_eq!(
            crate::shell::layout::screen_cell(f64::from(view.files[0].root.rect().width)),
            layout.file_columns(viewport, false).width(crate::panes::layout::PaneSide::First),
            "the single pane takes the whole file region"
        );
    }

    #[test]
    fn the_split_divider_survives_both_interface_styles() {
        use crate::shell::layout::PANE_GUTTER;
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        view.apply_layout(layout, viewport, true);
        for style in [UiStyle::Solid, UiStyle::Outline] {
            view.apply_ui_style(style);
            let _ = app.render();
            assert!(view.divider.is_shown(), "the divider paints in {style:?}");
            assert_eq!(view.divider.rect().width, 1.0, "the divider keeps its gutter cell in {style:?}");
        }
        // Swapping the panes reorders the workspace and moving the terminal
        // rewrites its child order; the divider stays between the two panes.
        view.swap_file_areas();
        view.set_terminal_placement(false);
        view.apply_layout(layout, viewport, true);
        let _ = app.render();
        assert!(view.divider.is_shown(), "the divider survives a swap and a terminal move");
        assert_eq!(
            crate::shell::layout::screen_cell(view.files[1].root.rect().screen_x),
            crate::shell::layout::screen_cell(view.files[0].root.rect().screen_x)
                + crate::shell::layout::screen_cell(f64::from(view.files[0].root.rect().width))
                + PANE_GUTTER,
            "the divider still takes the single gutter cell"
        );
    }

    fn layout_for(height: u16) -> ShellLayout {
        ShellLayout::calculate(
            ShellViewport { width: 80, height },
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            false,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        )
    }

    fn expected_rows(height: u16) -> u16 {
        crate::config::TERMINAL_HEIGHT_DEFAULT.min(height.saturating_sub(3)).max(1)
    }

    #[test]
    fn the_preview_reaches_the_workspace_bottom() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(
            viewport,
            true,
            crate::config::SIDEBAR_WIDTH_DEFAULT,
            true,
            crate::config::PREVIEW_WIDTH_DEFAULT,
            crate::config::TERMINAL_HEIGHT_DEFAULT,
        );
        view.apply_layout(layout, viewport, false);
        let notice_rows = view.notice_rows();
        view.preview_mut().apply_layout(
            layout,
            viewport,
            crate::shell::layout::TerminalSpace::Closed,
            UiStyle::Solid,
            2,
            notice_rows,
        );
        let _ = app.render();
        let workspace = view.workspace.rect();
        let preview = view.preview.root().rect();
        assert_eq!(
            preview.top + preview.height,
            workspace.top + workspace.height,
            "the preview fills to the workspace bottom instead of leaving a row"
        );
    }

    #[test]
    fn showing_a_notice_relayouts_the_preview() {
        use crate::shell::state::{ShellNotice, ShellNoticeKind};

        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let viewport = ShellViewport { width: 120, height: 24 };
        let layout = ShellLayout::calculate(viewport, true, 24, true, 40, 12);
        view.apply_layout(layout, viewport, false);
        view.preview_mut().apply_layout(
            layout,
            viewport,
            crate::shell::layout::TerminalSpace::Closed,
            UiStyle::Solid,
            2,
            0,
        );
        let _ = app.render();
        let before = view.preview.root().rect().height;
        let notice = ShellNotice { message: "warning".to_owned(), kind: ShellNoticeKind::Operation };
        view.set_notice(Some(&notice));
        let _ = app.render();
        assert_eq!(view.preview.root().rect().height, before - 1.0, "the notice takes one preview row");
        view.set_notice(None);
        let _ = app.render();
        assert_eq!(view.preview.root().rect().height, before, "clearing it gives the row back");
    }

    #[test]
    fn the_drawer_rows_match_the_calculated_height_at_every_viewport() {
        for height in [3u16, 24, 40] {
            let app = TestApp::new(80, height);
            let view = build(&app);
            view.set_terminal_visible(true);
            view.apply_layout(layout_for(height), ShellViewport { width: 80, height }, false);
            let _ = app.render();

            let rows = view.terminal.rect().height;
            assert_eq!(rows, f32::from(layout_for(height).terminal_height()), "viewport {height}");
            assert_eq!(rows, f32::from(expected_rows(height)), "the configured height, clamped, at viewport {height}");
        }
    }

    #[test]
    fn the_terminal_body_starts_below_one_header_row() {
        let app = TestApp::new(80, 24);
        let view = build(&app);
        view.set_terminal_visible(true);
        view.apply_layout(layout_for(24), ShellViewport { width: 80, height: 24 }, false);
        let _ = app.render();

        assert_eq!(view.terminal_header.rect().height, 1.0, "the header is exactly one row");
        assert_eq!(
            view.terminal_view.rect().screen_y,
            view.terminal.rect().screen_y + 1.0,
            "no gap sits between the header and the terminal body"
        );
        assert_eq!(
            view.terminal_view.rect().height,
            view.terminal.rect().height - 1.0,
            "the body fills every row below the header"
        );
    }

    #[test]
    fn the_terminal_content_starts_on_the_first_body_row() {
        let app = TestApp::new(80, 24);
        let view = build(&app);
        view.set_terminal_visible(true);
        view.apply_layout(layout_for(24), ShellViewport { width: 80, height: 24 }, false);
        view.terminal_view.write("hello");
        let frame = app.render();

        let top = crate::shell::layout::screen_cell(view.terminal_view.rect().screen_y);
        assert!(frame.row(u32::from(top)).contains("hello"), "no blank row sits above the shell content");
    }

    #[test]
    fn the_drawer_mounts_inside_the_file_view_by_default() {
        let app = TestApp::new(80, 24);
        let view = build(&app);
        view.set_terminal_visible(true);
        view.apply_layout(layout_for(24), ShellViewport { width: 80, height: 24 }, false);
        let _ = app.render();

        let drawer = view.terminal.rect();
        let files = view.files[0].root.rect();
        assert!(drawer.screen_x >= files.screen_x, "the drawer starts inside the file column");
        assert_eq!(
            drawer.screen_y + f64::from(drawer.height),
            files.screen_y + f64::from(files.height),
            "the drawer is the last row of the file column"
        );
    }

    #[test]
    fn the_drawer_can_return_to_the_workspace_row() {
        let app = TestApp::new(80, 24);
        let mut view = build(&app);
        view.set_terminal_visible(true);
        view.set_terminal_placement(false);
        view.apply_layout(layout_for(24), ShellViewport { width: 80, height: 24 }, false);
        let _ = app.render();

        let drawer = view.terminal.rect();
        let workspace = view.workspace.rect();
        assert_eq!(drawer.screen_x, workspace.screen_x, "the workspace drawer spans the whole row");
        assert_eq!(
            drawer.screen_y,
            workspace.screen_y + f64::from(workspace.height),
            "the drawer sits below the workspace"
        );
    }

    #[test]
    fn moving_the_drawer_keeps_the_scrim_opacity_consistent() {
        let app = TestApp::new(80, 24);
        let mut view = build(&app);
        view.set_content_opacity(0.5);
        view.set_terminal_placement(false);
        assert!((view.content_opacity - 0.5).abs() < f32::EPSILON, "the workspace opacity stays published");
        assert!((terminal_opacity(&view) - 0.5).abs() < f32::EPSILON, "outside the workspace it dims");
        view.set_terminal_placement(true);
        assert!((terminal_opacity(&view) - 1.0).abs() < f32::EPSILON, "inside it inherits the workspace");
        view.set_terminal_placement(false);
        assert!((terminal_opacity(&view) - 0.5).abs() < f32::EPSILON, "moving out dims it again");
    }

    fn terminal_opacity(view: &ShellView) -> f32 {
        view.terminal_opacity_tested()
    }

    #[test]
    fn the_default_title_paints_the_accent_wordmark_and_tagline() {
        let app = TestApp::new(80, 24);
        let resolved = resolved_theme();
        let view = build(&app);
        let frame = app.render();

        assert_eq!(view.sidebar.header.rect().height, 5.0, "the block keeps five rows");
        assert!(sidebar_text(&frame, 0).trim().is_empty(), "one blank row above the wordmark");
        let (_, fg) = wordmark_cell(&frame);
        assert_eq!(fg, crate::shell::theme_adapter::to_open_color(resolved.accent), "the wordmark takes the accent");
        assert!(frame.row(3).starts_with("  terminal file manager"));
        assert!(sidebar_text(&frame, 4).trim().is_empty(), "one blank row below the tagline");
    }

    #[test]
    fn files_mode_paints_the_sidebar_color_without_a_tagline() {
        let app = TestApp::new(80, 24);
        let resolved = resolved_theme();
        let mut view = build(&app);
        view.show_sidebar_title(SidebarTitle::Files);
        let frame = app.render();

        assert_eq!(view.sidebar.header.rect().height, 4.0, "the block drops the tagline row");
        let (_, fg) = wordmark_cell(&frame);
        assert_eq!(fg, crate::shell::theme_adapter::to_open_color(resolved.text_sidebar));
        assert!(!frame.text().contains("terminal file manager"));
        assert!(sidebar_text(&frame, 3).trim().is_empty(), "one blank row below the wordmark");
    }

    #[test]
    fn none_mode_hides_the_block_and_moves_the_places_up() {
        let app = TestApp::new(80, 24);
        let mut view = build(&app);
        view.show_sidebar_title(SidebarTitle::None);
        let _ = app.render();

        // A hidden zero-height node still reports a one-cell paint box, but the
        // flow gives it no row: the body starts at the top.
        assert!(!view.sidebar.header.is_shown(), "the block is hidden");
        assert_eq!(view.sidebar.body.rect().screen_y, 0.0, "the body takes the top row");
    }

    #[test]
    fn a_narrow_sidebar_clips_the_wordmark() {
        let app = TestApp::new(80, 24);
        let mut view = build(&app);
        view.show_sidebar_title(SidebarTitle::Files);
        view.apply_layout(
            ShellLayout::calculate(
                ShellViewport { width: 80, height: 24 },
                true,
                12,
                false,
                crate::config::PREVIEW_WIDTH_DEFAULT,
                crate::config::TERMINAL_HEIGHT_DEFAULT,
            ),
            ShellViewport { width: 80, height: 24 },
            false,
        );
        let frame = app.render();

        assert_eq!(view.sidebar.header.rect().width, 12.0);
        assert_ne!(frame.cell(11, 1).map(|cell| cell.symbol.as_str()), Some(" "), "the glyph is cut at the edge");
    }

    #[test]
    fn a_theme_change_repaints_the_mounted_title() {
        let app = TestApp::new(80, 24);
        let mut view = build(&app);
        view.show_sidebar_title(SidebarTitle::Files);
        let mut next = resolved_theme();
        next.text_sidebar = Color::from_rgb(0x11, 0x22, 0x33);
        view.set_resolved_theme(next);
        view.apply_theme(crate::shell::theme_adapter::to_opentui(&next, TransparentBg::Off));
        let frame = app.render();

        let (_, fg) = wordmark_cell(&frame);
        assert_eq!(fg, crate::shell::theme_adapter::to_open_color(next.text_sidebar));
    }
}
