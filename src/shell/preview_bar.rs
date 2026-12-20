//! The half-cell horizontal scrollbar under the preview body.
//!
//! ## States
//!
//! The bar is `Hidden` when the widest mounted line fits the body, or `Shown`
//! with a thumb that is at the left end, between the ends, or at the right end.
//! A shown bar optionally carries a drag: the column offset inside the thumb
//! where the press landed.
//!
//! ## Events
//!
//! `measure` (body width and widest line), `scrolled` (every scroll source,
//! through [`ScrollBox::on_scroll`]), `recolor`, and pointer events on the bar
//! row: an arrow press, a thumb press, a thumb drag, a track press, and a
//! release.
//!
//! ## Invariants
//!
//! - The painted thumb is exactly the range a pointer hit tests as the thumb.
//! - A plain track press pages one viewport toward that side; it never jumps
//!   the thumb to the pressed column.
//! - A thumb press does not move the view; a drag maps the thumb's start column
//!   proportionally onto the scroll range.
//! - The thumb is at least one cell and always stays inside the track.
//! - The bar is hidden, with no hit zones, whenever nothing overflows.

use super::layout::screen_cell;
use opentui::input::{MouseButton, MouseEvent, MouseEventKind};
use opentui::prelude::{App, Color, MousePointer, ScrollBox, Span, Style, Text, Theme, Widget, WrapMode};
use std::cell::Cell;
use std::rc::Rc;

/// What one column of the bar stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarHit {
    LeftArrow,
    RightArrow,
    Thumb,
    TrackLeft,
    TrackRight,
    None,
}

/// The painted geometry of a shown bar, in cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BarMetrics {
    /// The whole bar row, arrows included.
    pub(crate) width: usize,
    /// The first track column, after the left arrow when arrows show.
    pub(crate) track_start: usize,
    /// The track length between the arrows.
    pub(crate) track_len: usize,
    /// The thumb's first column, relative to the track.
    pub(crate) thumb_start: usize,
    /// The thumb length, at least one cell.
    pub(crate) thumb_len: usize,
    /// The largest scroll offset the content allows.
    pub(crate) max_scroll: f64,
    /// Whether the two arrow affordances take the end columns.
    pub(crate) arrows: bool,
}

impl BarMetrics {
    /// The geometry for one body width, widest line, and scroll offset, or
    /// `None` when nothing overflows.
    pub(crate) fn new(width: u16, widest: u16, scroll: f64) -> Option<Self> {
        if width == 0 || widest <= width {
            return None;
        }
        let max_scroll = f64::from(widest - width);
        let width = usize::from(width);
        let widest = usize::from(widest);
        // Two end columns are arrows only when a track column remains between.
        let arrows = width >= 3;
        let track_start = usize::from(arrows);
        let track_len = width - track_start * 2;
        let thumb_len = track_len.saturating_mul(width) / widest;
        let thumb_len = thumb_len.clamp(1, track_len);
        let travel = track_len - thumb_len;
        let start = if travel == 0 {
            0
        } else {
            usize::from(screen_cell(scroll.clamp(0.0, max_scroll) / max_scroll * cells(travel)))
        };
        Some(Self { width, track_start, track_len, thumb_start: start.min(travel), thumb_len, max_scroll, arrows })
    }

    /// The columns the thumb may travel, from its first to its last position.
    pub(crate) fn travel(&self) -> usize {
        self.track_len - self.thumb_len
    }

    /// What one bar column stands for.
    pub(crate) fn hit(&self, column: usize) -> BarHit {
        if column >= self.width {
            return BarHit::None;
        }
        if self.arrows && column == 0 {
            return BarHit::LeftArrow;
        }
        if self.arrows && column + 1 == self.width {
            return BarHit::RightArrow;
        }
        let relative = column.saturating_sub(self.track_start);
        if relative < self.thumb_start {
            BarHit::TrackLeft
        } else if relative < self.thumb_start + self.thumb_len {
            BarHit::Thumb
        } else {
            BarHit::TrackRight
        }
    }

    /// The scroll offset for a thumb starting at one track column.
    pub(crate) fn offset_for_thumb_start(&self, start: usize) -> f64 {
        if self.travel() == 0 {
            return 0.0;
        }
        self.max_scroll * cells(start.min(self.travel())) / cells(self.travel())
    }

    /// The thumb start a pointer at one track column asks for while dragging,
    /// keeping the grab offset inside the thumb.
    pub(crate) fn thumb_start_for_pointer(&self, column: usize, grab: usize) -> usize {
        column.saturating_sub(grab).min(self.travel())
    }

    /// One viewport toward a side, clamped at the ends.
    pub(crate) fn page(&self, current: f64, forward: bool) -> f64 {
        let step = cells(self.width);
        if forward { (current + step).min(self.max_scroll) } else { (current - step).max(0.0) }
    }

    /// Half a viewport, the native scrollbar arrow step, clamped at the ends.
    pub(crate) fn step(&self, current: f64, forward: bool) -> f64 {
        let step = (cells(self.width) / 2.0).max(1.0);
        if forward { (current + step).min(self.max_scroll) } else { (current - step).max(0.0) }
    }
}

/// A cell count as a float. Every bar count comes from a `u16`, so it fits.
fn cells(value: usize) -> f64 {
    f64::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// The inputs one bar paint needs, shared with the scroll listener.
#[derive(Clone, Copy)]
struct BarState {
    width: u16,
    widest: u16,
    scroll: f64,
    thumb: Color,
    track: Color,
}

/// One half-cell horizontal scrollbar that mirrors the body scroller.
///
/// The native horizontal slider paints a full-cell block, so it stays hidden
/// and this row of `▄` glyphs stands in: an optional arrow at each end, a track
/// span, and a thumb span whose position follows every scroll source through
/// [`ScrollBox::on_scroll`]. The thumb drags, the track pages, and the arrows
/// step, matching a native scrollbar.
#[derive(Clone)]
pub(crate) struct ThinBar {
    text: Text,
    state: Rc<Cell<BarState>>,
    /// While dragging: the pointer's column offset inside the thumb.
    drag: Rc<Cell<Option<usize>>>,
}

impl ThinBar {
    /// Build the hidden bar row for one theme.
    pub(crate) fn new(app: &App, theme: Theme) -> Self {
        let text = Text::new(app, "").wrap(WrapMode::None).selectable(false);
        text.visible(false);
        let state = BarState { width: 0, widest: 0, scroll: 0.0, thumb: theme.thumb, track: theme.track };
        Self { text, state: Rc::new(Cell::new(state)), drag: Rc::new(Cell::new(None)) }
    }

    /// The bar row to mount in the body column.
    pub(crate) fn widget(&self) -> &Text {
        &self.text
    }

    /// Wire the bar to a scroller: repaint on every scroll, and handle pointer
    /// presses, drags, and releases on the bar row.
    pub(crate) fn attach(&self, scroll: &ScrollBox) {
        let bar = self.clone();
        let scroller = scroll.clone();
        self.text.mouse_pointer(MousePointer::POINTER).on_mouse(move |_cx, event| bar.mouse(&scroller, *event));
    }

    /// Record the body width and the widest mounted line, then repaint.
    pub(crate) fn measure(&self, width: u16, widest: u16) {
        let mut state = self.state.get();
        state.width = width;
        state.widest = widest;
        self.state.set(state);
        self.paint();
    }

    /// Record one new horizontal scroll offset, then repaint.
    pub(crate) fn scrolled(&self, x: f64) {
        let mut state = self.state.get();
        state.scroll = x;
        self.state.set(state);
        self.paint();
    }

    /// Take new thumb and track colors, then repaint.
    pub(crate) fn recolor(&self, thumb: Color, track: Color) {
        let mut state = self.state.get();
        state.thumb = thumb;
        state.track = track;
        self.state.set(state);
        self.paint();
    }

    /// The shown geometry at the current state.
    fn metrics(&self) -> Option<BarMetrics> {
        let state = self.state.get();
        BarMetrics::new(state.width, state.widest, state.scroll)
    }

    /// The current scroll offset, clamped to the content range.
    fn scroll(&self) -> f64 {
        let state = self.state.get();
        match self.metrics() {
            Some(metrics) => state.scroll.clamp(0.0, metrics.max_scroll),
            None => 0.0,
        }
    }

    /// Route one pointer event on the bar row.
    fn mouse(&self, scroll: &ScrollBox, event: MouseEvent) {
        let left = screen_cell(self.text.rect().screen_x.floor());
        let column = usize::from(event.x.saturating_sub(left));
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => self.press(scroll, column),
            MouseEventKind::Drag(MouseButton::Left) => self.drag_to(scroll, column),
            MouseEventKind::Up(MouseButton::Left) => self.drag.set(None),
            _ => {}
        }
    }

    /// A press starts a thumb drag, pages the track, or steps an arrow.
    fn press(&self, scroll: &ScrollBox, column: usize) {
        let Some(metrics) = self.metrics() else { return };
        match metrics.hit(column) {
            BarHit::LeftArrow => self.move_to(scroll, metrics.step(self.scroll(), false)),
            BarHit::RightArrow => self.move_to(scroll, metrics.step(self.scroll(), true)),
            BarHit::TrackLeft => self.move_to(scroll, metrics.page(self.scroll(), false)),
            BarHit::TrackRight => self.move_to(scroll, metrics.page(self.scroll(), true)),
            // A thumb press only grabs it: the view moves when the drag does.
            BarHit::Thumb => {
                let inside = column.saturating_sub(metrics.track_start).saturating_sub(metrics.thumb_start);
                self.drag.set(Some(inside.min(metrics.thumb_len.saturating_sub(1))));
            }
            BarHit::None => {}
        }
    }

    /// A drag moves the grabbed thumb and scrolls proportionally.
    fn drag_to(&self, scroll: &ScrollBox, column: usize) {
        let Some(grab) = self.drag.get() else { return };
        let Some(metrics) = self.metrics() else { return };
        let start = metrics.thumb_start_for_pointer(column.saturating_sub(metrics.track_start), grab);
        self.move_to(scroll, metrics.offset_for_thumb_start(start));
    }

    /// Apply one scroll offset to the scroller and the bar together.
    fn move_to(&self, scroll: &ScrollBox, x: f64) {
        let x = x.max(0.0);
        scroll.scroll_to(x, scroll.scroll_position().1);
        self.scrolled(x);
    }

    /// Repaint the `▄` row: hidden when nothing overflows, else arrows around a
    /// track with a proportional thumb at the scroll offset.
    fn paint(&self) {
        let Some(metrics) = self.metrics() else {
            self.text.visible(false);
            self.text.set_text("");
            return;
        };
        let state = self.state.get();
        self.text.visible(true);
        let span = |count: usize, color: Color| Span::styled("▄".repeat(count), Style::new().fg(color));
        let mut spans = Vec::new();
        if metrics.arrows {
            spans.push(Span::styled("◂", Style::new().fg(state.thumb)));
        }
        spans.push(span(metrics.thumb_start, state.track));
        spans.push(span(metrics.thumb_len, state.thumb));
        spans.push(span(metrics.track_len - metrics.thumb_start - metrics.thumb_len, state.track));
        if metrics.arrows {
            spans.push(Span::styled("▸", Style::new().fg(state.thumb)));
        }
        self.text.set_text(spans);
    }

    /// The painted bar text, for tests.
    #[cfg(test)]
    pub(crate) fn label(&self) -> String {
        self.text.text()
    }
}

#[cfg(test)]
mod tests {
    use super::{BarHit, BarMetrics, cells};

    #[test]
    fn the_thumb_hit_range_is_the_painted_thumb() {
        let metrics = BarMetrics::new(40, 400, 0.0).expect("the line overflows");
        assert_eq!((metrics.track_start, metrics.track_len), (1, 38));
        assert_eq!(metrics.thumb_len, 3, "38 track cells times the 40/400 visible share");
        assert_eq!(metrics.hit(0), BarHit::LeftArrow);
        assert_eq!(metrics.hit(1), BarHit::Thumb, "the thumb starts one column in");
        assert_eq!(metrics.hit(3), BarHit::Thumb, "the last painted thumb cell is a thumb hit");
        assert_eq!(metrics.hit(4), BarHit::TrackRight, "the first cell after the thumb pages right");
        assert_eq!(metrics.hit(39), BarHit::RightArrow);
        assert_eq!(metrics.hit(40), BarHit::None, "past the row is no hit");
    }

    #[test]
    fn a_track_press_pages_one_viewport_instead_of_jumping_to_the_end() {
        let metrics = BarMetrics::new(40, 400, 0.0).expect("the line overflows");
        assert_eq!(metrics.page(0.0, true), 40.0, "a right track press moves one viewport");
        assert!(metrics.page(0.0, true) < metrics.max_scroll, "a middle click does not clamp to the maximum");
        assert_eq!(metrics.page(40.0, true), 80.0);
        assert_eq!(metrics.page(40.0, false), 0.0);
        assert_eq!(metrics.page(0.0, false), 0.0, "paging left at the start stays at the start");
        assert_eq!(metrics.page(metrics.max_scroll, true), metrics.max_scroll, "paging right clamps at the end");
    }

    #[test]
    fn an_arrow_steps_half_a_viewport_and_clamps_at_both_ends() {
        let metrics = BarMetrics::new(40, 400, 0.0).expect("the line overflows");
        assert_eq!(metrics.step(0.0, true), 20.0);
        assert_eq!(metrics.step(0.0, false), 0.0);
        assert_eq!(metrics.step(metrics.max_scroll, false), metrics.max_scroll - 20.0);
        assert_eq!(metrics.step(metrics.max_scroll, true), metrics.max_scroll);
    }

    #[test]
    fn dragging_the_thumb_maps_its_start_onto_the_scroll_range() {
        let metrics = BarMetrics::new(40, 400, 0.0).expect("the line overflows");
        let travel = metrics.travel();
        assert_eq!(metrics.offset_for_thumb_start(0), 0.0);
        let middle = metrics.offset_for_thumb_start(travel / 2);
        let one_cell = metrics.max_scroll / cells(travel);
        assert!((middle - metrics.max_scroll / 2.0).abs() <= one_cell, "the midpoint lands within one cell");
        assert_eq!(metrics.offset_for_thumb_start(travel), metrics.max_scroll);
        assert_eq!(metrics.offset_for_thumb_start(travel + 10), metrics.max_scroll, "a drag past the end clamps");
        assert_eq!(metrics.thumb_start_for_pointer(0, 2), 0, "the grab offset cannot push the thumb negative");
        assert_eq!(metrics.thumb_start_for_pointer(metrics.width, 0), travel, "a drag past the end clamps");
    }

    #[test]
    fn a_much_wider_line_keeps_a_one_cell_thumb() {
        let metrics = BarMetrics::new(40, 65_000, 0.0).expect("the line overflows");
        assert_eq!(metrics.thumb_len, 1, "the thumb never vanishes");
        assert_eq!(metrics.hit(1), BarHit::Thumb);
        assert_eq!(metrics.hit(2), BarHit::TrackRight);
    }

    #[test]
    fn a_barely_overflowing_line_still_paints_a_thumb_inside_the_track() {
        let metrics = BarMetrics::new(40, 41, 0.0).expect("the line overflows");
        assert!(metrics.thumb_len <= metrics.track_len);
        assert_eq!(metrics.travel(), 1, "a nearly full thumb keeps one cell of travel");
        assert_eq!(metrics.hit(1), BarHit::Thumb);
    }

    #[test]
    fn a_narrow_bar_drops_the_arrows_before_the_track() {
        let two = BarMetrics::new(2, 10, 0.0).expect("the line overflows");
        assert!(!two.arrows);
        assert_eq!((two.track_start, two.track_len), (0, 2));
        let three = BarMetrics::new(3, 10, 0.0).expect("the line overflows");
        assert!(three.arrows);
        assert_eq!((three.track_start, three.track_len), (1, 1));
    }

    #[test]
    fn a_hidden_bar_has_no_geometry() {
        assert_eq!(BarMetrics::new(40, 40, 0.0), None, "a line that fits hides the bar");
        assert_eq!(BarMetrics::new(0, 100, 0.0), None, "no width hides the bar");
    }
}
