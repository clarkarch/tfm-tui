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
//! - A two-cell level icon sits in the left column, tinted like the title.
//! - Only the icon and the title take the level color; the body stays muted.
//! - The width is `min(32, viewport - 4).max(12)` clamped to the viewport,
//!   with a 2-cell right inset and a 1-row top inset; the text budget also
//!   loses the icon column and its gap.
//! - A cut card expands and collapses; a fitting card dismisses.
//! - A progress card is never dismissed by a card click while it runs; a
//!   settled card dismisses on click.
//! - Hover pauses; leaving resumes.

use super::runtime::RuntimeEvent;
use crate::config::UiStyle;
use crate::icons::IconSettings;
use crate::icons::catalog::{CHECK_ROLE, ERROR_ROLE, INFORMATION_ROLE};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::notify::model::{Level, Phase, ProgressStatus, Toast, ToastId, ToastKind, ToastModel};
use crate::notify::progress::{ProgressSnapshot, bar};
use crate::shell::label;
use crate::theme::{Color, ResolvedTheme};
use opentui::prelude::{Align, App, AppProxy, BorderStyle, Container, Edge, MousePointer, Sides, Text, View, Widget};
use std::collections::HashMap;

/// The small square level-icon slot, the same shape as every other chrome icon.
const TOAST_ICON_SLOT: IconSlotSize = IconSlotSize::new(ToastModel::ICON_WIDTH, 1);

/// The border chrome one toast card reserves in each direction.
pub(crate) const fn toast_border(ui_style: UiStyle) -> u16 {
    match ui_style {
        UiStyle::Solid => 0,
        UiStyle::Outline => 2,
    }
}

/// A progress control label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgressAction {
    /// Toggle pause and resume.
    Toggle,
    /// Cancel the operation.
    Cancel,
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
        let fill = crate::shell::theme_adapter::to_open_color(fill);
        let title_fg = crate::shell::theme_adapter::to_open_color(title_fg);
        let body_fg = crate::shell::theme_adapter::to_open_color(body_fg);
        let border_sides = match ui_style {
            UiStyle::Solid => Sides::NONE,
            UiStyle::Outline => Sides::ALL,
        };
        self.root
            .bg(fill)
            .border_sides(border_sides)
            .border_color(crate::shell::theme_adapter::to_open_color(resolved.border_normal))
            .width(width)
            .height(height);
        self.icon.slot().bg(fill);
        self.title.fg(title_fg).bg(fill);
        self.body.fg(body_fg).bg(fill);
        self.bar.fg(title_fg).bg(fill);
        self.count.fg(body_fg).bg(fill);
        self.pause.fg(title_fg).bg(fill);
        self.cancel.fg(title_fg).bg(fill);
        self.controls.bg(fill);
    }
}

struct ToastCard {
    root: View,
    icon: IconView,
    mounted: Option<ToastMounted>,
    title: Text,
    body: Text,
    bar: Text,
    count: Text,
    controls: View,
    pause: Text,
    cancel: Text,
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
    #[allow(dead_code, reason = "runtime tests print stack diagnostics")]
    pub(crate) fn card_count(&self) -> usize {
        self.cards.len()
    }

    /// The first card rectangle and visibility.
    #[must_use]
    #[allow(dead_code, reason = "runtime tests print stack diagnostics")]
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
        self.viewport = viewport;
        let width = model.card_width();
        let layout_changed = self.width != width || self.viewport != viewport;
        self.width = width;
        let visible = model.is_visible() || model.overflow() > 0;
        self.root.visible(visible);
        self.root.width(viewport.0).height(viewport.1);

        let budget = model.text_budget();
        let left = model.left_inset();
        let overflow = model.overflow() > 0;
        let overflow_y = model.top_inset();
        let mut y = overflow_y.saturating_add(u16::from(overflow));
        self.root.position(Edge::Left, left);
        if overflow {
            self.overflow.set_text(format!("{} earlier", model.overflow()));
            self.overflow.fg(crate::shell::theme_adapter::to_open_color(resolved.text_muted));
            self.overflow_row
                .visible(true)
                .width(width)
                .height(1)
                .position(Edge::Left, 0)
                .position(Edge::Top, overflow_y);
        } else {
            self.overflow_row.visible(false);
        }

        for toast in model.toasts() {
            let height = model.card_height(toast);
            let target_y = y;
            y = y.saturating_add(height).saturating_add(1);
            let is_new = !self.cards.contains_key(&toast.id());
            if is_new {
                self.insert_card(toast.id(), left, target_y, animation, model.card_padding());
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
            );
        }

        let ids: Vec<ToastId> =
            self.cards.keys().copied().filter(|id| !model.toasts().iter().any(|toast| toast.id() == *id)).collect();
        for id in ids {
            self.remove(id);
        }

        self.root.width(width).height(y.max(1));
        self.revision = model.revision();
    }

    fn insert_card(&mut self, id: ToastId, left: u16, top: u16, animation: bool, model_padding: u16) {
        let icon = IconView::new(&self.app, TOAST_ICON_SLOT.width(), TOAST_ICON_SLOT.height());
        let title = Text::new(&self.app, "").selectable(false).bold().shrink(0.0).height(1);
        let body = Text::new(&self.app, "").selectable(false).shrink(0.0).wrap(opentui::prelude::WrapMode::None);
        let bar = Text::new(&self.app, "").selectable(false).shrink(0.0).height(1).visible(false);
        let count = Text::new(&self.app, "").selectable(false).shrink(0.0).grow(1.0).height(1);
        let pause = Text::new(&self.app, "pause").selectable(false).shrink(0.0).mouse_pointer(MousePointer::POINTER);
        let cancel = Text::new(&self.app, "cancel").selectable(false).shrink(0.0).mouse_pointer(MousePointer::POINTER);
        let controls = View::new(&self.app).row().height(1).gap(1).visible(false).child(&count);
        controls.child(&pause).child(&cancel);
        let content = View::new(&self.app).column().shrink(1.0).child(&title).child(&body).child(&bar).child(&controls);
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
        self.root.add(&root);
        if animation {
            let start = f64::from(self.viewport.0.saturating_sub(left));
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
        self.cards.insert(
            id,
            ToastCard {
                root,
                icon,
                mounted: None,
                title,
                body,
                bar,
                count,
                controls,
                pause,
                cancel,
                y: top,
                height: 1,
                fading: false,
            },
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one card carries its geometry, colors, icon inputs, and motion state"
    )]
    #[allow(clippy::fn_params_excessive_bools, reason = "animation and layout_changed are independent")]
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
    ) {
        let Some(card) = self.cards.get_mut(&toast.id()) else {
            return;
        };
        let (fill, title_fg, body_fg) = card_colors(toast_level(toast), resolved);
        let role = toast_role(toast);
        let generation = icon_runtime.generation();
        let needs_present = card.mounted.as_ref().is_none_or(|mounted| {
            mounted.role != role
                || mounted.tint != title_fg
                || mounted.flatten != fill
                || mounted.generation != generation
        });
        if needs_present {
            let request = IconSemanticRequest::new(role, TOAST_ICON_SLOT, icon_settings, title_fg, fill, true);
            match icon_runtime.present_semantic(&mut card.icon, request) {
                Ok(crate::icons::runtime::IconPresentation::Pending { .. }) => {
                    // Keep the descriptor empty so the settle repaint presents
                    // the finished pixels into the reserved slot.
                    card.mounted = None;
                }
                Ok(_) => {
                    card.mounted = Some(ToastMounted { role, tint: title_fg, flatten: fill, generation });
                }
                Err(_) => card.mounted = None,
            }
        }

        card.paint(fill, title_fg, body_fg, (width, height), self.ui_style, resolved);
        card.title.set_text(title_line(toast, budget, &self.app));

        match toast.kind() {
            ToastKind::Progress { done, total, unit, status, .. } => {
                card.body.visible(false);
                card.bar.visible(true);
                card.controls.visible(true);
                let width = budget.clamp(1, 18);
                let snapshot = ProgressSnapshot { done: *done, total: *total, unit: *unit };
                card.bar.set_text(bar(*done, *total, width));
                let suffix = match status {
                    ProgressStatus::Done => " done",
                    ProgressStatus::Failed => " failed",
                    ProgressStatus::Cancelled => " cancelled",
                    ProgressStatus::Running | ProgressStatus::Paused => "",
                };
                let count = match unit {
                    crate::notify::model::ProgressUnit::Members => match total {
                        Some(total) => format!("{done}/{total}"),
                        None => format!("{done}"),
                    },
                    crate::notify::model::ProgressUnit::Bytes => snapshot.count_line(),
                };
                card.count.set_text(format!("{count}{suffix}"));
                let paused = *status == ProgressStatus::Paused;
                card.pause.set_text(if paused { "resume" } else { "pause" });
                card.pause.visible(matches!(status, ProgressStatus::Running | ProgressStatus::Paused));
                card.cancel.visible(matches!(status, ProgressStatus::Running | ProgressStatus::Paused));
            }
            ToastKind::Plain => {
                card.body.visible(true);
                card.bar.visible(false);
                card.controls.visible(false);
                let expanded = toast.expanded();
                let lines = toast.body().lines(expanded, budget, &|text| label::width_of(&self.app, text));
                card.body.set_text(lines.join("\n"));
                if let Ok(rows) = u16::try_from(lines.len()) {
                    card.body.height(rows);
                }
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

    /// Remove one card and reattach the survivors.
    pub(crate) fn remove(&mut self, id: ToastId) {
        if self.cards.remove(&id).is_some() {
            self.root.clear();
            self.root.add(&self.overflow_row);
            for card in self.cards.values() {
                self.root.add(&card.root);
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

fn card_colors(level: Level, resolved: &ResolvedTheme) -> (Color, Color, Color) {
    // The card keeps the old app's plain accent surface. Only the level icon
    // and the title carry the level text role; the description stays muted.
    let fill = resolved.surface_selected;
    let title = match level {
        Level::Info => resolved.text_base,
        Level::Success => resolved.feedback_success,
        Level::Error => resolved.feedback_error,
    }
    .readable_on(fill);
    let body = resolved.text_muted.readable_on(fill);
    (fill, title, body)
}

fn title_line(toast: &Toast, budget: usize, app: &App) -> String {
    let title =
        if toast.count() > 1 { format!("{} ×{}", toast.title(), toast.count()) } else { toast.title().to_owned() };
    label::truncate_right(app, &title, u16::try_from(budget).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests {
    use super::{Level, card_colors, toast_border};
    use crate::config::UiStyle;
    use crate::theme::{TerminalThemeInput, ThemeSettings, resolve};

    #[test]
    fn outline_cards_reserve_a_border_in_each_direction() {
        assert_eq!(toast_border(UiStyle::Solid), 0, "a solid card has no border");
        assert_eq!(toast_border(UiStyle::Outline), 2, "an outline card draws both sides");
    }

    #[test]
    fn the_body_is_quieter_than_the_title_and_stays_readable() {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme resolves");
        let resolved = *resolution.theme();
        for level in [Level::Info, Level::Success, Level::Error] {
            let (fill, title, body) = card_colors(level, &resolved);
            assert!(title.contrast_ratio(fill) >= 4.5, "{level:?} title is readable");
            assert!(body.contrast_ratio(fill) >= 4.5, "{level:?} body is readable");
            assert!(body.contrast_ratio(fill) < title.contrast_ratio(fill), "{level:?} body sits below the title");
        }
    }
}
