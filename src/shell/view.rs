//! `OpenTUI` widgets for the app shell.

use super::layout::ShellLayout;
use super::runtime::RuntimeEvent;
use super::state::{FocusTarget, ShellEvent, ShellNotice, WorkspaceRegion};
use super::theme_adapter::to_open_color;
use crate::launch::Target;
use crate::theme::ResolvedTheme;
use opentui::prelude::{App, AppProxy, Container, Text, Theme, View, Widget};

/// The mounted widgets that make up the app shell.
pub(crate) struct ShellView {
    root: View,
    notice: View,
    notice_text: Text,
    toolbar: View,
    brand: Text,
    path: Text,
    workspace: View,
    sidebar: View,
    sidebar_title: Text,
    sidebar_empty: Text,
    files: View,
    files_title: Text,
    files_empty: Text,
    preview: View,
    preview_title: Text,
    preview_empty: Text,
    terminal: View,
    terminal_title: Text,
    terminal_empty: Text,
    status: View,
    status_text: Text,
    theme: Theme,
    resolved: ResolvedTheme,
    focus: FocusTarget,
}

impl ShellView {
    /// Build the shell widget tree and attach it to the app root.
    pub(crate) fn new(app: &App, target: &Target, proxy: &AppProxy, resolved: &ResolvedTheme) -> Self {
        let theme = app.theme();
        let root = app.root();
        root.clear();
        root.column().bg(theme.background);

        let notice_text = Text::new(app, "").fg(theme.warning).selectable(false);
        let notice =
            View::new(app).row().height(1).bg(theme.background).padding_x(1).visible(false).child(&notice_text);

        let brand = Text::new(app, "tfm").fg(theme.accent).bold().selectable(false);
        let path = Text::new(app, target.directory.to_string_lossy().into_owned())
            .fg(theme.foreground)
            .truncate(true)
            .selectable(false);
        let toolbar =
            View::new(app).row().height(1).gap(1).bg(theme.background).padding_x(1).child(&brand).child(&path);

        let sidebar_title = Text::new(app, "Places").fg(theme.muted).selectable(false);
        let sidebar_empty = Text::new(app, "Places are not loaded yet.").fg(theme.muted).selectable(false);
        let sidebar = View::new(app)
            .column()
            .width(24)
            .bg(theme.surface)
            .padding_x(1)
            .gap(1)
            .focusable(true)
            .child(&sidebar_title)
            .child(&sidebar_empty);

        let files_title = Text::new(app, "Files").fg(theme.muted).selectable(false);
        let files_empty = Text::new(app, "File browsing is not available yet.").fg(theme.muted).selectable(false);
        let files = View::new(app)
            .column()
            .grow(1.0)
            .bg(theme.background)
            .padding_x(1)
            .gap(1)
            .focusable(true)
            .child(&files_title)
            .child(&files_empty);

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
            View::new(app).row().grow(1.0).bg(theme.background).child(&sidebar).child(&files).child(&preview);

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

        let status_text = Text::new(app, "0 selected").fg(theme.muted).selectable(false);
        let status = View::new(app).row().height(1).bg(theme.background).padding_x(1).child(&status_text);

        root.add(&notice);
        root.add(&toolbar);
        root.add(&workspace);
        root.add(&terminal);
        root.add(&status);

        attach_click_handlers(&sidebar, &files, &preview, &terminal, proxy);

        Self {
            root,
            notice,
            notice_text,
            toolbar,
            brand,
            path,
            workspace,
            sidebar,
            sidebar_title,
            sidebar_empty,
            files,
            files_title,
            files_empty,
            preview,
            preview_title,
            preview_empty,
            terminal,
            terminal_title,
            terminal_empty,
            status,
            status_text,
            theme,
            resolved: *resolved,
            focus: FocusTarget::Workspace(WorkspaceRegion::Files),
        }
    }

    /// Apply the current `OpenTUI` theme to every mounted shell widget.
    pub(crate) fn apply_theme(&mut self, theme: Theme, resolved: &ResolvedTheme) {
        self.theme = theme;
        self.resolved = *resolved;
        self.root.bg(theme.background);
        self.notice.bg(theme.background);
        self.toolbar.bg(theme.background);
        self.workspace.bg(theme.background);
        self.files.bg(theme.background);
        self.sidebar.bg(theme.surface);
        self.preview.bg(theme.surface);
        self.terminal.bg(theme.surface);
        self.status.bg(theme.background);

        self.brand.fg(theme.accent);
        self.path.fg(theme.foreground);
        self.notice_text.fg(theme.warning);
        self.sidebar_empty.fg(to_open_color(self.resolved.text_sidebar_muted));
        self.files_empty.fg(theme.muted);
        self.preview_empty.fg(theme.muted);
        self.terminal_empty.fg(theme.muted);
        self.status_text.fg(theme.muted);
        self.apply_focus_color();
    }

    /// Apply responsive region sizes and visibility.
    pub(crate) fn apply_layout(&self, layout: ShellLayout) {
        self.sidebar.visible(layout.shows_sidebar()).width(layout.sidebar_width());
        self.preview.visible(layout.shows_preview()).width(layout.preview_width());
        self.terminal.height(layout.terminal_height());
    }

    /// Show or hide the terminal drawer.
    pub(crate) fn set_terminal_visible(&self, visible: bool) {
        self.terminal.visible(visible);
    }

    /// Show or clear the startup notice.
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
        self.apply_focus_color();
        match target {
            FocusTarget::Workspace(WorkspaceRegion::Sidebar) => self.sidebar.focus(),
            FocusTarget::Workspace(WorkspaceRegion::Files) => self.files.focus(),
            FocusTarget::Workspace(WorkspaceRegion::Preview) => self.preview.focus(),
            FocusTarget::Terminal => self.terminal.focus(),
        }
    }

    fn apply_focus_color(&self) {
        self.sidebar_title.fg(if self.focus == FocusTarget::Workspace(WorkspaceRegion::Sidebar) {
            self.theme.focus
        } else {
            to_open_color(self.resolved.text_sidebar_muted)
        });
        self.files_title.fg(if self.focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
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
