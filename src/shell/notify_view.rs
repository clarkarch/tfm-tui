//! The mounted toast stack.
//!
//! ## States
//!
//! - One `ToastCard` exists per model toast, keyed by `ToastId`.
//! - Each card has a mounted descriptor while its level icon is presented.
//! - The overflow row exists while the model's overflow count is non-zero.
//!
//! ## Events
//!
//! Pointer enter and leave send hover holds, a card click sends a card click,
//! a progress label sends its control action, and an animated fade sends the
//! fade completion token back to the runtime.
//!
//! ## Invariants
//!
//! - The stack takes no keyboard focus and never adds a scrim.
//! - Cards sit at `z_index` 3500, above the menu scrim and panel.
//! - Every card is a filled block in Solid, Outline, and Force. Outline adds a
//!   rounded border around the same fill.
//! - The two-cell level icon column shows only when `show-icons` is on. Exactly
//!   one element carries the level color: the icon when it shows, the sentence
//!   when it is hidden.
//! - An empty title hides its row, so a one-sentence card is body rows plus two
//!   padding rows.
//! - The width is `min(32, viewport - 4).max(12)` clamped to the viewport, with
//!   a 2-cell inset on the anchored side and a 1-row inset on the anchored
//!   edge. A bottom anchor mirrors the stack upward, with the overflow row at
//!   the bottom edge.
//! - A cut card expands and collapses; a fitting card dismisses.
//! - A progress card is never dismissed by a card click while it runs; a
//!   settled card dismisses on click.
//! - Hover pauses; leaving resumes.
//! - The progress controls reuse the shared action palette: the primary
//!   control is lit, the other muted, and neither paints a background box.
//! - A hovered progress control is lit and the other is muted. The hover lives
//!   in the card, so a progress repaint keeps it until a leave event clears it.

use super::runtime::RuntimeEvent;
use crate::config::UiStyle;
use crate::config::notification::BarStyle;
use crate::icons::IconSettings;
use crate::icons::catalog::{CHECK_ROLE, ERROR_ROLE, INFORMATION_ROLE};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::notify::model::{Level, Phase, ProgressStatus, Toast, ToastId, ToastKind, ToastModel};
use crate::notify::progress::progress_bar;
use crate::shell::label;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{Align, App, AppProxy, BorderStyle, Container, Edge, MousePointer, Sides, Text, View, Widget};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) use super::notify_controls::ProgressAction;
use super::notify_controls::{ControlVisual, paint_controls};

/// The small square level-icon slot, the same shape as every other chrome icon.
const TOAST_ICON_SLOT: IconSlotSize = IconSlotSize::new(ToastModel::ICON_WIDTH, 1);

/// The border chrome one toast card reserves in each direction.
pub(crate) const fn toast_border(ui_style: UiStyle) -> u16 {
    match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    }
}

impl ToastCard {
    /// Paint the card fill, text colors, and interface-style border.
    fn paint(
        &self,
        fill: Color,
        title_fg: Color,
        body_fg: Color,
        size: (u16, u16),
        ui_style: UiStyle,
        resolved: &ResolvedTheme,
    ) {
        let (width, height) = size;
        let fill_open = crate::shell::theme_adapter::to_open_color(fill);
        let title_fg = crate::shell::theme_adapter::to_open_color(title_fg);
        let body_fg = crate::shell::theme_adapter::to_open_color(body_fg);
        let border_sides = match ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        };
        self.root
            .bg(fill_open)
            .border_sides(border_sides)
            .border_color(crate::shell::theme_adapter::to_open_color(resolved.border_normal))
            .width(width)
            .height(height);
        self.icon.slot().bg(fill_open);
        self.title.fg(title_fg).bg(fill_open);
        self.body.fg(body_fg).bg(fill_open);
        self.bar.fg(title_fg).bg(fill_open);
        self.count.fg(body_fg).bg(fill_open);
        self.controls.bg(fill_open);
        let previous = self.controls_paint.get();
        let enabled = previous.is_some_and(ControlVisual::enabled);
        let visual = previous
            .unwrap_or_else(|| ControlVisual::new(*resolved, fill_open, enabled))
            .repainted(*resolved, fill_open, enabled);
        self.controls_paint.set(Some(visual));
        paint_controls(&self.pause, &self.cancel, visual);
    }

    /// Repaint the controls for a progress status and keep their hover.
    fn paint_progress_controls(&self, resolved: &ResolvedTheme, fill: Color, enabled: bool) {
        let surface = crate::shell::theme_adapter::to_open_color(fill);
        let visual = self
            .controls_paint
            .get()
            .unwrap_or_else(|| ControlVisual::new(*resolved, surface, enabled))
            .repainted(*resolved, surface, enabled);
        self.controls_paint.set(Some(visual));
        paint_controls(&self.pause, &self.cancel, visual);
    }
}

struct ToastCard {
    root: View,
    icon: IconView,
    mounted: Option<ToastMounted>,
    title: Text,
    body: Text,
    before_bar: View,
    bar: Text,
    after_bar: View,
    count: Text,
    controls: View,
    pause: Text,
    cancel: Text,
    /// The shared control palette and hover, kept across progress repaints.
    controls_paint: Rc<Cell<Option<ControlVisual>>>,
    y: u16,
    height: u16,
    fading: bool,
}

/// What the level icon slot was last presented with.
struct ToastMounted {
    role: &'static str,
    tint: Color,
    flatten: Color,
    generation: u64,
}

/// The mounted stack.
pub(crate) struct ToastView {
    app: App,
    proxy: AppProxy,
    root: View,
    overflow_row: View,
    overflow: Text,
    cards: HashMap<ToastId, ToastCard>,
    viewport: (u16, u16),
    revision: u64,
    width: u16,
    ui_style: UiStyle,
}

impl ToastView {
    /// Build the empty stack above the menu layer.
    pub(crate) fn new(app: &App, proxy: &AppProxy, ui_style: UiStyle) -> Self {
        let root = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .width(1)
            .height(1)
            .z_index(3500)
            .column()
            .visible(false);
        let overflow = Text::new(app, "").selectable(false).shrink(0.0);
        let overflow_row = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .row()
            .height(1)
            .padding_x(1 + ToastModel::ICON_WIDTH + ToastModel::ICON_GAP)
            .visible(false)
            .child(&overflow);
        root.add(&overflow_row);
        app.root().add(&root);
        Self {
            app: app.clone(),
            proxy: proxy.clone(),
            root,
            overflow_row,
            overflow,
            cards: HashMap::new(),
            viewport: (app.size().0, app.size().1),
            revision: u64::MAX,
            width: 0,
            ui_style,
        }
    }

    /// Apply the live interface style and force the next sync to repaint.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        self.invalidate();
    }

    /// The model revision this view painted.
    #[must_use]
    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    /// Force the next sync to repaint, as a theme change needs.
    pub(crate) fn invalidate(&mut self) {
        self.revision = u64::MAX;
    }

    /// The mounted card count.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn card_count(&self) -> usize {
        self.cards.len()
    }

    /// The first card rectangle and visibility.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn debug_card(&self) -> Option<(opentui::prelude::Rect, bool)> {
        self.cards.values().next().map(|card| (card.root.rect(), card.root.is_visible()))
    }

    /// Repaint the projection when the model changed.
    pub(crate) fn sync(
        &mut self,
        model: &ToastModel,
        viewport: (u16, u16),
        icon_runtime: &mut IconRuntime,
        icon_settings: IconSettings,
        resolved: &ResolvedTheme,
        animation: bool,
    ) {
        let width = model.card_width();
        let layout_changed = self.width != width || self.viewport != viewport;
        self.width = width;
        self.viewport = viewport;
        let visible = model.is_visible() || model.overflow() > 0;
        let position = model.position();
        let show_icons = model.show_icons();
        let bar_style = model.bar_style();
        self.root.visible(visible);

        let budget = model.text_budget();
        let left = model.left_inset();
        let (placements, overflow_y) = place_stack(model, viewport);
        let overflow = overflow_y.is_some();
        let overflow_y = overflow_y.unwrap_or(0);
        let shown = placements.len();

        // The layer covers only its own cells. A full-viewport layer sits above
        // the menu and swallows clicks meant for it.
        let mut top = if overflow { overflow_y } else { viewport.1 };
        let mut bottom = if overflow { overflow_y.saturating_add(1) } else { 0 };
        for (height, at) in &placements {
            top = top.min(*at);
            bottom = bottom.max(at.saturating_add(*height));
        }
        let root_top = if placements.is_empty() && !overflow { 0 } else { top };
        let root_height = bottom.saturating_sub(root_top).max(1);
        self.root.position(Edge::Left, left).position(Edge::Top, root_top).width(width).height(root_height);

        if overflow {
            self.overflow.set_text(format!("{} earlier", model.overflow()));
            self.overflow.fg(crate::shell::theme_adapter::to_open_color(resolved.text_muted));
            self.overflow_row
                .visible(true)
                .width(width)
                .height(1)
                .position(Edge::Left, 0)
                .position(Edge::Top, overflow_y.saturating_sub(root_top))
                .padding_x(if show_icons { 1 + ToastModel::ICON_WIDTH + ToastModel::ICON_GAP } else { 1 });
        } else {
            self.overflow_row.visible(false);
        }

        for (toast, (height, target_y)) in model.toasts().iter().zip(placements) {
            let target_y = target_y.saturating_sub(root_top);
            let is_new = !self.cards.contains_key(&toast.id());
            if is_new {
                let slide = animation.then(|| {
                    if position.is_left() {
                        -f64::from(left.saturating_add(width))
                    } else {
                        f64::from(viewport.0.saturating_sub(left))
                    }
                });
                self.insert_card(toast.id(), target_y, slide, model.card_padding());
            }
            self.update_card(
                toast,
                width,
                height,
                budget,
                icon_runtime,
                icon_settings,
                resolved,
                animation,
                layout_changed,
                target_y,
                show_icons,
                bar_style,
            );
        }

        let ids: Vec<ToastId> = self
            .cards
            .keys()
            .copied()
            .filter(|id| !model.toasts().iter().take(shown).any(|toast| toast.id() == *id))
            .collect();
        for id in ids {
            self.remove(id);
        }

        self.revision = model.revision();
    }

    fn insert_card(&mut self, id: ToastId, top: u16, slide: Option<f64>, model_padding: u16) {
        let icon = IconView::new(&self.app, TOAST_ICON_SLOT.width(), TOAST_ICON_SLOT.height());
        let title = Text::new(&self.app, "").selectable(false).bold().shrink(0.0).height(1);
        let body = Text::new(&self.app, "").selectable(false).shrink(0.0).wrap(opentui::prelude::WrapMode::None);
        let before_bar = View::new(&self.app).height(1).visible(false);
        let bar = Text::new(&self.app, "").selectable(false).shrink(0.0).height(1).visible(false);
        let after_bar = View::new(&self.app).height(1).visible(false);
        let count = Text::new(&self.app, "").selectable(false).shrink(0.0).grow(1.0).height(1);
        let pause = Text::new(&self.app, "Pause").selectable(false).shrink(0.0).mouse_pointer(MousePointer::POINTER);
        let cancel = Text::new(&self.app, "Cancel").selectable(false).shrink(0.0).mouse_pointer(MousePointer::POINTER);
        let controls = View::new(&self.app).row().height(1).gap(1).visible(false).child(&count);
        controls.child(&pause).child(&cancel);
        let content = View::new(&self.app)
            .column()
            .shrink(1.0)
            .child(&title)
            .child(&body)
            .child(&before_bar)
            .child(&bar)
            .child(&after_bar)
            .child(&controls);
        let root = View::new(&self.app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, top)
            .z_index(3500)
            .row()
            .border(BorderStyle::Rounded)
            .align_items(Align::Start)
            .gap(ToastModel::ICON_GAP)
            .padding_x(model_padding)
            .padding_y(1)
            .shrink(0.0)
            .mouse_pointer(MousePointer::POINTER)
            .child(icon.slot())
            .child(&content);
        root.on_click({
            let proxy = self.proxy.clone();
            move |_, _| {
                let _ = proxy.send(RuntimeEvent::ToastClick(id));
            }
        });
        root.on_hover({
            let proxy = self.proxy.clone();
            move |_, hovered| {
                let _ = proxy.send(RuntimeEvent::ToastHover { id, hovered });
            }
        });
        let send = |action: ProgressAction| {
            let proxy = self.proxy.clone();
            move |cx: &mut opentui::prelude::Cx<'_>, _: &opentui::prelude::MouseEvent| {
                cx.stop_propagation();
                let _ = proxy.send(RuntimeEvent::ToastProgress { id, action });
            }
        };
        pause.on_click(send(ProgressAction::Toggle));
        cancel.on_click(send(ProgressAction::Cancel));
        // The hover lives in the card, not in the model: the card repaints on
        // every progress event, and a fresh paint must not wipe it.
        let controls_paint: Rc<Cell<Option<ControlVisual>>> = Rc::new(Cell::new(None));
        let hover = |action: ProgressAction| {
            let cell = Rc::clone(&controls_paint);
            let pause = pause.clone();
            let cancel = cancel.clone();
            move |_: &mut opentui::prelude::Cx<'_>, hovered: bool| {
                let Some(visual) = cell.get() else {
                    return;
                };
                let visual = visual.with_hover(action, hovered);
                cell.set(Some(visual));
                paint_controls(&pause, &cancel, visual);
            }
        };
        pause.on_hover(hover(ProgressAction::Toggle));
        cancel.on_hover(hover(ProgressAction::Cancel));
        self.root.add(&root);
        if let Some(start) = slide {
            self.slide_in(&root, start);
        }
        self.cards.insert(
            id,
            ToastCard {
                root,
                icon,
                mounted: None,
                title,
                body,
                before_bar,
                bar,
                after_bar,
                count,
                controls,
                pause,
                cancel,
                controls_paint,
                y: top,
                height: 1,
                fading: false,
            },
        );
    }

    /// Slide one new card in from the anchored side.
    fn slide_in(&self, root: &View, start: f64) {
        root.translate(start, 0.0);
        let card_root = root.clone();
        let app = self.app.clone();
        let mut elapsed = 0.0_f64;
        app.animate(move |_, delta| {
            elapsed += delta.as_secs_f64();
            let t = (elapsed / 0.18).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            card_root.translate(start * (1.0 - eased), 0.0);
            t < 1.0
        });
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one card carries its geometry, colors, icon inputs, and motion state"
    )]
    #[allow(
        clippy::fn_params_excessive_bools,
        reason = "animation, layout_changed, and show_icons are independent inputs"
    )]
    fn update_card(
        &mut self,
        toast: &Toast,
        width: u16,
        height: u16,
        budget: usize,
        icon_runtime: &mut IconRuntime,
        icon_settings: IconSettings,
        resolved: &ResolvedTheme,
        animation: bool,
        layout_changed: bool,
        top: u16,
        show_icons: bool,
        bar_style: BarStyle,
    ) {
        let Some(card) = self.cards.get_mut(&toast.id()) else {
            return;
        };
        let title_shown = !matches!(toast.kind(), ToastKind::Progress { .. }) && !toast.title().is_empty();
        let colors = card_colors(toast_level(toast), show_icons, title_shown, resolved);
        let (fill, title_fg, body_fg) = (colors.fill, colors.title, colors.body);
        let role = toast_role(toast);
        let generation = icon_runtime.generation();
        let needs_present = card.mounted.as_ref().is_none_or(|mounted| {
            mounted.role != role
                || mounted.tint != colors.level
                || mounted.flatten != fill
                || mounted.generation != generation
        });
        card.icon.slot().visible(show_icons);
        card.root.gap(if show_icons { ToastModel::ICON_GAP } else { 0 });
        if show_icons && needs_present {
            let request = IconSemanticRequest::new(role, TOAST_ICON_SLOT, icon_settings, colors.level, fill, true);
            match icon_runtime.present_semantic(&mut card.icon, request) {
                Ok(crate::icons::runtime::IconPresentation::Pending { .. }) => {
                    // Keep the descriptor empty so the settle repaint presents
                    // the finished pixels into the reserved slot.
                    card.mounted = None;
                }
                Ok(_) => {
                    card.mounted = Some(ToastMounted { role, tint: colors.level, flatten: fill, generation });
                }
                Err(_) => card.mounted = None,
            }
        }

        card.paint(fill, title_fg, body_fg, (width, height), self.ui_style, resolved);
        card.title.set_text(title_line(toast, budget, &self.app));
        card.title.visible(title_shown);

        let lines = toast.body().lines(toast.expanded(), budget, &|text| label::width_of(&self.app, text));
        card.body.set_text(lines.join("\n"));
        if let Ok(rows) = u16::try_from(lines.len()) {
            card.body.height(rows);
        }
        card.body.visible(true);

        match toast.kind() {
            ToastKind::Progress { done, total, status, .. } => {
                card.before_bar.visible(true);
                card.bar.visible(true);
                card.after_bar.visible(true);
                card.controls.visible(true);
                card.count.set_text("");
                card.bar.set_text(progress_bar(bar_style, *done, *total, budget));
                let paused = *status == ProgressStatus::Paused;
                let enabled = matches!(status, ProgressStatus::Running | ProgressStatus::Paused);
                card.pause.set_text(if paused { "Resume" } else { "Pause" });
                card.pause.visible(enabled);
                card.cancel.visible(enabled);
                card.paint_progress_controls(resolved, fill, enabled);
            }
            ToastKind::Plain => {
                card.before_bar.visible(false);
                card.bar.visible(false);
                card.after_bar.visible(false);
                card.controls.visible(false);
            }
        }

        if card.y != top && !layout_changed {
            let from = f64::from(card.y) - f64::from(top);
            card.root.position(Edge::Top, top);
            if animation {
                let root = card.root.clone();
                let mut elapsed = 0.0_f64;
                self.app.animate(move |_, delta| {
                    elapsed += delta.as_secs_f64();
                    let t = (elapsed / 0.12).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - t).powi(3);
                    root.translate(0.0, from * (1.0 - eased));
                    t < 1.0
                });
            } else {
                card.root.translate(0.0, 0.0);
            }
        } else if layout_changed {
            card.root.position(Edge::Top, top);
        }
        card.y = top;
        card.height = height;
        if !card.fading && matches!(toast.phase(), Phase::Visible { .. }) {
            card.root.opacity(1.0);
        }
    }

    /// Start or finish a fade.
    #[allow(clippy::cast_possible_truncation, clippy::as_conversions, reason = "an animation fraction fits f32")]
    pub(crate) fn fade(&mut self, id: ToastId, token: u64, animated: bool) {
        let Some(card) = self.cards.get_mut(&id) else {
            let _ = self.proxy.send(RuntimeEvent::ToastFadeFinished { id, token });
            return;
        };
        card.fading = true;
        if !animated {
            let _ = self.proxy.send(RuntimeEvent::ToastFadeFinished { id, token });
            return;
        }
        let root = card.root.clone();
        let proxy = self.proxy.clone();
        let mut elapsed = 0.0_f64;
        self.app.animate(move |_, delta| {
            elapsed += delta.as_secs_f64();
            let t = (elapsed / 0.14).clamp(0.0, 1.0);
            root.opacity(1.0 - t as f32);
            if t < 1.0 {
                true
            } else {
                let _ = proxy.send(RuntimeEvent::ToastFadeFinished { id, token });
                false
            }
        });
    }

    /// Remove one card and reattach the survivors in stack order.
    pub(crate) fn remove(&mut self, id: ToastId) {
        if self.cards.remove(&id).is_some() {
            self.root.clear();
            self.root.add(&self.overflow_row);
            // A `HashMap` iterates in an arbitrary order, so re-adding in that
            // order would shuffle the stack; `y` is the painted stack order.
            let mut survivors: Vec<(u16, ToastId)> = self.cards.iter().map(|(id, card)| (card.y, *id)).collect();
            survivors.sort_by_key(|(y, _)| *y);
            for (_, id) in survivors {
                if let Some(card) = self.cards.get(&id) {
                    self.root.add(&card.root);
                }
            }
        }
    }

    /// Clear every card.
    pub(crate) fn clear(&mut self) {
        self.cards.clear();
        self.root.clear();
        self.root.add(&self.overflow_row);
    }
}

/// Lay the stack out from its anchored edge, recording absolute rows.
///
/// Returns each shown card's height and row in stack order, plus the overflow
/// row's row when one shows. A bottom anchor runs upward, so the overflow row
/// ends at the bottom edge and the stack mirrors the top layout. A card stack
/// is contiguous, so the first card that does not fit ends it: every later card
/// would land on the anchor row and hide the earlier one, and the rest stay
/// unmounted until the viewport grows.
fn place_stack(model: &ToastModel, viewport: (u16, u16)) -> (Vec<(u16, u16)>, Option<u16>) {
    let position = model.position();
    let mut y = if position.is_bottom() { viewport.1.saturating_sub(model.top_inset()) } else { model.top_inset() };
    let overflow_y = (model.overflow() > 0).then(|| {
        if position.is_bottom() {
            y = y.saturating_sub(1);
            y
        } else {
            let at = y;
            y = y.saturating_add(1);
            at
        }
    });
    let mut placements: Vec<(u16, u16)> = Vec::new();
    for toast in model.toasts() {
        let height = model.card_height(toast);
        let fits = if position.is_bottom() { y >= height } else { y.saturating_add(height) <= viewport.1 };
        if !fits {
            break;
        }
        let target_y = if position.is_bottom() {
            y = y.saturating_sub(height);
            let at = y;
            y = y.saturating_sub(1);
            at
        } else {
            let at = y;
            y = y.saturating_add(height).saturating_add(1);
            at
        };
        placements.push((height, target_y));
    }
    (placements, overflow_y)
}

fn toast_level(toast: &Toast) -> Level {
    match toast.kind() {
        ToastKind::Progress { status: ProgressStatus::Done, .. } => Level::Success,
        ToastKind::Progress { status: ProgressStatus::Failed, .. } => Level::Error,
        ToastKind::Progress { .. } | ToastKind::Plain => toast.level(),
    }
}

fn toast_role(toast: &Toast) -> &'static str {
    match toast_level(toast) {
        Level::Info => INFORMATION_ROLE,
        Level::Success => CHECK_ROLE,
        Level::Error => ERROR_ROLE,
    }
}

/// The resolved colors of one toast card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CardColors {
    /// The card fill.
    fill: Color,
    /// The title text.
    title: Color,
    /// The body text.
    body: Color,
    /// The level marker, carried by the icon when it shows.
    level: Color,
}

#[allow(clippy::fn_params_excessive_bools, reason = "icon presence and title presence are independent layout facts")]
fn card_colors(level: Level, show_icons: bool, title_shown: bool, resolved: &ResolvedTheme) -> CardColors {
    // The card keeps the old app's plain accent surface. Exactly one element
    // carries the level color: the icon when it shows, the sentence when it is
    // hidden. With the icon on, the body is normal text when it is the only
    // text and muted beside a title.
    let fill = resolved.surface_selected;
    let level = match level {
        Level::Info => resolved.text_base,
        Level::Success => resolved.feedback_success,
        Level::Error => resolved.feedback_error,
    }
    .readable_on(fill);
    let title = if show_icons { resolved.text_base.readable_on(fill) } else { level };
    let body = if show_icons {
        if title_shown { resolved.text_muted.readable_on(fill) } else { resolved.text_base.readable_on(fill) }
    } else {
        level
    };
    CardColors { fill, title, body, level }
}

fn title_line(toast: &Toast, budget: usize, app: &App) -> String {
    if toast.title().is_empty() {
        return String::new();
    }
    let title =
        if toast.count() > 1 { format!("{} ×{}", toast.title(), toast.count()) } else { toast.title().to_owned() };
    label::truncate_right(app, &title, u16::try_from(budget).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests {
    use super::{Level, ToastView, card_colors, toast_border};
    use crate::config::UiStyle;
    use crate::config::notification::ToastPosition;
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::notify::model::{ToastDraft, ToastModel};
    use crate::theme::{TerminalThemeInput, ThemeSettings, resolve};
    use opentui::testing::TestApp;
    use opentui::widget::Widget;

    #[test]
    fn outline_cards_reserve_a_border_in_each_direction() {
        assert_eq!(toast_border(UiStyle::Solid), 0, "a solid card has no border");
        assert_eq!(toast_border(UiStyle::Outline), 2, "an outline card draws both sides");
    }

    fn resolved() -> crate::theme::ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme resolves");
        *resolution.theme()
    }

    #[test]
    fn the_body_is_quieter_than_the_title_and_stays_readable() {
        let resolved = resolved();
        for level in [Level::Info, Level::Success, Level::Error] {
            let colors = card_colors(level, true, true, &resolved);
            assert!(colors.title.contrast_ratio(colors.fill) >= 4.5, "{level:?} title is readable");
            assert!(colors.body.contrast_ratio(colors.fill) >= 4.5, "{level:?} body is readable");
            assert!(
                colors.body.contrast_ratio(colors.fill) < colors.title.contrast_ratio(colors.fill),
                "{level:?} body sits below the title"
            );
        }
    }

    #[test]
    fn the_icon_toggle_moves_the_level_color() {
        let resolved = resolved();
        for level in [Level::Info, Level::Success, Level::Error] {
            let off = card_colors(level, false, false, &resolved);
            assert_eq!(off.body, off.title, "{level:?} without an icon colors the sentence by level");
            let on = card_colors(level, true, false, &resolved);
            assert_eq!(on.body, resolved.text_base.readable_on(resolved.surface_selected), "the only text is normal");
            assert_eq!(
                on.level,
                match level {
                    Level::Info => resolved.text_base,
                    Level::Success => resolved.feedback_success,
                    Level::Error => resolved.feedback_error,
                }
                .readable_on(resolved.surface_selected),
                "{level:?} keeps the level color on the icon"
            );
            let beside = card_colors(level, true, true, &resolved);
            assert_eq!(beside.body, resolved.text_muted.readable_on(resolved.surface_selected));
        }
    }

    #[test]
    fn a_viewport_resize_repositions_cards_instead_of_animating_from_old_rows() {
        let app = TestApp::new(40, 8);
        let proxy = app.proxy();
        let mut view = ToastView::new(app.app(), &proxy, UiStyle::Solid);
        let mut model = ToastModel::default();
        model.set_position(ToastPosition::BottomRight);
        let measure = |text: &str| crate::shell::label::width_of(app.app(), text);
        for index in 0..5 {
            model.push(ToastDraft::sentence(Level::Info, format!("card {index}")), 40, 30, &measure);
        }
        let mut icons = IconRuntime::new();
        view.sync(&model, (40, 8), &mut icons, IconSettings::default(), &resolved(), false);
        let _ = app.render();
        view.sync(&model, (40, 4), &mut icons, IconSettings::default(), &resolved(), true);
        let _ = app.render();
        let root_top = view.root.rect().screen_y;
        for card in view.cards.values() {
            assert_eq!(
                card.root.rect().screen_y,
                root_top + f64::from(card.y),
                "a resize places a card at its new row instead of animating from the old one"
            );
        }
    }

    #[test]
    fn a_stack_taller_than_the_viewport_truncates_instead_of_stacking_on_row_zero() {
        let app = TestApp::new(40, 8);
        let proxy = app.proxy();
        let mut view = ToastView::new(app.app(), &proxy, UiStyle::Solid);
        let mut model = ToastModel::default();
        model.set_position(ToastPosition::BottomRight);
        let measure = |text: &str| crate::shell::label::width_of(app.app(), text);
        // A tall model keeps five cards; the view then paints an eight-row viewport.
        for index in 0..5 {
            model.push(ToastDraft::sentence(Level::Info, format!("card {index}")), 40, 30, &measure);
        }
        let mut icons = IconRuntime::new();
        view.sync(&model, (40, 8), &mut icons, IconSettings::default(), &resolved(), false);
        let _ = app.render();
        assert!(view.cards.len() < model.toasts().len(), "the stack drops the cards that do not fit");
        let mut rects: Vec<_> = view.cards.values().map(|card| card.root.rect()).collect();
        rects.sort_by(|a, b| a.screen_y.total_cmp(&b.screen_y));
        for rect in &rects {
            assert!(rect.screen_y >= 0.0, "{rect:?} stays on screen");
            assert!(rect.screen_y + f64::from(rect.height) <= 8.0, "{rect:?} fits the viewport");
        }
        for pair in rects.windows(2) {
            assert!(
                pair[0].screen_y + f64::from(pair[0].height) <= pair[1].screen_y,
                "{:?} and {:?} do not overlap",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn every_bar_glyph_measures_one_cell_in_the_toast_width() {
        let app = TestApp::new(80, 24);
        let glyphs = ['█', '░', '#', '-', '|', '.', '▰', '▱', '❯', ' ', '[', ']'];
        for glyph in glyphs {
            assert_eq!(crate::shell::label::width_of(app.app(), &glyph.to_string()), 1, "glyph {glyph:?}");
        }
        let line =
            crate::notify::progress::progress_bar(crate::config::notification::BarStyle::Chevrons, 50, Some(100), 18);
        assert_eq!(crate::shell::label::width_of(app.app(), &line), 18);
    }
}
