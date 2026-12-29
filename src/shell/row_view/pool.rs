//! Pool sizing, mounting, and unmounting for the mounted-row adapter.
//!
//! The pool holds at most the current bound: the viewport plus the pool
//! overscan while windowing is on, one slot per entry otherwise. During an
//! entrance the bound grows by the leaving rows, capped at twice the base, and
//! returns after settle. Every mount writes the pointer target and the slot
//! state together. A shrink clears the canvas and re-adds the retained roots
//! because the framework has no per-child removal.

use super::super::probe;
use super::super::runtime::RuntimeEvent;
use super::super::view_window::OVERSCAN_ROWS;
use super::{META_WIDTH, RowGeometry, RowStyle, Rows, Slot};
use crate::shell::state::ShellEvent;
use opentui::prelude::{
    Align, Alignment, Container, Edge, Input, Justify, MouseButton, MouseEventKind, MousePointer, Text, View, Widget,
    WrapMode as TextWrap,
};

/// Extra pool rows beyond the viewport on each side.
///
/// The window keeps [`OVERSCAN_ROWS`] and the pool keeps twice that, so a slide
/// over a whole screen still fits without growing.
const POOL_OVERSCAN_ROWS: u32 = OVERSCAN_ROWS * 2;

impl Rows {
    /// The base pool bound for the current geometry and toggle.
    pub(super) fn bound(&self) -> usize {
        let rows = if self.windowed { self.viewport_rows.saturating_add(POOL_OVERSCAN_ROWS) } else { self.total_rows };
        let bound = rows.saturating_mul(self.geometry.columns());
        usize::try_from(bound).unwrap_or(usize::MAX)
    }

    /// The bound while an entrance runs: the base plus the leaving rows, at
    /// most twice the base.
    pub(super) fn pool_bound(&self) -> usize {
        let base = self.bound();
        if !self.entrance_running() {
            return base;
        }
        let leaving = self.pool.iter().filter(|slot| slot.state.is_leaving()).count();
        base.saturating_add(leaving).min(base.saturating_mul(2))
    }

    /// Record the current counts for the tests.
    pub(super) fn write_probe(&self) {
        let mounted = self.pool.iter().filter(|slot| slot.mounted_index().is_some()).count();
        let bound = self.pool_bound();
        match self.style {
            RowStyle::Grid => probe::write_grid(mounted, self.pool.len(), bound),
            RowStyle::List => probe::write_list(mounted, self.pool.len(), bound),
        }
    }

    /// The first free pool slot.
    pub(super) fn free_slot(&self) -> Option<usize> {
        self.pool.iter().position(|slot| slot.state.is_vacant())
    }

    /// The slot that owns one entry: its mounted slot, else a free one.
    ///
    /// `None` means the pool is full, so the caller must not mount. A leaving
    /// slot is never returned.
    pub(super) fn slot_for(&self, index: u32) -> Option<usize> {
        self.pool.iter().position(|slot| slot.mounted_index() == Some(index)).or_else(|| self.free_slot())
    }

    /// Drop every slot and rebuild the pool for a new shape.
    ///
    /// New metrics need new widgets: size, label geometry, and wrap are baked
    /// into each slot at build time. The pool is rebuilt here, not left to the
    /// next window effect, because a frozen window applies no effect while a
    /// gesture is live.
    pub(super) fn reshape(&mut self) {
        self.unmount_all();
        self.pool.clear();
        self.canvas.clear();
        self.cache.clear();
        self.resize_pool();
    }

    /// Hide one slot and drop its descriptor.
    pub(super) fn unmount(&mut self, at: usize) {
        let Some(slot) = self.pool.get_mut(at) else { return };
        if slot.root.is_visible() {
            slot.root.visible(false);
        }
        slot.target.set(super::RowTarget::Inert);
        slot.state = super::SlotState::Vacant;
        slot.mounted = None;
    }

    /// Hide every slot, leaving rows included.
    pub(super) fn unmount_all(&mut self) {
        for at in 0..self.pool.len() {
            self.unmount(at);
        }
    }

    /// Hide every mounted slot, keeping leaving rows for their exit.
    pub(super) fn unmount_all_mounted(&mut self) {
        for at in 0..self.pool.len() {
            if self.pool.get(at).is_some_and(|slot| slot.mounted_index().is_some()) {
                self.unmount(at);
            }
        }
    }

    /// Whether one entry index sits outside a window of rows.
    ///
    /// An index past the last entry is outside too, so a filtered listing
    /// hides the slots its shorter row no longer fills.
    pub(super) fn outside(&self, index: u32, rows: &std::ops::Range<u32>) -> bool {
        index >= self.entry_count || !rows.contains(&self.geometry.row_of(index))
    }

    /// Hide every mounted slot outside `rows`.
    pub(super) fn unmount_outside(&mut self, rows: &std::ops::Range<u32>) {
        for at in 0..self.pool.len() {
            let outside =
                self.pool.get(at).and_then(Slot::mounted_index).is_some_and(|index| self.outside(index, rows));
            if outside {
                self.unmount(at);
            }
        }
    }

    /// Mount one entry index into a free slot.
    ///
    /// The pointer target and the slot state are written together, and the row
    /// is positioned absolutely before it is shown. A leaving slot is never
    /// overwritten. The descriptor stays `None` so the next sync repaints the
    /// icon.
    pub(super) fn mount_at(&mut self, at: usize, index: u32) {
        let Some(rows) = self.window.rows() else { return };
        if !rows.contains(&self.geometry.row_of(index)) {
            return;
        }
        if self.pool.get(at).is_some_and(|slot| slot.state.is_leaving()) {
            return;
        }
        let (left, top) = self.geometry.position(index);
        let fallback_text = crate::shell::theme_adapter::to_open_color(self.resolved.text_base);
        let fallback_meta = crate::shell::theme_adapter::to_open_color(self.resolved.text_muted);
        let (background, cells, fgs) = match self.labels.get(&index) {
            Some(labels) => (labels.background, labels.cells.clone(), labels.fgs.clone()),
            None => (
                self.fallback.background,
                self.geometry.blank_cells(),
                self.geometry.blank_fgs(fallback_text, fallback_meta),
            ),
        };
        let Some(slot) = self.pool.get_mut(at) else { return };
        slot.target.set(super::RowTarget::Entry(index));
        slot.state = super::SlotState::Mounted { index };
        slot.root.position(Edge::Left, left);
        slot.root.position(Edge::Top, top);
        slot.root.bg(background);
        // A recycled row starts from the resting paint; the running entrance
        // re-applies this path's frame after the mount.
        slot.root.opacity(1.0);
        slot.root.translate(0.0, 0.0);
        slot.editor.visible(false);
        for (cell, text) in slot.cells.iter_mut().zip(&cells) {
            cell.set_text(text.clone());
        }
        for (cell, fg) in slot.cells.iter_mut().zip(&fgs) {
            cell.fg(*fg);
        }
        slot.root.visible(true);
        slot.mounted = None;
    }

    /// Expand row ranges into the entry indices they mount.
    pub(super) fn row_entries(&self, rows: std::ops::Range<u32>) -> Vec<u32> {
        let columns = self.geometry.columns();
        let mut entries = Vec::new();
        for row in rows {
            for column in 0..columns {
                let index = row.saturating_mul(columns).saturating_add(column);
                if index >= self.entry_count {
                    return entries;
                }
                entries.push(index);
            }
        }
        entries
    }

    /// Mount every entry of the current window.
    pub(super) fn mount_rows(&mut self) {
        let Some(rows) = self.window.rows() else { return };
        for index in self.row_entries(rows) {
            let Some(at) = self.free_slot() else { break };
            self.mount_at(at, index);
        }
    }

    /// Mount the entries of two ordered bands of newly entered rows.
    pub(super) fn mount_bands(&mut self, top: std::ops::Range<u32>, bottom: std::ops::Range<u32>) {
        for index in self.row_entries(top).into_iter().chain(self.row_entries(bottom)) {
            let Some(at) = self.free_slot() else { break };
            self.mount_at(at, index);
        }
    }

    /// Record the live document counts, unless a frozen replacement is
    /// pending. The release sync then still sees the change and runs the
    /// replaced effect instead of finding the counts already updated.
    pub(super) fn apply_counts(&mut self, entry_count: u32, total_rows: u32, pending: bool) {
        if pending {
            return;
        }
        self.entry_count = entry_count;
        self.total_rows = total_rows;
    }

    /// Resize the pool to the current bound.
    ///
    /// Growing appends new roots to the canvas. Shrinking unmounts the surplus,
    /// truncates the pool, then rebuilds the canvas from the retained roots in
    /// order, because there is no public per-child removal.
    pub(super) fn resize_pool(&mut self) {
        let bound = self.pool_bound();
        while self.pool.len() < bound {
            let slot = self.build_slot();
            self.pool.push(slot);
        }
        if self.pool.len() > bound {
            let mut excess = self.pool.len() - bound;
            let mut removed = false;
            while excess > 0 {
                let Some(at) = self.pool.iter().rposition(|slot| slot.state.is_vacant()) else { break };
                self.pool.remove(at);
                excess -= 1;
                removed = true;
            }
            if removed {
                self.canvas.clear();
                for slot in &self.pool {
                    self.canvas.add(&slot.root);
                }
            }
        }
    }

    /// The empty root for one slot, sized and laid out for the current style.
    fn blank_root(&self) -> View {
        let root = View::new(&self.app).absolute().mouse_pointer(MousePointer::POINTER);
        match self.geometry {
            RowGeometry::Grid { metrics, .. } => root
                .column()
                .width(metrics.width())
                .height(metrics.height())
                .justify(Justify::Start)
                .align_items(Align::Center),
            RowGeometry::List { row_height, usable_width, .. } => {
                root.row().width(usable_width).height(row_height).gap(1).align_items(Align::Center)
            }
        }
    }

    /// Build one free row slot.
    fn build_slot(&self) -> Slot {
        let label_width = self.geometry.label_width();
        let label_height = match self.geometry {
            RowGeometry::Grid { metrics, .. } => metrics.label_height(),
            RowGeometry::List { row_height, .. } => row_height,
        };
        let (text_wrap, label_height) = match self.wrap {
            super::WrapMode::None => (TextWrap::None, 1),
            super::WrapMode::Char => (TextWrap::Char, label_height),
            super::WrapMode::Word => (TextWrap::Word, label_height),
        };
        let mut label = Text::new(&self.app, "")
            .width(label_width)
            .height(label_height)
            .wrap(text_wrap)
            .truncate(false)
            .selectable(false);
        if self.style == RowStyle::Grid {
            label = label.align(Alignment::Center);
        }
        let editor = Input::new(&self.app).width(label_width).height(1).visible(false).set_keymap(Input::gui_keymap());
        let change_proxy = self.proxy.clone();
        editor.on_change(move |_, value| {
            let _ = change_proxy.send(RuntimeEvent::InlineChanged(value.to_owned()));
        });
        let submit_proxy = self.proxy.clone();
        editor.on_submit(move |_, _| {
            let _ = submit_proxy.send(RuntimeEvent::State(ShellEvent::SubmitInline));
        });
        editor.on_click(|cx, _| cx.stop_propagation());
        let slot_size = self.geometry.icon_slot();
        let icon = crate::icons::view::IconView::new(&self.app, slot_size.width(), slot_size.height());
        let mut root = self.blank_root().child(icon.slot()).child(&editor).child(&label);
        // One right-aligned metadata cell ends the row: the age, a separator,
        // then the size, so the size owns the row's right edge.
        let meta = (self.style == RowStyle::List).then(|| {
            Text::new(&self.app, "").width(META_WIDTH).align(Alignment::Right).truncate(true).selectable(false)
        });
        if let Some(meta) = &meta {
            root = root.child(meta);
        }
        root = root.visible(false);

        let target = std::rc::Rc::new(std::cell::Cell::new(super::RowTarget::Inert));
        let proxy = self.proxy.clone();
        let row_target = target.clone();
        let row_side = self.side.clone();
        root.on_mouse(move |cx, event| {
            let side = row_side.get();
            let super::RowTarget::Entry(index) = row_target.get() else {
                // A leaving row is visible during its exit but reports no
                // entry. Swallow the press so it cannot reach the background.
                if matches!(
                    event.kind,
                    MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
                        | MouseEventKind::Up(MouseButton::Left)
                ) {
                    cx.stop_propagation();
                }
                return;
            };
            let index = usize::try_from(index).unwrap_or(usize::MAX);
            match event.kind {
                // The selection moves at the press so the payload is armed
                // before the first drag cell, and the trailing click is gone.
                MouseEventKind::Down(MouseButton::Left) => {
                    cx.stop_propagation();
                    let _ = proxy.send(RuntimeEvent::FilePress {
                        side,
                        index,
                        modifiers: event.modifiers,
                        column: event.x,
                        row: event.y,
                    });
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    let _ = proxy.send(RuntimeEvent::FileDrag { side, column: event.x, row: event.y });
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    cx.stop_propagation();
                    let _ = proxy.send(RuntimeEvent::FileRelease { side, column: event.x, row: event.y });
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    cx.stop_propagation();
                    let _ = proxy.send(RuntimeEvent::ContextClick { side, index, column: event.x, row: event.y });
                }
                // Enter on real pointer motion. The framework also re-fires
                // hover after any repaint; a rebuild under a stationary
                // pointer must not light the row that happened to land under
                // it, so motion alone drives the hover.
                MouseEventKind::Moved => {
                    let _ = proxy.send(RuntimeEvent::FileHover { side, index: Some(index) });
                }
                _ => {}
            }
        });
        let hover_proxy = self.proxy.clone();
        let hover_side = self.side.clone();
        root.on_hover(move |_, hovered| {
            if !hovered {
                let _ = hover_proxy.send(RuntimeEvent::FileHover { side: hover_side.get(), index: None });
            }
        });

        self.canvas.add(&root);
        let mut cells = vec![label];
        if let Some(meta) = meta {
            cells.push(meta);
        }
        Slot { root, icon, editor, editor_session: None, cells, target, state: super::SlotState::Vacant, mounted: None }
    }
}
