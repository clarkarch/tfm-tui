//! `OpenTUI` widgets for the app shell.

use super::layout::ShellLayout;
use super::runtime::RuntimeEvent;
use super::state::{FocusTarget, ShellEvent, ShellNotice, WorkspaceRegion};
use super::theme_adapter::to_open_color;
use crate::config::UiStyle;
use crate::launch::Target;
use crate::theme::ResolvedTheme;
use opentui::prelude::{App, AppProxy, BorderStyle, Color, Container, ScrollBox, Sides, Text, Theme, View, Widget};
use std::cell::Cell;
use std::rc::Rc;

/// The widgets mounted in the places sidebar.
struct SidebarWidgets {
    root: View,
    header: View,
    body: View,
    brand: Text,
    title: Text,
    empty: Text,
}

/// The widgets mounted in the file browser.
struct FileWidgets {
    root: View,
    directory_bar: View,
    body: View,
    path: Text,
    title: Text,
    empty: Text,
    message: Text,
    grid: Option<ScrollBox>,
    list: Option<ScrollBox>,
    status: View,
    status_text: Text,
}

/// Framework-owned focus state for global input routing.
#[derive(Debug, Clone)]
pub(crate) struct ShellFocusAdapter {
    target: Rc<Cell<FocusTarget>>,
}

impl ShellFocusAdapter {
    fn new() -> Self {
        Self { target: Rc::new(Cell::new(FocusTarget::Workspace(WorkspaceRegion::Files))) }
    }

    /// The current focus target.
    pub(crate) fn target(&self) -> FocusTarget {
        self.target.get()
    }

    fn set(&self, target: FocusTarget) {
        self.target.set(target);
    }
}

/// The mounted widgets that make up the app shell.
pub(crate) struct ShellView {
    root: View,
    notice: View,
    notice_text: Text,
    workspace: View,
    sidebar: SidebarWidgets,
    files: FileWidgets,
    preview: View,
    preview_title: Text,
    preview_empty: Text,
    terminal: View,
    terminal_title: Text,
    terminal_empty: Text,
    theme: Theme,
    resolved: ResolvedTheme,
    ui_style: UiStyle,
    focus: FocusTarget,
    focus_adapter: ShellFocusAdapter,
}

impl ShellView {
    /// Build the shell widget tree and attach it to the app root.
    pub(crate) fn new(
        app: &App,
        target: &Target,
        proxy: &AppProxy,
        resolved: &ResolvedTheme,
        ui_style: UiStyle,
    ) -> Self {
        let theme = app.theme();
        let root = app.root();
        root.clear();
        root.column().bg(theme.background);

        let notice_text = Text::new(app, "").fg(theme.warning).selectable(false);
        let notice =
            View::new(app).row().height(1).bg(theme.background).padding_x(1).visible(false).child(&notice_text);

        let sidebar = build_sidebar(app, &theme);
        let files = build_files(app, target, &theme);

        let preview_title = Text::new(app, "Preview").fg(theme.muted).selectable(false);
        let preview_empty = Text::new(app, "No preview.").fg(theme.muted).selectable(false);
        let preview = View::new(app)
            .column()
            .width(32)
            .bg(theme.surface)
            .padding_x(1)
            .gap(1)
            .focusable(true)
            .child(&preview_title)
            .child(&preview_empty);

        let workspace =
            View::new(app).row().grow(1.0).bg(theme.background).child(&sidebar.root).child(&files.root).child(&preview);

        let terminal_title = Text::new(app, "Terminal").fg(theme.muted).selectable(false);
        let terminal_empty =
            Text::new(app, "The embedded terminal is not available yet.").fg(theme.muted).selectable(false);
        let terminal = View::new(app)
            .column()
            .height(8)
            .bg(theme.surface)
            .padding_x(1)
            .gap(1)
            .focusable(true)
            .visible(false)
            .child(&terminal_title)
            .child(&terminal_empty);

        root.add(&notice);
        root.add(&workspace);
        root.add(&terminal);

        attach_click_handlers(&sidebar.root, &files.root, &preview, &terminal, proxy);

        let mut view = Self {
            root,
            notice,
            notice_text,
            workspace,
            sidebar,
            files,
            preview,
            preview_title,
            preview_empty,
            terminal,
            terminal_title,
            terminal_empty,
            theme,
            resolved: *resolved,
            ui_style,
            focus: FocusTarget::Workspace(WorkspaceRegion::Files),
            focus_adapter: ShellFocusAdapter::new(),
        };
        view.apply_ui_style(ui_style);
        view
    }

    /// Apply the current `OpenTUI` theme to every mounted shell widget.
    pub(crate) fn apply_theme(&mut self, theme: Theme, resolved: &ResolvedTheme) {
        self.theme = theme;
        self.resolved = *resolved;
        self.root.bg(theme.background);
        self.notice.bg(theme.background);
        self.workspace.bg(theme.background);

        self.sidebar.brand.fg(theme.accent);
        self.files.path.fg(theme.foreground);
        self.notice_text.fg(theme.warning);
        self.sidebar.empty.fg(to_open_color(self.resolved.text_sidebar_muted));
        self.files.empty.fg(theme.muted);
        self.files.message.fg(theme.muted);
        self.preview_empty.fg(theme.muted);
        self.terminal_empty.fg(theme.muted);
        self.files.status_text.fg(theme.muted);
        self.apply_focus_color();
        self.apply_surface_style();
    }

    /// Apply the live interface style to every workspace surface.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        self.apply_surface_style();
    }

    fn apply_surface_style(&self) {
        let chrome = match self.ui_style {
            UiStyle::Solid => self.theme.surface,
            UiStyle::Outline => Color::TRANSPARENT,
        };
        let file_surface = match self.ui_style {
            UiStyle::Solid => self.theme.background,
            UiStyle::Outline => Color::TRANSPARENT,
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
        self.files
            .root
            .bg(file_surface)
            .border_color(self.theme.border)
            .border(BorderStyle::Rounded)
            .border_sides(border_sides);
        self.files.directory_bar.bg(file_surface);
        self.files.body.bg(file_surface);
        self.files.status.bg(file_surface);
        self.preview.bg(chrome).border_color(self.theme.border).border(BorderStyle::Rounded).border_sides(border_sides);
        self.terminal
            .bg(chrome)
            .border_color(self.theme.border)
            .border(BorderStyle::Rounded)
            .border_sides(border_sides);
    }

    /// Apply responsive region sizes and visibility.
    pub(crate) fn apply_layout(&self, layout: ShellLayout) {
        self.sidebar.root.visible(layout.shows_sidebar()).width(layout.sidebar_width());
        self.preview.visible(layout.shows_preview()).width(layout.preview_width());
        self.terminal.height(layout.terminal_height());
    }

    /// Show or hide the terminal drawer.
    pub(crate) fn set_terminal_visible(&self, visible: bool) {
        self.terminal.visible(visible);
    }

    /// Mount the grid and list containers in place of the file-region placeholder.
    pub(crate) fn mount_file_area(&mut self, grid: &ScrollBox, list: &ScrollBox) {
        self.files.body.clear();
        self.files.body.add(&self.files.message);
        self.files.body.add(grid);
        self.files.body.add(list);
        self.files.grid = Some(grid.clone());
        self.files.list = Some(list.clone());
    }

    /// Show the active file view and hide the other.
    pub(crate) fn set_active_view(&self, mode: crate::browser::ViewMode) {
        if let Some(grid) = &self.files.grid {
            grid.visible(mode == crate::browser::ViewMode::Grid);
        }
        if let Some(list) = &self.files.list {
            list.visible(mode == crate::browser::ViewMode::List);
        }
    }

    /// Show a loading or error message instead of the file views.
    pub(crate) fn set_file_message(&self, message: Option<&str>) {
        match message {
            Some(text) => {
                self.files.message.set_text(text.to_owned());
                self.files.message.visible(true);
                if let Some(grid) = &self.files.grid {
                    grid.visible(false);
                }
                if let Some(list) = &self.files.list {
                    list.visible(false);
                }
            }
            None => {
                self.files.message.visible(false);
            }
        }
    }

    /// Update the directory bar path.
    pub(crate) fn set_path(&self, text: String) {
        self.files.path.set_text(text);
    }

    /// Update the file-region status text.
    pub(crate) fn set_status(&self, text: String) {
        self.files.status_text.set_text(text);
    }

    /// Show or clear the shell notice.
    pub(crate) fn set_notice(&self, notice: Option<&ShellNotice>) {
        match notice {
            Some(notice) => {
                self.notice_text.set_text(notice.message.clone());
                self.notice.visible(true);
            }
            None => {
                self.notice.visible(false);
            }
        }
    }

    /// Move native focus and update the visible focus cue.
    pub(crate) fn set_focus(&mut self, target: FocusTarget) {
        self.focus = target;
        self.focus_adapter.set(target);
        self.apply_focus_color();
        match target {
            FocusTarget::Workspace(WorkspaceRegion::Sidebar) => self.sidebar.root.focus(),
            FocusTarget::Workspace(WorkspaceRegion::Files) => self.files.root.focus(),
            FocusTarget::Workspace(WorkspaceRegion::Preview) => self.preview.focus(),
            FocusTarget::Terminal => self.terminal.focus(),
            FocusTarget::Menu => {}
        }
    }

    /// The adapter used by global input routing.
    pub(crate) fn focus_adapter(&self) -> ShellFocusAdapter {
        self.focus_adapter.clone()
    }

    fn apply_focus_color(&self) {
        self.sidebar.title.fg(if self.focus == FocusTarget::Workspace(WorkspaceRegion::Sidebar) {
            self.theme.focus
        } else {
            to_open_color(self.resolved.text_sidebar_muted)
        });
        self.files.title.fg(if self.focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
            self.theme.focus
        } else {
            self.theme.muted
        });
        self.preview_title.fg(if self.focus == FocusTarget::Workspace(WorkspaceRegion::Preview) {
            self.theme.focus
        } else {
            self.theme.muted
        });
        self.terminal_title.fg(if self.focus == FocusTarget::Terminal { self.theme.focus } else { self.theme.muted });
    }
}

fn build_sidebar(app: &App, theme: &Theme) -> SidebarWidgets {
    let brand = Text::new(app, "tfm").fg(theme.accent).bold().selectable(false);
    let header = View::new(app).row().height(1).bg(theme.surface).padding_x(1).child(&brand);
    let title = Text::new(app, "Places").fg(theme.muted).selectable(false);
    let empty = Text::new(app, "Places are not loaded yet.").fg(theme.muted).selectable(false);
    let body = View::new(app).column().grow(1.0).bg(theme.surface).padding_x(1).gap(1).child(&title).child(&empty);
    let root = View::new(app).column().width(24).bg(theme.surface).focusable(true).child(&header).child(&body);

    SidebarWidgets { root, header, body, brand, title, empty }
}

fn build_files(app: &App, target: &Target, theme: &Theme) -> FileWidgets {
    let path = Text::new(app, target.directory.to_string_lossy().into_owned())
        .fg(theme.foreground)
        .truncate(true)
        .selectable(false);
    let directory_bar = View::new(app).row().height(1).bg(theme.background).padding_x(1).child(&path);
    let title = Text::new(app, "Files").fg(theme.muted).selectable(false);
    let empty = Text::new(app, "File browsing is not available yet.").fg(theme.muted).selectable(false);
    let message =
        Text::new(app, "").fg(theme.muted).wrap(opentui::prelude::WrapMode::Word).selectable(false).visible(false);
    let body = View::new(app).column().grow(1.0).bg(theme.background).padding_x(1).gap(1).child(&title).child(&empty);
    let status_text = Text::new(app, "0 selected").fg(theme.muted).selectable(false);
    let status = View::new(app).row().height(1).bg(theme.background).padding_x(1).child(&status_text);
    let root = View::new(app)
        .column()
        .grow(1.0)
        .bg(theme.background)
        .focusable(true)
        .child(&directory_bar)
        .child(&body)
        .child(&status);

    FileWidgets { root, directory_bar, body, path, title, empty, message, grid: None, list: None, status, status_text }
}

fn attach_click_handlers(sidebar: &View, files: &View, preview: &View, terminal: &View, proxy: &AppProxy) {
    let sidebar_proxy = proxy.clone();
    sidebar.on_click(move |_, _| {
        let _ = sidebar_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar)));
    });
    let files_proxy = proxy.clone();
    files.on_click(move |_, _| {
        let _ = files_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Files)));
    });
    let preview_proxy = proxy.clone();
    preview.on_click(move |_, _| {
        let _ = preview_proxy.send(RuntimeEvent::State(ShellEvent::FocusRegion(WorkspaceRegion::Preview)));
    });
    let terminal_proxy = proxy.clone();
    terminal.on_click(move |_, _| {
        let _ = terminal_proxy.send(RuntimeEvent::State(ShellEvent::FocusTerminal));
    });
}
