//! The sync pass: geometry, window effect, label cache, and present.
//!
//! It lives beside the adapter it drives, so `mod.rs` keeps the type and its
//! smaller accessors while this module owns the one long state-to-widget pass.

use super::{
    Browser, BrowserLayout, Emphasis, Focus, InlineEdit, MAX_GLIDE_CELLS, MIN_GLIDE_CELLS, RowContext, RowPaint,
    RowStyle, Shape, Target, WindowEffect, current_top, merge_effect, surfaces, visible_rows,
};
use opentui::prelude::Widget;
use std::time::SystemTime;

impl super::RowView {
    /// Sync rows with the browser state and the running layout.
    #[allow(
        clippy::too_many_lines,
        clippy::too_many_arguments,
        reason = "one geometry, effect, cache, and present pass in order"
    )]
    pub(crate) fn sync(
        &mut self,
        browser: &Browser,
        layout: BrowserLayout,
        hovered: Option<usize>,
        area: (u16, u16),
        inline: Option<&InlineEdit>,
        drop_hover: Option<&Target>,
        paint: &mut RowPaint<'_>,
        now: SystemTime,
    ) {
        let (_, content_height) = area;
        let app = paint.app;
        let entries = browser.visible_entries();
        let listing_generation = browser.listing_generation();
        let geometry = self.geometry(layout, area, browser.preferences().zoom, entries.len(), paint.thumbs.active());
        let stride = geometry.stride();
        let viewport_rows = geometry.viewport_rows(content_height);
        let total_rows = geometry.total_rows(entries.len());
        let shape = Shape { geometry, wrap: layout.wrap() };
        let shape_changed = self.shape != Some(shape);
        let windowed = paint.windowed_rendering;
        let focused = match browser.focus() {
            Focus::Entry { path, .. } => Some(path.clone()),
            Focus::None => None,
        };
        let focused_index = focused
            .as_ref()
            .and_then(|path| entries.iter().position(|entry| &entry.path == path))
            .and_then(|index| u32::try_from(index).ok());
        let hovered = hovered.and_then(|index| u32::try_from(index).ok());
        let (selected_surface, selected_text) = surfaces::selected_colors(paint.resolved, paint.resolved.surface_base);
        let generation = paint.icon_runtime.generation();
        self.wheel_cells.set(geometry.wheel_cells(paint.wheel_step));

        let mut rows = self.rows.borrow_mut();
        rows.resolved = *paint.resolved;
        rows.resting_base = paint.resting_base;
        rows.selected_surface = selected_surface;
        rows.selected_text = selected_text;
        rows.generation = generation;
        rows.fallback =
            surfaces::surfaces(Emphasis::Resting, paint.resolved, paint.resting_base, selected_surface, selected_text);
        rows.rescale_for_stride(stride);
        rows.viewport_rows = viewport_rows;
        rows.viewport_height = content_height;
        rows.hovered = hovered;
        rows.geometry = geometry;
        rows.wrap = layout.wrap();
        rows.smooth_scrolling = paint.smooth_scrolling;
        rows.smooth_scroll_ms = paint.smooth_scroll_ms;
        rows.set_animation(paint.animation);
        rows.set_folder_icons(paint.folder_icons);
        rows.size_units = paint.size_units;

        let viewport_rows = rows.viewport_rows;
        let (visible, top) = match self.style {
            RowStyle::Grid => {
                let visible = visible_rows(&rows.scroll, rows.stride, content_height, total_rows);
                let top = visible.start;
                (visible, top)
            }
            RowStyle::List => {
                let top = current_top(&rows.scroll, rows.stride);
                (top..top.saturating_add(viewport_rows), top)
            }
        };
        rows.visible_rows = visible;
        let replaced = rows.pending_replaced || total_rows != rows.total_rows;
        rows.pending_replaced = false;
        let mut effect = if rows.frozen {
            WindowEffect::Unchanged
        } else if windowed != rows.windowed {
            rows.window.set_windowed(windowed, top, viewport_rows, total_rows)
        } else if replaced {
            rows.window.replaced(top, viewport_rows, total_rows)
        } else if shape_changed {
            rows.window.shape_changed(top, viewport_rows, total_rows)
        } else {
            WindowEffect::Unchanged
        };
        if replaced && !rows.frozen && matches!(&effect, WindowEffect::Unchanged) {
            effect = rows.window.replaced(top, viewport_rows, total_rows);
        }
        if replaced || shape_changed {
            rows.stop_glide();
        }

        if focused_index != rows.focused {
            if let Some(index) = focused_index {
                let current = rows.current_cells();
                let row_top = rows.geometry.row_of(index).saturating_mul(stride);
                if let Some(target) = surfaces::scroll_target(current, row_top, stride, u32::from(content_height)) {
                    let distance = target.abs_diff(current);
                    let instant = !rows.smooth_scrolling || rows.smooth_scroll_ms == 0;
                    if instant || !(MIN_GLIDE_CELLS..=MAX_GLIDE_CELLS).contains(&distance) {
                        rows.snap_scroll(target);
                    } else {
                        rows.aim_scroll(target);
                    }
                }
            }
            rows.focused = focused_index;
        }

        let follow_top = current_top(&rows.scroll, rows.stride);
        if !rows.frozen {
            let follow = rows.window.follow(follow_top, viewport_rows, total_rows);
            effect = merge_effect(effect, follow);
        }
        // A frozen press still shows the old document. Defer the counts too, so
        // the release sees the difference and runs the replaced effect instead
        // of losing it to an assignment made while the window was held.
        let pending_replacement = rows.pending_replacement(listing_generation);
        rows.apply_counts(u32::try_from(entries.len()).unwrap_or(u32::MAX), total_rows, pending_replacement);
        rows.windowed = windowed;

        // A frozen press keeps the old document mounted. Presenting the new
        // entries here would rewrite the very slots the release is about to
        // exit, so wait: the release sync runs the exit and entrance normally.
        // The check comes before reshape, which clears the pool and canvas.
        rows.apply_shape_guard(shape_changed, pending_replacement);
        if !pending_replacement {
            rows.drive_entrance_entries(listing_generation);
            rows.build_labels(
                browser,
                &entries,
                layout,
                focused.as_ref(),
                hovered,
                now,
                paint.hidden_muted,
                paint.icons,
            );
        }

        let selection = browser.selection();
        let mut context = RowContext {
            app,
            layout,
            icon_runtime: &mut *paint.icon_runtime,
            icons: paint.icons,
            resolved: paint.resolved,
            size_units: paint.size_units,
            now,
            generation,
            selection,
            hovered,
            focused: focused.as_ref(),
            resting_base: paint.resting_base,
            selected_surface,
            selected_text,
            match_highlight: paint.match_highlight,
            hidden_muted: paint.hidden_muted,
            folder_icons: paint.folder_icons,
            inline,
            drop_hover,
            thumbs: paint.thumbs,
            side: paint.side,
        };
        rows.apply(&effect);
        if !pending_replacement {
            rows.present_window(browser, &entries, &mut context);
        }
        let tick_now = rows.app.now();
        rows.advance_entrance(tick_now);

        let canvas_height = rows.geometry.content_height(total_rows, content_height);
        // The canvas is absolute, so it does not size the scroll content by
        // itself. Setting the content height keeps the scroll range honest.
        rows.scroll.content_view().height(canvas_height);
        rows.canvas.width(rows.geometry.usable_width()).height(canvas_height);
        rows.write_probe();
        self.shape = Some(shape);
    }
}
