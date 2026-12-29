//! The per-region sync passes for the top bar.

use super::{
    App, BAR_ICON_SLOT, BorderStyle, ButtonPhase, CHEVRON_LEFT_ROLE, CHEVRON_RIGHT_ROLE, CRUMB_ICON_GAP, Container,
    Crumb, CrumbEmphasis, CrumbWidgets, Edge, IconMounted, IconSemanticRequest, IconView, MousePointer, OpenColor,
    OpenTheme, POPUP_CONTENT_HEIGHT, POPUP_CONTENT_WIDTH, RuntimeEvent, SEARCH_ICON_WIDTH, SEARCH_ROLE,
    SORT_ICON_WIDTH, SORT_ROLE, Sides, SortDirection, Text, ToolbarMode, TopBarClick, TopBarHover, TopBarLayout,
    TopBarModel, TopBarPaint, TopBarView, UiStyle, View, Widget, crumb_icon_overhead, crumb_icon_role, crumbs, label,
    layout, nav_colors, sync_crumb_icon, sync_row_icon,
};

impl TopBarView {
    pub(super) fn rebuild_crumbs(&mut self, app: &App, theme: &OpenTheme, crumbs: &[Crumb]) {
        self.crumb_container.clear();
        self.crumbs.clear();
        for (index, crumb) in crumbs.iter().enumerate() {
            let emphasis = CrumbEmphasis::of(crumb.kind);
            let label = Text::new(app, crumb.label.clone())
                .fg(crumbs::crumb_label_color(emphasis, theme))
                .selectable(false)
                .truncate(false);
            if emphasis == CrumbEmphasis::Current {
                label.bold();
            }
            // The Home and Root crumbs carry their icon in every kind, so the
            // icon is mounted from the marker and not from the crumb kind.
            let icon = crumb.icon.map(|_| IconView::new(app, BAR_ICON_SLOT.width(), BAR_ICON_SLOT.height()));
            let icon_role = crumb.icon.map(crumb_icon_role);
            let root = View::new(app).row().height(1).shrink(0.0);
            let root = match icon.as_ref() {
                Some(icon) => root.gap(CRUMB_ICON_GAP).child(icon.slot()),
                None => root,
            };
            let root = root.child(&label);
            let generation = self.generation;
            let click_proxy = self.proxy.clone();
            let target = crumb.target.clone();
            let click_side = self.side.clone();
            root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click_proxy.send(RuntimeEvent::TopBarClick {
                    side: click_side.get(),
                    click: TopBarClick::Crumb(target.clone()),
                });
            });
            let hover_proxy = self.proxy.clone();
            let hover_side = self.side.clone();
            root.on_hover(move |_, hovered| {
                let _ = hover_proxy.send(RuntimeEvent::TopBarHover {
                    side: hover_side.get(),
                    target: TopBarHover::Crumb { generation, index },
                    hovered,
                });
            });
            root.mouse_pointer(MousePointer::POINTER);
            self.crumbs.push(CrumbWidgets {
                id: format!("{}:{}", crumb.label, crumb.target.label()),
                root,
                label,
                target: crumb.target.clone(),
                icon,
                icon_role,
                icon_mounted: None,
                emphasis,
                hovered: false,
            });
        }
    }

    pub(super) fn sync_nav_buttons(&mut self, history: &crate::browser::history::History, paint: &mut TopBarPaint<'_>) {
        self.back.phase = self.back.phase.with_enabled(history.can_back());
        self.forward.phase = self.forward.phase.with_enabled(history.can_forward());
        let generation = paint.icon_runtime.generation();
        for (widgets, role) in [(&mut self.back, CHEVRON_LEFT_ROLE), (&mut self.forward, CHEVRON_RIGHT_ROLE)] {
            let (tint, flatten, background) = nav_colors(widgets.phase, paint.resolved, paint.resting_base);
            widgets.root.bg(background);
            let stale = widgets.icon.is_pending()
                || widgets.mounted.is_none_or(|mounted| {
                    mounted.tint != tint || mounted.flatten != flatten || mounted.generation != generation
                });
            if stale {
                let request = IconSemanticRequest::new(role, BAR_ICON_SLOT, paint.icons, tint, flatten, false);
                if paint.icon_runtime.present_semantic(&mut widgets.icon, request).is_ok() {
                    widgets.mounted = Some(IconMounted { tint, flatten, generation, role });
                } else {
                    widgets.mounted = None;
                }
            }
        }
    }

    pub(super) fn sync_search_control(&mut self, paint: &mut TopBarPaint<'_>) {
        self.search_control.width(SEARCH_ICON_WIDTH);
        // The old button paints the hover surface from the pointer only; an
        // open box does not keep the control lit.
        let hovered = self.search_phase == ButtonPhase::Hovered;
        sync_icon_control(
            &self.search_control,
            &mut self.search_icon,
            &mut self.search_mounted,
            SEARCH_ROLE,
            hovered,
            paint,
        );
    }

    pub(super) fn sync_sort_control(&mut self, sort_open: bool, paint: &mut TopBarPaint<'_>) {
        self.sort_control.width(SORT_ICON_WIDTH);
        self.sort_width = SORT_ICON_WIDTH;
        let hovered = self.sort_phase == ButtonPhase::Hovered || sort_open;
        sync_icon_control(&self.sort_control, &mut self.sort_icon, &mut self.sort_mounted, SORT_ROLE, hovered, paint);
    }

    pub(super) fn sync_crumbs(
        &mut self,
        crumbs: &[Crumb],
        bar_layout: &TopBarLayout,
        bar_width: u16,
        editing: bool,
        paint: &mut TopBarPaint<'_>,
    ) -> bool {
        self.crumb_container.visible(!editing);
        if editing {
            return false;
        }
        let theme = self.theme;
        let drop_crumb = self.drop_crumb;
        let current_index = crumbs.len().saturating_sub(1);
        // Configure each visible crumb's width and text.
        for (index, crumb) in crumbs.iter().enumerate() {
            let Some(widgets) = self.crumbs.get_mut(index) else {
                continue;
            };
            let visible = bar_layout.visible.contains(&index);
            widgets.root.visible(visible);
            if !visible {
                continue;
            }
            let width = if index == current_index {
                bar_layout.current_width
            } else {
                self.last_widths.get(index).copied().unwrap_or(0)
            };
            // The base icon slot and its gap come out of the crumb's width.
            let overhead = crumb_icon_overhead(crumb);
            let label_width = width.saturating_sub(overhead);
            let full_width = self.last_widths.get(index).copied().unwrap_or(0).saturating_sub(overhead);
            let text = if label_width < full_width {
                label::truncate_right(paint.app, &crumb.label, label_width)
            } else {
                crumb.label.clone()
            };
            widgets.label.set_text(text);
            widgets.label.width(label_width);
            widgets.root.width(width);
            let background = if widgets.hovered || drop_crumb == Some(index) {
                crate::shell::theme_adapter::to_open_color(paint.resolved.surface_high)
            } else {
                OpenColor::TRANSPARENT
            };
            widgets.root.bg(background);
            // Only the current location's crumb is lit; every ancestor stays
            // muted until the location changes.
            widgets.label.fg(crumbs::crumb_label_color(widgets.emphasis, &theme));
            sync_crumb_icon(widgets, paint);
        }

        // Rebuild the container children only when the layout signature changes.
        let layout_changed = self.last_layout.as_ref() != Some(bar_layout) || self.last_bar_width != bar_width;
        if layout_changed {
            self.crumb_container.clear();
            let span = bar_layout.crumb_span(&self.last_widths);
            self.crumb_container.width(span);
            let gaps = bar_layout.visible.len().saturating_sub(1) + usize::from(bar_layout.ellipsis.is_present());
            while self.separators.len() < gaps {
                self.separators.push(Text::new(&self.app, " > ").fg(theme.muted).selectable(false));
            }
            let mut separator_index = 0;
            let mut first = true;
            if bar_layout.ellipsis.is_present() {
                self.ellipsis.fg(theme.muted);
                self.crumb_container.add(&self.ellipsis);
                first = false;
            }
            for index in &bar_layout.visible {
                if !first && let Some(separator) = self.separators.get(separator_index) {
                    separator.fg(theme.muted);
                    self.crumb_container.add(separator);
                    separator_index += 1;
                }
                if let Some(widgets) = self.crumbs.get(*index) {
                    self.crumb_container.add(&widgets.root);
                }
                first = false;
            }
            self.last_layout = Some(bar_layout.clone());
            self.last_bar_width = bar_width;
            // Re-parenting a row drops the native image, so present it again
            // even though the descriptor still matches.
            for index in &bar_layout.visible {
                if let Some(widgets) = self.crumbs.get_mut(*index) {
                    widgets.icon_mounted = None;
                    sync_crumb_icon(widgets, paint);
                }
            }
        } else {
            // Repaint separator and ellipsis colors without a rebuild.
            for separator in &self.separators {
                separator.fg(theme.muted);
            }
            self.ellipsis.fg(theme.muted);
        }
        layout_changed
    }

    pub(super) fn sync_popup(
        &mut self,
        model: &TopBarModel<'_>,
        sort_open: bool,
        search_width: u16,
        paint: &mut TopBarPaint<'_>,
    ) {
        self.popup.visible(sort_open);
        if !sort_open {
            for row in &mut self.popup_rows {
                row.hovered = false;
            }
            return;
        }
        // A visibility flip can drop native focus; the open popup owns it.
        self.popup.focus();
        let theme = self.theme;
        let border = u16::from(matches!(model.ui_style, UiStyle::Outline));
        let popup_width = POPUP_CONTENT_WIDTH.saturating_add(border.saturating_mul(2));
        let popup_height = POPUP_CONTENT_HEIGHT.saturating_add(border.saturating_mul(2));
        let (fallback_left, fallback_top) = layout::sort_popup_position(
            model.viewport,
            model.layout,
            model.ui_style,
            model.notice_visible,
            model.above_bar_rows,
            SORT_ICON_WIDTH,
            search_width,
            popup_width,
            popup_height,
        );
        // The bar's own mounted rect is pane-aware, while the layout math only
        // knows the whole file region. Anchor to the real sort control when it
        // has been laid out, so the popup follows the active pane in a split.
        let bar = self.root.rect();
        let sort = self.sort_control.rect();
        let (left, top) = if bar.width > 0.0 && sort.width > 0.0 {
            // Clamp inside this pane when the popup fits, otherwise inside the
            // viewport; the popup belongs to the pane that owns the sort control
            // but must never paint past the screen edge.
            let bar_left = layout::screen_cell(bar.screen_x);
            let bar_right = bar_left.saturating_add(layout::screen_cell(f64::from(bar.width)));
            let desired = layout::screen_cell(sort.screen_x);
            let viewport_max = model.viewport.width.saturating_sub(popup_width);
            let left = if popup_width <= bar_right.saturating_sub(bar_left) {
                desired.min(bar_right.saturating_sub(popup_width)).max(bar_left)
            } else {
                desired.min(viewport_max)
            };
            let bar_top = layout::screen_cell(bar.screen_y);
            let below = bar_top.saturating_add(1);
            let top = if below.saturating_add(popup_height) <= model.viewport.height {
                below
            } else {
                bar_top.saturating_sub(popup_height)
            };
            (left, top.min(model.viewport.height.saturating_sub(popup_height)))
        } else {
            (fallback_left, fallback_top)
        };
        // A floating popup keeps its raised fill in both styles. Outline only
        // adds the border, because the dimmed workspace stays outside it.
        let surface = theme.surface;
        let border_sides = match model.ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        };
        self.popup
            .width(popup_width)
            .height(popup_height)
            .position(Edge::Left, left)
            .position(Edge::Top, top)
            .bg(surface)
            .border_color(theme.border)
            .border(BorderStyle::Rounded)
            .border_sides(border_sides);

        // The popup paints its own raised surface in both styles, so a
        // resting row icon flattens onto that.
        let resting_flatten = paint.resolved.surface_raised;
        let selected = match model.toolbar {
            Some(ToolbarMode::SortMenu { selected }) => *selected,
            _ => model.sort,
        };
        for row in &mut self.popup_rows {
            let is_selected = row.mode == selected;
            let is_active = row.mode == model.sort;
            let background = if is_selected {
                theme.selection_bg
            } else if row.hovered {
                theme.highlight_bg
            } else {
                surface
            };
            row.root.bg(background);
            let text_color = if is_selected { theme.selection_fg } else { theme.foreground };
            row.label.fg(text_color);
            let arrow = match model.direction {
                SortDirection::Ascending => "↑",
                SortDirection::Descending => "↓",
            };
            row.indicator.set_text(if is_active { arrow.to_owned() } else { " ".to_owned() });
            row.indicator.fg(if is_active { theme.accent } else { theme.muted });
            // The mode icon follows its label: the selected row uses the
            // selected text color, every other row uses the primary color.
            let (tint, flatten) = if is_selected {
                (paint.resolved.text_selected, paint.resolved.surface_selected)
            } else if row.hovered {
                (paint.resolved.text_base, paint.resolved.surface_high)
            } else {
                (paint.resolved.text_base, resting_flatten)
            };
            sync_row_icon(row, tint, flatten, paint);
        }
    }
}

/// Recolors one toolbar icon control and re-presents its icon when stale.
fn sync_icon_control(
    control: &View,
    icon: &mut IconView,
    mounted: &mut Option<IconMounted>,
    role: &'static str,
    hovered: bool,
    paint: &mut TopBarPaint<'_>,
) {
    let (tint, flatten, background) = if hovered {
        (
            paint.resolved.text_base,
            paint.resolved.surface_high,
            crate::shell::theme_adapter::to_open_color(paint.resolved.surface_high),
        )
    } else {
        (paint.resolved.text_base, paint.resting_base, OpenColor::TRANSPARENT)
    };
    control.bg(background);
    let generation = paint.icon_runtime.generation();
    let stale = icon.is_pending()
        || mounted.is_none_or(|mounted| {
            mounted.tint != tint || mounted.flatten != flatten || mounted.generation != generation
        });
    if stale {
        let request = IconSemanticRequest::new(role, BAR_ICON_SLOT, paint.icons, tint, flatten, false);
        if paint.icon_runtime.present_semantic(icon, request).is_ok() {
            *mounted = Some(IconMounted { tint, flatten, generation, role });
        } else {
            *mounted = None;
        }
    }
}
