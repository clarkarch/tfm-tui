//! The `OpenTUI` adapter for the file-area tab strip.
//!
//! The strip is a projection of the active pane's tab set: it owns only the
//! mounted chip widgets, the hover phase, and the live chip drag, never the tabs
//! themselves. A chip click, middle click, close, release after a reorder drag,
//! or plus press leaves as a typed [`TabInput`]; the runtime decides what it
//! does to the tab set.
//!
//! ## States
//!
//! - `Hidden` when the pane has one tab and `tab-bar` is off.
//! - `Shown` with one chip per tab in the strip window and the new-tab button.
//!   Each chip is `Resting`, `Hovered`, or `Active`.
//! - A chip pointer is `Idle` or `Dragging`, which tracks the insertion target.
//! - The chip entrance is `Stable`, or `Transition` while the chips added or
//!   closed by the last projection run their spans under one token.
//!
//! ## Events
//!
//! `sync` diffs the live tab ids, titles, active index, and available width
//! against the mounted chips. Pointer input arrives from the widgets and leaves
//! as [`TabInput`]. The entrance sees `Replace` when a chip is added or closed
//! and `Sync` when a rebuild re-mounts chips mid-transition; a tick advances it.
//!
//! ## Invariants
//!
//! - Chips shrink from [`TAB_CHIP_MAX_W`] down to [`TAB_CHIP_MIN_W`]; below
//!   that the strip keeps a window that always contains the active chip.
//! - The close slot leads the chip and reserves two cells whether the icon is
//!   shown or not, so revealing it never shifts the label or following chips.
//! - The close and plus controls present their semantic roles through the icon
//!   runtime in the standard two-cell slot, flattening onto the surface they
//!   sit on; the plus is centered in the new-tab button.
//! - A chip never edits a tab; every input is a typed event to the runtime. A
//!   drag only computes a target and reports it on release.
//! - Only a chip added or closed starts the entrance. A reorder, a window
//!   scroll, a hover, an active change, a theme change, and a resize never do;
//!   a reorder keeps every id, so it is never an add or a close.
//! - A leaving chip stays mounted until its span settles, then it is hidden.
//!   It is never a pointer target: [`TabStripView::chip_at`] reads only the
//!   live chips.
//! - One ticker is armed while the entrance runs and dropped on settle. A tick
//!   whose token is stale paints nothing and changes nothing.

use super::layout::point_inside;
use super::runtime::RuntimeEvent;
use super::surface_entrance::{SurfaceEntrance, arm_entrance};
use super::surfaces::{Emphasis, selected_colors, surfaces};
use crate::config::animation::AnimationSurface;
use crate::icons::IconSettings;
use crate::icons::catalog::{CLOSE_ROLE, PLUS_ROLE};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::shell::label;
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Align, App, AppProxy, Container, Justify, MouseButton, MouseEventKind, MousePointer, Text, View, Widget,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The roomy chip width, kept whenever the strip fits.
pub(crate) const TAB_CHIP_MAX_W: u16 = 24;
/// The narrowest readable chip; below this the strip scrolls instead.
pub(crate) const TAB_CHIP_MIN_W: u16 = 8;
/// The new-tab button width.
pub(crate) const TAB_NEW_BTN_W: u16 = 3;
/// The horizontal pad the strip host leaves on each side.
pub(crate) const TAB_STRIP_PAD_X: u16 = 1;
/// The cells the close slot reserves inside every chip.
const CLOSE_SLOT_W: u16 = 2;
/// The left pad inside every chip.
const CHIP_PAD: u16 = 1;
/// The close icon's slot, one row tall and as wide as its reserved cells.
const CLOSE_ICON_SLOT: IconSlotSize = IconSlotSize::new(CLOSE_SLOT_W, 1);
/// The plus icon's slot, matching the standard two-cell semantic marker.
const PLUS_ICON_SLOT: IconSlotSize = IconSlotSize::new(2, 1);

/// The last rebuilt shape: chip identities with titles, the active index, the
/// chip widths, and the shown window. A hover changes none of it.
type StripSignature = (Vec<(u64, String)>, usize, Vec<u16>, usize, usize);

/// One pointer input from the strip, resolved against real tab indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabInput {
    /// A chip was clicked, or a folder was dropped on it.
    Activate {
        /// The flat tab index.
        index: usize,
    },
    /// A chip's close slot or middle click asked to close it.
    Close {
        /// The flat tab index.
        index: usize,
    },
    /// The new-tab button was pressed.
    New,
    /// A dragged chip was released at another index.
    Reorder {
        /// The chip's original flat index.
        from: usize,
        /// The flat index it should take.
        to: usize,
    },
    /// A chip gained or lost the pointer.
    Hover {
        /// The flat tab index.
        index: usize,
        /// Whether the pointer is over it.
        hovered: bool,
    },
}

/// Which chips the strip window shows and how wide each one is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabStripLayout {
    /// One width per tab, in strip order.
    pub(crate) widths: Vec<u16>,
    /// The first shown tab.
    pub(crate) start: usize,
    /// One past the last shown tab.
    pub(crate) end: usize,
}

/// Compute chip widths and the visible window for an available chip area.
///
/// Chips shrink together from the maximum to the minimum. Once even the
/// minimum does not fit, the window follows the active chip.
pub(crate) fn tab_strip_layout(avail: u16, count: usize, active: usize) -> TabStripLayout {
    if count == 0 {
        return TabStripLayout { widths: Vec::new(), start: 0, end: 0 };
    }
    let tabs = u16::try_from(count).unwrap_or(u16::MAX);
    let per = avail.saturating_sub(TAB_NEW_BTN_W).saturating_sub(tabs) / tabs.max(1);
    if per >= TAB_CHIP_MIN_W {
        let width = per.min(TAB_CHIP_MAX_W);
        return TabStripLayout { widths: vec![width; count], start: 0, end: count };
    }
    // At the minimum, one gap per chip plus the plus button bounds the window.
    let cap = avail.saturating_sub(TAB_NEW_BTN_W);
    let mut fit = usize::from(cap / (TAB_CHIP_MIN_W + 1)).max(1).min(count);
    if cap == 0 {
        fit = 0;
    }
    let width =
        if fit == 0 { 0 } else { (cap / u16::try_from(fit).unwrap_or(u16::MAX)).saturating_sub(1).min(TAB_CHIP_MIN_W) };
    let start = if fit == 0 {
        active.min(count)
    } else if active < fit {
        0
    } else {
        active.saturating_add(1).saturating_sub(fit).min(count.saturating_sub(fit))
    };
    TabStripLayout { widths: vec![width; count], start, end: start.saturating_add(fit) }
}

/// The live strip projection.
pub(crate) struct TabStripModel<'a> {
    /// One derived title per tab, in strip order.
    pub(crate) titles: &'a [String],
    /// The active tab index.
    pub(crate) active: usize,
    /// Whether `tab-bar` forces the strip visible with one tab.
    pub(crate) forced: bool,
    /// The pointer hover, when one chip is under it.
    pub(crate) hovered: Option<usize>,
    /// The chip area width in cells.
    pub(crate) avail: u16,
}

/// The theme inputs one strip repaint needs.
pub(crate) struct TabStripPaint<'a> {
    /// The app the chips mount in.
    pub(crate) app: &'a App,
    /// The published theme.
    pub(crate) resolved: &'a ResolvedTheme,
    /// The validated icon presentation settings.
    pub(crate) icons: IconSettings,
    /// The icon runtime that presents each control's semantic role.
    pub(crate) icon_runtime: &'a mut IconRuntime,
    /// The actual color behind the strip, matching the host's painted canvas.
    pub(crate) background: crate::theme::Color,
}

/// What one mounted chip's pointer handlers may report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipTarget {
    /// A leaving chip: it reports nothing, but still swallows the press.
    Inert,
    /// The live flat tab index this chip shows.
    Tab(usize),
}

/// One mounted chip.
struct ChipWidgets {
    /// The tab identity this chip paints, stable across a reorder.
    id: u64,
    /// The target every pointer handler on this chip reads.
    target: Rc<Cell<ChipTarget>>,
    root: View,
    label: Text,
    close: IconView,
    /// Whether the close icon is revealed, so its click may close the tab.
    close_shown: Rc<Cell<bool>>,
}

/// The mounted new-tab button.
struct PlusWidgets {
    root: View,
    icon: IconView,
}

/// One left-button drag over a chip.
///
/// Kept in the strip adapter because it is pointer state, not tab state. A
/// chip captures the press, so the same state sees every drag and the release
/// even when the pointer leaves the chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DragState {
    /// The chip the drag started on.
    from: usize,
    /// The pointer column where it started.
    start_x: u16,
    /// The chip width plus the strip gap.
    stride: u16,
    /// The index the drag currently targets.
    target: usize,
    /// Whether a hover was sent for the target, so the release can clear it.
    hover_sent: bool,
}

impl DragState {
    fn new(from: usize, x: u16, stride: u16) -> Self {
        Self { from, start_x: x, stride: stride.max(1), target: from, hover_sent: false }
    }

    /// The flat index under a pointer column, by whole chip strides.
    fn target_for(self, x: u16, count: usize) -> usize {
        let last = i32::try_from(count.saturating_sub(1)).unwrap_or(i32::MAX);
        let origin = i32::try_from(self.from).unwrap_or(i32::MAX);
        let delta = i32::from(x).saturating_sub(i32::from(self.start_x));
        let stride = i32::from(self.stride);
        let steps = if delta >= 0 { (delta + stride / 2) / stride } else { -((-delta + stride / 2) / stride) };
        let target = origin.saturating_add(steps).clamp(0, last);
        usize::try_from(target).unwrap_or(0)
    }
}

/// The mounted strip.
pub(crate) struct TabStripView {
    root: View,
    chips: Vec<ChipWidgets>,
    plus: Option<PlusWidgets>,
    proxy: AppProxy,
    side: Rc<Cell<crate::panes::layout::PaneSide>>,
    hovered: Option<usize>,
    active: usize,
    /// The live left-button drag, shared by every chip's pointer handler.
    drag: Rc<Cell<Option<DragState>>>,
    /// Whether the strip currently takes a row. Hidden chips keep their hit
    /// rects, so hit-testing must check this.
    shown: bool,
    /// The chip entrance: one transition machine, its clock, and its ticker.
    animation: Rc<RefCell<SurfaceEntrance<u64>>>,
    /// Every tab id at the last projection, so a close is told from a window
    /// scroll: a scrolled-out chip is still in this list, a closed one is not.
    last_ids: Vec<u64>,
    /// The last rebuilt shape, so hover alone never rebuilds chips.
    signature: Option<StripSignature>,
    /// One flatten color per mounted chip, for the paint tests.
    #[cfg(test)]
    close_flatten: Vec<crate::theme::Color>,
    /// The plus control's flatten color, for the paint tests.
    #[cfg(test)]
    plus_flatten: Option<crate::theme::Color>,
}

impl TabStripView {
    /// Build one empty strip mounted by the shell view.
    pub(crate) fn new(app: &App, proxy: &AppProxy, side: crate::panes::layout::PaneSide) -> Self {
        let root = View::new(app).row().grow(1.0).height(1).gap(1).visible(false);
        Self {
            root,
            chips: Vec::new(),
            plus: None,
            proxy: proxy.clone(),
            side: Rc::new(Cell::new(side)),
            hovered: None,
            active: 0,
            drag: Rc::new(Cell::new(None)),
            shown: false,
            animation: Rc::new(RefCell::new(SurfaceEntrance::new(AnimationSurface::TabStrip))),
            last_ids: Vec::new(),
            signature: None,
            #[cfg(test)]
            close_flatten: Vec::new(),
            #[cfg(test)]
            plus_flatten: None,
        }
    }

    /// The strip container.
    pub(crate) fn widget(&self) -> &View {
        &self.root
    }

    /// Adopt the live tab-strip animation spec and item ceiling.
    pub(crate) fn set_animation_spec(&self, spec: crate::config::AnimationSpec) {
        self.animation.borrow_mut().set_spec(spec);
    }

    /// Point the strip's pointer closures at another pane after a pane swap.
    pub(crate) fn rebind_side(&mut self, side: crate::panes::layout::PaneSide) {
        self.side.set(side);
    }

    /// Project one tab set into the mounted chips without chip identities.
    ///
    /// A test-only shape sync: with no ids there is nothing to tell an add from
    /// a reorder, so the entrance never starts.
    #[cfg(test)]
    pub(crate) fn sync(&mut self, model: &TabStripModel<'_>, paint: &mut TabStripPaint<'_>) {
        self.sync_with_ids(model, &[], paint);
    }

    /// Project one tab set into the mounted chips.
    ///
    /// `ids` holds one stable identity per tab in strip order. A reorder keeps
    /// every id, so only a real add or close starts the entrance.
    pub(crate) fn sync_with_ids(&mut self, model: &TabStripModel<'_>, ids: &[u64], paint: &mut TabStripPaint<'_>) {
        let visible = model.forced || model.titles.len() > 1;
        self.root.visible(visible);
        self.shown = visible;
        if !visible {
            // Nothing is shown, so a set change now must not animate when the
            // strip comes back: remember the ids as already projected.
            self.hovered = None;
            self.last_ids = ids.to_vec();
            return;
        }
        self.hovered = model.hovered;
        self.active = model.active;
        let layout = tab_strip_layout(model.avail, model.titles.len(), model.active);
        let signature = (
            ids.iter().zip(model.titles).map(|(id, title)| (*id, title.clone())).collect(),
            model.active,
            layout.widths.clone(),
            layout.start,
            layout.end,
        );
        if self.signature.as_ref() != Some(&signature) {
            self.rebuild(model, ids, &layout, paint);
            self.signature = Some(signature);
        }
        self.apply_hover(paint);
    }

    /// The chip under one terminal cell, by real tab index.
    pub(crate) fn chip_at(&self, column: u16, row: u16) -> Option<usize> {
        if !self.shown {
            return None;
        }
        self.chips
            .iter()
            .enumerate()
            .find(|(_, chip)| point_inside(chip.root.rect(), column, row))
            .map(|(shown, _)| self.signature.as_ref().map_or(shown, |(_, _, _, start, _)| start.saturating_add(shown)))
    }

    fn rebuild(
        &mut self,
        model: &TabStripModel<'_>,
        ids: &[u64],
        layout: &TabStripLayout,
        paint: &mut TabStripPaint<'_>,
    ) {
        let old_chips = std::mem::take(&mut self.chips);
        self.root.clear();
        self.plus = None;
        let count = model.titles.len();
        for index in layout.start..layout.end {
            let Some(title) = model.titles.get(index) else {
                continue;
            };
            // Without identities the chip still mounts; its index stands in.
            let id = ids.get(index).copied().unwrap_or_else(|| u64::try_from(index).unwrap_or(u64::MAX));
            let width = layout.widths.get(index).copied().unwrap_or(TAB_CHIP_MIN_W);
            self.mount_chip(paint, id, index, title, width, count);
        }
        self.mount_plus(paint);

        // A chip is added or closed only when its id enters or leaves the whole
        // set. A window scroll keeps every id, and a reorder keeps the set.
        let old_ids = std::mem::take(&mut self.last_ids);
        let new_ids: Vec<u64> = ids.to_vec();
        let added: Vec<u64> = new_ids.iter().copied().filter(|id| !old_ids.contains(id)).collect();
        let closed: Vec<u64> = old_ids.iter().copied().filter(|id| !new_ids.contains(id)).collect();
        self.last_ids = new_ids;

        if added.is_empty() && closed.is_empty() {
            let chips: Vec<(u64, View)> = self.chips.iter().map(|chip| (chip.id, chip.root.clone())).collect();
            self.animation.borrow_mut().resync(&chips);
            // A rebuild detached the leaving chips; keep them mounted while a
            // running exit still paints them.
            let leaving_roots = self.animation.borrow().leaving_roots();
            for root in leaving_roots {
                self.root.add(&root);
            }
            return;
        }
        let entering = self
            .chips
            .iter()
            .filter(|chip| added.contains(&chip.id))
            .map(|chip| (chip.id, chip.root.clone()))
            .collect();
        // A closed chip keeps its handlers while it exits, so its shared target
        // flips to `Inert` first: a click can paint but never reports an index.
        for chip in &old_chips {
            if closed.contains(&chip.id) {
                chip.target.set(ChipTarget::Inert);
            }
        }
        let leaving = old_chips
            .iter()
            .filter(|chip| closed.contains(&chip.id))
            .map(|chip| (chip.id, chip.root.clone()))
            .collect();
        self.begin_chip_entrance(paint.app, entering, leaving);
        // The leaving chips stay in the row, after the live ones, until the
        // exit settles; their hit rects are never read because `chip_at` only
        // walks the live chips.
        let leaving_roots = self.animation.borrow().leaving_roots();
        for root in leaving_roots {
            self.root.add(&root);
        }
    }

    /// Start the chip entrance and arm its one ticker.
    fn begin_chip_entrance(&mut self, app: &App, entering: Vec<(u64, View)>, leaving: Vec<(u64, View)>) {
        let Some(token) = self.animation.borrow_mut().begin(entering, leaving) else {
            return;
        };
        arm_entrance(app, &self.animation, token);
    }

    /// Mount one chip: close slot, label, and its pointer wiring.
    fn mount_chip(&mut self, paint: &TabStripPaint<'_>, id: u64, index: usize, title: &str, width: u16, count: usize) {
        let title_width = width.saturating_sub(CLOSE_SLOT_W).saturating_sub(CHIP_PAD);
        let label = Text::new(paint.app, label::truncate_right(paint.app, title, title_width))
            .truncate(true)
            .max_width(title_width)
            .grow(1.0)
            .selectable(false);
        // The close control leads the chip and always reserves its two cells,
        // so revealing it never shifts the label or the chips after it.
        let close = IconView::new(paint.app, CLOSE_ICON_SLOT.width(), CLOSE_ICON_SLOT.height());
        close.slot().visible(false);
        let close_wrap = View::new(paint.app)
            .row()
            .width(CLOSE_SLOT_W)
            .height(1)
            .justify(Justify::Center)
            .align_items(Align::Center);
        close_wrap.child(close.slot());
        let chip = View::new(paint.app).row().height(1).width(width).mouse_pointer(MousePointer::POINTER);
        let gap = View::new(paint.app).width(CHIP_PAD).height(1);
        chip.child(&close_wrap).child(&gap).child(&label);

        let target = Rc::new(Cell::new(ChipTarget::Tab(index)));
        let close_shown = Rc::new(Cell::new(false));
        let suppress_click = Rc::new(Cell::new(false));
        wire_chip_pointer(
            &chip,
            &close_wrap,
            ChipWire {
                proxy: self.proxy.clone(),
                drag: Rc::clone(&self.drag),
                side: Rc::clone(&self.side),
                target: Rc::clone(&target),
                width,
                count,
                close_shown: Rc::clone(&close_shown),
                suppress_click: Rc::clone(&suppress_click),
            },
        );
        let activate_proxy = self.proxy.clone();
        let activate_side = Rc::clone(&self.side);
        let activate_target = Rc::clone(&target);
        chip.on_click(move |cx, _| {
            // A drag that ended on a different chip already reported its
            // reorder; the release must not also activate the old index.
            if suppress_click.replace(false) {
                return;
            }
            let ChipTarget::Tab(index) = activate_target.get() else {
                cx.stop_propagation();
                return;
            };
            cx.stop_propagation();
            let _ = activate_proxy
                .send(RuntimeEvent::Tab { side: activate_side.get(), input: TabInput::Activate { index } });
        });
        let hover_proxy = self.proxy.clone();
        let hover_side = Rc::clone(&self.side);
        let hover_target = Rc::clone(&target);
        chip.on_hover(move |_, hovered| {
            let ChipTarget::Tab(index) = hover_target.get() else {
                return;
            };
            let _ = hover_proxy
                .send(RuntimeEvent::Tab { side: hover_side.get(), input: TabInput::Hover { index, hovered } });
        });

        self.root.child(&chip);
        self.chips.push(ChipWidgets { id, target, root: chip, label, close, close_shown });
    }

    /// Mount the new-tab button and keep its icon for the next paint.
    fn mount_plus(&mut self, paint: &TabStripPaint<'_>) {
        let plus = View::new(paint.app)
            .row()
            .width(TAB_NEW_BTN_W)
            .height(1)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .mouse_pointer(MousePointer::POINTER);
        let plus_icon = IconView::new(paint.app, PLUS_ICON_SLOT.width(), PLUS_ICON_SLOT.height());
        plus.child(plus_icon.slot());
        let plus_proxy = self.proxy.clone();
        let plus_side = Rc::clone(&self.side);
        plus.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = plus_proxy.send(RuntimeEvent::Tab { side: plus_side.get(), input: TabInput::New });
        });
        self.root.child(&plus);
        self.plus = Some(PlusWidgets { root: plus, icon: plus_icon });
    }

    fn apply_hover(&mut self, paint: &mut TabStripPaint<'_>) {
        let base = paint.resolved.surface_base;
        let canvas = paint.background;
        let icons = paint.icons;
        let muted = paint.resolved.text_muted;
        let (selected_surface, selected_text) = selected_colors(paint.resolved, base);
        #[cfg(test)]
        self.close_flatten.clear();
        for (shown, chip) in self.chips.iter_mut().enumerate() {
            let index = self.signature.as_ref().map_or(shown, |(_, _, _, start, _)| start.saturating_add(shown));
            let emphasis = if index == self.active {
                Emphasis::Selected
            } else if self.hovered == Some(index) {
                Emphasis::Hovered
            } else {
                Emphasis::Resting
            };
            let colors = surfaces(emphasis, paint.resolved, base, selected_surface, selected_text);
            chip.root.bg(colors.background);
            chip.label.fg(colors.text_fg);
            let show_close = self.hovered == Some(index);
            chip.close.slot().visible(show_close);
            chip.close_shown.set(show_close);
            // A resting chip is transparent over the host canvas, so its icon
            // flattens onto that canvas; a lit chip flattens onto its own fill.
            let flatten = if emphasis == Emphasis::Resting { canvas } else { colors.flatten };
            if show_close {
                let tint = if emphasis == Emphasis::Selected { selected_text } else { muted };
                let request = IconSemanticRequest::new(CLOSE_ROLE, CLOSE_ICON_SLOT, icons, tint, flatten, false);
                let _ = paint.icon_runtime.present_semantic(&mut chip.close, request);
            }
            #[cfg(test)]
            self.close_flatten.push(flatten);
        }
        if let Some(plus) = &mut self.plus {
            plus.root.bg(super::theme_adapter::to_open_color(canvas));
            let request = IconSemanticRequest::new(PLUS_ROLE, PLUS_ICON_SLOT, icons, muted, canvas, false);
            let _ = paint.icon_runtime.present_semantic(&mut plus.icon, request);
            #[cfg(test)]
            {
                self.plus_flatten = Some(canvas);
            }
        }
    }
}

/// The pointer wiring one chip needs.
struct ChipWire {
    proxy: AppProxy,
    drag: Rc<Cell<Option<DragState>>>,
    side: Rc<Cell<crate::panes::layout::PaneSide>>,
    target: Rc<Cell<ChipTarget>>,
    width: u16,
    count: usize,
    close_shown: Rc<Cell<bool>>,
    suppress_click: Rc<Cell<bool>>,
}

/// Wire a chip's pointer: middle-click close, left-drag reorder, and the close
/// control's own click.
///
/// Every handler reads the shared target first. A leaving chip reads `Inert`,
/// swallows the press, and reports nothing.
fn wire_chip_pointer(chip: &View, close_wrap: &View, wire: ChipWire) {
    let ChipWire { proxy, drag, side, target, width, count, close_shown, suppress_click } = wire;
    let close_proxy = proxy.clone();
    let close_drag = Rc::clone(&drag);
    let close_side = Rc::clone(&side);
    let close_target = Rc::clone(&target);
    close_wrap.on_click(move |cx, _| {
        let ChipTarget::Tab(index) = close_target.get() else {
            cx.stop_propagation();
            return;
        };
        // The slot keeps its cells while the icon is hidden; an invisible X is
        // not a close target, so let the click reach the chip and activate it.
        if !close_shown.get() {
            return;
        }
        let side = close_side.get();
        if let Some(state) = close_drag.take()
            && state.hover_sent
        {
            let _ = close_proxy
                .send(RuntimeEvent::Tab { side, input: TabInput::Hover { index: state.target, hovered: false } });
        }
        cx.stop_propagation();
        let _ = close_proxy.send(RuntimeEvent::Tab { side, input: TabInput::Close { index } });
    });
    chip.on_mouse(move |cx, event| {
        let ChipTarget::Tab(index) = target.get() else {
            if matches!(
                event.kind,
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right | MouseButton::Middle)
                    | MouseEventKind::Up(MouseButton::Left)
            ) {
                cx.stop_propagation();
            }
            return;
        };
        let side = side.get();
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                suppress_click.set(false);
                drag.set(Some(DragState::new(index, event.x, width.saturating_add(1))));
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(mut state) = drag.get() {
                    let target = state.target_for(event.x, count);
                    if target != state.target {
                        // The target chip's hover surface is the insertion marker
                        // while the drag is live.
                        let _ = proxy.send(RuntimeEvent::Tab {
                            side,
                            input: TabInput::Hover { index: state.target, hovered: false },
                        });
                        let _ = proxy
                            .send(RuntimeEvent::Tab { side, input: TabInput::Hover { index: target, hovered: true } });
                        state.target = target;
                        state.hover_sent = true;
                        drag.set(Some(state));
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(state) = drag.take() {
                    if state.hover_sent {
                        let _ = proxy.send(RuntimeEvent::Tab {
                            side,
                            input: TabInput::Hover { index: state.target, hovered: false },
                        });
                    }
                    if state.target != state.from {
                        let _ = proxy.send(RuntimeEvent::Tab {
                            side,
                            input: TabInput::Reorder { from: state.from, to: state.target },
                        });
                        // The release still lands on the pressed chip, so its click
                        // handler must ignore this one.
                        suppress_click.set(true);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Middle) => {
                cx.stop_propagation();
                let _ = proxy.send(RuntimeEvent::Tab { side, input: TabInput::Close { index } });
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        CHIP_PAD, CLOSE_SLOT_W, DragState, TAB_CHIP_MAX_W, TAB_CHIP_MIN_W, TAB_NEW_BTN_W, TabInput, TabStripModel,
        TabStripPaint, TabStripView, tab_strip_layout,
    };
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::icons::view::{IconSlotPresentation, IconView};
    use crate::panes::layout::PaneSide;
    use crate::shell::runtime::RuntimeEvent;
    use crate::theme::{TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::{Container, Widget};
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Collect every strip input the widgets send during a test.
    fn collect_inputs(app: &TestApp) -> Rc<RefCell<Vec<TabInput>>> {
        let inputs = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&inputs);
        app.on_message(move |_, event| {
            if let RuntimeEvent::Tab { input, .. } = event {
                sink.borrow_mut().push(*input);
            }
        });
        inputs
    }

    fn resolved() -> crate::theme::ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme resolves");
        *resolution.theme()
    }

    fn settled_runtime() -> IconRuntime {
        let mut runtime = IconRuntime::new();
        runtime.settle();
        runtime.set_terminal_metrics(100, 50, Some((1000, 800)));
        runtime
    }

    /// Mount a two-chip strip and return it with the canvas it painted on.
    fn mounted_strip(app: &TestApp, hovered: Option<usize>) -> (TabStripView, crate::theme::Color) {
        mounted_strip_titled(app, &["first", "second"], hovered)
    }

    /// Mount a strip with the given titles and return it with its canvas.
    fn mounted_strip_titled(
        app: &TestApp,
        titles: &[&str],
        hovered: Option<usize>,
    ) -> (TabStripView, crate::theme::Color) {
        let mut strip = TabStripView::new(app, &app.proxy(), PaneSide::First);
        app.root().add(strip.widget());
        let titles: Vec<String> = titles.iter().map(|title| (*title).to_owned()).collect();
        let ids: Vec<u64> = titles.iter().map(|title| id(title)).collect();
        let resolved = resolved();
        let canvas = resolved.surface_base.bumped();
        let mut runtime = settled_runtime();
        strip.sync_with_ids(
            &TabStripModel { titles: &titles, active: 0, forced: false, hovered, avail: 80 },
            &ids,
            &mut TabStripPaint {
                app,
                resolved: &resolved,
                icons: IconSettings::default(),
                icon_runtime: &mut runtime,
                background: canvas,
            },
        );
        let _ = app.render();
        (strip, canvas)
    }

    /// A stable chip id derived from a title, so a test can drop one chip and
    /// keep the others' identities.
    fn id(title: &str) -> u64 {
        u64::from(title.as_bytes().first().copied().unwrap_or(0))
    }

    /// Re-project a strip with title-derived ids and no hover.
    fn sync_strip(strip: &mut TabStripView, app: &TestApp, titles: &[&str], avail: u16) {
        sync_strip_hovered(strip, app, titles, avail, None);
    }

    /// Re-project a strip with title-derived ids and an optional hover.
    fn sync_strip_hovered(
        strip: &mut TabStripView,
        app: &TestApp,
        titles: &[&str],
        avail: u16,
        hovered: Option<usize>,
    ) {
        let titles: Vec<String> = titles.iter().map(|title| (*title).to_owned()).collect();
        let ids: Vec<u64> = titles.iter().map(|title| id(title)).collect();
        let resolved = resolved();
        let mut runtime = settled_runtime();
        strip.sync_with_ids(
            &TabStripModel { titles: &titles, active: 0, forced: true, hovered, avail },
            &ids,
            &mut TabStripPaint {
                app,
                resolved: &resolved,
                icons: IconSettings::default(),
                icon_runtime: &mut runtime,
                background: resolved.surface_base.bumped(),
            },
        );
    }

    /// An enabled tab-strip spec with a short run so a manual tick settles it.
    fn enabled_spec() -> crate::config::AnimationSpec {
        use crate::config::animation::{AnimationSettings, AnimationSurface, AnimationValue};
        let mut settings = AnimationSettings::default();
        let surface = AnimationSurface::TabStrip;
        settings.set(surface, AnimationValue::Enabled(true));
        // Long enough that a real render in a test never settles a run; the
        // manual settle tick jumps past it.
        settings.set(surface, AnimationValue::Ms(5_000));
        settings.spec(surface)
    }

    /// One strip with the entrance enabled and one chip mounted.
    fn animated_strip(app: &TestApp) -> TabStripView {
        let mut strip = TabStripView::new(app, &app.proxy(), PaneSide::First);
        app.root().add(strip.widget());
        strip.animation.borrow_mut().set_spec(enabled_spec());
        sync_strip(&mut strip, app, &["a"], 80);
        strip
    }

    /// The running token, settled by one long manual tick.
    fn settle(strip: &TabStripView) {
        let token = strip.animation.borrow().token();
        if let Some(token) = token {
            strip.animation.borrow_mut().advance(token, 10_000);
        }
    }

    #[test]
    fn an_added_chip_enters_and_a_closed_chip_exits() {
        let app = TestApp::new(80, 10);
        let mut strip = animated_strip(&app);
        settle(&strip);
        assert!(!strip.animation.borrow().is_running());

        // A second chip is added: it is the only entering item.
        sync_strip(&mut strip, &app, &["a", "b"], 80);
        {
            let animation = strip.animation.borrow();
            assert!(animation.is_running(), "the add starts the entrance");
            assert_eq!(animation.entering_ids().len(), 1, "only the added chip enters");
            assert_eq!(animation.entering_ids().first().copied(), Some(id("b")));
            assert!(animation.leaving_ids().is_empty(), "an add closes nothing");
        }
        settle(&strip);

        // Closing the first chip leaves it mounted as the leaving item.
        sync_strip(&mut strip, &app, &["b"], 80);
        {
            let animation = strip.animation.borrow();
            assert!(animation.is_running(), "the close starts the exit");
            assert!(animation.entering_ids().is_empty(), "a close adds nothing");
            assert_eq!(animation.leaving_ids().len(), 1, "the closed chip leaves");
            assert_eq!(animation.leaving_ids().first().copied(), Some(id("a")));
        }
        settle(&strip);
        assert!(!strip.animation.borrow().is_running(), "the transition settles");
        assert!(strip.animation.borrow().leaving_ids().is_empty(), "the leaving chip is dropped after settle");
    }

    #[test]
    fn hover_theme_and_resize_repaints_never_start_a_transition() {
        let app = TestApp::new(80, 10);
        let mut strip = animated_strip(&app);
        settle(&strip);

        // Hover moves neither the ids nor the shape.
        sync_strip_hovered(&mut strip, &app, &["a"], 80, Some(0));
        assert!(!strip.animation.borrow().is_running(), "hover never animates");

        // A resize rebuilds with new widths but the same ids.
        sync_strip(&mut strip, &app, &["a"], 20);
        assert!(!strip.animation.borrow().is_running(), "a resize never animates");
    }

    #[test]
    fn a_reorder_keeps_every_id_and_never_animates() {
        let app = TestApp::new(80, 10);
        let mut strip = TabStripView::new(&app, &app.proxy(), PaneSide::First);
        app.root().add(strip.widget());
        strip.animation.borrow_mut().set_spec(enabled_spec());
        sync_strip(&mut strip, &app, &["a", "b"], 80);
        settle(&strip);

        // The same two ids in the other order is a reorder, not an add or close.
        let titles = vec!["b".to_owned(), "a".to_owned()];
        let ids = vec![id("b"), id("a")];
        let resolved = resolved();
        let mut runtime = settled_runtime();
        strip.sync_with_ids(
            &TabStripModel { titles: &titles, active: 0, forced: false, hovered: None, avail: 80 },
            &ids,
            &mut TabStripPaint {
                app: &app,
                resolved: &resolved,
                icons: IconSettings::default(),
                icon_runtime: &mut runtime,
                background: resolved.surface_base.bumped(),
            },
        );
        assert!(!strip.animation.borrow().is_running(), "a reorder never animates");
        assert!(!strip.animation.borrow().ticker_armed(), "a reorder arms no ticker");
    }

    #[test]
    fn a_stale_token_is_ignored() {
        let app = TestApp::new(80, 10);
        let mut strip = animated_strip(&app);
        let first = strip.animation.borrow().token().expect("the first run");
        sync_strip(&mut strip, &app, &["a", "b"], 80);
        let second = strip.animation.borrow().token().expect("the second run");
        assert_ne!(first, second, "a replacement starts a new token");

        strip.animation.borrow_mut().advance(first, 10_000);
        assert!(strip.animation.borrow().is_running(), "the stale tick settles nothing");
        assert_eq!(strip.animation.borrow().token(), Some(second));
    }

    #[test]
    fn a_click_on_a_leaving_chip_sends_nothing() {
        let app = TestApp::new(80, 10);
        let inputs = collect_inputs(&app);
        let mut strip = animated_strip(&app);
        sync_strip(&mut strip, &app, &["a", "b"], 80);
        settle(&strip);
        sync_strip(&mut strip, &app, &["b"], 80);
        let _ = app.render();

        let leaving = strip.animation.borrow().leaving_roots();
        assert!(!leaving.is_empty(), "the closed chip is leaving");
        inputs.borrow_mut().clear();
        for root in &leaving {
            let rect = root.rect();
            let x = crate::shell::layout::screen_cell(rect.screen_x + f64::from(rect.width) / 2.0);
            let y = crate::shell::layout::screen_cell(rect.screen_y);
            app.click(x, y);
        }
        assert!(inputs.borrow().is_empty(), "a leaving chip reports nothing: {:?}", inputs.borrow());

        // Positive control: the same click on a live chip still activates.
        let live = strip.chips.first().expect("a live chip").root.rect();
        let x = crate::shell::layout::screen_cell(live.screen_x + f64::from(live.width) / 2.0);
        let y = crate::shell::layout::screen_cell(live.screen_y);
        app.click(x, y);
        assert!(
            inputs.borrow().iter().any(|input| matches!(input, TabInput::Activate { .. })),
            "a live chip activates: {:?}",
            inputs.borrow()
        );
    }

    #[test]
    fn the_ticker_is_dropped_after_settle() {
        let app = TestApp::new(80, 10);
        let strip = animated_strip(&app);
        assert!(strip.animation.borrow().ticker_armed(), "the running entrance arms one ticker");
        settle(&strip);
        assert!(!strip.animation.borrow().is_running());
        assert!(!strip.animation.borrow().ticker_armed(), "the settled entrance drops its ticker");
    }

    #[test]
    fn roomy_strips_keep_the_maximum_chip_width() {
        let layout = tab_strip_layout(120, 2, 0);
        assert_eq!(layout.widths, vec![TAB_CHIP_MAX_W, TAB_CHIP_MAX_W]);
        assert_eq!((layout.start, layout.end), (0, 2));
    }

    #[test]
    fn chips_shrink_together_to_fit() {
        let layout = tab_strip_layout(40, 4, 0);
        assert!(layout.widths.iter().all(|width| *width < TAB_CHIP_MAX_W));
        assert!(layout.widths.iter().all(|width| *width >= TAB_CHIP_MIN_W));
        assert_eq!((layout.start, layout.end), (0, 4));
    }

    #[test]
    fn at_the_minimum_the_window_follows_the_active_chip() {
        let layout = tab_strip_layout(20, 4, 0);
        assert_eq!(layout.widths, vec![TAB_CHIP_MIN_W; 4]);
        assert_eq!((layout.start, layout.end), (0, 1));

        let layout = tab_strip_layout(20, 4, 3);
        assert_eq!((layout.start, layout.end), (3, 4));
    }

    #[test]
    fn narrow_strips_never_overflow_the_available_width() {
        for avail in 4..=40u16 {
            for count in 1..=5usize {
                for active in 0..count {
                    let layout = tab_strip_layout(avail, count, active);
                    let shown = layout.end.saturating_sub(layout.start);
                    let width = layout.widths.get(layout.start).copied().unwrap_or(0);
                    let total = width
                        .saturating_mul(u16::try_from(shown).unwrap_or(u16::MAX))
                        .saturating_add(u16::try_from(shown).unwrap_or(u16::MAX))
                        .saturating_add(TAB_NEW_BTN_W);
                    assert!(total <= avail, "avail {avail}, count {count}, active {active}: {layout:?}");
                    if shown > 0 {
                        assert!(layout.start <= active && active < layout.end, "the active chip stays visible");
                    }
                }
            }
        }
    }

    #[test]
    fn an_empty_strip_has_no_window() {
        let layout = tab_strip_layout(80, 0, 0);
        assert_eq!(layout.widths, Vec::<u16>::new());
        assert_eq!((layout.start, layout.end), (0, 0));
    }

    #[test]
    fn the_close_slot_leads_the_chip_and_keeps_its_two_cells() {
        let app = TestApp::new(80, 10);
        let (strip, _) = mounted_strip(&app, Some(0));

        let chip = strip.chips.first().expect("the first chip mounts");
        let chip_rect = chip.root.rect();
        let close_rect = chip.close.slot().rect();
        let label_rect = chip.label.rect();
        assert_eq!(f64::from(chip_rect.width), f64::from(TAB_CHIP_MAX_W));
        assert_eq!(f64::from(close_rect.width), f64::from(CLOSE_SLOT_W), "the close slot keeps its reserved width");
        assert!(
            label_rect.screen_x >= close_rect.screen_x + f64::from(close_rect.width),
            "the label follows the close slot: {label_rect:?} vs {close_rect:?}"
        );
        assert!(
            close_rect.screen_x + f64::from(close_rect.width) <= chip_rect.screen_x + f64::from(chip_rect.width),
            "the close slot stays inside the chip"
        );
        let plus = strip.plus.as_ref().expect("the plus control mounts").root.rect();
        assert!(plus.screen_x > chip_rect.screen_x, "the plus button follows the chips");
    }

    #[test]
    fn the_close_slot_is_flush_with_the_chip_left_edge() {
        for title in ["x", "a very long tab title that must truncate"] {
            let app = TestApp::new(80, 10);
            let (strip, _) = mounted_strip_titled(&app, &[title, "other"], Some(0));
            let chip = strip.chips.first().expect("the first chip mounts");
            let chip_rect = chip.root.rect();
            let close_rect = chip.close.slot().rect();
            let close_left = close_rect.screen_x;
            let chip_left = chip_rect.screen_x;
            assert!(
                (close_left - chip_left).abs() < 0.001,
                "the close slot sits at the chip's left content edge for {title:?}: {close_rect:?} vs {chip_rect:?}"
            );
            assert_eq!(
                chip.label.rect().screen_x,
                close_rect.screen_x + f64::from(close_rect.width) + f64::from(CHIP_PAD),
                "one gap separates the close slot and label for {title:?}"
            );
        }
    }

    /// Whether a mounted raster has more than one pixel value, i.e. real
    /// glyph content rather than a uniform fill.
    fn raster_has_content(icon: &IconView) -> bool {
        let Some(pixels) = icon.raster_pixels() else {
            return false;
        };
        let mut colors = std::collections::BTreeSet::new();
        for pixel in pixels.bytes().as_chunks::<4>().0 {
            colors.insert(*pixel);
        }
        colors.len() > 1
    }

    /// Whether every cell of a rect differs from the given background.
    fn cells_differ_from(
        frame: &opentui::testing::Capture,
        rect: opentui::prelude::Rect,
        background: opentui::prelude::Color,
    ) -> bool {
        let x0 = crate::shell::layout::screen_cell(rect.screen_x);
        let y0 = crate::shell::layout::screen_cell(rect.screen_y);
        let width = crate::shell::layout::screen_cell(f64::from(rect.width));
        let height = crate::shell::layout::screen_cell(f64::from(rect.height));
        (y0..y0 + height).all(|y| {
            (x0..x0 + width).all(|x| {
                frame
                    .cell(u32::from(x), u32::from(y))
                    .is_some_and(|cell| cell.fg != background || cell.bg != background)
            })
        })
    }

    #[test]
    fn raster_mode_paints_visible_close_and_plus_icons() {
        let app = TestApp::new(80, 10);
        let (strip, canvas) = mounted_strip(&app, Some(0));
        let frame = app.render();
        let canvas = crate::shell::theme_adapter::to_open_color(canvas);

        let chip = strip.chips.first().expect("the first chip mounts");
        assert_eq!(chip.close.presentation(), IconSlotPresentation::Raster, "the close icon is a raster");
        assert!(raster_has_content(&chip.close), "the close raster has glyph pixels");
        assert!(cells_differ_from(&frame, chip.close.slot().rect(), canvas), "the close cells paint");

        let plus = strip.plus.as_ref().expect("the plus control mounts");
        assert_eq!(plus.icon.presentation(), IconSlotPresentation::Raster, "the plus icon is a raster");
        assert!(raster_has_content(&plus.icon), "the plus raster has glyph pixels");
        assert!(cells_differ_from(&frame, plus.icon.slot().rect(), canvas), "the plus cells paint");
    }

    #[test]
    fn the_plus_button_surface_and_whole_rect_stay_clickable() {
        let app = TestApp::new(80, 10);
        let inputs = collect_inputs(&app);
        let (strip, canvas) = mounted_strip(&app, None);
        let frame = app.render();
        let canvas_open = crate::shell::theme_adapter::to_open_color(canvas);
        let rect = strip.plus.as_ref().expect("the plus control mounts").root.rect();
        let x0 = crate::shell::layout::screen_cell(rect.screen_x);
        let y = crate::shell::layout::screen_cell(rect.screen_y);
        let width = crate::shell::layout::screen_cell(f64::from(rect.width));

        // The leftmost cell is outside the centered icon, so it shows the
        // button's own surface.
        let surface = frame.cell(u32::from(x0), u32::from(y)).expect("the plus surface renders");
        assert_eq!(surface.bg, canvas_open, "the plus button paints the canvas");

        for offset in 0..width {
            inputs.borrow_mut().clear();
            app.click(x0.saturating_add(offset), y);
            assert!(
                inputs.borrow().iter().any(|input| matches!(input, TabInput::New)),
                "cell {offset} of the plus button opens a tab"
            );
        }
    }

    #[test]
    fn the_plus_and_resting_close_flatten_onto_the_host_canvas() {
        let app = TestApp::new(80, 10);
        let (strip, canvas) = mounted_strip(&app, None);

        assert_eq!(strip.close_flatten.get(1).copied(), Some(canvas), "the resting close uses the canvas");
        assert_eq!(strip.plus_flatten, Some(canvas), "the plus control uses the canvas");
    }

    #[test]
    fn a_hovered_close_flattens_onto_its_chip_fill() {
        use crate::shell::surfaces::{Emphasis, selected_colors, surfaces};

        let app = TestApp::new(80, 10);
        let (strip, _) = mounted_strip(&app, Some(1));
        let resolved = resolved();
        let base = resolved.surface_base;
        let (selected_surface, selected_text) = selected_colors(&resolved, base);
        let expected = surfaces(Emphasis::Hovered, &resolved, base, selected_surface, selected_text).flatten;

        assert_eq!(strip.close_flatten.get(1).copied(), Some(expected), "the hovered close matches the chip fill");
    }

    #[test]
    fn a_reorder_drag_sends_one_reorder_and_no_activate() {
        let app = TestApp::new(80, 10);
        let inputs = collect_inputs(&app);
        let (strip, _) = mounted_strip(&app, None);
        let chip = strip.chips.first().expect("the first chip mounts");
        let rect = chip.root.rect();
        let x = crate::shell::layout::screen_cell(chip.label.rect().screen_x);
        let y = crate::shell::layout::screen_cell(rect.screen_y);

        // Thirteen cells stays inside a 24-wide chip but crosses half a stride,
        // so the drag targets the next chip while the release still lands here.
        app.drag((x, y), (x.saturating_add(13), y));

        let inputs = inputs.borrow();
        let reorders = inputs.iter().filter(|input| matches!(input, TabInput::Reorder { .. })).count();
        assert_eq!(reorders, 1, "the drag reports one reorder: {inputs:?}");
        assert!(
            !inputs.iter().any(|input| matches!(input, TabInput::Activate { .. })),
            "the release does not also activate: {inputs:?}"
        );
    }

    #[test]
    fn a_hidden_close_slot_activates_its_chip() {
        let app = TestApp::new(80, 10);
        let inputs = collect_inputs(&app);
        let (strip, _) = mounted_strip(&app, None);
        let close = strip.chips.first().expect("the first chip mounts").close.slot().rect();
        let x = crate::shell::layout::screen_cell(close.screen_x);
        let y = crate::shell::layout::screen_cell(close.screen_y);

        app.click(x, y);

        let inputs = inputs.borrow();
        assert!(
            inputs.iter().any(|input| matches!(input, TabInput::Activate { index: 0 })),
            "the invisible X lets the chip activate: {inputs:?}"
        );
        assert!(
            !inputs.iter().any(|input| matches!(input, TabInput::Close { .. })),
            "the invisible X is not a close target: {inputs:?}"
        );
    }

    #[test]
    fn a_revealed_close_slot_closes_its_chip() {
        let app = TestApp::new(80, 10);
        let inputs = collect_inputs(&app);
        let (strip, _) = mounted_strip(&app, Some(0));
        let close = strip.chips.first().expect("the first chip mounts").close.slot().rect();
        let x = crate::shell::layout::screen_cell(close.screen_x);
        let y = crate::shell::layout::screen_cell(close.screen_y);

        app.click(x, y);

        let inputs = inputs.borrow();
        assert!(
            inputs.iter().any(|input| matches!(input, TabInput::Close { index: 0 })),
            "the revealed X closes: {inputs:?}"
        );
        assert!(
            !inputs.iter().any(|input| matches!(input, TabInput::Activate { .. })),
            "the revealed X does not also activate: {inputs:?}"
        );
    }

    #[test]
    fn a_drag_maps_pointer_columns_to_whole_chip_strides() {
        let drag = DragState::new(1, 10, 10);
        assert_eq!(drag.target_for(10, 4), 1, "no movement stays put");
        assert_eq!(drag.target_for(24, 4), 2, "one stride right");
        assert_eq!(drag.target_for(35, 4), 3, "far right clamps to the last chip");
        assert_eq!(drag.target_for(0, 4), 0, "far left clamps to the first chip");
    }

    #[test]
    fn rebinding_a_strip_moves_its_inputs_to_the_new_pane() {
        let app = TestApp::new(80, 10);
        let sides = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&sides);
        app.on_message(move |_, event| {
            if let RuntimeEvent::Tab { side, .. } = event {
                sink.borrow_mut().push(*side);
            }
        });
        let (mut strip, _) = mounted_strip(&app, None);
        strip.rebind_side(PaneSide::Second);
        let chip = strip.chips.first().expect("the first chip mounts");
        let rect = chip.root.rect();
        let x = crate::shell::layout::screen_cell(chip.label.rect().screen_x);
        let y = crate::shell::layout::screen_cell(rect.screen_y);

        app.click(x, y);

        assert_eq!(
            sides.borrow().first(),
            Some(&PaneSide::Second),
            "the chip reports the rebound pane: {:?}",
            sides.borrow()
        );
    }

    #[test]
    fn a_window_end_change_rebuilds_the_strip() {
        let app = TestApp::new(80, 24);
        let (mut strip, _) = mounted_strip_titled(&app, &["a", "b", "c", "d", "e"], None);
        // At the minimum width the window is `fit` chips from the active one.
        sync_strip(&mut strip, &app, &["a", "b", "c", "d", "e"], 21);
        assert_eq!(strip.chips.len(), 2, "avail 21 fits two chips");
        sync_strip(&mut strip, &app, &["a", "b", "c", "d", "e"], 30);
        assert_eq!(strip.chips.len(), 3, "the same start with a wider end remounts the strip");
    }
}
