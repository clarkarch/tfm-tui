//! Status-bar painting and ordering.
//!
//! ## States
//!
//! [`StatusEntrance`] is either resting (no ticker, text at full opacity and
//! its cell) or entering one one-item document under a token.
//!
//! ## Events
//!
//! - `Show`: the rendered line changed and the caller allows motion. It starts
//!   a one-item entrance with the live spec.
//! - `Skip`: the line changed for a reason that must not animate (a progress
//!   tick, a spinner frame, a clock). It settles at once and updates the text.
//! - `Advance`: one tick. A stale token changes nothing.
//!
//! ## Invariants
//!
//! - Only the text widget is painted; the bar container and its background are
//!   never animated.
//! - At most one ticker runs, and it is dropped on the tick that settles.
//! - The item identity is always the single entry `0`, so stagger clamps to one
//!   item by construction.

use super::{
    Alignment, BarPosition, Container, MousePointer, OpenColor, PaneSide, ShellView, StatusBarSettings, StatusTone,
    TransparentBg, UiStyle, Widget,
};
use crate::config::animation::{AnimationSpec, AnimationSurface, SlideDir};
use crate::shell::ease;
use crate::shell::entrance::{Entrance, Overlap};
use opentui::app::AnimationTick;
use opentui::prelude::Text;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// Whether one status-line change may animate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusMotion {
    /// A summary or transient replacement, with the live spec and ceiling.
    Animate(AnimationSpec, u32),
    /// A progress tick, spinner frame, or clock update: paint at rest.
    Skip,
}

/// The one-item status entrance, its clock, and its ticker.
pub(super) struct StatusEntrance {
    text: Text,
    entrance: Entrance<usize>,
    spec: AnimationSpec,
    started: Option<Instant>,
    /// The last rendered line, so an unchanged repaint starts nothing.
    last: String,
    ticker: Option<AnimationTick>,
}

impl StatusEntrance {
    /// Build a resting entrance over one status text widget.
    pub(super) fn new(text: Text) -> Self {
        Self {
            text,
            entrance: Entrance::new(),
            spec: AnimationSpec::for_surface(AnimationSurface::StatusBar),
            started: None,
            last: String::new(),
            ticker: None,
        }
    }

    /// Milliseconds since this run started.
    fn elapsed_ms(&self) -> u32 {
        self.started.map_or(0, |started| u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX))
    }

    /// The travel direction, resolving `Auto` to the surface default.
    fn direction(&self) -> SlideDir {
        match self.spec.slide_dir() {
            SlideDir::Auto => crate::shell::surface_entrance::default_direction(AnimationSurface::StatusBar),
            explicit => explicit,
        }
    }

    /// Paint one frame on the text only.
    fn paint(&self, opacity: u8, translate: u16) {
        let magnitude = f64::from(translate);
        let (x, y) = match self.direction() {
            SlideDir::Auto | SlideDir::Right => (-magnitude, 0.0),
            SlideDir::Left => (magnitude, 0.0),
            SlideDir::Up => (0.0, magnitude),
            SlideDir::Down => (0.0, -magnitude),
        };
        self.text.opacity(f32::from(opacity) / 100.0).translate(x, y);
    }

    /// Put the text back on its resting cell.
    fn rest(&self) {
        self.text.opacity(1.0).translate(0.0, 0.0);
    }

    /// Settle any run and leave the text at rest.
    fn settle(&mut self) {
        self.entrance.cancel();
        self.ticker = None;
        self.started = None;
        self.rest();
    }

    /// Advance one token and paint its frame.
    fn advance(&mut self, token: u64, elapsed_ms: u32) -> bool {
        let ease = self.spec.ease();
        let Some(frame) = self.entrance.frame(token, elapsed_ms, |progress| ease::milli(ease, progress)) else {
            return self.entrance.is_running();
        };
        if let Some(paint) = frame.entering().first() {
            self.paint(paint.opacity(), paint.translate());
        }
        if !frame.running() {
            self.ticker = None;
            self.started = None;
            self.rest();
            return false;
        }
        true
    }

    /// Adopt one rendered line and start the entrance it deserves.
    ///
    /// Returns whether a ticker must be armed. An unchanged line does nothing,
    /// so a repaint for a cursor, theme, or layout change starts no transition.
    fn show(&mut self, text: String, motion: StatusMotion) -> bool {
        if self.last == text {
            return false;
        }
        self.last.clone_from(&text);
        self.text.set_text(text);
        match motion {
            StatusMotion::Skip => {
                self.settle();
                false
            }
            StatusMotion::Animate(spec, max_items) => {
                self.spec = spec;
                if !spec.runs_for(1, max_items) {
                    self.settle();
                    return false;
                }
                let Some(token) = self.entrance.replace(vec![0], Vec::new(), &spec, Overlap::Together) else {
                    return false;
                };
                self.started = Some(Instant::now());
                let _ = self.advance(token, 0);
                true
            }
        }
    }

    /// Whether a run is in flight, for tests.
    #[cfg(test)]
    pub(super) fn is_running(&self) -> bool {
        self.entrance.is_running()
    }
}

/// Arm the one ticker for a running status entrance.
fn arm_status(shared: &Rc<RefCell<StatusEntrance>>) {
    {
        let mut animation = shared.borrow_mut();
        animation.ticker = None;
        if !animation.entrance.is_running() {
            return;
        }
    }
    // A weak handle: the ticker lives inside the entrance, so a strong one
    // would make a cycle that never drops.
    let weak = Rc::downgrade(shared);
    let text = shared.borrow().text.clone();
    let handle = text.on_animation_tick(60.0, move |_, _| {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let Ok(mut animation) = shared.try_borrow_mut() else {
            return;
        };
        let Some(token) = animation.entrance.token() else {
            animation.ticker = None;
            return;
        };
        let elapsed = animation.elapsed_ms();
        let _ = animation.advance(token, elapsed);
    });
    shared.borrow_mut().ticker = Some(handle);
}

impl ShellView {
    /// Update one file pane's status text.
    ///
    /// The text animates only when its rendered line changes and `motion`
    /// allows it; a progress tick or spinner frame passes [`StatusMotion::Skip`]
    /// and paints at rest.
    pub(crate) fn set_status(
        &mut self,
        side: PaneSide,
        text: String,
        align: crate::config::Alignment,
        tone: StatusTone,
        motion: StatusMotion,
    ) {
        let color = Self::status_fg(tone, self.status_text_color, self.status_muted_color);
        let files = self.file_area_mut(side);
        files.status_tone = tone;
        let shared = Rc::clone(&files.status_animation);
        files.status_text.align(match align {
            crate::config::Alignment::Left => Alignment::Left,
            crate::config::Alignment::Center => Alignment::Center,
            crate::config::Alignment::Right => Alignment::Right,
        });
        files.status_text.fg(color);
        if shared.borrow_mut().show(text, motion) {
            arm_status(&shared);
        }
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

#[cfg(test)]
mod tests {
    use super::{StatusEntrance, StatusMotion};
    use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};
    use opentui::prelude::Text;
    use opentui::testing::TestApp;

    fn enabled() -> crate::config::AnimationSpec {
        let surface = AnimationSurface::StatusBar;
        let mut settings = AnimationSettings::default();
        settings.set(surface, AnimationValue::Enabled(true));
        settings.spec(surface)
    }

    #[test]
    fn a_changed_line_enters_but_a_progress_tick_stays_at_rest() {
        let app = TestApp::new(80, 24);
        let mut entrance = StatusEntrance::new(Text::new(&app, ""));

        assert!(entrance.show("3 selected".to_owned(), StatusMotion::Animate(enabled(), 500)), "a summary enters");
        assert!(entrance.is_running());

        assert!(!entrance.show("⠋ Reading…".to_owned(), StatusMotion::Skip), "progress does not enter");
        assert!(!entrance.is_running(), "the skip settles the run");
    }

    #[test]
    fn an_unchanged_line_starts_nothing() {
        let app = TestApp::new(80, 24);
        let mut entrance = StatusEntrance::new(Text::new(&app, ""));
        assert!(!entrance.show(String::new(), StatusMotion::Animate(enabled(), 500)), "the empty line is unchanged");
        assert!(!entrance.is_running());
    }

    #[test]
    fn a_disabled_spec_settles_at_rest() {
        let app = TestApp::new(80, 24);
        let mut entrance = StatusEntrance::new(Text::new(&app, ""));
        let spec = AnimationSettings::default().spec(AnimationSurface::StatusBar);
        assert!(!entrance.show("3 selected".to_owned(), StatusMotion::Animate(spec, 500)));
        assert!(!entrance.is_running());
    }
}
