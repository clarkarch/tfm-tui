//! The `OpenTUI` adapter for the sidebar title block.
//!
//! ## States
//!
//! [`SidebarTitle`] selects `Tfm`, `Files`, or `None`. The adapter mirrors the
//! mode and owns the block, its [`AsciiFont`] wordmark, and its tagline.
//!
//! ## Events
//!
//! `show` applies one mode with the resolved theme. `apply_theme` repaints the
//! mounted mode after a palette change.
//!
//! ## Invariants
//!
//! - The block takes its mode height: five rows for `Tfm`, four for `Files`,
//!   and none for `None`, so the places viewport math and the paint agree.
//! - `Tfm` paints the accent wordmark and the muted tagline. `Files` paints the
//!   sidebar-role wordmark and no tagline. `None` hides the block entirely.
//! - The block clips at the sidebar edge, so a narrow sidebar never bleeds.
//! - The wordmark never takes mouse selection; the sidebar root owns focus.

use super::theme_adapter::to_open_color;
use crate::config::SidebarTitle;
use crate::theme::ResolvedTheme;
use opentui::prelude::{App, AsciiFont, Container, Edge, Font, Justify, Overflow, Text, View, Widget, WrapMode};

/// The tagline under the wordmark.
const TAGLINE: &str = " terminal file manager";

/// The mounted title block and its mode.
pub(crate) struct SidebarTitleView {
    root: View,
    wordmark: AsciiFont,
    tagline: Text,
    mode: SidebarTitle,
}

impl SidebarTitleView {
    /// Build the block in its default mode.
    pub(crate) fn new(app: &App, resolved: &ResolvedTheme) -> Self {
        let wordmark = AsciiFont::new(app, Font::TINY).selectable(false);
        let tagline = Text::new(app, TAGLINE).wrap(WrapMode::None).truncate(true).selectable(false);
        // The fixed height centers the wordmark and tagline with one blank row
        // above and below; the left pad matches the place rows' edge.
        let root = View::new(app)
            .column()
            .height(SidebarTitle::default().height())
            .justify(Justify::Center)
            .padding_edge(Edge::Left, 1)
            .overflow(Overflow::Hidden)
            .child(&wordmark)
            .child(&tagline);
        let mut view = Self { root, wordmark, tagline, mode: SidebarTitle::default() };
        view.show(SidebarTitle::default(), resolved);
        view
    }

    /// The widget that belongs in the sidebar header.
    pub(crate) fn widget(&self) -> &View {
        &self.root
    }

    /// Paint one mode with the current palette.
    pub(crate) fn show(&mut self, mode: SidebarTitle, resolved: &ResolvedTheme) {
        self.mode = mode;
        self.root.visible(mode != SidebarTitle::None).height(mode.height());
        let wordmark = match mode {
            SidebarTitle::Files => resolved.text_sidebar,
            SidebarTitle::Tfm | SidebarTitle::None => resolved.accent,
        };
        self.wordmark.set_text(mode.wordmark()).colors(&[to_open_color(wordmark)]).visible(mode.wordmark_visible());
        self.tagline.fg(to_open_color(resolved.text_sidebar_muted)).visible(mode.tagline_visible());
    }

    /// Repaint the mounted mode after a palette change.
    pub(crate) fn apply_theme(&mut self, resolved: &ResolvedTheme) {
        self.show(self.mode, resolved);
    }
}
