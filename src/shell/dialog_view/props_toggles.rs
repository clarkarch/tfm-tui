//! The Properties header toggles: star, bookmark, and execute.
//!
//! Three raster icons sit beside the dialog title. Each is clickable and maps
//! to its live action index, so the shared dialog activation path runs it. The
//! icon tint carries the state; there are no text labels.

use crate::icons::IconSettings;
use crate::icons::catalog::{CHECK_ROLE, STAR_ROLE};
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::shell::option::{self, OptionState};
use crate::shell::properties::{PropAction, Properties};
use crate::shell::runtime::RuntimeEvent;
use crate::shell::theme_adapter;
use crate::theme::ResolvedTheme;
use opentui::prelude::{App, AppProxy, Color as OpenColor, Container, Justify, MousePointer, View, Widget};
use std::cell::Cell;
use std::rc::Rc;

/// The two-cell icon slot.
const SLOT: IconSlotSize = IconSlotSize::new(2, 1);
/// The bookmark role, which the catalog carries as a plain id.
const BOOKMARK_ROLE: &str = "bookmark";

/// One toggle: its icon, its action index, and its click target.
struct Toggle {
    wanted: PropAction,
    root: View,
    icon: IconView,
    index: Rc<Cell<Option<usize>>>,
}

/// The mounted toggle strip.
pub(crate) struct PropsToggles {
    root: View,
    toggles: [Toggle; 3],
}

impl PropsToggles {
    /// Builds the strip and its click handlers.
    pub(crate) fn new(app: &App, proxy: &AppProxy) -> Self {
        let root = View::new(app).row().height(SLOT.height()).gap(1).justify(Justify::Center).visible(false);
        // Bookmark leads the strip, then star, then the execute checkbox.
        let toggles = [PropAction::Bookmark, PropAction::Star, PropAction::Execute].map(|wanted| {
            let mut icon = IconView::new(app, SLOT.width(), SLOT.height());
            icon.exempt_from_dim();
            let index = Rc::new(Cell::new(None));
            let cell = Rc::clone(&index);
            let click_proxy = proxy.clone();
            let target = View::new(app)
                .row()
                .width(SLOT.width())
                .height(SLOT.height())
                .justify(Justify::Center)
                .mouse_pointer(MousePointer::POINTER)
                .child(icon.slot());
            target.on_click(move |cx, _| {
                cx.stop_propagation();
                if let Some(index) = cell.get() {
                    let _ = click_proxy.send(RuntimeEvent::DialogActivate(index));
                }
            });
            root.add(&target);
            Toggle { wanted, root: target, icon, index }
        });
        Self { root, toggles }
    }

    /// The strip root, mounted in the dialog header.
    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    /// Hides the strip for dialogs that are not Properties.
    pub(crate) fn hide(&self) {
        self.root.visible(false);
    }

    /// Paints each toggle that exists for this target.
    pub(crate) fn sync(
        &mut self,
        properties: &Properties,
        resolved: &ResolvedTheme,
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
        surface: OpenColor,
    ) {
        let actions = properties.actions();
        let mode = properties.mode();
        let mut any = false;
        for toggle in &mut self.toggles {
            let index = actions.iter().position(|action| *action == toggle.wanted);
            toggle.index.set(index);
            toggle.root.visible(index.is_some());
            let Some(index) = index else {
                continue;
            };
            any = true;
            let (role, on) = match toggle.wanted {
                PropAction::Star => (STAR_ROLE, properties.starred()),
                PropAction::Bookmark => (BOOKMARK_ROLE, properties.bookmarked()),
                PropAction::Execute => (CHECK_ROLE, mode.is_some_and(|mode| mode & 0o111 != 0)),
                PropAction::Class(_) => continue,
            };
            let focused = properties.selected() == index;
            let paint =
                option::paint(if focused { OptionState::Selected } else { OptionState::Resting }, resolved, surface);
            toggle.root.bg(paint.background);
            let tint = if on {
                resolved.accent
            } else if focused {
                theme_adapter::from_open_color(paint.foreground)
            } else {
                resolved.text_muted
            };
            let _ = icons.present_semantic(
                &mut toggle.icon,
                IconSemanticRequest::new(
                    role,
                    SLOT,
                    icon_settings,
                    tint,
                    theme_adapter::from_open_color(paint.background),
                    true,
                ),
            );
        }
        self.root.visible(any);
    }
}

#[cfg(test)]
mod tests {
    use super::PropsToggles;
    use crate::icons::IconSettings;
    use crate::icons::runtime::IconRuntime;
    use crate::shell::properties::{Facts, Properties, PropsOutcome};
    use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeSettings};
    use opentui::prelude::Container;
    use opentui::testing::TestApp;
    use opentui::widget::Widget;

    fn resolved() -> ResolvedTheme {
        *crate::theme::resolve(&ThemeSettings::default(), &TerminalThemeInput::default()).expect("theme").theme()
    }

    #[test]
    fn the_selected_header_toggle_paints_the_focus_background() {
        let app = TestApp::new(100, 24);
        let proxy = app.proxy();
        let mut toggles = PropsToggles::new(&app, &proxy);
        app.root().add(toggles.root());
        let resolved = resolved();
        let mut properties = Properties::single(std::path::PathBuf::from("/tmp/a"), 1, false, false);
        properties.settle(
            1,
            PropsOutcome::Facts(
                Facts {
                    size: 1,
                    modified: None,
                    accessed: None,
                    uid: 1,
                    gid: 1,
                    is_dir: true,
                    is_symlink: false,
                    executable: false,
                    runnable: false,
                },
                0o755,
            ),
        );
        properties.focus(0);
        let surface = crate::shell::theme_adapter::to_open_color(resolved.surface_raised);
        let mut icons = IconRuntime::new();
        toggles.sync(&properties, &resolved, &mut icons, IconSettings::default(), surface);
        let frame = app.render();
        let rect = toggles.toggles.first().expect("bookmark toggle").root.rect();
        let cell = frame
            .cell(
                u32::from(crate::shell::layout::screen_cell(rect.screen_x)),
                u32::from(crate::shell::layout::screen_cell(rect.screen_y)),
            )
            .expect("toggle cell");
        assert_eq!(cell.bg, crate::shell::theme_adapter::to_open_color(resolved.surface_selected));
    }
}
