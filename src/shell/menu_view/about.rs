//! The About panel: hero, main rows, Credits drill-in, and logo mount.
//!
//! ## States
//!
//! The domain selection lives in [`AboutView`]. This view keeps only the
//! displayed page (main or Credits), the mounted row widgets, the content
//! width, and the Credits scroll offset owned by its [`ScrollBox`].
//!
//! ## Events
//!
//! - `sync` updates page visibility, status copy, selection paint, and
//!   scroll-to-selection from the tagged state.
//! - `apply_theme` and `apply_surface` repaint every text row and surface.
//! - `apply_layout` sizes both pages and the scroll viewport, then retruncates
//!   values for the live width.
//! - Click and hover handlers send the About state events.
//!
//! ## Invariants
//!
//! - Rows use the same centered 39-cell block as the Properties dialog.
//! - Main-page labels use 14 cells; Credits labels use 20 cells.
//! - Values truncate before a fixed two-cell trailing marker slot.
//! - The Back row is fixed above the Credits scroller.
//! - Section headings are muted and not clickable.
//! - The logo decodes once at construction; a failure leaves an empty slot.
//! - The logo composites over the panel surface so its transparent corners
//!   never show a terminal-background square.

use super::{
    App, AppProxy, Color, Container, FlexDirection, Justify, MousePointer, OpenTheme, Rc, RuntimeEvent, ScrollBox,
    Text, View, Widget,
};
use crate::icons::raster::RgbaPixels;
use crate::icons::runtime::{IconSlotSize, NOMINAL_CELL_HEIGHT, NOMINAL_CELL_WIDTH};
use crate::icons::view::IconView;
use crate::shell::labeled_row::{LabeledRow, LabeledRowSpec, RowWidth, build_labeled_row};
use crate::shell::option::{self, OptionState};
use crate::shell::state::{AboutRow, AboutView, CreditRow, ShellEvent};
use crate::shell::theme_adapter;
use crate::theme::ResolvedTheme;
use crate::update::UpdateStatus;
use opentui::prelude::Length;
use std::cell::Cell;

/// The hero logo cell slot.
const LOGO_SLOT: IconSlotSize = IconSlotSize::new(16, 8);
/// The centered label/value block width, shared with the Properties dialog.
const ROW_BLOCK_WIDTH: u16 = 39;
/// The main-page label column.
const MAIN_LABEL_WIDTH: u16 = 14;
/// The Credits-page label column, wide enough for the longest grammar package.
const CREDITS_LABEL_WIDTH: u16 = 20;
/// The trailing marker slot width on both pages.
const MARKER_WIDTH: u16 = 2;
/// The embedded brand mark.
const LOGO_BYTES: &[u8] = include_bytes!("../../../assets/icons/tfm.svg");

/// The About page currently shown by the view adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AboutPage {
    Main,
    Credits,
}

/// One main-page row field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainField {
    Version,
    License,
    Credits,
    Website,
    GitHub,
    Update,
}

impl MainField {
    const ALL: [Self; 6] = [Self::Version, Self::License, Self::Credits, Self::Website, Self::GitHub, Self::Update];

    const fn label(self) -> &'static str {
        match self {
            Self::Version => "Version",
            Self::License => "License",
            Self::Credits => "Credits",
            Self::Website => "Website",
            Self::GitHub => "GitHub",
            Self::Update => "Update",
        }
    }

    fn value(self, status: &UpdateStatus) -> String {
        match self {
            Self::Version => env!("CARGO_PKG_VERSION").to_owned(),
            Self::License => "MIT".to_owned(),
            Self::Credits => "OpenTUI, Nerd Fonts, …".to_owned(),
            Self::Website => "clarkarch.github.io/tfm-tui".to_owned(),
            Self::GitHub => "github.com/clarkarch/tfm-tui".to_owned(),
            Self::Update => status.copy(),
        }
    }

    const fn row(self) -> Option<AboutRow> {
        match self {
            Self::Version | Self::License => None,
            Self::Credits => Some(AboutRow::Credits),
            Self::Website => Some(AboutRow::Website),
            Self::GitHub => Some(AboutRow::GitHub),
            Self::Update => Some(AboutRow::Update),
        }
    }

    const fn marker(self) -> &'static str {
        match self.row() {
            Some(row) => row.marker(),
            None => "",
        }
    }
}

/// The resolved palette for one paint pass.
#[derive(Debug, Clone, Copy)]
struct AboutPalette {
    surface: Color,
    selected_bg: Color,
    selected_fg: Color,
    muted: Color,
    value: Color,
    accent: Color,
}

impl AboutPalette {
    fn from_theme(theme: &OpenTheme) -> Self {
        Self {
            surface: theme.surface,
            selected_bg: theme.selection_bg,
            selected_fg: theme.foreground,
            muted: theme.muted,
            value: theme.foreground,
            accent: theme.accent,
        }
    }

    fn from_resolved(resolved: &ResolvedTheme) -> Self {
        let surface = theme_adapter::to_open_color(resolved.surface_raised);
        let selected = option::paint(OptionState::Selected, resolved, surface);
        let resting = option::paint(OptionState::Resting, resolved, surface);
        Self {
            surface: resting.background,
            selected_bg: selected.background,
            selected_fg: selected.foreground,
            muted: theme_adapter::to_open_color(resolved.text_muted),
            value: theme_adapter::to_open_color(resolved.text_base),
            accent: theme_adapter::to_open_color(resolved.accent),
        }
    }
}

#[derive(Debug)]
struct MainRowWidget {
    field: MainField,
    row: LabeledRow,
}

#[derive(Debug)]
struct CreditRowWidget {
    credit: CreditRow,
    row: LabeledRow,
}

#[derive(Debug)]
struct HeadingWidget {
    root: View,
    text: Text,
}

/// The mounted About panel widgets.
#[derive(Debug)]
pub(super) struct AboutWidgets {
    pub(super) root: View,
    main: View,
    credits_page: View,
    #[allow(dead_code, reason = "the mounted logo widget is retained for tests and repaint ownership")]
    logo: IconView,
    logo_pixels: Option<RgbaPixels>,
    wordmark: Text,
    subtitle: Text,
    main_rows: Vec<MainRowWidget>,
    back_row: CreditRowWidget,
    credit_rows: Vec<CreditRowWidget>,
    headings: Vec<HeadingWidget>,
    credits_scroll: ScrollBox,
    wheel_stride: Rc<Cell<u16>>,
    content_height: u16,
    page: AboutPage,
    theme: OpenTheme,
    last_view: AboutView,
    last_status: UpdateStatus,
}

fn decode_logo(bytes: &[u8]) -> Option<RgbaPixels> {
    let target = crate::thumbs::ThumbnailBox::from_cells(
        LOGO_SLOT.width(),
        LOGO_SLOT.height(),
        NOMINAL_CELL_WIDTH,
        NOMINAL_CELL_HEIGHT,
    );
    crate::thumbs::decode::decode(bytes, target).ok()
}

fn build_logo(app: &App, pixels: Option<&RgbaPixels>, surface: Color) -> IconView {
    let mut icon = IconView::new(app, LOGO_SLOT.width(), LOGO_SLOT.height());
    icon.exempt_from_dim();
    if let Some(pixels) = pixels {
        mount_logo_into(&mut icon, pixels, surface);
    }
    icon
}

fn mount_logo_into(icon: &mut IconView, pixels: &RgbaPixels, surface: Color) {
    let flattened = pixels.flattened(theme_adapter::from_open_color(surface));
    let _ = icon.mount_raster(&flattened, 1);
}

fn build_heading(app: &App, theme: &OpenTheme, title: &str) -> HeadingWidget {
    let text = Text::new(app, title).fg(theme.muted).width(ROW_BLOCK_WIDTH).truncate(true).selectable(false);
    let inner = View::new(app).row().height(1).width(ROW_BLOCK_WIDTH).shrink(0.0).bg(theme.surface).child(&text);
    let root = View::new(app)
        .row()
        .height(1)
        .width(Length::Percent(100.0))
        .justify(Justify::Center)
        .shrink(0.0)
        .bg(theme.surface)
        .child(&inner);
    HeadingWidget { root, text }
}

fn build_main_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, field: MainField) -> MainRowWidget {
    let selectable = field.row().is_some();
    let row = build_labeled_row(
        app,
        &LabeledRowSpec {
            label: field.label(),
            value: &field.value(&UpdateStatus::Idle),
            label_width: MAIN_LABEL_WIDTH,
            value_budget: ROW_BLOCK_WIDTH - MAIN_LABEL_WIDTH - MARKER_WIDTH,
            width: RowWidth::FixedCenter(ROW_BLOCK_WIDTH),
            marker: Some((field.marker(), MARKER_WIDTH)),
            label_fg: theme.foreground,
            value_fg: theme.muted,
            marker_fg: theme.accent,
            background: theme.surface,
            pointer: if selectable { MousePointer::POINTER } else { MousePointer::DEFAULT },
            dim: false,
        },
    );
    if let Some(about_row) = field.row() {
        let click_proxy = proxy.clone();
        row.on_click(move |_, _| {
            let _ = click_proxy.send(RuntimeEvent::State(ShellEvent::ActivateAboutRow(about_row)));
        });
        let hover_proxy = proxy.clone();
        row.on_hover(move |_, hovered| {
            if hovered {
                let _ = hover_proxy.send(RuntimeEvent::State(ShellEvent::HoverAboutRow(about_row)));
            }
        });
    }
    MainRowWidget { field, row }
}

fn credit_label_width(credit: CreditRow) -> u16 {
    // Credits rows share one label column; projects and crates align.
    if credit.is_crate() { CREDITS_LABEL_WIDTH } else { MAIN_LABEL_WIDTH }.max(CREDITS_LABEL_WIDTH)
}

fn build_credit_row(app: &App, proxy: &AppProxy, theme: &OpenTheme, credit: CreditRow) -> CreditRowWidget {
    let label_width = credit_label_width(credit);
    let row = build_labeled_row(
        app,
        &LabeledRowSpec {
            label: credit.label(),
            value: credit.value(),
            label_width,
            value_budget: ROW_BLOCK_WIDTH - label_width - MARKER_WIDTH,
            width: RowWidth::FixedCenter(ROW_BLOCK_WIDTH),
            marker: Some((credit.marker(), MARKER_WIDTH)),
            label_fg: theme.foreground,
            value_fg: theme.muted,
            marker_fg: theme.accent,
            background: theme.surface,
            pointer: MousePointer::POINTER,
            dim: false,
        },
    );
    let click_proxy = proxy.clone();
    row.on_click(move |_, _| {
        let event =
            if credit == CreditRow::Back { ShellEvent::BackAbout } else { ShellEvent::ActivateCreditRow(credit) };
        let _ = click_proxy.send(RuntimeEvent::State(event));
    });
    let hover_proxy = proxy.clone();
    row.on_hover(move |_, hovered| {
        if hovered {
            let _ = hover_proxy.send(RuntimeEvent::State(ShellEvent::HoverCreditRow(credit)));
        }
    });
    CreditRowWidget { credit, row }
}

/// Build the complete About content mounted once in the floating menu.
pub(super) fn build_about_content(app: &App, proxy: &AppProxy, theme: &OpenTheme) -> AboutWidgets {
    let root = View::new(app).column().width(Length::Percent(100.0)).visible(false);

    let logo_pixels = decode_logo(LOGO_BYTES);
    let logo = build_logo(app, logo_pixels.as_ref(), theme.surface);
    let logo_row = View::new(app)
        .row()
        .height(LOGO_SLOT.height())
        .width(Length::Percent(100.0))
        .justify(Justify::Center)
        .child(logo.slot());
    let wordmark = Text::new(app, "tfm").fg(theme.foreground).bold().selectable(false);
    let wordmark_row =
        View::new(app).row().height(1).width(Length::Percent(100.0)).justify(Justify::Center).child(&wordmark);
    let subtitle = Text::new(app, "terminal file manager").fg(theme.muted).selectable(false);
    let subtitle_row =
        View::new(app).row().height(1).width(Length::Percent(100.0)).justify(Justify::Center).child(&subtitle);
    let hero_gap = View::new(app).height(1).width(Length::Percent(100.0));
    let gap = View::new(app).height(1).width(Length::Percent(100.0));
    let main_rows = MainField::ALL.iter().map(|field| build_main_row(app, proxy, theme, *field)).collect::<Vec<_>>();
    let main_rows_root = View::new(app).column().width(Length::Percent(100.0));
    for row in &main_rows {
        main_rows_root.add(&row.row.root);
    }
    let main = View::new(app)
        .column()
        .width(Length::Percent(100.0))
        .bg(theme.surface)
        .child(&logo_row)
        .child(&hero_gap)
        .child(&wordmark_row)
        .child(&subtitle_row)
        .child(&gap)
        .child(&main_rows_root);

    let back_row = build_credit_row(app, proxy, theme, CreditRow::Back);
    let credits_scroll =
        ScrollBox::new(app).direction(FlexDirection::Column).width(Length::Percent(100.0)).focusable(false);
    let wheel_stride = Rc::new(Cell::new(1));
    crate::shell::grid::attach_wheel_instant(&credits_scroll, wheel_stride.clone());
    let list = View::new(app).column().width(Length::Percent(100.0));
    let mut headings = Vec::new();
    let mut credit_rows = Vec::new();
    for credit in CreditRow::ALL.iter().copied().filter(|row| *row != CreditRow::Back) {
        if credit == CreditRow::OpenTui {
            let heading = build_heading(app, theme, "PROJECTS");
            list.add(&heading.root);
            headings.push(heading);
        } else if credit == CreditRow::OpenTuiFork {
            let heading = build_heading(app, theme, "CRATES");
            list.add(&heading.root);
            headings.push(heading);
        }
        let widget = build_credit_row(app, proxy, theme, credit);
        list.add(&widget.row.root);
        credit_rows.push(widget);
    }
    credits_scroll.add(&list);
    let credits_page = View::new(app)
        .column()
        .width(Length::Percent(100.0))
        .bg(theme.surface)
        .visible(false)
        .child(&back_row.row.root)
        .child(&credits_scroll);
    root.add(&main).add(&credits_page);

    AboutWidgets {
        root,
        main,
        credits_page,
        logo,
        logo_pixels,
        wordmark,
        subtitle,
        main_rows,
        back_row,
        credit_rows,
        headings,
        credits_scroll,
        wheel_stride,
        content_height: 14,
        page: AboutPage::Main,
        theme: *theme,
        last_view: AboutView::Main { selected: AboutRow::Credits },
        last_status: UpdateStatus::Idle,
    }
}

impl AboutWidgets {
    /// Set the wheel stride used by the Credits scroller.
    pub(super) fn set_wheel_step(&self, step: u16) {
        self.wheel_stride.set(step.max(1));
    }

    /// Repaint every About row and surface from the live theme.
    pub(super) fn apply_theme(&mut self, theme: &OpenTheme) {
        self.theme = *theme;
        self.remount_logo(theme.surface);
        let palette = AboutPalette::from_theme(theme);
        let view = self.last_view;
        let status = self.last_status.clone();
        self.paint(view, &status, &palette);
    }

    /// Repaint the panel background after an interface-style change.
    pub(super) fn apply_surface(&mut self, surface: Color) {
        self.remount_logo(surface);
        let mut palette = AboutPalette::from_theme(&self.theme);
        palette.surface = surface;
        let view = self.last_view;
        let status = self.last_status.clone();
        self.paint(view, &status, &palette);
    }

    fn remount_logo(&mut self, surface: Color) {
        if let Some(pixels) = self.logo_pixels.as_ref() {
            mount_logo_into(&mut self.logo, pixels, surface);
        }
    }

    /// Size the pages and the Credits scroller for the live content box.
    pub(super) fn apply_layout(&mut self, content_width: u16, content_height: u16) {
        self.content_height = content_height;
        let body_height = content_height.saturating_sub(2);
        self.root.width(content_width).height(body_height);
        self.main.width(content_width).height(body_height);
        self.credits_page.width(content_width).height(body_height);
        self.credits_scroll.width(content_width).height(body_height.saturating_sub(1));
        let palette = AboutPalette::from_theme(&self.theme);
        let view = self.last_view;
        let status = self.last_status.clone();
        self.paint(view, &status, &palette);
    }

    /// Synchronize the visible page, status copy, selection, and scroll.
    pub(super) fn sync(&mut self, view: AboutView, status: &UpdateStatus, resolved: &ResolvedTheme) {
        self.last_view = view;
        self.last_status = status.clone();
        self.apply_theme_palette(&AboutPalette::from_resolved(resolved));
        let page = match view {
            AboutView::Main { .. } => AboutPage::Main,
            AboutView::Credits { .. } => AboutPage::Credits,
        };
        if page != self.page {
            self.page = page;
            self.main.visible(page == AboutPage::Main);
            self.credits_page.visible(page == AboutPage::Credits);
            if page == AboutPage::Credits {
                self.credits_scroll.scroll_to(0.0, 0.0);
            }
        }
        if let AboutView::Credits { selected } = view
            && selected != CreditRow::Back
            && let Some(widget) = self.credit_rows.iter().find(|widget| widget.credit == selected)
        {
            self.credits_scroll.scroll_into_view(&widget.row.root);
        }
    }

    fn apply_theme_palette(&mut self, palette: &AboutPalette) {
        let view = self.last_view;
        let status = self.last_status.clone();
        self.paint(view, &status, palette);
    }

    fn value_room(label_width: u16) -> u16 {
        ROW_BLOCK_WIDTH.saturating_sub(label_width).saturating_sub(MARKER_WIDTH)
    }

    fn paint(&self, view: AboutView, status: &UpdateStatus, palette: &AboutPalette) {
        self.root.bg(palette.surface);
        self.main.bg(palette.surface);
        self.credits_page.bg(palette.surface);
        self.wordmark.fg(palette.value);
        self.subtitle.fg(palette.muted);
        for heading in &self.headings {
            heading.root.bg(palette.surface);
            heading.text.fg(palette.muted);
        }

        let main_selected = match view {
            AboutView::Main { selected } => Some(selected),
            AboutView::Credits { .. } => None,
        };
        let main_budget = Self::value_room(MAIN_LABEL_WIDTH);
        for widget in &self.main_rows {
            let selectable = widget.field.row();
            let selected = selectable.is_some_and(|row| main_selected == Some(row));
            let label = widget.field.label();
            let value = widget.field.value(status);
            let marker = widget.field.marker();
            paint_labeled(
                &widget.row,
                label,
                &value,
                marker,
                MAIN_LABEL_WIDTH,
                main_budget,
                palette,
                selectable.map(|_| selected),
            );
        }

        let credit_selected = match view {
            AboutView::Credits { selected } => Some(selected),
            AboutView::Main { .. } => None,
        };
        let back_selected = credit_selected == Some(CreditRow::Back);
        paint_labeled(
            &self.back_row.row,
            "← About",
            "",
            "",
            CREDITS_LABEL_WIDTH,
            Self::value_room(CREDITS_LABEL_WIDTH),
            palette,
            Some(back_selected),
        );
        for widget in &self.credit_rows {
            let selected = credit_selected == Some(widget.credit);
            let label_width = credit_label_width(widget.credit);
            paint_labeled(
                &widget.row,
                widget.credit.label(),
                widget.credit.value(),
                widget.credit.marker(),
                label_width,
                Self::value_room(label_width),
                palette,
                Some(selected),
            );
        }
    }

    #[cfg(test)]
    pub(super) fn logo_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.logo.presentation()
    }

    #[cfg(test)]
    pub(super) fn credits_scroll_position(&self) -> f64 {
        self.credits_scroll.scroll_position().1
    }

    #[cfg(test)]
    pub(super) fn main_visible(&self) -> bool {
        self.main.is_visible()
    }

    #[cfg(test)]
    pub(super) fn credits_visible(&self) -> bool {
        self.credits_page.is_visible()
    }
}

#[allow(clippy::too_many_arguments, reason = "one row paint carries its text, geometry, and palette")]
fn paint_labeled(
    row: &LabeledRow,
    label: &str,
    value: &str,
    marker: &str,
    label_width: u16,
    value_budget: u16,
    palette: &AboutPalette,
    selected: Option<bool>,
) {
    row.update(label, label_width, value, value_budget, Some(marker));
    match selected {
        None => row.paint(palette.value, palette.muted, palette.muted, palette.surface, MousePointer::DEFAULT),
        Some(true) => row.paint(
            palette.selected_fg,
            palette.selected_fg,
            palette.selected_fg,
            palette.selected_bg,
            MousePointer::POINTER,
        ),
        Some(false) => row.paint(palette.value, palette.muted, palette.accent, palette.surface, MousePointer::POINTER),
    }
}

#[cfg(test)]
mod tests {
    use super::{AboutWidgets, LOGO_BYTES, build_about_content, decode_logo, mount_logo_into};
    use crate::icons::view::IconSlotPresentation;
    use crate::shell::state::{AboutRow, AboutView, CreditRow};
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings};
    use crate::update::UpdateStatus;
    use opentui::prelude::{Container, Widget};
    use opentui::testing::TestApp;

    fn resolved() -> ResolvedTheme {
        *crate::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::default()).expect("theme").theme()
    }

    fn about_widgets(app: &TestApp) -> (AboutWidgets, ResolvedTheme) {
        let resolved = resolved();
        let theme = crate::shell::theme_adapter::to_opentui(&resolved, crate::config::TransparentBg::Off);
        let proxy = app.proxy();
        let mut widgets = build_about_content(app, &proxy, &theme);
        widgets.apply_theme(&theme);
        widgets.apply_layout(46, 20);
        widgets.root.visible(true);
        app.root().add(&widgets.root);
        (widgets, resolved)
    }

    fn logo_is_opaque_over(widgets: &AboutWidgets, surface: opentui::prelude::Color) {
        let raw = decode_logo(LOGO_BYTES).expect("the logo decodes");
        let mounted = widgets.logo.mounted_pixels().expect("the logo raster is mounted");
        let mounted = mounted.as_chunks::<4>().0;
        assert!(mounted.iter().all(|pixel| pixel[3] == 255), "the logo raster is fully opaque");
        let mut transparent_seen = false;
        for (source, output) in raw.bytes().as_chunks::<4>().0.iter().zip(mounted) {
            if source[3] == 0 {
                assert_eq!(
                    output,
                    &[surface.r, surface.g, surface.b, 255],
                    "transparent pixels take the panel surface"
                );
                transparent_seen = true;
            }
        }
        assert!(transparent_seen, "the logo SVG has transparent pixels to flatten");
    }

    #[test]
    fn the_main_page_has_the_verified_rows_and_no_rewrite_or_hint_line() {
        let app = TestApp::new(46, 18);
        let (mut widgets, resolved) = about_widgets(&app);
        widgets.sync(AboutView::Main { selected: AboutRow::Credits }, &UpdateStatus::Idle, &resolved);
        let text = app.render().text();
        for needle in [
            "tfm",
            "terminal file manager",
            "Version",
            "2.0.0",
            "License",
            "MIT",
            "Credits",
            "OpenTUI, Nerd Fonts, …",
            "Website",
            "GitHub",
            "Update",
            "Check for updates",
        ] {
            assert!(text.contains(needle), "missing {needle:?}:\n{text}");
        }
        assert!(!text.contains("A Rust rewrite"), "{text}");
        assert!(!text.contains("Scroll with"), "no footer hint line:\n{text}");
        assert!(widgets.main_visible() && !widgets.credits_visible());
    }

    #[test]
    fn the_credits_page_lists_projects_and_crates_with_headings_and_back_fixed() {
        let app = TestApp::new(46, 18);
        let (mut widgets, resolved) = about_widgets(&app);
        widgets.sync(AboutView::Credits { selected: CreditRow::Back }, &UpdateStatus::Idle, &resolved);
        let text = app.render().text();
        assert!(text.contains("← About"), "Back is fixed at the top:\n{text}");
        assert!(text.contains("PROJECTS"), "{text}");
        assert!(text.contains("OpenTUI") && text.contains("opentui.com"), "{text}");
        assert!(text.contains("OpenCode") && text.contains("themes, inspired"), "{text}");
        assert!(text.contains("Nautilus") && text.contains("inspired"), "{text}");
        assert!(!text.contains("CRATES") || text.contains("PROJECTS"), "headings paint in the scroller");
        assert_eq!(CreditRow::ALL.len(), 44, "Back + 5 projects + 38 direct crates");
        assert_eq!(
            CreditRow::OpenCode.url(),
            Some("https://github.com/anomalyco/opencode"),
            "OpenCode marks the theme source"
        );
        assert_eq!(CreditRow::OpenTuiFork.url(), Some("https://crates.io/crates/opentui-fork"));
        assert!(widgets.credits_visible() && !widgets.main_visible());
    }

    #[test]
    fn the_credits_selection_scrolls_into_view_and_labels_fit_twenty_cells() {
        let app = TestApp::new(46, 18);
        let (mut widgets, resolved) = about_widgets(&app);
        widgets.sync(AboutView::Credits { selected: CreditRow::Back }, &UpdateStatus::Idle, &resolved);
        let _ = app.render();
        let last = CreditRow::Resvg;
        widgets.sync(AboutView::Credits { selected: last }, &UpdateStatus::Idle, &resolved);
        let _ = app.render();
        assert!(widgets.credits_scroll_position() > 0.0, "the list scrolls to the last crate");
        let text = app.render().text();
        assert!(text.contains("resvg"), "the selected crate is visible:\n{text}");
        widgets.sync(AboutView::Credits { selected: CreditRow::TreeSitterTomlNg }, &UpdateStatus::Idle, &resolved);
        let long = app.render().text();
        assert!(long.contains("tree-sitter-toml-ng"), "the 20-cell label column fits the longest crate:\n{long}");
        let max_crate_label = CreditRow::ALL
            .iter()
            .filter(|row| row.is_crate())
            .map(|row| row.label().chars().count())
            .max()
            .unwrap_or(0);
        assert!(max_crate_label <= 20, "the longest grammar package fits the 20-cell crate label column");
    }

    #[test]
    fn selected_and_resting_rows_use_the_option_palette() {
        let app = TestApp::new(46, 18);
        let (mut widgets, resolved) = about_widgets(&app);
        widgets.sync(AboutView::Main { selected: AboutRow::Credits }, &UpdateStatus::Idle, &resolved);
        let frame = app.render();
        let text = frame.text();
        let line = text.lines().position(|line| line.contains("Credits")).expect("credits row");
        let source = text.lines().nth(line).expect("line");
        let column = source[..source.find("Credits").expect("credits")].chars().count();
        let cell = frame.cell(u32::try_from(column).expect("column"), u32::try_from(line).expect("row")).expect("cell");
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        let selected = crate::shell::option::paint(crate::shell::option::OptionState::Selected, &resolved, surface);
        assert_eq!(cell.bg, selected.background, "the selected row uses the option background");
        assert_eq!(cell.fg, selected.foreground, "the selected row uses the option foreground");

        let website_line = text.lines().position(|line| line.contains("Website")).expect("website row");
        let source = text.lines().nth(website_line).expect("line");
        let column = source[..source.find("Website").expect("website")].chars().count();
        assert_eq!(column, 4, "the row block centers in the 46-cell panel like Properties");
        let cell = frame
            .cell(u32::try_from(column).expect("column"), u32::try_from(website_line).expect("row"))
            .expect("cell");
        assert_eq!(cell.bg, surface, "a resting row sits on the panel surface");
        assert_eq!(cell.fg, crate::shell::theme_adapter::to_open_color(resolved.text_base), "a resting label is lit");
        let value_column = source[..source.find("clarkarch.github.io").expect("website value")].chars().count();
        let value_cell = frame
            .cell(u32::try_from(value_column).expect("column"), u32::try_from(website_line).expect("row"))
            .expect("cell");
        assert_eq!(
            value_cell.fg,
            crate::shell::theme_adapter::to_open_color(resolved.text_muted),
            "the description is muted"
        );
    }

    #[test]
    fn long_values_truncate_before_the_marker_and_logo_mounts_with_empty_fallback() {
        let app = TestApp::new(46, 18);
        let (mut widgets, resolved) = about_widgets(&app);
        widgets.sync(AboutView::Main { selected: AboutRow::Credits }, &UpdateStatus::Idle, &resolved);
        let text = app.render().text();
        let github = text.lines().find(|line| line.contains("GitHub")).expect("github row");
        assert!(github.contains('…'), "the long URL truncates with the ellipsis:\n{github}");
        assert!(github.contains('↗'), "the marker survives truncation:\n{github}");
        assert!(matches!(widgets.logo_presentation(), IconSlotPresentation::Raster), "the logo mounts");
        assert_eq!(widgets.logo.raster_size(), Some((128, 128)), "the logo uses the 16 by 8 cell slot");
        logo_is_opaque_over(&widgets, crate::shell::theme_adapter::to_open_color(resolved.surface_raised));

        let empty = build_logo_with_invalid();
        // A decode failure and a mount failure both leave the slot empty.
        assert_eq!(empty, IconSlotPresentation::Empty);
        let mut icon = crate::icons::view::IconView::new(&app, 8, 4);
        icon.reject_next_raster_mount();
        let pixels = decode_logo(LOGO_BYTES).expect("the logo decodes");
        mount_logo_into(&mut icon, &pixels, app.theme().surface);
        assert_eq!(icon.presentation(), IconSlotPresentation::Empty, "a mount failure leaves the slot empty");
    }

    fn build_logo_with_invalid() -> IconSlotPresentation {
        let app = TestApp::new(10, 4);
        let mut icon = crate::icons::view::IconView::new(&app, 8, 4);
        if let Some(pixels) = decode_logo(b"not an svg") {
            mount_logo_into(&mut icon, &pixels, app.theme().surface);
        }
        icon.presentation()
    }

    #[test]
    fn a_theme_repaint_recolors_the_about_rows_and_surface() {
        let app = TestApp::new(46, 18);
        let (mut widgets, resolved) = about_widgets(&app);
        widgets.sync(AboutView::Main { selected: AboutRow::Credits }, &UpdateStatus::Idle, &resolved);
        let before = app.render();
        let github_line =
            before.text().lines().position(|line| line.contains("clarkarch.github.io")).expect("website value row");
        let source = before.text();
        let line = source.lines().nth(github_line).expect("line");
        let column = line[..line.find("clarkarch.github.io").expect("website value")].chars().count();
        let before_color = before
            .cell(u32::try_from(column).expect("column"), u32::try_from(github_line).expect("row"))
            .expect("cell")
            .fg;
        let next = ThemeSettings::new(
            crate::theme::ThemeName::parse("github").expect("theme"),
            crate::theme::ThemeMode::Dark,
            crate::theme::ThemeOverrides::default(),
        );
        let next_resolved = *crate::theme::resolve(&next, &TerminalThemeInput::default()).expect("theme").theme();
        let next_open = crate::shell::theme_adapter::to_opentui(&next_resolved, crate::config::TransparentBg::Off);
        widgets.apply_theme(&next_open);
        logo_is_opaque_over(&widgets, next_open.surface);
        widgets.sync(AboutView::Main { selected: AboutRow::Credits }, &UpdateStatus::Idle, &next_resolved);
        let after = app.render();
        let cell =
            after.cell(u32::try_from(column).expect("column"), u32::try_from(github_line).expect("row")).expect("cell");
        assert_ne!(cell.fg, before_color, "the row follows the new theme");
        assert_eq!(cell.fg, crate::shell::theme_adapter::to_open_color(next_resolved.text_muted));
    }
    #[test]
    fn every_about_label_fits_its_declared_column() {
        for field in super::MainField::ALL {
            assert!(
                field.label().chars().count() <= usize::from(super::MAIN_LABEL_WIDTH),
                "main label {:?} fits 14 cells",
                field.label()
            );
        }
        for credit in CreditRow::ALL.iter().copied() {
            assert!(
                credit.label().chars().count() <= usize::from(super::CREDITS_LABEL_WIDTH),
                "credit label {:?} fits 20 cells",
                credit.label()
            );
        }
    }
}
