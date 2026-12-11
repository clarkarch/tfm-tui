//! Pool sizing, mounting, and unmounting for the mounted-row adapter.
//!
//! The pool holds at most the current bound: the viewport plus the pool
//! overscan while windowing is on, one slot per entry otherwise. Every mount
//! writes the index cell and `mounted_index` together. A shrink clears the
//! canvas and re-adds the retained roots because the framework has no
//! per-child removal.

use super::super::probe;
use super::super::runtime::RuntimeEvent;
use super::super::view_window::OVERSCAN_ROWS;
use super::{RowGeometry, RowStyle, Rows, Slot};
use crate::shell::state::ShellEvent;
use opentui::prelude::{
    Align, Alignment, Container, Edge, Input, Justify, MouseButton, MouseEventKind, MousePointer, Text, View, Widget,
    WrapMode as TextWrap,
};

/// The list size column width in cells.
const SIZE_WIDTH: u16 = 9;
/// The list modified column width in cells.
const MODIFIED_WIDTH: u16 = 16;
/// Extra pool rows beyond the viewport on each side.
///
/// The window keeps [`OVERSCAN_ROWS`] and the pool keeps twice that, so a slide
/// over a whole screen still fits without growing.
const POOL_OVERSCAN_ROWS: u32 = OVERSCAN_ROWS * 2;

impl Rows {
    /// The pool bound for the current geometry and toggle.
    fn bound(&self) -> usize {
        let rows = if self.windowed { self.viewport_rows.saturating_add(POOL_OVERSCAN_ROWS) } else { self.total_rows };
        let bound = rows.saturating_mul(self.geometry.columns());
        usize::try_from(bound).unwrap_or(usize::MAX)
    }

    /// Record the current counts for the tests.
    pub(super) fn write_probe(&self) {
        let mounted = self.pool.iter().filter(|slot| slot.mounted_index.is_some()).count();
        match self.style {
            RowStyle::Grid => probe::write_grid(mounted, self.pool.len(), self.bound()),
            RowStyle::List => probe::write_list(mounted, self.pool.len(), self.bound()),
        }
    }

    /// The first free pool slot.
    pub(super) fn free_slot(&self) -> Option<usize> {
        self.pool.iter().position(|slot| slot.mounted_index.is_none())
    }

    /// Hide one slot and drop its descriptor.
    pub(super) fn unmount(&mut self, at: usize) {
        let Some(slot) = self.pool.get_mut(at) else { return };
        if slot.root.is_visible() {
            slot.root.visible(false);
        }
        slot.mounted_index = None;
        slot.mounted = None;
    }

    /// Hide every mounted slot.
    pub(super) fn unmount_all(&mut self) {
        for at in 0..self.pool.len() {
            self.unmount(at);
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
                self.pool.get(at).and_then(|slot| slot.mounted_index).is_some_and(|index| self.outside(index, rows));
            if outside {
                self.unmount(at);
            }
        }
    }

    /// Mount one entry index into a free slot.
    ///
    /// The index cell and `mounted_index` are written together, and the row is
    /// positioned absolutely before it is shown. The descriptor stays `None` so
    /// the next sync repaints the icon.
    pub(super) fn mount_at(&mut self, at: usize, index: u32) {
        let Some(rows) = self.window.rows() else { return };
        if !rows.contains(&self.geometry.row_of(index)) {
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
        slot.index.set(index);
        slot.mounted_index = Some(index);
        slot.root.position(Edge::Left, left);
        slot.root.position(Edge::Top, top);
        slot.root.bg(background);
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

    /// Resize the pool to the current bound.
    ///
    /// Growing appends new roots to the canvas. Shrinking unmounts the surplus,
    /// truncates the pool, then rebuilds the canvas from the retained roots in
    /// order, because there is no public per-child removal.
    pub(super) fn resize_pool(&mut self) {
        let bound = self.bound();
        while self.pool.len() < bound {
            let slot = self.build_slot();
            self.pool.push(slot);
        }
        if self.pool.len() > bound {
            for at in bound..self.pool.len() {
                self.unmount(at);
            }
            self.pool.truncate(bound);
            self.canvas.clear();
            for slot in &self.pool {
                self.canvas.add(&slot.root);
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
        let size = (self.style == RowStyle::List)
            .then(|| Text::new(&self.app, "").width(SIZE_WIDTH).align(Alignment::Right).selectable(false));
        let modified =
            (self.style == RowStyle::List).then(|| Text::new(&self.app, "").width(MODIFIED_WIDTH).selectable(false));
        if let Some(size) = &size {
            root = root.child(size);
        }
        if let Some(modified) = &modified {
            root = root.child(modified);
        }
        root = root.visible(false);

        let index = std::rc::Rc::new(std::cell::Cell::new(0));
        let proxy = self.proxy.clone();
        let row_index = index.clone();
        root.on_mouse(move |cx, event| {
            let index = usize::try_from(row_index.get()).unwrap_or(usize::MAX);
            match event.kind {
                // The selection moves at the press so the payload is armed
                // before the first drag cell, and the trailing click is gone.
                MouseEventKind::Down(MouseButton::Left) => {
                    cx.stop_propagation();
                    let _ = proxy.send(RuntimeEvent::FilePress {
                        index,
                        modifiers: event.modifiers,
                        column: event.x,
                        row: event.y,
                    });
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    let _ = proxy.send(RuntimeEvent::FileDrag { column: event.x, row: event.y });
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    cx.stop_propagation();
                    let _ = proxy.send(RuntimeEvent::FileRelease { column: event.x, row: event.y });
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    cx.stop_propagation();
                    let _ = proxy.send(RuntimeEvent::ContextClick { index, column: event.x, row: event.y });
                }
                // Enter on real pointer motion. The framework also re-fires
                // hover after any repaint; a rebuild under a stationary
                // pointer must not light the row that happened to land under
                // it, so motion alone drives the hover.
                MouseEventKind::Moved => {
                    let _ = proxy.send(RuntimeEvent::FileHover(Some(index)));
                }
                _ => {}
            }
        });
        let hover_proxy = self.proxy.clone();
        root.on_hover(move |_, hovered| {
            if !hovered {
                let _ = hover_proxy.send(RuntimeEvent::FileHover(None));
            }
        });

        self.canvas.add(&root);
        let mut cells = vec![label];
        if let Some(size) = size {
            cells.push(size);
        }
        if let Some(modified) = modified {
            cells.push(modified);
        }
        Slot { root, icon, editor, editor_session: None, cells, index, mounted_index: None, mounted: None }
    }
}
