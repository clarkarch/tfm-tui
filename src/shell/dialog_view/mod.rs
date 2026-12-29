//! The modal dialog view.
//!
//! A full-screen scrim and one centered panel. The command editor mounts native
//! `Input` fields and a live preview. While the shell reports `Closing` the
//! panel container runs its exit and the panel stays painted and inert until
//! `Closed`; the body rows never animate.

mod action_bar;
mod body;
mod bulk;
mod choice;
mod editor;
mod layout;
mod models;
mod password;
mod properties;
mod props_toggles;

use super::overlay_entrance::OverlayEntrance;
use super::palette::Palette;
use super::runtime::RuntimeEvent;
use crate::config::UiStyle;
use crate::config::animation::{AnimationSpec, AnimationSurface};
use crate::fs::bulk_rename::{NumberStyle, preview_names};
use crate::icons::IconSettings;
use crate::icons::catalog::{CHECK_ROLE, CLOSE_ROLE};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::shell::dialog::{Dialog, DialogKind, EditorField};
use crate::shell::state::{OverlayPhase, ShellEvent};
use crate::text::truncate_chars as truncate;
use crate::theme::ResolvedTheme;
use action_bar::ActionBarView;
use body::{RowRole, body_height, body_rows, prose_rows};
use bulk::{BulkView, bulk_preview, bulk_preview_cap};
use choice::{ChoiceBody, ChoiceModel, ChoiceRow, ChoiceStatus};
use editor::CommandEditorView;
use models::choice_model;
use opentui::prelude::{
    App, AppProxy, BorderStyle, Color as OpenColor, Container, Edge, Input, Justify, Length, MouseButton,
    MouseEventKind, MousePointer, Sides, Text, Theme, View, Widget, WrapMode,
};
use password::PasswordView;
use properties::PropertiesBody;
use props_toggles::PropsToggles;

/// The panel width.
const WIDTH: u16 = 62;
/// The wider panel the bulk preview needs.
const BULK_WIDTH: u16 = 76;
/// The picker panel width.
const PICKER_WIDTH: u16 = 60;
/// The properties panel width.
const PROPS_WIDTH: u16 = 46;
/// The command editor panel width.
const EDITOR_WIDTH: u16 = 76;
/// The header close slot.
const CLOSE_SLOT: IconSlotSize = IconSlotSize::new(2, 1);

/// The mounted dialog.
#[allow(clippy::struct_excessive_bools, reason = "registration and scrim-fill are independent widget facts")]
pub(crate) struct DialogView {
    scrim: View,
    panel: View,
    header: View,
    title: Text,
    header_gap: View,
    close_root: View,
    close_icon: IconView,
    editor: CommandEditorView,
    bulk: BulkView,
    choice: ChoiceBody,
    properties: PropertiesBody,
    props_toggles: PropsToggles,
    password: PasswordView,
    rows: View,
    action_gap: View,
    action_bar: ActionBarView,
    signature: Vec<String>,
    ui_style: UiStyle,
    surface: OpenColor,
    close_hover_surface: std::rc::Rc<std::cell::Cell<OpenColor>>,
    close_resting_surface: std::rc::Rc<std::cell::Cell<OpenColor>>,
    close_registered: bool,
    panel_rect: (u16, u16, u16, u16),
    body_rows: Vec<View>,
    animation: std::rc::Rc<std::cell::RefCell<OverlayEntrance>>,
    animation_spec: AnimationSpec,
    /// Whether the scrim fills, so only then does the container fade it.
    scrim_fades: bool,
    phase: OverlayPhase,
}

impl DialogView {
    /// Builds the hidden layer.
    #[allow(clippy::too_many_lines, reason = "one mount sets up every body and field")]
    pub(crate) fn new(app: &App, proxy: &AppProxy, theme: &Theme) -> Self {
        let scrim = View::new(app)
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .z_index(200)
            .bg(crate::shell::surfaces::scrim_fill(crate::config::ScrimSettings::default().plan().fill_alpha()))
            .fill_dims_images(true)
            .visible(false);
        let click_proxy = proxy.clone();
        scrim.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
        });
        let right_proxy = proxy.clone();
        scrim.on_mouse(move |cx, event| {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) {
                cx.stop_propagation();
                // Dismiss the dialog and retarget the menu to the cell under
                // the pointer, or just dismiss when it lands on chrome.
                let _ = right_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
                let _ = right_proxy.send(RuntimeEvent::ContextRetarget { column: event.x, row: event.y });
            }
        });
        let panel = View::new(app)
            .column()
            .absolute()
            .position(Edge::Left, 0u32)
            .position(Edge::Top, 0u32)
            .width(WIDTH)
            .height(8)
            .padding_y(1)
            .z_index(201)
            .focusable(true)
            .bg(theme.surface)
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .visible(false);
        let header = View::new(app)
            .row()
            .width(Length::Percent(100.0))
            .height(1)
            .gap(1)
            .padding_edge(Edge::Right, 1)
            .bg(theme.surface);
        let title =
            Text::new(app, "").height(1).grow(1.0).truncate(true).padding_edge(Edge::Left, 1).selectable(false).bold();
        let mut close_icon = IconView::new(app, CLOSE_SLOT.width(), CLOSE_SLOT.height());
        close_icon.exempt_from_dim();
        let close_root = View::new(app)
            .row()
            .width(CLOSE_SLOT.width())
            .height(CLOSE_SLOT.height())
            .justify(Justify::Center)
            .mouse_pointer(MousePointer::POINTER)
            .child(close_icon.slot());
        let props_toggles = PropsToggles::new(app, proxy);
        header.add(&title);
        header.add(props_toggles.root());
        header.add(&close_root);
        let header_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let rows = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let action_gap = View::new(app).width(Length::Percent(100.0)).height(1);
        let action_bar = ActionBarView::new(app);
        panel.add(&header);
        panel.add(&header_gap);
        let editor = CommandEditorView::new(app, proxy);
        editor.set_visible(false);
        let bulk = BulkView::new(app, proxy);
        bulk.set_visible(false);
        panel.add(&editor.root);
        panel.add(&bulk.root);
        let picker = ChoiceBody::new(app, proxy, "Filter");
        picker.set_visible(false);
        panel.add(picker.root());
        let properties = PropertiesBody::new(app);
        properties.set_visible(false);
        panel.add(properties.root());
        let password = PasswordView::new(app, proxy);
        password.set_visible(false);
        panel.add(password.root());
        panel.add(&rows);
        panel.add(&action_gap);
        panel.add(action_bar.root());
        app.root().add(&scrim);
        app.root().add(&panel);
        let mut view = Self {
            scrim,
            panel,
            header,
            title,
            header_gap,
            close_root,
            close_icon,
            editor,
            bulk,
            choice: picker,
            properties,
            props_toggles,
            password,
            rows,
            action_gap,
            action_bar,
            signature: Vec::new(),
            ui_style: UiStyle::Solid,
            surface: OpenColor::TRANSPARENT,
            close_hover_surface: std::rc::Rc::new(std::cell::Cell::new(OpenColor::TRANSPARENT)),
            close_resting_surface: std::rc::Rc::new(std::cell::Cell::new(OpenColor::TRANSPARENT)),
            close_registered: false,
            panel_rect: (0, 0, 0, 0),
            body_rows: Vec::new(),
            animation: std::rc::Rc::new(std::cell::RefCell::new(OverlayEntrance::new(
                app,
                proxy,
                AnimationSpec::for_surface(AnimationSurface::Dialog),
                |token| ShellEvent::DialogExitSettled { token },
            ))),
            animation_spec: AnimationSpec::for_surface(AnimationSurface::Dialog),
            scrim_fades: false,
            phase: OverlayPhase::Open,
        };
        view.apply_ui_style(UiStyle::Solid);
        view
    }

    /// Applies the live interface style.
    pub(crate) fn apply_ui_style(&mut self, ui_style: UiStyle) {
        self.ui_style = ui_style;
        let border = dialog_border_sides(ui_style);
        // A floating dialog keeps its fill in Outline mode; only the border
        // changes. Workspace chrome is what goes transparent. The surface is
        // the last live theme value, never a hardcoded color.
        let surface = self.surface;
        self.panel.border_sides(border).bg(surface);
        self.header.bg(surface);
        self.header_gap.bg(surface);
        self.action_gap.bg(surface);
        self.bulk.root.bg(surface);
        self.choice.root().bg(surface);
        self.properties.root().bg(surface);
        self.password.root().bg(surface);
        self.rows.bg(surface);
        self.action_bar.bg(surface);
        self.close_root.bg(surface);
    }

    pub(crate) fn hide(&mut self) {
        self.scrim.visible(false);
        self.panel.visible(false);
        self.editor.set_visible(false);
        self.bulk.set_visible(false);
        self.choice.set_visible(false);
        self.choice.reset_filter();
        self.properties.set_visible(false);
        self.password.set_visible(false);
        self.animation.borrow_mut().clear();
    }

    /// Repaint the scrim fill without changing its mount or hit target.
    pub(crate) fn set_scrim(&self, color: OpenColor) {
        self.scrim.bg(color);
    }

    /// The close icon's mounted presentation.
    #[cfg(test)]
    pub(super) fn close_icon_presentation(&self) -> crate::icons::view::IconSlotPresentation {
        self.close_icon.presentation()
    }

    /// The selected text in the focused editor input.
    pub(crate) fn editor_selection(&self, field: EditorField) -> Option<String> {
        let text = match field {
            EditorField::Label => self.editor.label.selected_text(),
            EditorField::Command => self.editor.command.selected_text(),
            EditorField::Icon => self.editor.icon.selected_text(),
            _ => String::new(),
        };
        (!text.is_empty()).then_some(text)
    }

    /// The selected text in the bulk field.
    pub(crate) fn bulk_selection(&self) -> Option<String> {
        self.bulk_visible().then(|| self.bulk.input.selected_text()).filter(|text| !text.is_empty())
    }

    /// Whether the bulk field is the live body.
    pub(crate) fn bulk_visible(&self) -> bool {
        self.bulk.root.is_visible()
    }

    /// Sets the shell lifecycle phase for the next paint.
    pub(crate) fn set_phase(&mut self, phase: OverlayPhase) {
        self.phase = phase;
    }

    /// Paints the dialog.
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "one dialog paint carries its kind, theme, size, and sink"
    )]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        dialog: &Dialog,
        resolved: &ResolvedTheme,
        proxy: &AppProxy,
        viewport: (u16, u16),
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
        size_units: crate::config::SizeUnits,
        gate: &DialogGate,
    ) {
        self.scrim.visible(true);
        self.panel.visible(true);
        let rows = body_rows(dialog);
        let editor = dialog.editor();
        let bulk = dialog.is_bulk();
        let chooser = choice_model(dialog);
        let properties = dialog.properties();
        let password = dialog.password_prompt();
        if let Some(properties) = properties {
            self.props_toggles.sync(
                properties,
                resolved,
                icons,
                icon_settings,
                crate::shell::theme_adapter::to_open_color(resolved.surface_raised),
            );
        } else {
            self.props_toggles.hide();
        }
        self.editor.set_visible(editor.is_some());
        self.bulk.set_visible(bulk);
        self.choice.set_visible(chooser.is_some());
        self.properties.set_visible(properties.is_some());
        self.password.set_visible(password.is_some());
        self.panel.focusable(!bulk && chooser.is_none() && properties.is_none() && password.is_none());
        self.rows.visible(editor.is_none() && !bulk && chooser.is_none() && properties.is_none() && password.is_none());
        gate.set_text(
            editor.is_some_and(|editor| editor.focus.is_text()) || bulk || chooser.is_some() || password.is_some(),
        );
        gate.set_bulk(bulk);
        let action_rows = dialog.action_rows();
        let preferred = if bulk {
            BULK_WIDTH
        } else if chooser.is_some() {
            PICKER_WIDTH
        } else if properties.is_some() {
            PROPS_WIDTH
        } else if editor.is_some() {
            EDITOR_WIDTH
        } else {
            WIDTH
        };
        let available = layout::available(viewport, preferred, self.ui_style);
        let bulk_cap = bulk_preview_cap(viewport.1, self.ui_style);
        let mut choice_budget = crate::shell::choice::CHOICE_ROWS;
        let body = if let Some(editor) = editor {
            CommandEditorView::rows(editor)
        } else if let Some(model) = &chooser {
            let body_width = layout::width(viewport, preferred).saturating_sub(layout::border(self.ui_style));
            // A chooser has no action row, so its chrome is the border, the
            // header and its gap, and the vertical padding.
            let budget_height = viewport.1.saturating_sub(layout::border(self.ui_style)).saturating_sub(4);
            let mut measured = choice::height(app, model, choice_budget, body_width);
            if measured > budget_height {
                let overflow = usize::from(measured - budget_height);
                choice_budget = choice_budget.saturating_sub(overflow).max(1);
                measured = choice::height(app, model, choice_budget, body_width);
            }
            measured
        } else if let Some(properties) = properties {
            properties::body_height(properties)
        } else if password.is_some() {
            PasswordView::height()
        } else if bulk {
            // The preview paints exactly these rows, so the solved height fits it.
            u16::try_from(bulk_preview(dialog, bulk_cap).rows()).unwrap_or(1).saturating_add(5)
        } else {
            body_height(app, &rows, available).max(1)
        };
        let solved = layout::solve(
            viewport,
            &layout::DialogSpec {
                preferred_width: preferred,
                body_rows: body,
                action_rows: &action_rows,
                ui_style: self.ui_style,
            },
        );
        let has_actions = solved.has_actions;
        self.action_gap.visible(has_actions);
        self.action_bar.set_visible(has_actions);
        let width = solved.width;
        let height = solved.height;
        let left = solved.left;
        let top = solved.top;
        let action_layout = solved.action;
        self.panel_rect = (left, top, width, height);
        let surface = resolved.surface_raised;
        self.surface = crate::shell::theme_adapter::to_open_color(surface);
        self.panel
            .position(Edge::Left, u32::from(left))
            .position(Edge::Top, u32::from(top))
            .width(width.min(viewport.0))
            .height(height.min(viewport.1))
            .bg(crate::shell::theme_adapter::to_open_color(surface))
            .border_color(crate::shell::theme_adapter::to_open_color(resolved.border_strong))
            .border_sides(dialog_border_sides(self.ui_style));
        self.header.bg(crate::shell::theme_adapter::to_open_color(surface));
        self.header_gap.bg(crate::shell::theme_adapter::to_open_color(surface));
        self.action_gap.bg(crate::shell::theme_adapter::to_open_color(surface));
        self.bulk.root.bg(crate::shell::theme_adapter::to_open_color(surface));
        self.choice.root().bg(crate::shell::theme_adapter::to_open_color(surface));
        self.rows.bg(crate::shell::theme_adapter::to_open_color(surface));
        self.properties.root().bg(crate::shell::theme_adapter::to_open_color(surface));
        self.password.root().bg(crate::shell::theme_adapter::to_open_color(surface));
        self.action_bar.bg(crate::shell::theme_adapter::to_open_color(surface));
        self.title.set_text(dialog.title());
        self.title.fg(crate::shell::theme_adapter::to_open_color(resolved.accent));
        self.close_root.bg(crate::shell::theme_adapter::to_open_color(surface));
        let _ = icons.present_semantic(
            &mut self.close_icon,
            IconSemanticRequest::new(CLOSE_ROLE, CLOSE_SLOT, icon_settings, resolved.text_muted, surface, true),
        );
        let hover_surface = crate::shell::theme_adapter::to_open_color(resolved.surface_high);
        let resting_surface = crate::shell::theme_adapter::to_open_color(surface);
        self.close_hover_surface.set(hover_surface);
        self.close_resting_surface.set(resting_surface);
        if !self.close_registered {
            self.close_registered = true;
            let close_proxy = proxy.clone();
            self.close_root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = close_proxy.send(RuntimeEvent::State(ShellEvent::CloseDialog));
            });
            let hover_close = self.close_root.clone();
            let hover_cell = std::rc::Rc::clone(&self.close_hover_surface);
            let resting_cell = std::rc::Rc::clone(&self.close_resting_surface);
            self.close_root.on_hover(move |_, hovered| {
                hover_close.bg(if hovered { hover_cell.get() } else { resting_cell.get() });
            });
        }
        if let Some(editor) = editor {
            let text_focused = self.editor.sync(
                editor,
                resolved,
                crate::shell::theme_adapter::to_open_color(surface),
                icons,
                icon_settings,
            );
            if !text_focused {
                self.panel.focus();
            }
        } else if let Some(model) = &chooser {
            let picker_surface = crate::shell::theme_adapter::to_open_color(surface);
            self.choice.color(resolved, picker_surface);
            let body_width = width.saturating_sub(layout::border(self.ui_style));
            self.choice.sync(
                app,
                model,
                resolved,
                picker_surface,
                proxy,
                choice_budget,
                body_width,
                icons,
                icon_settings,
            );
        } else if let Some(properties) = properties {
            let props_surface = crate::shell::theme_adapter::to_open_color(surface);
            self.properties.color(resolved, props_surface);
            self.properties.sync(
                app,
                properties,
                resolved,
                props_surface,
                proxy,
                icons,
                icon_settings,
                width,
                self.ui_style,
                size_units,
            );
        } else if let Some(prompt) = password {
            let prompt_surface = crate::shell::theme_adapter::to_open_color(surface);
            self.password.sync(prompt, resolved, prompt_surface);
        } else if bulk {
            self.sync_bulk(app, dialog, resolved, surface, available, bulk_cap);
        } else {
            self.panel.focus();
        }
        let mut signature: Vec<String> = rows.iter().map(|row| format!("{:?}:{}", row.role, row.text)).collect();
        signature.push(format!("selected:{}", dialog.selected()));
        if let Some(editor) = editor {
            signature.push(format!("existing:{}", editor.existing));
        }
        if signature != self.signature {
            self.signature = signature;
            if editor.is_none() && !bulk {
                self.rows.clear();
                self.body_rows.clear();
                for body in &rows {
                    let height = body.height(app, available).max(1);
                    let text = Text::new(app, body.text.clone())
                        .height(height)
                        .wrap(WrapMode::Word)
                        .truncate(false)
                        .selectable(false);
                    let text = text.fg(crate::shell::theme_adapter::to_open_color(match body.role {
                        RowRole::Muted => resolved.text_muted,
                        RowRole::Normal => resolved.text_base,
                    }));
                    let row =
                        View::new(app).row().width(Length::Percent(100.0)).height(height).padding_x(1).child(&text);
                    self.rows.add(&row);
                    self.body_rows.push(row);
                }
            }
        }
        if has_actions {
            self.action_bar.sync(
                app,
                &action_layout,
                dialog.selected(),
                dialog.apply_enabled(),
                resolved,
                crate::shell::theme_adapter::to_open_color(surface),
                proxy,
            );
        }
        self.sync_animation(dialog);
    }

    /// Adopt the live dialog animation spec.
    pub(crate) fn set_animation_spec(&mut self, spec: AnimationSpec) {
        self.animation_spec = spec;
    }

    /// Tell the container whether the live scrim fills.
    pub(crate) fn set_scrim_fades(&mut self, fades: bool) {
        self.scrim_fades = fades;
    }

    /// Run the entrance or exit over the mounted body rows and container.
    fn sync_animation(&mut self, dialog: &Dialog) {
        // A dialog's identity is its title, never its body text: a body
        // change must not restart the container entrance.
        let document = dialog.title().clone();
        let container = crate::shell::overlay_entrance::ContainerPaint {
            panel: Some(self.panel.clone()),
            scrim: self.scrim_fades.then(|| self.scrim.clone()),
        };
        let arm = {
            let mut animation = self.animation.borrow_mut();
            animation.set_spec(self.animation_spec);
            match self.phase {
                OverlayPhase::Closing { token } => animation.exit(token, container),
                OverlayPhase::Open => animation.enter(document, container),
            }
        };
        if arm {
            super::overlay_entrance::arm_ticker(&self.animation);
        }
    }
}

/// Solid dialogs stay borderless; only an outlined interface draws all sides.
const fn dialog_border_sides(ui_style: UiStyle) -> Sides {
    match ui_style {
        UiStyle::Solid => Sides::NONE,
        UiStyle::Outline => Sides::ALL,
    }
}

/// Framework gate so input knows a dialog is open and which keys navigate it.
#[derive(Debug, Clone)]
pub(crate) struct DialogGate {
    open: std::rc::Rc<std::cell::Cell<bool>>,
    text: std::rc::Rc<std::cell::Cell<bool>>,
    bulk: std::rc::Rc<std::cell::Cell<bool>>,
    nav: std::rc::Rc<std::cell::RefCell<Vec<(String, crate::keys::action::Action)>>>,
}

impl DialogGate {
    pub(crate) fn new() -> Self {
        Self {
            open: std::rc::Rc::new(std::cell::Cell::new(false)),
            text: std::rc::Rc::new(std::cell::Cell::new(false)),
            bulk: std::rc::Rc::new(std::cell::Cell::new(false)),
            nav: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
        }
    }

    pub(crate) fn set(&self, open: bool) {
        self.open.set(open);
        if !open {
            self.text.set(false);
            self.bulk.set(false);
        }
    }

    pub(crate) fn set_bulk(&self, bulk: bool) {
        self.bulk.set(bulk);
    }

    pub(crate) fn bulk(&self) -> bool {
        self.bulk.get()
    }

    pub(crate) fn open(&self) -> bool {
        self.open.get()
    }

    pub(crate) fn set_text(&self, text: bool) {
        self.text.set(text);
    }

    pub(crate) fn text(&self) -> bool {
        self.text.get()
    }

    /// Replaces the live navigation bindings.
    pub(crate) fn set_nav(&self, nav: Vec<(String, crate::keys::action::Action)>) {
        self.nav.replace(nav);
    }

    /// The action one canonical stroke owns, when it is a dialog key.
    pub(crate) fn action(&self, stroke: &str) -> Option<crate::keys::action::Action> {
        self.nav.borrow().iter().find(|(candidate, _)| candidate == stroke).map(|(_, action)| *action)
    }
}

#[cfg(test)]
mod tests {
    use super::{DialogGate, DialogView, bulk_preview_cap, dialog_border_sides};
    use crate::config::UiStyle;
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::shell::dialog::{Dialog, EditorField};
    use crate::shell::runtime::RuntimeEvent;
    use opentui::prelude::{Sides, Theme};
    use opentui::testing::TestApp;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a_solid_dialog_has_no_sides_and_an_outline_dialog_has_all_four() {
        assert_eq!(dialog_border_sides(UiStyle::Solid), Sides::NONE);
        assert_eq!(dialog_border_sides(UiStyle::Outline), Sides::ALL);
    }

    #[test]
    fn a_short_viewport_leaves_the_bulk_fixed_rows_room_first() {
        assert_eq!(bulk_preview_cap(11, UiStyle::Solid), 0, "the fixed rows fill an 11-row viewport");
        assert_eq!(bulk_preview_cap(15, UiStyle::Solid), 4);
    }

    #[test]
    fn a_viewport_capped_bulk_preview_counts_every_hidden_name() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        // An 18-row viewport leaves a seven-row preview cap.
        let app = TestApp::new(100, 18);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut dialog = Dialog::bulk(
            (0..10).map(|index| std::path::PathBuf::from(format!("/tmp/tfm-bulk-cap-{index}.txt"))).collect(),
        );
        dialog.set_bulk_stem("renamed-cap".to_owned());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 18),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        assert_eq!(bulk_preview_cap(18, UiStyle::Solid), 7);
        let text = app.render().text();
        let painted = text.lines().filter(|line| line.contains('→')).count();
        assert_eq!(painted, 6, "six names share the seven-row cap with the indicator:\n{text}");
        assert!(text.contains("… 4 more"), "the indicator counts the four hidden names:\n{text}");
    }

    #[test]
    fn the_conflict_action_labels_stay_inside_the_panel() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        for (vw, vh) in [(100_u16, 30_u16), (40, 12)] {
            let app = TestApp::new(vw, vh);
            let proxy = app.proxy();
            let mut view = DialogView::new(&app, &proxy, &Theme::dark());
            let dialog = Dialog::conflict("a.txt", true);
            let mut icons = IconRuntime::new();
            let gate = DialogGate::new();
            view.sync(
                &app,
                &dialog,
                &resolved,
                &proxy,
                (vw, vh),
                &mut icons,
                IconSettings::default(),
                crate::config::SizeUnits::Compact,
                &gate,
            );
            let frame = app.render();
            let text = frame.text();
            let (panel_left, _panel_top, panel_width, _panel_height) = view.panel_rect;
            let width = usize::from(panel_width);
            let left = usize::from(panel_left);
            assert!(
                text.contains("This item") && text.contains("All remaining"),
                "both conflict row labels paint at {vw}x{vh}:\n{text}"
            );
            for label in ["Replace", "Keep Both", "Skip"] {
                let mut seen = 0;
                for line in text.lines().filter(|line| !line.contains("this item")) {
                    let mut from = 0;
                    while let Some(found) = line[from..].find(label) {
                        let column = from + found;
                        let cells = line[..column].chars().count();
                        assert!(
                            cells >= left && cells + label.chars().count() <= left + width,
                            "{label} at {cells} is outside {left}..{} at {vw}x{vh}",
                            left + width
                        );
                        seen += 1;
                        from = column + label.len();
                    }
                }
                assert_eq!(seen, 2, "{label} appears once per conflict row at {vw}x{vh}");
            }
        }
    }

    #[test]
    fn action_buttons_use_the_lit_text_palette() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::confirm("Delete", "Permanent?", "Confirm");
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let frame = app.render();
        let text = frame.text();
        let locate = |needle: &str| {
            let line = text.lines().position(|line| line.contains(needle)).expect(needle);
            let source = text.lines().nth(line).expect(needle);
            let column = source[..source.find(needle).expect(needle)].chars().count();
            (u32::try_from(column).expect("column"), u32::try_from(line).expect("row"))
        };
        let cancel = locate("Cancel");
        let confirm = locate("Confirm");
        let cell = |(x, y): (u32, u32)| frame.cell(x, y).expect("cell").clone();
        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        assert_eq!(cell(cancel).fg, base, "the selected button is lit text");
        assert_eq!(cell(cancel).bg, surface, "a lit action paints no background box");
        assert_eq!(cell(confirm).fg, muted, "a resting button is muted");
        assert_eq!(cell(confirm).bg, surface, "a resting button keeps the panel surface");
    }

    #[test]
    fn hovering_an_action_button_sends_its_index() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::confirm("Delete", "Permanent?", "Confirm");
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );

        let captured = Rc::new(Cell::new(None));
        let sink = Rc::clone(&captured);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::State(crate::shell::state::ShellEvent::ActionHover(index)) = event {
                sink.set(Some(*index));
            }
        });
        let frame = app.render();
        let text = frame.text();
        let line = text.lines().position(|line| line.contains("Confirm")).expect("the action row");
        let source = text.lines().nth(line).expect("Confirm");
        let column = source[..source.find("Confirm").expect("Confirm")].chars().count();
        app.hover(u16::try_from(column).expect("column"), u16::try_from(line).expect("row"));
        assert_eq!(captured.get(), Some(1), "the second action reports its flat index");
    }

    #[test]
    fn a_disabled_action_is_dim_and_never_clickable() {
        use opentui::prelude::Attributes;
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        // An empty stem makes the bulk plan invalid, so Rename is disabled.
        let dialog = Dialog::bulk(vec![std::path::PathBuf::from("/tmp/a.txt")]);
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let frame = app.render();
        let text = frame.text();
        let line =
            text.lines().position(|line| line.contains("Cancel") && line.contains("Rename")).expect("the action row");
        let source = text.lines().nth(line).expect("Rename");
        let column = source[..source.find("Rename").expect("Rename")].chars().count();
        let cell = frame.cell(u32::try_from(column).expect("column"), u32::try_from(line).expect("row")).expect("cell");
        assert!(cell.attributes.contains(Attributes::DIM), "a disabled action is dim");
        assert_eq!(
            cell.fg,
            crate::shell::theme_adapter::to_open_color(resolved.text_muted),
            "a disabled action is muted"
        );
    }

    #[test]
    fn the_format_model_shows_the_extension_hint_and_a_cursor_following_description() {
        use crate::fs::archive::write::CompressChoice;
        let mut picker = crate::shell::picker::FormatPicker::new(Vec::new(), CompressChoice::default_choice());
        let first = super::models::format_model(&picker);
        assert!(first.rows.iter().all(|row| row.hint.starts_with('.')), "the hint is the extension");
        let first_description = first.rows.get(first.selected.expect("cursor")).and_then(|row| row.description.clone());
        assert!(first_description.is_some(), "Compress describes its choice");
        picker.move_cursor(true);
        let second = super::models::format_model(&picker);
        let second_description =
            second.rows.get(second.selected.expect("cursor")).and_then(|row| row.description.clone());
        assert_ne!(first_description, second_description, "the footer follows the cursor");
    }

    #[test]
    fn the_picker_model_has_no_description_footer_and_its_filter_narrows_rows() {
        use crate::desktop::apps::{AppChoice, AppId};
        let mut picker = crate::shell::picker::Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 1);
        picker.settle(
            1,
            crate::shell::picker::PickerOutcome::Apps(vec![
                AppChoice {
                    id: AppId::new("firefox.desktop"),
                    name: "Firefox".to_owned(),
                    file: std::path::PathBuf::from("/apps/firefox.desktop"),
                    default: true,
                },
                AppChoice {
                    id: AppId::new("files.desktop"),
                    name: "Files".to_owned(),
                    file: std::path::PathBuf::from("/apps/files.desktop"),
                    default: false,
                },
            ]),
        );
        let model = super::models::picker_model(&picker);
        assert!(model.rows.iter().all(|row| row.description.is_none()), "Open With keeps its height");
        picker.set_filter("fire".to_owned());
        let filtered = super::models::picker_model(&picker);
        assert_eq!(filtered.rows.len(), 1);
        assert_eq!(filtered.rows[0].label, "Firefox");
    }

    #[test]
    fn a_long_confirm_body_wraps_at_full_color() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let body = "a long confirm body that keeps going and going so it cannot fit on one line at all";
        let app = TestApp::new(60, 20);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::confirm("Delete", body, "Delete");
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (60, 20),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let rows = super::body_rows(&dialog);
        assert_eq!(rows.len(), 1, "a confirm body is exactly one description row");
        assert_eq!(rows[0].role, super::RowRole::Normal, "the description keeps the body color");
        let frame = app.render();
        let text = frame.text();
        for word in body.split_whitespace() {
            assert!(text.contains(word), "{word} is truncated: {text}");
        }
        assert!(!text.contains("can't be undone"), "a confirm carries no warning row: {text}");
        let line_index = text.lines().position(|line| line.contains("cannot")).expect("the wrapped description");
        let line = text.lines().nth(line_index).expect("cannot");
        let column = line[..line.find("cannot").expect("cannot")].chars().count();
        let cell =
            frame.cell(u32::try_from(column).expect("column"), u32::try_from(line_index).expect("row")).expect("cell");
        assert_eq!(
            cell.fg,
            crate::shell::theme_adapter::to_open_color(resolved.text_base),
            "the description paints at full body color"
        );
    }

    #[test]
    fn the_dialog_gate_resolves_a_remapped_navigation_stroke() {
        use crate::keys::action::Action;
        let gate = DialogGate::new();
        gate.set_nav(vec![("ctrl+n".to_owned(), Action::MoveDown)]);
        assert_eq!(gate.action("ctrl+n"), Some(Action::MoveDown));
        assert_eq!(gate.action("down"), None, "only the live table answers");
    }

    #[test]
    fn every_dialog_kind_paints_inside_its_panel_at_40x12() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(40, 12);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let path = std::path::PathBuf::from("/tmp/a.txt");
        let dialogs = vec![
            Dialog::confirm("Delete", "Permanent?", "Delete"),
            Dialog::conflict("a.txt", true),
            Dialog::bulk(vec![path.clone()]),
            Dialog::command(crate::shell::command_editor::CommandEditor::new()),
            Dialog::with_picker(crate::shell::picker::Picker::new(path.clone(), 1)),
            Dialog::with_properties(crate::shell::properties::Properties::single(path.clone(), 1, false, false)),
            Dialog::archive_format(vec![path], crate::fs::archive::write::CompressChoice::default_choice()),
        ];
        for dialog in dialogs {
            view.sync(
                &app,
                &dialog,
                &resolved,
                &proxy,
                (40, 12),
                &mut icons,
                IconSettings::default(),
                crate::config::SizeUnits::Compact,
                &gate,
            );
            let frame = app.render();
            let (left, top, width, height) = view.panel_rect;
            for (index, cell) in frame.cells.iter().enumerate() {
                if cell.symbol.trim().is_empty() {
                    continue;
                }
                let width_u32 = frame.width;
                let x = u32::try_from(index).unwrap_or(0) % width_u32;
                let y = u32::try_from(index).unwrap_or(0) / width_u32;
                assert!(
                    x >= u32::from(left)
                        && x < u32::from(left) + u32::from(width)
                        && y >= u32::from(top)
                        && y < u32::from(top) + u32::from(height),
                    "{} at ({x},{y}) is outside the panel ({left},{top},{width},{height}) for {dialog:?}",
                    cell.symbol
                );
            }
        }
    }

    #[test]
    fn the_picker_hint_is_muted_in_both_selected_and_resting_rows() {
        use crate::desktop::apps::{AppChoice, AppId};
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut picker = crate::shell::picker::Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 1);
        picker.settle(
            1,
            crate::shell::picker::PickerOutcome::Apps(vec![
                AppChoice {
                    id: AppId::new("firefox.desktop"),
                    name: "Firefox".to_owned(),
                    file: std::path::PathBuf::from("/apps/firefox.desktop"),
                    default: true,
                },
                AppChoice {
                    id: AppId::new("files.desktop"),
                    name: "Files".to_owned(),
                    file: std::path::PathBuf::from("/apps/files.desktop"),
                    default: false,
                },
            ]),
        );
        let dialog = Dialog::with_picker(picker);
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let frame = app.render();
        let text = frame.text();
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        for hint in ["firefox", "files"] {
            let line_index = text.lines().position(|line| line.contains(hint)).expect(hint);
            let line = text.lines().nth(line_index).expect(hint);
            let column = line[..line.find(hint).expect(hint)].chars().count();
            let cell = frame
                .cell(u32::try_from(column).expect("column"), u32::try_from(line_index).expect("row"))
                .expect("cell");
            assert_eq!(cell.fg, muted, "the {hint} hint is muted");
        }
    }

    #[test]
    fn the_focused_command_field_uses_the_selected_surface() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut dialog = Dialog::command(crate::shell::command_editor::CommandEditor::new());
        dialog.editor_mut().expect("editor").focus = EditorField::Timeout;
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let frame = app.render();
        let text = frame.text();
        let cell_at = |line_index: usize, needle: &str| {
            let line = text.lines().nth(line_index).expect(needle);
            let column = line[..line.find(needle).expect(needle)].chars().count();
            frame
                .cell(u32::try_from(column).expect("column"), u32::try_from(line_index).expect("row"))
                .expect("cell")
                .clone()
        };
        let timeout_line = text
            .lines()
            .position(|line| line.contains("60000 ms"))
            .unwrap_or_else(|| panic!("the timeout row:\n{text}"));
        let focused = cell_at(timeout_line, "60000 ms");
        let base = crate::shell::theme_adapter::to_open_color(resolved.text_base);
        let muted = crate::shell::theme_adapter::to_open_color(resolved.text_muted);
        let selected = crate::shell::theme_adapter::to_open_color(resolved.surface_selected);
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        assert_eq!(focused.bg, selected);
        assert_eq!(focused.fg, base);
        let focused_label = cell_at(timeout_line, "Timeout");
        assert_eq!(focused_label.bg, selected, "the field label follows the value");
        assert_eq!(focused_label.fg, base);

        let shell_line = text.lines().position(|line| line.contains("Shell")).expect("the shell row");
        let resting = cell_at(shell_line, "Off");
        assert_eq!(resting.bg, surface);
        assert_eq!(resting.fg, muted);
        let resting_label = cell_at(shell_line, "Shell");
        assert_eq!(resting_label.bg, surface, "a resting label stays on the panel surface");
        assert_eq!(resting_label.fg, muted);
    }

    #[test]
    fn a_non_text_editor_field_releases_the_text_input() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut dialog = Dialog::command(crate::shell::command_editor::CommandEditor::new());
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        assert!(view.editor.label_focused(), "the first field is the Label input");
        dialog.editor_mut().expect("editor").focus = EditorField::Shell;
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        assert!(!view.editor.label_focused(), "a non-text field hands the keyboard to the panel");
    }

    #[test]
    fn the_command_editor_mounts_surface_check_icons() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let dialog = Dialog::command(crate::shell::command_editor::CommandEditor::new());
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let checks = view.editor.surface_checks();
        assert_eq!(checks.len(), 4, "every surface has a checkbox");
        for (field, role, slot, presentation) in checks {
            assert_eq!(role, crate::icons::catalog::CHECK_ROLE, "{field:?}");
            assert_eq!((slot.width(), slot.height()), (2, 1), "{field:?} uses a 2x1 slot");
            assert!(
                !matches!(presentation, crate::icons::view::IconSlotPresentation::Empty),
                "{field:?} mounts the catalog glyph: {presentation:?}"
            );
        }
    }

    #[test]
    fn the_editor_height_counts_only_visible_rows() {
        let editor = crate::shell::command_editor::CommandEditor::new();
        let base = super::CommandEditorView::rows(&editor);
        let mut with_error = editor.clone();
        with_error.error = Some("bad".to_owned());
        assert_eq!(super::CommandEditorView::rows(&with_error), base + 1);
        let mut with_both = with_error;
        with_both.test = Some("ok".to_owned());
        assert_eq!(super::CommandEditorView::rows(&with_both), base + 2);
    }

    #[test]
    fn many_paints_register_one_close_click() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let dialog = Dialog::confirm("Confirm", "Body", "Confirm");
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let count = Rc::new(Cell::new(0_usize));
        let counter = Rc::clone(&count);
        app.on_message(move |_, event: &RuntimeEvent| {
            if matches!(event, RuntimeEvent::State(crate::shell::state::ShellEvent::CloseDialog)) {
                counter.set(counter.get().saturating_add(1));
            }
        });
        let settings = IconSettings::default();
        for _ in 0..50 {
            view.sync(
                &app,
                &dialog,
                &resolved,
                &proxy,
                (100, 30),
                &mut icons,
                settings,
                crate::config::SizeUnits::Compact,
                &gate,
            );
        }
        let frame = app.render();
        let header = frame
            .text()
            .lines()
            .position(|line| line.contains("Confirm"))
            .and_then(|line| u16::try_from(line).ok())
            .expect("the title row");
        let left = (100 - super::WIDTH) / 2;
        app.click(left.saturating_add(60), header);
        app.advance(std::time::Duration::from_millis(40));
        assert_eq!(count.get(), 1, "one close event per click");
    }

    #[test]
    fn the_palette_model_carries_label_hint_and_command_help() {
        let palette = crate::shell::palette::Palette::new(&crate::keys::presets::BindingTable::defaults());
        let model = super::models::palette_model(&palette);
        assert_eq!(model.rows.len(), palette.visible_len());
        let first = model.rows.first().expect("a palette row");
        assert_eq!(first.label, "Quit", "the first action paints its label");
        assert!(!first.hint.is_empty(), "a bound action paints its shortcut");
        let description = first.description.as_deref().expect("a palette description");
        assert!(description.starts_with("app.quit · "), "the description names the command: {description}");
        assert_eq!(model.status, super::ChoiceStatus::Message(String::new()), "matches paint no status");
        assert_eq!(model.selected, Some(0), "the palette opens on the first row");
    }

    #[test]
    fn the_password_prompt_paints_bullets_and_not_the_password() {
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut prompt = crate::shell::dialog::PasswordPrompt::challenge(
            "Copy 2 items",
            1,
            Some("Authentication failed".to_owned()),
        );
        prompt.set_draft("secret".to_owned());
        let dialog = Dialog::password(prompt);
        view.sync(
            &app,
            &dialog,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        let text = app.render().text();
        assert!(text.contains("Copy 2 items"), "{text}");
        assert!(text.contains("••••••"), "the password is masked with bullets:\n{text}");
        assert!(!text.contains("secret"), "the password text is masked:\n{text}");
        assert!(text.contains("Authentication failed"), "{text}");
        assert!(text.contains("Attempt 2 of 3"), "{text}");
        assert!(text.contains("Cancel") && text.contains("Authenticate"), "{text}");
        assert!(gate.text(), "the password Input owns printable keys");
        assert!(view.password.input_focused(), "the password Input owns the keyboard");
    }

    #[test]
    fn the_palette_status_is_no_matches_only_at_zero() {
        let mut palette = crate::shell::palette::Palette::new(&crate::keys::presets::BindingTable::defaults());
        palette.set_filter("zzzz-no-such-command".to_owned());
        let model = super::models::palette_model(&palette);
        assert_eq!(model.rows.len(), 0);
        assert_eq!(model.status, super::ChoiceStatus::Message("No matches".to_owned()));
    }

    #[test]
    fn an_old_picker_filter_does_not_leak_into_a_new_palette() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();

        let mut picker =
            Dialog::archive_format(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        picker.choice_filter("zip".to_owned());
        view.sync(
            &app,
            &picker,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        assert_eq!(view.choice.filter_value(), "zip", "the picker filter reaches the shared field");

        view.hide();
        let palette =
            Dialog::with_palette(crate::shell::palette::Palette::new(&crate::keys::presets::BindingTable::defaults()));
        view.sync(
            &app,
            &palette,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        assert_eq!(view.choice.filter_value(), "", "the new palette starts from an empty filter");
    }

    #[test]
    fn a_reset_clears_the_focused_filter() {
        let app = TestApp::new(100, 30);
        let proxy = app.proxy();
        let mut view = DialogView::new(&app, &proxy, &Theme::dark());
        let resolved = *crate::theme::resolve(
            &crate::theme::ThemeSettings::default(),
            &crate::theme::TerminalThemeInput::default(),
        )
        .expect("theme")
        .theme();
        let mut icons = IconRuntime::new();
        let gate = DialogGate::new();
        let mut picker =
            Dialog::archive_format(Vec::new(), crate::fs::archive::write::CompressChoice::default_choice());
        picker.choice_filter("zip".to_owned());
        view.sync(
            &app,
            &picker,
            &resolved,
            &proxy,
            (100, 30),
            &mut icons,
            IconSettings::default(),
            crate::config::SizeUnits::Compact,
            &gate,
        );
        assert!(view.choice.filter_focused(), "the shared field owns typing");
        assert_eq!(view.choice.filter_value(), "zip");

        view.choice.reset_filter();

        assert_eq!(view.choice.filter_value(), "", "a reset clears even a focused field");
    }
    #[test]
    fn the_picker_model_marks_the_default_handler() {
        use crate::desktop::apps::{AppChoice, AppId};
        use crate::shell::picker::{Picker, PickerOutcome};
        let mut picker = Picker::new(std::path::PathBuf::from("/tmp/a.txt"), 1);
        picker.settle(
            1,
            PickerOutcome::Apps(vec![AppChoice {
                id: AppId::new("firefox.desktop"),
                name: "Firefox".to_owned(),
                file: std::path::PathBuf::from("/apps/firefox.desktop"),
                default: true,
            }]),
        );
        let model = super::models::picker_model(&picker);
        assert!(model.rows[0].hint.contains("default"), "the default handler is marked: {:?}", model.rows[0]);
        picker.set_filter("no-match".to_owned());
        let filtered = super::models::picker_model(&picker);
        assert_eq!(filtered.rows.len(), 0);
        assert_eq!(filtered.selected, None);
        assert_eq!(filtered.status, super::ChoiceStatus::Message("No matches".to_owned()));
    }
}
