//! The preview pane widget tree.
//!
//! ## States
//!
//! The header is `Shown` (a name, a path, a details line, and/or a rule) or
//! `Hidden` when `[preview] info = none`. The body is `Empty`, `Text`,
//! `Markdown`, `Folder`, `Image`, `Message`, or `Loading`, one at a time.
//!
//! ## Events
//!
//! `show_info` repaints the header, `show_*` replaces the body, `apply_theme`
//! restyles without re-reading, and `apply_layout` resizes the region.
//!
//! ## Invariants
//!
//! - One persistent [`ScrollBox`] owns every scrolling body, so its position
//!   survives a same-file repaint and resets only when the content key changes.
//! - `info = none` paints no header row at all: name, path, details, and rule
//!   are hidden and the body gets every row.
//! - A theme change never changes the mounted text; it only recolors it.

use super::layout::{ShellLayout, ShellViewport, TerminalSpace};
use super::preview_bar::ThinBar;
use super::theme_adapter::to_open_color;
use crate::browser::geometry::WrapMode as LabelWrap;
use crate::icons::catalog::EYE_ROLE;
use crate::icons::runtime::{IconRenderRequest, IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::icons::{IconRecipe, IconSettings};
use crate::theme::{Color as ThemeColor, ResolvedTheme};
use opentui::app::AnimationTick;
use opentui::prelude::{
    Align, App, BorderStyle, Color, Container, Justify, Length, Markdown, ScrollAction, ScrollBox, Sides, Style, Text,
    Theme, View, Widget, WrapMode,
};
use opentui::syntax::SyntaxTheme;
use opentui::widget::MarkdownColors;

/// The default header row count for `info = name` plus the divider.
pub(crate) const PREVIEW_HEADER_ROWS: u16 = 2;

/// One loading caption: the shared braille spinner frame before the label.
fn loading_caption(frame: u8) -> String {
    format!("{} Loading…", crate::shell::runtime::spinner_frame(frame))
}

/// The header text for one repaint.
#[derive(Debug, Default)]
pub(crate) struct InfoPaint<'a> {
    /// The name line, a folder with a trailing slash.
    pub name: Option<&'a str>,
    /// The path line.
    pub path: Option<&'a str>,
    /// The muted details line.
    pub details: Option<&'a str>,
    /// Whether the rule is drawn.
    pub divider: bool,
}

/// The color role of one folder row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderTone {
    /// The muted summary above the tree.
    Muted,
    /// A folder entry.
    Folder,
    /// A file entry.
    File,
}

/// One folder row requested by the runtime.
#[derive(Debug, Clone)]
pub(crate) struct FolderRowSpec {
    /// The indentation and branch glyphs before the icon, empty in list style.
    pub(crate) prefix: String,
    /// The row text.
    pub(crate) text: String,
    /// The row's color role.
    pub(crate) tone: FolderTone,
    /// The icon recipe, when entry icons are on.
    pub(crate) recipe: Option<IconRecipe>,
}

/// One mounted folder row: an optional fixed icon slot and its label.
struct FolderRow {
    prefix: Text,
    icon: Option<IconView>,
    label: Text,
    recipe: Option<IconRecipe>,
    tone: FolderTone,
    /// The recipe and runtime generation last mounted, so a repaint of
    /// unchanged icons does not re-upload their images.
    presented: Option<(IconRecipe, u64)>,
}

/// The mounted body kind.
enum Body {
    Empty,
    Message,
    Text { code: opentui::widget::Code, numbers: opentui::widget::LineNumbers },
    Markdown { markdown: Markdown },
    Folder { rows: Vec<FolderRow> },
    Image,
    Loading,
}

/// The geometry inputs the last layout applied, so header and notice changes
/// can resize the body without waiting for another layout effect.
#[derive(Debug, Clone, Copy)]
struct PreviewLayout {
    layout: ShellLayout,
    viewport: ShellViewport,
    terminal: TerminalSpace,
    ui_style: crate::config::UiStyle,
    notice_rows: u16,
}

/// The mounted preview widgets.
pub(crate) struct PreviewView {
    root: View,
    info: View,
    name: Text,
    path: Text,
    details: Text,
    rule: View,
    body: View,
    scroll: ScrollBox,
    bar: ThinBar,
    message: Text,
    image: IconView,
    loading: View,
    loading_icon: IconView,
    loading_label: Text,
    /// The blink animation, alive only while the loading body is mounted.
    /// The ticker follows the loading view, so it parks whenever it is hidden.
    loading_ticker: Option<AnimationTick>,
    theme: Theme,
    resolved: ResolvedTheme,
    mounted: Body,
    header_rows: u16,
    layout: Option<PreviewLayout>,
    wrap: WrapMode,
    body_width: u16,
    /// Whether branch connectors take their entry's color.
    tree_connector_color: bool,
    /// The widest mounted line in cells, measured when the body applies.
    widest: u16,
}

impl PreviewView {
    /// Build the preview pane.
    pub(crate) fn new(app: &App, theme: Theme, resolved: ResolvedTheme) -> Self {
        let name = Text::new(app, "Preview").fg(theme.muted).truncate(true).selectable(false);
        let path = Text::new(app, "").fg(theme.muted).truncate(true).selectable(false).visible(false);
        let details = Text::new(app, "").fg(theme.muted).truncate(true).selectable(false).visible(false);
        let rule =
            View::new(app).height(1).border(BorderStyle::Rounded).border_sides(Sides::TOP).border_color(theme.border);
        let info =
            View::new(app).column().height(PREVIEW_HEADER_ROWS).child(&name).child(&path).child(&details).child(&rule);

        let scroll = ScrollBox::new(app).grow(1.0);
        scroll.scrollbar_colors(theme.thumb, theme.track);
        scroll.visible(false);
        let bar = ThinBar::new(app, theme);
        let bar_for_scroll = bar.clone();
        // The native horizontal slider is a full-cell block; the thin bar
        // replaces it and follows every scroll source through this listener.
        let scroll =
            scroll.scrollbar_axes(false, true).on_scroll(move |_cx, event| bar_for_scroll.scrolled(event.position.0));
        bar.attach(&scroll);
        let message = Text::new(app, "No preview.").fg(theme.muted).wrap(WrapMode::Word).selectable(false);
        let image = IconView::new(app, 1, 1);
        let loading_icon = IconView::new(app, 4, 2);
        let loading_label = Text::new(app, loading_caption(0)).fg(theme.muted).selectable(false);
        let loading = View::new(app)
            .column()
            .grow(1.0)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .child(loading_icon.slot())
            .child(&loading_label)
            .visible(false);
        let body = View::new(app)
            .column()
            .grow(1.0)
            .child(&scroll)
            .child(bar.widget())
            .child(image.slot())
            .child(&message)
            .child(&loading);
        image.slot().visible(false);

        let root =
            View::new(app).column().width(32).bg(theme.surface).padding_x(1).focusable(true).child(&info).child(&body);

        Self {
            root,
            info,
            name,
            path,
            details,
            rule,
            body,
            scroll,
            bar,
            message,
            image,
            loading,
            loading_icon,
            loading_label,
            loading_ticker: None,
            theme,
            resolved,
            mounted: Body::Empty,
            header_rows: PREVIEW_HEADER_ROWS,
            layout: None,
            wrap: WrapMode::None,
            body_width: 0,
            tree_connector_color: false,
            widest: 0,
        }
    }

    /// The focusable region root.
    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    /// The image slot, for the thumbnail owner table to fill.
    pub(crate) fn image_mut(&mut self) -> &mut IconView {
        &mut self.image
    }

    /// The mounted preview image's pixels, for tests.
    #[cfg(test)]
    pub(crate) fn image_pixels(&self) -> Option<Vec<u8>> {
        self.image.mounted_pixels()
    }

    /// Repaint the header and reserve its rows.
    pub(crate) fn show_info(&mut self, paint: &InfoPaint<'_>) {
        self.name.set_text(paint.name.unwrap_or_default().to_owned());
        self.name.visible(paint.name.is_some());
        self.path.set_text(paint.path.unwrap_or_default().to_owned());
        self.path.visible(paint.path.is_some());
        self.details.set_text(paint.details.unwrap_or_default().to_owned());
        self.details.visible(paint.details.is_some());
        self.rule.visible(paint.divider);
        let rows = u16::from(paint.name.is_some())
            + u16::from(paint.path.is_some())
            + u16::from(paint.details.is_some())
            + u16::from(paint.divider);
        let changed = rows != self.header_rows;
        self.header_rows = rows;
        self.info.height(rows).visible(rows > 0);
        if changed && let Some(layout) = self.layout {
            self.apply_layout_inner(layout);
        }
    }

    /// Re-apply the stored layout with a new notice row count.
    pub(crate) fn set_notice_rows(&mut self, notice_rows: u16) {
        let Some(mut layout) = self.layout else { return };
        if layout.notice_rows == notice_rows {
            return;
        }
        layout.notice_rows = notice_rows;
        self.layout = Some(layout);
        self.apply_layout_inner(layout);
    }

    /// Mount a text body with its gutter widget.
    pub(crate) fn show_text(
        &mut self,
        app: &App,
        code: &opentui::widget::Code,
        numbers: &opentui::widget::LineNumbers,
    ) {
        self.reset_body();
        self.scroll.content_view().add(numbers);
        self.scroll.visible(true);
        self.mounted = Body::Text { code: code.clone(), numbers: numbers.clone() };
        self.apply_wrap(app);
        self.restyle_body();
    }

    /// Mount a Markdown body.
    pub(crate) fn show_markdown(&mut self, app: &App, markdown: &Markdown) {
        self.reset_body();
        self.scroll.content_view().add(markdown);
        self.scroll.visible(true);
        self.mounted = Body::Markdown { markdown: markdown.clone() };
        self.apply_wrap(app);
        self.restyle_body();
    }

    /// Mount folder rows, each with an optional fixed 2x1 icon slot.
    ///
    /// `tree_connector_color` decides whether branch glyphs take their entry's
    /// color or stay muted.
    pub(crate) fn show_folder_rows(&mut self, app: &App, rows: &[FolderRowSpec], tree_connector_color: bool) {
        self.reset_body();
        self.tree_connector_color = tree_connector_color;
        let mut mounted = Vec::with_capacity(rows.len());
        for spec in rows {
            let color = to_open_color(self.row_color(spec.tone));
            let prefix = Text::new(app, spec.prefix.clone()).selectable(false).wrap(WrapMode::None);
            prefix.fg(to_open_color(self.prefix_color(spec.tone)));
            let label = Text::new(app, spec.text.clone()).selectable(false);
            label.fg(color);
            let icon = spec.recipe.as_ref().map(|_| IconView::new(app, 2, 1));
            let root = View::new(app).row().height(1).align_items(Align::Center);
            root.add(&prefix);
            if let Some(icon) = &icon {
                root.add(icon.slot());
                // One cell between the icon and its label.
                root.add(&View::new(app).width(1));
            }
            root.add(&label);
            self.scroll.content_view().add(&root);
            mounted.push(FolderRow {
                prefix,
                icon,
                label,
                recipe: spec.recipe.clone(),
                tone: spec.tone,
                presented: None,
            });
        }
        self.scroll.visible(true);
        self.mounted = Body::Folder { rows: mounted };
        self.apply_wrap(app);
    }

    /// The label color for one folder-row tone.
    fn row_color(&self, tone: FolderTone) -> ThemeColor {
        match tone {
            FolderTone::Muted => self.resolved.text_muted,
            FolderTone::Folder => self.resolved.accent,
            FolderTone::File => self.resolved.text_base,
        }
    }

    /// The branch-connector color for one folder-row tone.
    ///
    /// Connectors stay muted unless the tree connector color setting is on.
    fn prefix_color(&self, tone: FolderTone) -> ThemeColor {
        if self.tree_connector_color { self.row_color(tone) } else { self.resolved.text_muted }
    }

    /// Present every mounted folder-row icon through the shared runtime.
    ///
    /// A settle repaint calls this again; the runtime cache makes repeat roles
    /// cheap, and a glyph mode paints the catalog glyph in the same slot.
    pub(crate) fn present_folder_icons(
        &mut self,
        runtime: &mut IconRuntime,
        settings: IconSettings,
        tint: ThemeColor,
        background: ThemeColor,
    ) {
        let Body::Folder { rows } = &mut self.mounted else {
            return;
        };
        let generation = runtime.generation();
        for row in rows {
            let (Some(icon), Some(recipe)) = (&mut row.icon, &row.recipe) else {
                continue;
            };
            // A mounted raster is re-presented only when the recipe, the
            // generation, or the slot itself changed. Without this every
            // settle would upload every visible icon again.
            let current = row.presented.as_ref().is_some_and(|(last, at)| last == recipe && *at == generation);
            if current && !icon.is_pending() {
                continue;
            }
            let request = IconRenderRequest::new(recipe, IconSlotSize::new(2, 1), settings, tint, background, false);
            if let Ok(presentation) = runtime.present(icon, request)
                && matches!(
                    presentation,
                    crate::icons::runtime::IconPresentation::Raster { .. }
                        | crate::icons::runtime::IconPresentation::Glyph { .. }
                )
            {
                row.presented = Some((recipe.clone(), generation));
            }
        }
    }

    /// Present the loading eye through the shared runtime, only while loading.
    ///
    /// The slot is the standard 2x1 semantic box, so glyph mode paints the
    /// catalog eye and raster mode keeps the same artwork.
    pub(crate) fn present_loading_icon(
        &mut self,
        runtime: &mut IconRuntime,
        settings: IconSettings,
        tint: ThemeColor,
        background: ThemeColor,
    ) {
        if !matches!(self.mounted, Body::Loading) {
            return;
        }
        let _ = runtime.present_semantic(
            &mut self.loading_icon,
            IconSemanticRequest::new(EYE_ROLE, IconSlotSize::new(4, 2), settings, tint, background, false),
        );
    }

    /// Mount the image slot.
    pub(crate) fn show_image(&mut self) {
        self.reset_body();
        self.image.slot().visible(true);
        self.mounted = Body::Image;
    }

    /// Mount one message in place of the body.
    pub(crate) fn show_message(&mut self, text: &str) {
        self.reset_body();
        self.message.set_text(text.to_owned());
        self.message.visible(true);
        self.mounted = Body::Message;
    }

    /// Mount the delayed loading indicator: the large eye over a spinning
    /// braille caption.
    pub(crate) fn show_loading(&mut self) {
        self.reset_body();
        let caption = self.loading_label.clone();
        let mut frame = 0u64;
        // The shared spinner cadence: 10 fps, one braille frame per tick.
        // `ticks` jumps after a late frame, so the cycle keeps its pace. A
        // fresh ticker per mount starts the caption at the first frame.
        self.loading_ticker = Some(self.loading.on_animation_tick(10.0, move |_cx, tick| {
            frame = frame.wrapping_add(tick.ticks);
            caption.set_text(loading_caption(u8::try_from(frame % 10).unwrap_or(0)));
        }));
        self.loading.visible(true);
        self.mounted = Body::Loading;
    }

    /// Clear the body but keep the persistent scroller.
    fn reset_body(&mut self) {
        self.scroll.content_view().clear();
        self.scroll.visible(false);
        self.image.slot().visible(false);
        self.message.visible(false);
        self.loading.visible(false);
        self.loading_ticker = None;
        self.loading_label.set_text(loading_caption(0));
        self.widest = 0;
        self.bar.measure(self.body_width, 0);
    }

    /// The line-number toggle for the mounted text, if any.
    pub(crate) fn set_line_numbers(&self, show: bool) {
        if let Body::Text { numbers, .. } = &self.mounted {
            numbers.show_line_numbers(show);
        }
    }

    /// The wrap mode for the mounted body.
    pub(crate) fn set_wrap(&mut self, app: &App, mode: LabelWrap) {
        self.wrap = match mode {
            LabelWrap::None => WrapMode::None,
            LabelWrap::Char => WrapMode::Char,
            LabelWrap::Word => WrapMode::Word,
        };
        self.apply_wrap(app);
    }

    /// Apply the current wrap mode to the mounted body and the scroller axes.
    fn apply_wrap(&mut self, app: &App) {
        let mut widest = 0u16;
        match &self.mounted {
            Body::Text { code, numbers } => {
                code.wrap(self.wrap);
                if self.wrap == WrapMode::None {
                    // Size the code to its widest line so the scroller can
                    // scroll sideways; the gutter keeps its own width.
                    code.grow(0.0);
                    let tab_width = code.buffer().info().map_or(4, |info| info.tab_width);
                    widest = widest_line(app, &code.code(), tab_width);
                    code.width(Length::Cells(f32::from(widest)));
                    numbers.width(Length::Auto);
                } else {
                    numbers.width(Length::Cells(f32::from(self.body_width)));
                    code.width(Length::Auto);
                    code.grow(1.0);
                }
            }
            Body::Folder { rows } => {
                for row in rows {
                    row.label.wrap(self.wrap);
                    let icon = if row.icon.is_some() { 3 } else { 0 };
                    let prefix = u16::try_from(row.prefix.info().width_max).unwrap_or(u16::MAX);
                    // An unwrapped row keeps its whole text so the scroller sees
                    // its width; a wrapped row takes the viewport and wraps there.
                    let width = if self.wrap == WrapMode::None {
                        u16::try_from(row.label.info().width_max).unwrap_or(u16::MAX)
                    } else {
                        self.body_width.saturating_sub(icon).saturating_sub(prefix)
                    };
                    row.label.width(Length::Cells(f32::from(width)));
                    widest = widest.max(prefix.saturating_add(icon).saturating_add(width));
                }
            }
            // Markdown wraps at its own width: give it the widest source line
            // when nothing should wrap, and the viewport when it should.
            Body::Markdown { markdown } => {
                let width = if self.wrap == WrapMode::None {
                    widest_line(app, &markdown.markdown(), 4)
                } else {
                    self.body_width
                };
                widest = width.max(1);
                markdown.width(Length::Cells(f32::from(widest)));
            }
            Body::Empty | Body::Message | Body::Image | Body::Loading => {}
        }
        self.widest = widest;
        self.bar.measure(self.body_width, widest);
        self.apply_scroll_axes();
    }

    /// Horizontal scrolling only when the widest mounted line overflows.
    fn apply_scroll_axes(&self) {
        let horizontal = self.wrap == WrapMode::None && self.widest > self.body_width;
        self.scroll.axes(horizontal, true);
    }

    /// Route one scroll action to the persistent body scroller.
    pub(crate) fn scroll(&self, action: ScrollAction) {
        self.scroll.perform(action);
        self.bar.scrolled(self.scroll.scroll_position().0);
    }

    /// Scroll the body back to the top for a new content key.
    pub(crate) fn reset_scroll(&self) {
        self.scroll.scroll_to(0.0, 0.0);
        self.bar.scrolled(0.0);
    }

    /// Restyle the mounted body and chrome from one resolved theme.
    pub(crate) fn apply_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.name.fg(theme.muted);
        self.path.fg(theme.muted);
        self.details.fg(theme.muted);
        self.rule.border_color(theme.border);
        self.message.fg(theme.muted);
        self.loading_label.fg(theme.muted);
        self.scroll.scrollbar_colors(theme.thumb, theme.track);
        self.bar.recolor(theme.thumb, theme.track);
        self.restyle_body();
    }

    /// Recolor the mounted body from the current theme and resolved palette.
    ///
    /// Every `show_*` mounts a fresh widget, so it calls this too: otherwise a
    /// body mounted after the last theme publish keeps the widget defaults
    /// until the next theme change.
    fn restyle_body(&mut self) {
        let resolved = self.resolved;
        match &self.mounted {
            Body::Text { code, numbers } => {
                let syntax = syntax_theme(&resolved);
                code.syntax_theme(syntax).fg(to_open_color(resolved.text_base));
                numbers.fg(to_open_color(resolved.text_faint));
            }
            Body::Markdown { markdown } => {
                let syntax = syntax_theme(&resolved);
                markdown.colors(MarkdownColors::from_theme(&self.theme)).syntax_theme(syntax);
            }
            Body::Folder { rows } => {
                for row in rows {
                    row.prefix.fg(to_open_color(self.prefix_color(row.tone)));
                    row.label.fg(to_open_color(self.row_color(row.tone)));
                }
            }
            Body::Empty | Body::Message | Body::Image | Body::Loading => {}
        }
    }

    /// Update the resolved theme used for later restyles.
    pub(crate) fn set_resolved_theme(&mut self, resolved: ResolvedTheme) {
        self.resolved = resolved;
    }

    /// Apply the region size, visibility, header row budget, and the rows the
    /// shell notice actually takes.
    pub(crate) fn apply_layout(
        &mut self,
        layout: ShellLayout,
        viewport: ShellViewport,
        terminal: TerminalSpace,
        ui_style: crate::config::UiStyle,
        _header_rows: u16,
        notice_rows: u16,
    ) {
        let inputs = PreviewLayout { layout, viewport, terminal, ui_style, notice_rows };
        self.layout = Some(inputs);
        self.apply_layout_inner(inputs);
    }

    /// Size the body from the actual painted header rows and notice rows.
    fn apply_layout_inner(&mut self, inputs: PreviewLayout) {
        let PreviewLayout { layout, viewport, terminal, ui_style, notice_rows } = inputs;
        let header_rows = self.header_rows;
        let (width, height) = layout.preview_content_size(viewport, terminal, ui_style, header_rows, notice_rows);
        let vertical_chrome = match ui_style {
            crate::config::UiStyle::Solid => 0,
            crate::config::UiStyle::Outline => 2,
        };
        self.root
            .visible(layout.shows_preview())
            .width(layout.preview_width())
            .height(height.saturating_add(header_rows).saturating_add(vertical_chrome));
        self.image.reserve_thumbnail_slot(width.max(1), height.max(1));
        self.body.width(width);
        self.body_width = width;
        let mut widest = self.widest;
        if self.wrap != WrapMode::None {
            match &self.mounted {
                Body::Text { numbers, .. } => {
                    numbers.width(Length::Cells(f32::from(width)));
                }
                Body::Folder { rows } => {
                    for row in rows {
                        let icon = if row.icon.is_some() { 3 } else { 0 };
                        let prefix = u16::try_from(row.prefix.info().width_max).unwrap_or(u16::MAX);
                        row.label.width(Length::Cells(f32::from(width.saturating_sub(icon).saturating_sub(prefix))));
                    }
                }
                // Markdown wraps at the viewport, so a resize must move its
                // width with the body instead of leaving the old one behind.
                Body::Markdown { markdown } => {
                    widest = width.max(1);
                    markdown.width(Length::Cells(f32::from(widest)));
                }
                Body::Empty | Body::Message | Body::Image | Body::Loading => {}
            }
        }
        self.widest = widest;
        self.bar.measure(width, widest);
        self.apply_scroll_axes();
    }

    /// Apply the chrome style and surface fill.
    pub(crate) fn apply_surface(&mut self, chrome: Color, border: Color, border_sides: Sides) {
        self.root.bg(chrome).border_color(border).border(BorderStyle::Rounded).border_sides(border_sides);
        self.info.bg(chrome);
        self.body.bg(chrome);
    }

    /// The mounted body kind, for tests.
    #[cfg(test)]
    pub(crate) fn body_kind(&self) -> &'static str {
        match self.mounted {
            Body::Empty => "empty",
            Body::Message => "message",
            Body::Text { .. } => "text",
            Body::Markdown { .. } => "markdown",
            Body::Folder { .. } => "folder",
            Body::Image => "image",
            Body::Loading => "loading",
        }
    }

    /// The mounted scroll widget, for tests.
    #[cfg(test)]
    pub(crate) fn scroll_widget(&self) -> &ScrollBox {
        &self.scroll
    }

    /// The mounted entry icon x positions, for tests.
    #[cfg(test)]
    pub(crate) fn folder_icon_xs(&self) -> Vec<f64> {
        match &self.mounted {
            Body::Folder { rows } => {
                rows.iter().filter_map(|row| row.icon.as_ref()).map(|icon| icon.slot().rect().screen_x).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Whether the header is shown, for tests.
    #[cfg(test)]
    pub(crate) fn info_shown(&self) -> bool {
        self.info.is_shown()
    }

    /// The name text, for tests.
    #[cfg(test)]
    pub(crate) fn name_text(&self) -> String {
        self.name.text()
    }

    /// The row count the header reserved, for tests.
    #[cfg(test)]
    pub(crate) fn header_height(&self) -> u16 {
        self.header_rows
    }

    /// The mounted folder rows that own an icon slot, for tests.
    #[cfg(test)]
    pub(crate) fn folder_icon_count(&self) -> usize {
        match &self.mounted {
            Body::Folder { rows } => rows.iter().filter(|row| row.icon.is_some()).count(),
            _ => 0,
        }
    }

    /// Whether the loading eye slot is drawn, for tests.
    #[cfg(test)]
    pub(crate) fn loading_icon_shown(&self) -> bool {
        self.loading_icon.slot().is_shown()
    }

    /// The loading eye slot's laid-out box, for tests.
    #[cfg(test)]
    pub(crate) fn loading_icon_rect(&self) -> opentui::prelude::Rect {
        self.loading_icon.slot().rect()
    }

    /// The loading caption text, for tests.
    #[cfg(test)]
    pub(crate) fn loading_label_text(&self) -> String {
        self.loading_label.text()
    }
}

/// The widest display line of a text body, in cells.
///
/// Tabs expand to the buffer's tab stops first, then the app's width method
/// measures each line, so a wide glyph counts its cells and not its bytes.
fn widest_line(app: &App, text: &str, tab_width: u32) -> u16 {
    let context = app.session().context();
    let method = app.width_method();
    let measure = crate::text::measure_with(|value| context.text_width(value, method).ok());
    let widest = text.split('\n').map(|line| measure(&expand_tabs(line, tab_width, &measure))).max().unwrap_or(0);
    u16::try_from(widest).unwrap_or(u16::MAX)
}

/// Expand tabs to the next tab stop, measuring the columns before each one.
fn expand_tabs(line: &str, tab_width: u32, measure: &dyn Fn(&str) -> u32) -> String {
    if !line.contains('\t') {
        return line.to_owned();
    }
    let tab = tab_width.max(1);
    let mut out = String::with_capacity(line.len());
    let mut column = 0u32;
    let mut chunk_start = 0usize;
    for (index, character) in line.char_indices() {
        if character != '\t' {
            continue;
        }
        let chunk = &line[chunk_start..index];
        out.push_str(chunk);
        column = column.saturating_add(measure(chunk));
        let spaces = tab - column % tab;
        out.extend(std::iter::repeat_n(' ', usize::try_from(spaces).unwrap_or(0)));
        column = column.saturating_add(spaces);
        chunk_start = index + 1;
    }
    out.push_str(&line[chunk_start..]);
    out
}

/// Build the syntax palette from the resolved theme's syntax colors.
fn syntax_theme(resolved: &ResolvedTheme) -> SyntaxTheme {
    let fg = |color: crate::theme::Color| Style::new().fg(to_open_color(color));
    let bold = |color: crate::theme::Color| fg(color).bold();
    let italic = |color: crate::theme::Color| fg(color).italic();
    SyntaxTheme::new()
        // Uncaptured text keeps the pane's normal text color instead of the
        // terminal default, which is what made mixed captures look patchy.
        .style("default", fg(resolved.text_base))
        .style("comment", italic(resolved.syntax_comment))
        .style("comment.documentation", italic(resolved.syntax_comment))
        .style("keyword", fg(resolved.syntax_keyword))
        .style("keyword.function", fg(resolved.syntax_function))
        .style("keyword.operator", fg(resolved.syntax_operator))
        .style("keyword.import", fg(resolved.syntax_keyword))
        .style("keyword.directive", fg(resolved.syntax_keyword))
        .style("conditional", fg(resolved.syntax_keyword))
        .style("repeat", fg(resolved.syntax_keyword))
        .style("include", fg(resolved.syntax_keyword))
        .style("exception", fg(resolved.syntax_keyword))
        .style("string", fg(resolved.syntax_string))
        .style("string.escape", fg(resolved.syntax_operator))
        .style("string.special", fg(resolved.syntax_type))
        .style("number", fg(resolved.syntax_number))
        .style("constant", fg(resolved.syntax_number))
        .style("constant.builtin", fg(resolved.syntax_number))
        .style("boolean", fg(resolved.syntax_number))
        .style("type", fg(resolved.syntax_type))
        .style("type.builtin", fg(resolved.syntax_type))
        .style("type.qualifier", fg(resolved.syntax_keyword))
        .style("attribute", fg(resolved.syntax_type))
        .style("label", fg(resolved.syntax_type))
        .style("namespace", fg(resolved.syntax_type))
        .style("tag", fg(resolved.syntax_type))
        .style("function", fg(resolved.syntax_function))
        .style("function.method", fg(resolved.syntax_function))
        .style("function.macro", fg(resolved.syntax_function))
        .style("constructor", fg(resolved.syntax_function))
        .style("property", fg(resolved.syntax_property))
        .style("field", fg(resolved.syntax_property))
        .style("variable", fg(resolved.syntax_variable))
        .style("variable.parameter", fg(resolved.syntax_variable))
        .style("variable.builtin", fg(resolved.syntax_property))
        .style("operator", fg(resolved.syntax_operator))
        .style("punctuation", fg(resolved.syntax_punctuation))
        .style("punctuation.bracket", fg(resolved.text_muted))
        .style("punctuation.delimiter", fg(resolved.text_muted))
        // Markdown's own grammar uses text.* and markup.* names.
        .style("text.title", bold(resolved.accent))
        .style("text.literal", fg(resolved.syntax_string))
        .style("text.reference", fg(resolved.syntax_operator))
        .style("text.emphasis", italic(resolved.text_base))
        .style("text.strong", bold(resolved.text_base))
        .style("text.uri", fg(resolved.syntax_operator))
        .style("text.raw", fg(resolved.syntax_string))
        .style("markup.heading", bold(resolved.accent))
        .style("markup.bold", bold(resolved.text_base))
        .style("markup.italic", italic(resolved.text_base))
        .style("markup.raw", fg(resolved.syntax_string))
        .style("markup.link", fg(resolved.syntax_operator))
        .style("markup.list", fg(resolved.syntax_keyword))
}

#[cfg(test)]
mod tests {
    use super::{FolderRowSpec, FolderTone, InfoPaint, PreviewView};
    use crate::browser::geometry::WrapMode;
    use crate::icons::IconRecipe;
    use crate::shell::layout::screen_cell;
    use crate::theme::{TerminalThemeInput, ThemeOverrides, ThemeSettings, resolve};
    use opentui::prelude::{Container, ScrollAction, Widget};
    use opentui::testing::{Capture, TestApp};
    use opentui::widget::{Code, LineNumbers};

    fn build(app: &TestApp) -> PreviewView {
        let resolved = *resolve(&ThemeSettings::default(), &TerminalThemeInput::new())
            .expect("the default theme resolves")
            .theme();
        PreviewView::new(app, app.theme(), resolved)
    }

    fn lay_out_at(view: &mut PreviewView, header_rows: u16, preview_width: u16) {
        let viewport = crate::shell::layout::ShellViewport { width: 120, height: 24 };
        view.apply_layout(
            crate::shell::layout::ShellLayout::calculate(
                viewport,
                true,
                24,
                true,
                preview_width,
                crate::config::TERMINAL_HEIGHT_DEFAULT,
            ),
            viewport,
            crate::shell::layout::TerminalSpace::Closed,
            crate::config::UiStyle::Solid,
            header_rows,
            1,
        );
    }

    fn lay_out(view: &mut PreviewView, header_rows: u16) {
        lay_out_at(view, header_rows, 40);
    }

    fn cell_with_symbol<'a>(frame: &'a Capture, symbol: &str) -> &'a opentui::testing::Cell {
        (0..frame.height)
            .find_map(|y| {
                (0..frame.width).find_map(|x| {
                    let cell = frame.cell(x, y)?;
                    (cell.symbol == symbol).then_some(cell)
                })
            })
            .expect("the symbol paints")
    }

    /// The first column of the thin bar's thumb.
    fn thin_thumb_start(frame: &Capture, thumb: opentui::prelude::Color) -> u32 {
        let row = (0..frame.height)
            .find(|&y| (0..frame.width).any(|x| frame.cell(x, y).is_some_and(|cell| cell.symbol == "▄")))
            .expect("the thin bar paints");
        (0..frame.width)
            .find(|&x| frame.cell(x, row).is_some_and(|cell| cell.symbol == "▄" && cell.fg == thumb))
            .expect("the thumb paints")
    }

    #[test]
    fn the_thin_bar_follows_the_horizontal_scroll_and_hides_when_everything_fits() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let long = Code::new(&app).set_code("x".repeat(400));
        let numbers = LineNumbers::new(&app, &long);
        view.show_text(&app, &long, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let thumb = app.theme().thumb;
        let first = thin_thumb_start(&app.render(), thumb);
        for _ in 0..80 {
            view.scroll(ScrollAction::Right);
        }
        let _ = app.render();
        assert!(thin_thumb_start(&app.render(), thumb) > first, "the thumb follows the scroll offset");

        let short = Code::new(&app).set_code("short");
        let numbers = LineNumbers::new(&app, &short);
        view.show_text(&app, &short, &numbers);
        let _ = app.render();
        assert!(view.bar.label().is_empty(), "a line that fits hides the thin bar");
    }

    #[test]
    fn a_track_press_pages_one_viewport_and_never_jumps_to_the_end() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let long = Code::new(&app).set_code("x".repeat(400));
        let numbers = LineNumbers::new(&app, &long);
        view.show_text(&app, &long, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();
        let rect = view.bar.widget().rect();
        let (left, top, width) =
            (screen_cell(rect.screen_x), screen_cell(rect.screen_y), screen_cell(f64::from(rect.width)));
        let max = view.scroll_widget().content_view().rect().width - rect.width;

        app.click(left + width - 2, top);
        let paged = view.scroll_widget().scroll_position().0;
        assert_eq!(paged, f64::from(width), "a track press moves exactly one viewport");
        assert!(paged < f64::from(max), "a middle track press does not clamp to the maximum");

        app.click(left + 1, top);
        assert_eq!(view.scroll_widget().scroll_position().0, 0.0, "the left track pages back");
    }

    #[test]
    fn the_bar_arrows_step_and_a_thumb_press_does_not_move_the_view() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let long = Code::new(&app).set_code("x".repeat(400));
        let numbers = LineNumbers::new(&app, &long);
        view.show_text(&app, &long, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();
        let rect = view.bar.widget().rect();
        let (left, top, width) =
            (screen_cell(rect.screen_x), screen_cell(rect.screen_y), screen_cell(f64::from(rect.width)));

        app.click(left + 1, top);
        assert_eq!(view.scroll_widget().scroll_position().0, 0.0, "pressing the thumb only grabs it");

        app.click(left + width - 1, top);
        let stepped = view.scroll_widget().scroll_position().0;
        assert_eq!(stepped, f64::from(width) / 2.0, "the right arrow steps half a viewport");
        app.click(left, top);
        assert_eq!(view.scroll_widget().scroll_position().0, 0.0, "the left arrow steps back");
    }

    #[test]
    fn dragging_the_thumb_scrolls_proportionally() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let long = Code::new(&app).set_code("x".repeat(400));
        let numbers = LineNumbers::new(&app, &long);
        view.show_text(&app, &long, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();
        let rect = view.bar.widget().rect();
        let (left, top) = (screen_cell(rect.screen_x), screen_cell(rect.screen_y));

        app.drag((left + 1, top), (left + 20, top));
        let dragged = view.scroll_widget().scroll_position().0;
        assert!(dragged > 0.0, "dragging the thumb scrolls");
        assert!(dragged < 400.0, "the drag follows the thumb, it does not jump to the end");
    }

    #[test]
    fn a_resize_that_fits_the_content_hides_the_bar() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("x".repeat(100));
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        lay_out_at(&mut view, 0, 40);
        app.root().add(view.root());
        let _ = app.render();
        assert!(!view.bar.label().is_empty(), "the overflowing body shows the bar");

        lay_out_at(&mut view, 0, 120);
        let _ = app.render();
        assert!(view.bar.label().is_empty(), "a resize that fits the content hides the bar");
    }

    #[test]
    fn the_placeholder_title_paints_in_its_region() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        lay_out(&mut view, super::PREVIEW_HEADER_ROWS);
        app.root().add(view.root());
        let frame = app.render();
        assert!(frame.text().contains("Preview"), "the placeholder title paints:\n{}", frame.text());
        assert!(frame.text().contains("No preview."), "the empty message paints:\n{}", frame.text());
    }

    #[test]
    fn the_header_paints_the_name_and_the_rule() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_info(&InfoPaint { name: Some("report.md"), divider: true, ..InfoPaint::default() });
        lay_out(&mut view, 2);
        app.root().add(view.root());
        let frame = app.render();
        assert!(view.info_shown());
        assert_eq!(view.name_text(), "report.md");
        assert_eq!(view.header_height(), 2, "the name and the divider");
        assert!(frame.text().contains('─'), "the divider paints as a rule:\n{}", frame.text());
    }

    #[test]
    fn the_layout_uses_the_actual_painted_header_rows() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_info(&InfoPaint { name: Some("report.md"), ..InfoPaint::default() });
        assert_eq!(view.header_height(), 1);
        // The caller's stale budget says two rows; the one painted row wins.
        lay_out(&mut view, super::PREVIEW_HEADER_ROWS);
        app.root().add(view.root());
        let _ = app.render();
        let body = view.body.rect();
        let root = view.root().rect();
        assert_eq!(root.height, body.height + 1.0, "the body loses only the painted header row: {root:?} {body:?}");
    }

    #[test]
    fn a_notice_row_change_relayouts_the_preview() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_info(&InfoPaint { name: Some("report.md"), divider: true, ..InfoPaint::default() });
        lay_out(&mut view, 2);
        app.root().add(view.root());
        let _ = app.render();
        let before = view.root().rect().height;
        view.set_notice_rows(0);
        let _ = app.render();
        assert_eq!(view.root().rect().height, before + 1.0, "a hidden notice returns one row to the preview");
        view.set_notice_rows(1);
        let _ = app.render();
        assert_eq!(view.root().rect().height, before, "showing the notice takes the row again");
    }

    #[test]
    fn info_none_hides_every_header_row() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_info(&InfoPaint::default());
        let _ = app.render();
        assert!(!view.info_shown(), "no header row is painted");
    }

    #[test]
    fn a_text_body_paints_its_code_beside_the_gutter() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("fn main() { let token = 42; }");
        let numbers = LineNumbers::new(&app, &code);
        numbers.show_line_numbers(true);
        view.show_text(&app, &code, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let frame = app.render();
        assert!(frame.text().contains("fn main()"), "the code column paints, not only the gutter:\n{}", frame.text());
        assert!(frame.text().contains("token"), "the line paints whole:\n{}", frame.text());
    }

    #[test]
    fn a_mounted_code_body_is_highlighted_without_a_theme_change() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("fn main() {}").filetype(Some("rust"));
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let frame = app.render();
        assert_eq!(
            cell_with_symbol(&frame, "f").fg,
            crate::shell::theme_adapter::to_open_color(view.resolved.syntax_keyword),
            "the keyword takes its capture style on first mount, not only after a theme change"
        );
    }

    #[test]
    fn a_text_body_mounts_the_gutter_and_a_message_replaces_it() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("fn main() {}");
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        let _ = app.render();
        assert_eq!(view.body_kind(), "text");
        assert!(view.scroll_widget().is_shown());

        view.show_message("Binary file");
        let _ = app.render();
        assert_eq!(view.body_kind(), "message");
        assert!(!view.scroll_widget().is_shown(), "the message replaces the scroller");
    }

    #[test]
    fn folder_rows_mount_in_the_persistent_scroller() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let rows = [
            FolderRowSpec {
                prefix: String::new(), text: "├─ src/".to_owned(), tone: FolderTone::Folder, recipe: None
            },
            FolderRowSpec {
                prefix: String::new(),
                text: "└─ main.rs".to_owned(),
                tone: FolderTone::File,
                recipe: None,
            },
        ];
        view.show_folder_rows(&app, &rows, false);
        let _ = app.render();
        assert_eq!(view.body_kind(), "folder");
    }

    #[test]
    fn connectors_stay_muted_until_the_color_setting_is_on() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let rows = [FolderRowSpec {
            prefix: "├─ ".to_owned(),
            text: "src/".to_owned(),
            tone: FolderTone::Folder,
            recipe: None,
        }];

        view.show_folder_rows(&app, &rows, false);
        assert_eq!(view.prefix_color(FolderTone::Folder), view.resolved.text_muted, "off keeps connectors muted");
        assert_eq!(view.row_color(FolderTone::Folder), view.resolved.accent, "the label keeps its tone");

        view.show_folder_rows(&app, &rows, true);
        assert_eq!(view.prefix_color(FolderTone::Folder), view.resolved.accent, "on follows the entry tone");
    }

    #[test]
    fn a_folder_row_reserves_its_icon_slot() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let rows = [
            FolderRowSpec {
                prefix: String::new(),
                text: "├─ src/".to_owned(),
                tone: FolderTone::Folder,
                recipe: Some(IconRecipe::ProceduralFile {
                    extension: "rs".to_owned(),
                    category: crate::icons::FileCategory::Code,
                }),
            },
            FolderRowSpec {
                prefix: String::new(),
                text: "└─ main.rs".to_owned(),
                tone: FolderTone::File,
                recipe: None,
            },
        ];
        view.show_folder_rows(&app, &rows, false);
        assert_eq!(view.folder_icon_count(), 1, "only a row with a recipe gets a slot");
    }

    #[test]
    fn an_entry_icon_follows_its_tree_prefix() {
        use super::{FolderRowSpec, FolderTone};
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let rows = [FolderRowSpec {
            prefix: "│  ├─ ".to_owned(),
            text: "main.rs".to_owned(),
            tone: FolderTone::File,
            recipe: Some(IconRecipe::ProceduralFile {
                extension: "rs".to_owned(),
                category: crate::icons::FileCategory::Code,
            }),
        }];
        view.show_folder_rows(&app, &rows, false);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();
        let x = view.folder_icon_xs()[0];
        assert!(x >= 1.0 + 5.0, "the icon starts after the prefix and the pane padding, at {x}");
    }

    #[test]
    fn the_horizontal_bar_stays_off_when_every_line_fits() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("short");
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();
        view.scroll(ScrollAction::Right);
        let _ = app.render();
        assert_eq!(view.scroll_widget().scroll_position().0, 0.0, "a line that fits does not scroll sideways");
    }

    #[test]
    fn a_long_code_line_scrolls_horizontally_and_wrap_disables_it() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let long = "x".repeat(200);
        let code = Code::new(&app).set_code(long);
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();

        view.scroll(ScrollAction::Right);
        let _ = app.render();
        assert!(view.scroll_widget().scroll_position().0 > 0.0, "an unwrapped long line overflows sideways");

        view.set_wrap(&app, WrapMode::Word);
        let _ = app.render();
        view.scroll(ScrollAction::Right);
        let _ = app.render();
        assert_eq!(view.scroll_widget().scroll_position().0, 0.0, "wrapping turns horizontal scrolling off");
        assert!(view.bar.label().is_empty(), "wrapping hides the thin bar");
    }

    #[test]
    fn folder_rows_wrap_and_scroll_with_the_same_setting() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let rows = [
            FolderRowSpec { prefix: String::new(), text: "└─ ".to_owned(), tone: FolderTone::File, recipe: None },
            FolderRowSpec { prefix: String::new(), text: "y".repeat(200), tone: FolderTone::File, recipe: None },
        ];
        view.show_folder_rows(&app, &rows, false);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();

        let _ = app.render();
        view.scroll(ScrollAction::Right);
        let _ = app.render();
        assert!(view.scroll_widget().scroll_position().0 > 0.0, "unwrapped folder lines overflow sideways");

        view.set_wrap(&app, WrapMode::Word);
        let _ = app.render();
        view.scroll(ScrollAction::Right);
        let _ = app.render();
        assert_eq!(view.scroll_widget().scroll_position().0, 0.0, "wrapping turns horizontal scrolling off");
    }

    #[test]
    fn markdown_takes_the_wrap_mode_as_its_width() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let markdown = opentui::widget::Markdown::new(&app).set_markdown("alpha ".repeat(40));
        view.show_markdown(&app, &markdown);
        lay_out(&mut view, 0);
        view.set_wrap(&app, WrapMode::None);
        app.root().add(view.root());
        let _ = app.render();
        let unwrapped = markdown.rect().width;

        view.set_wrap(&app, WrapMode::Word);
        let _ = app.render();
        assert!(markdown.rect().width < unwrapped, "wrapping narrows the Markdown to the viewport");
    }

    #[test]
    fn a_wrapped_markdown_body_follows_the_body_width_on_resize() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let markdown = opentui::widget::Markdown::new(&app).set_markdown("alpha ".repeat(40));
        view.show_markdown(&app, &markdown);
        lay_out(&mut view, 0);
        view.set_wrap(&app, WrapMode::Word);
        app.root().add(view.root());
        let _ = app.render();
        let narrow = markdown.rect().width;

        lay_out_at(&mut view, 0, 60);
        let _ = app.render();
        assert_eq!(markdown.rect().width, narrow + 20.0, "a wrapped Markdown follows the wider body");
    }

    #[test]
    fn a_theme_change_recolors_the_folder_row_prefix() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let rows = [FolderRowSpec {
            prefix: "¶ ".to_owned(),
            text: "src/".to_owned(),
            tone: FolderTone::Folder,
            recipe: None,
        }];
        view.show_folder_rows(&app, &rows, true);
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let before = cell_with_symbol(&app.render(), "¶").fg;

        let mut overrides = ThemeOverrides::default();
        overrides.set("accent", crate::theme::Color::from_rgb(0xff, 0x00, 0x88)).expect("accent is a flat override");
        let mut settings = ThemeSettings::default();
        settings.set_overrides(overrides);
        let resolved = *resolve(&settings, &TerminalThemeInput::new()).expect("the changed theme resolves").theme();
        view.set_resolved_theme(resolved);
        view.apply_theme(app.theme());

        let after = cell_with_symbol(&app.render(), "¶").fg;
        assert_ne!(after, before, "the prefix follows the changed accent");
        assert_eq!(after, super::to_open_color(resolved.accent), "the prefix takes its row tone");
    }

    #[test]
    fn showing_loading_hides_the_scroller_and_a_message_replaces_it() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("fn main() {}");
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        assert!(view.scroll_widget().is_shown());

        view.show_loading();
        let _ = app.render();
        assert_eq!(view.body_kind(), "loading");
        assert!(view.loading_icon_shown(), "the eye is the loading body");
        assert!(!view.scroll_widget().is_shown(), "loading replaces the scroller");

        view.show_message("Binary file");
        let _ = app.render();
        assert_eq!(view.body_kind(), "message");
        assert!(!view.loading_icon_shown(), "a message clears the loading view");
    }

    #[test]
    fn the_loading_eye_is_horizontally_centered_in_the_body() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_loading();
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();

        let icon = view.loading_icon_rect();
        let loading = view.loading.rect();
        let icon_center = icon.screen_x + f64::from(icon.width) / 2.0;
        let body_center = loading.screen_x + f64::from(loading.width) / 2.0;
        assert!((icon_center - body_center).abs() <= 0.5, "the 2x1 eye is centered: {icon_center} vs {body_center}");
    }

    #[test]
    fn a_theme_change_keeps_the_loading_body_and_recolors_its_caption() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_loading();
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let before = cell_with_symbol(&app.render(), "L").fg;

        let mut theme = app.theme();
        theme.muted = opentui::prelude::Color::RED;
        view.apply_theme(theme);
        let after = cell_with_symbol(&app.render(), "L").fg;

        assert_eq!(view.body_kind(), "loading", "a theme change never unmounts the body");
        assert_ne!(after, before, "the caption follows the changed muted color");
        assert_eq!(after, opentui::prelude::Color::RED);
    }

    #[test]
    fn the_loading_caption_spins_braille_frames_while_the_eye_stays() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        view.show_loading();
        lay_out(&mut view, 0);
        app.root().add(view.root());
        let _ = app.render();
        assert!(view.loading_icon_shown(), "the eye is the loading logo");
        let eye = view.loading_icon_rect();
        assert!(eye.width > 0.0 && eye.height > 0.0, "the eye owns a real box: {eye:?}");
        let first = view.loading_label_text();
        assert!(first.starts_with('⠋'), "the caption starts on the first braille frame: {first:?}");

        app.idle(std::time::Duration::from_millis(100));
        assert_ne!(view.loading_label_text(), first, "a tick advances the braille spinner");
        assert_eq!(view.loading_icon_rect(), eye, "the eye never moves while the caption spins");

        app.idle(std::time::Duration::from_millis(900));
        assert_eq!(view.loading_label_text(), first, "ten ticks complete the cycle");
        assert_eq!(view.loading_icon_rect(), eye, "the eye is still in the same box");
    }

    #[test]
    fn a_theme_change_restyles_the_mounted_code_without_unmounting_it() {
        let app = TestApp::new(120, 24);
        let mut view = build(&app);
        let code = Code::new(&app).set_code("let x = 1;");
        let numbers = LineNumbers::new(&app, &code);
        view.show_text(&app, &code, &numbers);
        let mut theme = app.theme();
        theme.foreground = opentui::prelude::Color::RED;
        view.apply_theme(theme);
        let _ = app.render();
        assert_eq!(view.body_kind(), "text", "the same body stays mounted");
    }
}
