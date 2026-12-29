//! Row presentation and icon painting for the mounted-row adapter.
//!
//! `present_window` mounts and diffs exactly the window rows. `present_slot`
//! plans one row's text, colors, and thumbnail decision, then writes only the
//! parts that changed. The icon and thumbnail arms are the documented paint
//! details where the two styles differ.

use super::super::label;
use super::super::runtime::ThumbnailDecision;
use super::super::surfaces::{self, Emphasis};
use super::{Mounted, RowContext, Rows};
use crate::browser::Browser;
use crate::config::ThumbnailFit;
use crate::fs::listing::Entry;
use crate::icons::runtime::IconRenderRequest;
use crate::shell::inline_edit::InlineEdit;
use crate::thumbs::ThumbnailKey;
use crate::thumbs::ThumbnailPlan;
use crate::thumbs::pool::ThumbnailPriority;
use opentui::widget::Widget;

impl Rows {
    /// Present exactly the window rows.
    pub(super) fn present_window(&mut self, browser: &Browser, entries: &[&Entry], context: &mut RowContext<'_>) {
        let Some(rows) = self.window.rows() else {
            if self.entrance_running() {
                self.unmount_all_mounted();
            } else {
                self.unmount_all();
            }
            return;
        };
        for at in 0..self.pool.len() {
            let outside =
                self.pool.get(at).and_then(super::Slot::mounted_index).is_some_and(|index| self.outside(index, &rows));
            if outside {
                self.unmount(at);
            }
        }
        for index in self.row_entries(rows) {
            let Some(entry) = entries.get(usize::try_from(index).unwrap_or(usize::MAX)) else { continue };
            let Some(at) = self.slot_for(index) else { break };
            if self.pool.get(at).is_some_and(|slot| slot.mounted_index() != Some(index)) {
                self.mount_at(at, index);
            }
            self.present_slot(at, index, entry, browser, context);
        }
        for at in 0..self.pool.len() {
            if self.pool.get(at).is_some_and(|slot| slot.state.is_vacant()) {
                self.unmount(at);
            }
        }
    }

    /// Diff one mounted row against its plan.
    #[allow(clippy::too_many_lines, reason = "one row's text, colors, and thumbnail diff together")]
    fn present_slot(&mut self, at: usize, index: u32, entry: &Entry, browser: &Browser, context: &mut RowContext<'_>) {
        let emphasis = if context.selection.contains(&entry.path)
            || context.drop_hover.and_then(crate::dnd::Target::path) == Some(entry.path.as_path())
        {
            Emphasis::Selected
        } else if context.focused == Some(&entry.path) {
            Emphasis::Focused
        } else if context.hovered == Some(index) {
            Emphasis::Hovered
        } else {
            Emphasis::Resting
        };
        let ranges = if context.match_highlight { browser.match_ranges(entry).unwrap_or_default() } else { Vec::new() };
        let (recipe, label) = self.cache.get(
            context.app,
            entry,
            self.geometry.label_width(),
            context.layout,
            &self.folder_hints,
            self.catalog.as_ref(),
            context.folder_icons,
            context.icons,
        );
        let paint = surfaces::surfaces(
            emphasis,
            context.resolved,
            context.resting_base,
            context.selected_surface,
            context.selected_text,
        );
        let background = paint.background;
        let muted = context.hidden_muted && entry.is_hidden() && emphasis != Emphasis::Selected;
        let tint = if muted { context.resolved.text_muted } else { paint.tint };
        let label_fg =
            if muted { crate::shell::theme_adapter::to_open_color(context.resolved.text_muted) } else { paint.text_fg };
        let match_fg = paint.match_fg;
        let cell_plan =
            self.plan_cells(entry, label, paint.text_fg, &paint, &ranges, muted, context.now, context.size_units);
        let signature = cell_plan.match_ranges.clone();
        let thumb_cells = self.geometry.thumb_cells();
        let priority = if self.visible_rows.contains(&self.geometry.row_of(index)) {
            ThumbnailPriority::Window
        } else {
            ThumbnailPriority::Backlog
        };
        let decision = context.thumbs.decide(
            context.side,
            self.style.view_mode(),
            index,
            entry,
            thumb_cells,
            context.generation,
            priority,
        );
        let editing = context.inline.map(InlineEdit::editing_path) == Some(entry.path.as_path());

        // Thumbnails mount raw cached pixels, so the scrim shade reaches them
        // here, at mount time, instead of through the icon runtime.
        let scrim = context.icon_runtime.scrim_shade();
        let Some(slot) = self.pool.get_mut(at) else { return };
        sync_mounted_path(slot, &entry.path);
        context.icon_runtime.apply_protocol(&mut slot.icon, context.icons.mode());
        slot.icon.set_scrim_shade(scrim);
        if slot.mounted_index() != Some(index) {
            // A slide can present a slot the hook could not mount.
            slot.target.set(super::RowTarget::Entry(index));
            slot.state = super::SlotState::Mounted { index };
            slot.mounted = None;
        }
        if !slot.root.is_visible() {
            slot.root.visible(true);
        }
        if let Some(cell) = slot.cells.first() {
            cell.visible(!editing);
        }
        if editing {
            let draft = context.inline.map_or_else(|| std::borrow::Cow::Borrowed(""), InlineEdit::display_draft);
            let session = context.inline.map(InlineEdit::session);
            // The draft trails the focused widget by one runtime event, so the
            // mounted editor owns its own text: reseeding it from the lagging
            // draft would rewind the line and park the caret at the end. A
            // recycled slot can still hold an older session's text, so reseed
            // an unfocused mismatch and keep that slot's caret in place.
            let value = slot.editor.value();
            let focused = slot.editor.is_focused();
            if slot.editor_session != session || (!focused && value.as_str() != draft.as_ref()) {
                let recycled = slot.editor_session == session;
                // The mounted row was unmounted while editing, so the model may
                // have grown past the slot's text. A caret that sat at the old
                // end belongs at the new end, not one character short. Both
                // offsets are display cells, as the cursor reports them.
                let caret = recycled.then(|| (slot.editor.cursor_offset(), label::width_of(context.app, &value)));
                slot.editor_session = session;
                slot.editor.set_value(draft.as_ref());
                if let Some((offset, old_end)) = caret {
                    let end = label::width_of(context.app, draft.as_ref());
                    let offset = if offset >= old_end { end } else { offset };
                    let _ = slot.editor.buffer().set_cursor(0, offset);
                }
            }
            let editor_fg = if context.inline.is_some_and(|edit| edit.error().is_some()) {
                crate::shell::theme_adapter::to_open_color(context.resolved.feedback_error)
            } else {
                label_fg
            };
            slot.editor
                .colors(editor_fg, background)
                .focused_colors(editor_fg, background)
                .selection_colors(crate::shell::theme_adapter::text_selection_colors(context.resolved))
                .visible(true);
        } else {
            slot.editor.visible(false);
        }
        let mounted = slot.mounted.as_ref();
        if let (Some(cell), Some(text), Some(fg)) =
            (slot.cells.first_mut(), cell_plan.cells.first(), cell_plan.fgs.first())
        {
            let stale = label_stale(mounted, text, &signature, match_fg);
            if stale {
                if ranges.is_empty() {
                    cell.set_text(text.clone());
                } else {
                    cell.set_text(label::render_content(
                        context.app,
                        &entry.name,
                        self.geometry.label_width(),
                        context.layout,
                        &ranges,
                        match_fg,
                    ));
                }
            }
            if mounted.is_none_or(|m| m.fgs.first() != Some(fg)) {
                cell.fg(*fg);
            }
        }
        for (at, cell) in slot.cells.iter_mut().enumerate().skip(1) {
            let Some(text) = cell_plan.cells.get(at) else { continue };
            let Some(fg) = cell_plan.fgs.get(at) else { continue };
            if mounted.is_none_or(|m| m.cells.get(at) != Some(text)) {
                cell.set_text(text.clone());
            }
            if mounted.is_none_or(|m| m.fgs.get(at) != Some(fg)) {
                cell.fg(*fg);
            }
        }
        if mounted.is_none_or(|m| m.background != background) {
            slot.root.bg(background);
        }
        let fit = context.thumbs.fit();
        let latest: Option<ThumbnailPlan> = match &decision {
            ThumbnailDecision::Ready { plan, .. } | ThumbnailDecision::Pending { plan, .. } => Some(plan.clone()),
            ThumbnailDecision::Icon => None,
        };
        let latest_key: Option<ThumbnailKey> = match &decision {
            ThumbnailDecision::Ready { key, .. } => Some(key.clone()),
            ThumbnailDecision::Pending { preview, .. } => preview.as_ref().map(|(key, _)| key.clone()),
            ThumbnailDecision::Icon => None,
        };
        let thumb_changed =
            mounted.and_then(|m| m.thumb.clone()) != latest || mounted.is_some_and(|m| m.path != entry.path);
        let key_changed = mounted.and_then(|m| m.thumb_key.clone()) != latest_key;
        let generation_changed = mounted.is_none_or(|m| m.generation != context.generation);
        let fit_changed = mounted.is_some_and(|m| m.thumb_fit != fit);
        let thumb_present = mounted.is_some_and(|m| m.thumb.is_some());
        let build = |generation: u64,
                     thumb: Option<ThumbnailPlan>,
                     thumb_key: Option<ThumbnailKey>,
                     thumb_fit: ThumbnailFit| Mounted {
            path: entry.path.clone(),
            recipe: recipe.clone(),
            cells: cell_plan.cells.clone(),
            ranges: signature.clone(),
            fgs: cell_plan.fgs.clone(),
            match_fg,
            background,
            flatten: paint.flatten,
            tint,
            generation,
            thumb,
            thumb_key,
            thumb_fit,
        };

        match &decision {
            ThumbnailDecision::Ready { plan, key, pixels } => {
                let mut mounted_key = Some(key.clone());
                if thumb_changed || generation_changed || key_changed {
                    slot.icon.prepare_thumbnail(
                        thumb_cells.0,
                        thumb_cells.1,
                        context.thumbs.image_fit(),
                        context.generation,
                    );
                    let accepted = slot
                        .icon
                        .mount_thumbnail(pixels, context.thumbs.image_fit(), context.generation)
                        .is_ok_and(|outcome| outcome == crate::icons::view::MountOutcome::Accepted);
                    if !accepted {
                        mounted_key = None;
                    }
                } else if fit_changed {
                    let _ = slot.icon.refit_thumbnail(context.thumbs.image_fit());
                }
                slot.mounted = Some(build(context.generation, Some(plan.clone()), mounted_key, fit));
            }
            ThumbnailDecision::Pending { plan, generation, preview } => {
                let mut mounted_key = latest_key;
                if thumb_changed || generation_changed || *generation != context.generation {
                    let _ = slot.icon.prepare_thumbnail(
                        thumb_cells.0,
                        thumb_cells.1,
                        context.thumbs.image_fit(),
                        *generation,
                    );
                    mounted_key = None;
                    if let Some((key, pixels)) = preview
                        && slot
                            .icon
                            .mount_thumbnail(pixels, context.thumbs.image_fit(), *generation)
                            .is_ok_and(|outcome| outcome == crate::icons::view::MountOutcome::Accepted)
                    {
                        mounted_key = Some(key.clone());
                    }
                } else if key_changed && let Some((key, pixels)) = preview {
                    mounted_key = slot
                        .icon
                        .mount_thumbnail(pixels, context.thumbs.image_fit(), *generation)
                        .is_ok_and(|outcome| outcome == crate::icons::view::MountOutcome::Accepted)
                        .then(|| key.clone());
                } else if fit_changed {
                    let _ = slot.icon.refit_thumbnail(context.thumbs.image_fit());
                }
                slot.mounted = Some(build(*generation, Some(plan.clone()), mounted_key, fit));
            }
            ThumbnailDecision::Icon => {
                if self.style == super::RowStyle::Grid && thumb_present {
                    slot.icon.restore_icon_slot();
                }
                let icon_stale = match self.style {
                    super::RowStyle::Grid => {
                        thumb_changed
                            || slot.icon.is_pending()
                            || mounted.is_none_or(|m| {
                                m.recipe != recipe
                                    || m.tint != tint
                                    || m.flatten != paint.flatten
                                    || m.generation != context.generation
                            })
                    }
                    super::RowStyle::List => {
                        slot.icon.is_pending()
                            || mounted.is_none_or(|m| {
                                m.recipe != recipe
                                    || m.tint != tint
                                    || m.flatten != paint.flatten
                                    || m.generation != context.generation
                            })
                            || mounted.is_some_and(|m| m.thumb.is_some())
                    }
                };
                if icon_stale {
                    let request = IconRenderRequest::new(
                        &recipe,
                        self.geometry.icon_slot(),
                        context.icons,
                        tint,
                        paint.flatten,
                        false,
                    );
                    if context.icon_runtime.present(&mut slot.icon, request).is_ok() {
                        if self.style == super::RowStyle::List && context.thumbs.active() {
                            slot.icon.reserve_thumbnail_slot(thumb_cells.0, thumb_cells.1);
                        }
                        slot.mounted = Some(build(context.generation, None, None, fit));
                    } else {
                        slot.mounted = None;
                    }
                } else if let Some(mounted) = &mut slot.mounted {
                    mounted.cells.clone_from(&cell_plan.cells);
                    mounted.ranges.clone_from(&signature);
                    mounted.fgs.clone_from(&cell_plan.fgs);
                    mounted.match_fg = match_fg;
                    mounted.background = background;
                }
            }
        }
    }
}

/// Keep a reused slot's mounted path in step with the entry it now shows.
fn sync_mounted_path(slot: &mut super::Slot, path: &std::path::Path) {
    if let Some(mounted) = &mut slot.mounted
        && mounted.path.as_path() != path
    {
        mounted.path = path.to_path_buf();
    }
}

/// Whether a mounted row's first label cell must be repainted.
///
/// The match tint is baked into the styled content, so it is part of the
/// staleness test alongside the plain text and the matched ranges.
fn label_stale(
    mounted: Option<&Mounted>,
    text: &str,
    ranges: &[(usize, usize)],
    match_fg: opentui::prelude::Color,
) -> bool {
    mounted.is_none_or(|m| {
        m.cells.first().map(String::as_str) != Some(text) || m.ranges != ranges || m.match_fg != match_fg
    })
}

#[cfg(test)]
mod tests {
    use super::{Mounted, label_stale};
    use crate::config::ThumbnailFit;
    use crate::icons::FileCategory;
    use crate::icons::IconRecipe;
    use crate::theme::Color;
    use opentui::prelude::Color as OpenColor;
    use std::path::PathBuf;

    fn mounted(match_fg: OpenColor) -> Mounted {
        Mounted {
            path: PathBuf::from("/a"),
            recipe: IconRecipe::ProceduralFile { extension: String::new(), category: FileCategory::Generic },
            cells: vec!["alpha".to_owned()],
            ranges: vec![(0, 1)],
            fgs: vec![OpenColor::WHITE],
            match_fg,
            background: OpenColor::TRANSPARENT,
            flatten: Color::from_rgb(0, 0, 0),
            tint: Color::from_rgb(0, 0, 0),
            generation: 1,
            thumb: None,
            thumb_key: None,
            thumb_fit: ThumbnailFit::Fit,
        }
    }

    #[test]
    fn a_match_tint_change_repaints_the_label() {
        let current = mounted(OpenColor::RED);
        assert!(!label_stale(Some(&current), "alpha", &[(0, 1)], OpenColor::RED), "same tint stays");
        assert!(label_stale(Some(&current), "alpha", &[(0, 1)], OpenColor::GREEN), "a new tint repaints");
    }

    #[test]
    fn a_reused_slot_updates_its_mounted_path() {
        let app = opentui::testing::TestApp::new(40, 10);
        let resolution =
            crate::theme::resolve(&crate::theme::ThemeSettings::default(), &crate::theme::TerminalThemeInput::new())
                .expect("theme");
        let view = super::super::RowView::new(
            &app,
            &app.proxy(),
            *resolution.theme(),
            super::super::RowStyle::List,
            crate::panes::layout::PaneSide::First,
        );
        let mut rows = view.rows.borrow_mut();
        rows.geometry = super::super::RowGeometry::List { row_height: 1, name_width: 10, usable_width: 40 };
        rows.window = crate::shell::view_window::RowWindow::Sliding { first: 0, count: 1 };
        rows.entry_count = 1;
        rows.viewport_rows = 1;
        rows.total_rows = 1;
        rows.resize_pool();
        rows.pool[0].mounted = Some(mounted(OpenColor::WHITE));
        super::sync_mounted_path(&mut rows.pool[0], std::path::Path::new("/b/alpha.txt"));
        assert_eq!(
            rows.pool[0].mounted.as_ref().map(|item| item.path.as_path()),
            Some(std::path::Path::new("/b/alpha.txt"))
        );
    }
}
