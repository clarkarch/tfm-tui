//! Status-bar painting and ordering.

use super::{
    Alignment, BarPosition, Container, MousePointer, OpenColor, PaneSide, ShellView, StatusBarSettings, StatusTone,
    TransparentBg, UiStyle, Widget,
};

impl ShellView {
    /// Update one file pane's status text.
    pub(crate) fn set_status(
        &mut self,
        side: PaneSide,
        text: String,
        align: crate::config::Alignment,
        tone: StatusTone,
    ) {
        let color = Self::status_fg(tone, self.status_text_color, self.status_muted_color);
        let files = self.file_area_mut(side);
        files.status_tone = tone;
        files.status_text.set_text(text);
        files.status_text.align(match align {
            crate::config::Alignment::Left => Alignment::Left,
            crate::config::Alignment::Center => Alignment::Center,
            crate::config::Alignment::Right => Alignment::Right,
        });
        files.status_text.fg(color);
    }

    fn status_fg(tone: StatusTone, text: OpenColor, muted: OpenColor) -> OpenColor {
        match tone {
            StatusTone::Summary => muted,
            StatusTone::Transient => text,
        }
    }

    /// Apply the full status bar settings to the mounted widgets.
    pub(crate) fn apply_status(&mut self, settings: StatusBarSettings, file_surface: OpenColor) {
        self.status = settings;
        let (background, text, muted) =
            crate::shell::surfaces::status_colors(settings.surface(), &self.resolved, file_surface);
        self.status_text_color = text;
        self.status_muted_color = muted;
        for files in &self.files {
            files.status.bg(background);
            files.status.padding_x(settings.padding());
            files.status.visible(settings.enabled());
            files.status.mouse_pointer(if settings.click() == crate::config::StatusClick::None {
                MousePointer::DEFAULT
            } else {
                MousePointer::POINTER
            });
            files.status_text.fg(Self::status_fg(files.status_tone, text, muted));
        }
        self.apply_status_order(settings.position());
    }

    pub(super) fn apply_status_style(&mut self) {
        let file_surface = if self.transparent_bg == TransparentBg::Force {
            OpenColor::TRANSPARENT
        } else {
            match self.ui_style {
                UiStyle::Solid => self.theme.background,
                UiStyle::Outline => OpenColor::TRANSPARENT,
            }
        };
        let (background, text, muted) =
            crate::shell::surfaces::status_colors(self.status.surface(), &self.resolved, file_surface);
        self.status_text_color = text;
        self.status_muted_color = muted;
        for files in &self.files {
            files.status.bg(background);
            files.status_text.fg(Self::status_fg(files.status_tone, text, muted));
        }
    }

    /// Adopt new status settings and repaint the bar.
    pub(crate) fn apply_status_settings(&mut self, settings: StatusBarSettings) {
        self.status = settings;
        self.refresh_status();
    }

    /// Repaint the status bar from its current settings and theme.
    pub(crate) fn refresh_status(&mut self) {
        let file_surface = if self.transparent_bg == TransparentBg::Force {
            OpenColor::TRANSPARENT
        } else {
            match self.ui_style {
                UiStyle::Solid => self.theme.background,
                UiStyle::Outline => OpenColor::TRANSPARENT,
            }
        };
        let status = self.status;
        self.apply_status(status, file_surface);
    }

    /// Reorder the file-region children for the bar position.
    pub(super) fn apply_status_order(&self, position: BarPosition) {
        for (index, files) in self.files.iter().enumerate() {
            files.root.clear();
            // The tab strip is above the directory bar in both orders; the
            // status bar is the only child that moves.
            files.root.add(&files.tab_strip);
            match position {
                BarPosition::Bottom => {
                    files.root.add(&files.directory_bar);
                    files.root.add(&files.body);
                    files.root.add(&files.status);
                }
                BarPosition::Top => {
                    files.root.add(&files.status);
                    files.root.add(&files.directory_bar);
                    files.root.add(&files.body);
                }
            }
            // The drawer is the last row of the file column, below the status
            // bar, so it never splits the bars from the rows they describe.
            if self.terminal_inside && index == self.terminal_side.index() {
                files.root.add(&self.terminal);
            }
        }
    }
}
