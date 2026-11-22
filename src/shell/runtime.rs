//! The `OpenTUI` runtime that owns and updates the app shell.

use super::grid::GridView;
use super::layout::{ShellLayout, ShellViewport};
use super::list::{ListView, human_bytes};
use super::menu_view::{MENU_ICON_SLOT, MenuInputAdapter, MenuPanelKind, MenuView, SETTINGS_FOOTER_ICON_SLOT};
use super::sidebar::{SidebarPaint, SidebarView};
use super::state::{
    CloseButtonState, FocusTarget, MenuDirection, MenuOpenSource, MenuView as MenuState, RootMenuItem, SettingsPane,
    ShellEffect, ShellEvent, ShellNotice, ShellNoticeKind, ShellState, ToolbarMode, WorkspaceRegion,
};
use super::theme_adapter;
use super::top_bar::{NavButton, ToolbarInputAdapter, TopBarClick, TopBarHover, TopBarModel, TopBarPaint, TopBarView};
use super::view::{ShellFocusAdapter, ShellView};
use crate::browser::geometry::{GridGeometry, tile_metrics};
use crate::browser::history::{History, HistoryEffect, HistoryEvent};
use crate::browser::{Browser, Effect as BrowserEffect, Event as BrowserEvent, FocusMove, Phase, SortMode, ViewMode};
use crate::config::browser::BrowserSettings;
use crate::config::settings::{SettingDirection, SettingsRowId};
use crate::config::writer::{ConfigChange, ConfigWriter};
use crate::config::{ConfigLocation, TransparentBg, UiStyle};
use crate::fs::listing::read_directory;
use crate::fs::location::{Location, resolve_target};
use crate::fs::path_display;
use crate::fs::virtual_places::{read_recent, read_starred};
use crate::icons::IconSettings;
use crate::icons::catalog::{CLOSE_ROLE, INFORMATION_ROLE};
use crate::icons::runtime::{GraphicsSupport, IconRuntime, IconSemanticRequest, graphics_support_for_session};
use crate::icons::state::ColorChange;
use crate::keys::action::Action;
use crate::keys::capture::{CaptureEvent, CaptureState};
use crate::keys::config::KeyConfig;
use crate::keys::runtime_bindings::KeyBindings;
use crate::launch::Target;
use crate::places::{self, DeviceProbe, PlaceKey, PlacesEnvironment, PlacesState};
use crate::theme::{
    Color, ResolvedMode, ResolvedTheme, TerminalThemeInput, ThemeController, ThemeEffect, ThemeEvent, ThemeSettings,
};
use opentui::app::ProxyError;
use opentui::keymap::Keymap;
use opentui::prelude::{App, AppProxy, Cx, Modifiers, MouseButton, MouseEventKind, ThemeMode as OpenThemeMode};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

/// A menu key handled by the floating menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Tab,
    BackTab,
}

/// The capture mode projected for the key-capture closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureMode {
    Off,
    Capturing,
    Conflict,
}

/// Framework-boundary gate so the key closure knows a capture is active.
#[derive(Debug, Clone)]
struct CaptureGate(Rc<Cell<CaptureMode>>);

impl CaptureGate {
    fn new() -> Self {
        Self(Rc::new(Cell::new(CaptureMode::Off)))
    }

    fn mode(&self) -> CaptureMode {
        self.0.get()
    }

    fn set(&self, mode: CaptureMode) {
        self.0.set(mode);
    }

    fn sync(&self, capture: &CaptureState) {
        self.set(match capture {
            CaptureState::Idle => CaptureMode::Off,
            CaptureState::Capturing { .. } => CaptureMode::Capturing,
            CaptureState::Conflict { .. } => CaptureMode::Conflict,
        });
    }
}

/// One directional movement key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveDirection {
    Up,
    Down,
    Left,
    Right,
}

/// The double-click detector state. Only plain clicks arm or compare it.
#[derive(Debug)]
enum ClickState {
    /// No plain click is waiting for a follow-up.
    None,
    /// A plain click waits for a second click on the same entry.
    Armed {
        /// The clicked path.
        path: PathBuf,
        /// When the click landed.
        at: Instant,
    },
}

/// A message sent to the shell runtime.
#[derive(Debug, Clone)]
pub(crate) enum RuntimeEvent {
    /// A pure shell state event.
    State(ShellEvent),
    /// A resolved core action.
    Action(Action),
    /// Persist one keybinding change.
    KeyChange(ConfigChange),
    /// One pressed key while a binding capture is active.
    CapturePress(String),
    /// Resolve or cancel an active binding capture.
    Capture(CaptureEvent),
    /// A file tile or row was clicked.
    FileClick {
        /// The index of the entry in the visible listing.
        index: usize,
        /// The modifiers held during the click.
        modifiers: Modifiers,
    },
    /// The pointer entered or left a file tile or row.
    FileHover(Option<usize>),
    /// The empty file-area background was clicked.
    FileEmptyClick,
    /// A sidebar place row was clicked.
    PlaceClick {
        /// The index of the place in the flattened place list.
        index: usize,
    },
    /// The pointer entered or left a sidebar place.
    PlaceHover(Option<PlaceKey>),
    /// One device probe settled.
    DevicesProbed {
        /// The generation of the probe that settled.
        generation: u64,
        /// The probe outcome.
        outcome: DeviceProbe,
    },
    /// A theme state event.
    Theme(ThemeEvent),
    /// Open the floating menu with the current theme settings.
    OpenMenu(MenuOpenSource),
    /// Route one key through the floating menu.
    MenuKey(MenuKey),
    /// The terminal changed its cell-grid size.
    TerminalResized {
        /// The new width in cells.
        width: u16,
        /// The new height in cells.
        height: u16,
    },
    /// The terminal reported its physical pixel size.
    PixelResolution {
        /// The terminal width in pixels.
        width: u32,
        /// The terminal height in pixels.
        height: u32,
    },
    /// A top-bar control was clicked.
    TopBarClick(TopBarClick),
    /// The pointer entered or left a top-bar control.
    TopBarHover {
        /// The hovered control.
        target: TopBarHover,
        /// Whether the pointer is over it.
        hovered: bool,
    },
    /// The path editor submitted a draft for validation.
    PathSubmit(String),
}

/// A handle for changing the running shell from outside its event loop.
#[derive(Clone, Debug)]
pub struct ShellHandle {
    proxy: AppProxy,
    startup_warnings: Vec<String>,
}

impl ShellHandle {
    /// The complete warning list captured at startup.
    #[must_use]
    pub fn startup_warnings(&self) -> &[String] {
        &self.startup_warnings
    }

    /// Apply validated theme settings to the mounted shell.
    ///
    /// The change is queued on the app's event loop, so existing widgets are
    /// recolored without restarting tfm.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_theme(&self, settings: &ThemeSettings) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::Theme(ThemeEvent::SettingsChanged(settings.clone())))
    }

    /// Show a non-blocking startup notice.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_notice(&self, message: impl Into<String>) -> Result<(), ProxyError> {
        let notice = ShellNotice { message: message.into(), kind: ShellNoticeKind::Startup };
        self.proxy.send(RuntimeEvent::State(ShellEvent::NoticeChanged(Some(notice))))
    }

    /// Clear the startup notice.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn clear_notice(&self) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::State(ShellEvent::NoticeChanged(None)))
    }

    /// Rebind one action and save the change atomically.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_binding(&self, action: Action, shortcuts: Vec<String>) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::KeyChange(ConfigChange::Binding { action, shortcuts }))
    }

    /// Record a terminal palette observation, as an OSC reply would.
    ///
    /// Tests use this because a headless app has no terminal to answer
    /// palette queries. The observation is queued on the app's event loop.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn observe_terminal_palette(&self, terminal: TerminalThemeInput) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)))
    }
}

/// Where the root crumb's label comes from.
///
/// Production reads the machine's hostname. An injected label keeps tests
/// deterministic, so they never render the machine's real name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RootLabel {
    /// Read the machine's hostname, falling back to `Root`.
    Machine,
    /// A fixed injected label; an empty label falls back to `Root`.
    Fixed(String),
}

/// The machine's hostname, when one can be read.
///
/// The hostname file is the one source that works without extra crates. An
/// unreadable or empty file leaves the root crumb on its `Root` fallback.
fn machine_name() -> Option<String> {
    let contents = std::fs::read_to_string("/etc/hostname").ok()?;
    hostname_from(&contents)
}

/// The trimmed hostname in raw file contents, when it is usable.
fn hostname_from(contents: &str) -> Option<String> {
    let name = contents.trim();
    if name.is_empty() { None } else { Some(name.to_owned()) }
}

/// Resolve the root crumb's label source into a display label.
///
/// The machine source reads the hostname; an injected label is used as it
/// stands, so a test never renders the machine's real name.
fn resolve_root_label(source: RootLabel) -> Option<String> {
    match source {
        RootLabel::Machine => machine_name(),
        RootLabel::Fixed(label) => Some(label),
    }
}

/// Build the icon runtime with the app's live capabilities and metrics.
fn build_icon_runtime(app: &App, ui: crate::config::UiSettings) -> IconRuntime {
    let mut icon_runtime = IconRuntime::new();
    icon_runtime.set_graphics_support(graphics_support_from_app(app));
    icon_runtime.set_transparent_bg(ui.transparent_bg());
    let pixel_resolution = app.pixel_resolution().map(|resolution| (resolution.width, resolution.height));
    icon_runtime.set_terminal_metrics(app.size().0, app.size().1, pixel_resolution);
    icon_runtime
}

struct ShellStartup<'a> {
    settings: &'a ThemeSettings,
    ui: crate::config::UiSettings,
    sidebar: crate::config::SidebarSettings,
    icons: IconSettings,
    browser: BrowserSettings,
    behavior: crate::config::BehaviorSettings,
    preview: crate::config::PreviewSettings,
    keys: KeyConfig,
    startup_notice: Option<&'a str>,
    config_location: Option<ConfigLocation>,
    places: Option<PlacesEnvironment>,
    /// The source of the root crumb's label.
    root_label: RootLabel,
    /// Whether the device probe runs. Injected test environments stay
    /// deterministic and skip it.
    devices_probe: bool,
}

/// The state and mounted widgets owned by one shell runtime.
struct ShellRuntime {
    state: ShellState,
    view: ShellView,
    menu: MenuView,
    theme: ThemeController,
    published_theme: ResolvedTheme,
    icon_runtime: IconRuntime,
    writer: Option<ConfigWriter>,
    browser: Browser,
    places: PlacesState,
    places_environment: Option<PlacesEnvironment>,
    /// The resolved root crumb label, when one is available.
    root_label: Option<String>,
    devices_probe: bool,
    device_generation: u64,
    grid: GridView,
    list: ListView,
    sidebar: SidebarView,
    keybindings: KeyBindings,
    click_state: ClickState,
    capture_gate: CaptureGate,
    hovered: Option<usize>,
    history: History,
    top_bar: TopBarView,
}

impl ShellRuntime {
    fn new(app: &App, target: &Target, proxy: &AppProxy, startup: ShellStartup<'_>) -> Self {
        let ShellStartup {
            settings,
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            keys,
            startup_notice,
            config_location,
            places,
            root_label,
            devices_probe,
        } = startup;
        let state = ShellState::new_with_settings(
            ShellViewport { width: app.size().0, height: app.size().1 },
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            keys.clone(),
        );
        let palette = app.palette();
        let terminal = theme_adapter::terminal_input(palette.as_ref(), app.theme_mode());
        let theme = ThemeController::new(settings, terminal);
        let resolution = theme.theme();
        let resolved = *resolution.theme();
        let open_theme = theme_adapter::to_opentui(&resolved, state.transparent_bg());
        app.set_theme(open_theme);

        let mut view = ShellView::new(app, target, proxy, ui.style(), ui.transparent_bg());
        view.apply_theme(open_theme);
        view.apply_layout(ShellLayout::calculate(
            state.viewport(),
            state.sidebar_width(),
            state.preview_open(),
            state.preview_width(),
        ));
        view.set_terminal_visible(state.terminal_open());
        view.set_notice(state.notice());
        view.set_focus(state.focus_target());

        let mut menu = MenuView::new(app, proxy, &open_theme, state.viewport(), ui.style());
        menu.apply_theme(open_theme);
        menu.set_visible(false);

        let icon_runtime = build_icon_runtime(app, ui);

        let grid = GridView::new(app, proxy);
        let list = ListView::new(app, proxy);
        view.mount_file_area(grid.widget(), list.widget());
        let sidebar_view = SidebarView::new(app, proxy);
        view.mount_sidebar(sidebar_view.widget());
        let top_bar = TopBarView::new(app, proxy, &open_theme);
        view.mount_top_bar(top_bar.widget());
        let (browser_state, effect) = Browser::start_with_selection(
            Location::Directory(target.directory.clone()),
            browser.preferences(),
            target.selected.clone(),
        );
        let history = seed_history(target);

        let (places_state, places_environment) = bootstrap_places(places, sidebar.visibility());

        // The root crumb shows the machine's name in production; an injected
        // label keeps the bar deterministic.
        let root_label = resolve_root_label(root_label);

        let writer = config_location.map(ConfigWriter::new);
        let mut runtime = Self {
            state,
            view,
            menu,
            theme,
            published_theme: resolved,
            icon_runtime,
            writer,
            browser: browser_state,
            places: places_state,
            places_environment,
            root_label,
            devices_probe,
            device_generation: 0,
            grid,
            list,
            sidebar: sidebar_view,
            keybindings: KeyBindings::new(proxy, &keys.binding_table()),
            click_state: ClickState::None,
            capture_gate: CaptureGate::new(),
            hovered: None,
            history,
            top_bar,
        };
        runtime.sync_file_area(app);
        runtime.apply_browser_effect(app, effect);
        if runtime.places_environment.is_none() {
            runtime.show_notice(app, "the home directory is not set; places are unavailable".to_owned());
        }
        if let Some(message) = startup_notice {
            let notice = ShellNotice { message: message.to_owned(), kind: ShellNoticeKind::Startup };
            for effect in runtime.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
                runtime.apply_effect(app, effect);
            }
        }
        runtime
    }

    fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::Theme(event) => self.handle_theme(cx, event),
            RuntimeEvent::State(event) => self.apply_state_event(cx, event.clone()),
            RuntimeEvent::Action(action) => self.dispatch_action(cx, *action),
            RuntimeEvent::KeyChange(change) => {
                let effects = self.state.apply_config_change(change.clone());
                self.apply_shell_effects(cx, effects);
            }
            RuntimeEvent::CapturePress(shortcut) => {
                let effects = self.state.capture_press(shortcut.clone());
                self.apply_shell_effects(cx, effects);
            }
            RuntimeEvent::Capture(event) => {
                let effects = self.state.capture_resolve(event.clone());
                self.apply_shell_effects(cx, effects);
            }
            RuntimeEvent::FileClick { index, modifiers } => {
                // Tile and row clicks stop propagation, so the outside-click
                // fallback never sees them; close any open toolbar control here.
                self.apply_state_event(cx, ShellEvent::CloseToolbar);
                self.handle_file_click(cx.app(), *index, *modifiers);
            }
            RuntimeEvent::FileHover(index) => {
                self.hovered = *index;
                self.sync_file_area(cx.app());
            }
            RuntimeEvent::FileEmptyClick => {
                self.apply_browser_event(cx.app(), BrowserEvent::EmptyAreaClick);
            }
            RuntimeEvent::PlaceClick { index } => {
                self.handle_place_click(cx, *index);
            }
            RuntimeEvent::PlaceHover(key) => {
                let effects = self.places.transition(places::Event::Hover(key.clone()));
                self.apply_places_effects(cx.app(), effects);
            }
            RuntimeEvent::DevicesProbed { generation, outcome } => {
                self.apply_device_probe(cx.app(), *generation, outcome.clone());
            }
            RuntimeEvent::OpenMenu(source) => {
                let settings = self.theme.request().settings();
                self.apply_state_event(cx, ShellEvent::OpenMenu { source: *source, settings });
            }
            RuntimeEvent::MenuKey(key) => self.handle_menu_key(cx, *key),
            RuntimeEvent::TerminalResized { width, height } => {
                self.apply_state_event(cx, ShellEvent::ViewportResized { width: *width, height: *height });
                self.icon_runtime.set_terminal_cells(*width, *height);
                self.repaint_icon_surfaces(cx.app());
            }
            RuntimeEvent::PixelResolution { width, height } => {
                let metrics = self.icon_runtime.metrics();
                self.icon_runtime.set_terminal_metrics(metrics.columns(), metrics.rows(), Some((*width, *height)));
                self.repaint_icon_surfaces(cx.app());
            }
            RuntimeEvent::TopBarClick(click) => self.handle_top_bar_click(cx, click.clone()),
            RuntimeEvent::TopBarHover { target, hovered } => self.handle_top_bar_hover(cx.app(), *target, *hovered),
            RuntimeEvent::PathSubmit(text) => self.handle_path_submit(cx, text),
        }
    }

    fn apply_state_event(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        let effects = self.state.transition(event);
        self.apply_shell_effects(cx, effects);
    }

    fn apply_shell_effects(&mut self, cx: &mut Cx<'_>, effects: Vec<ShellEffect>) {
        for effect in effects {
            match effect {
                ShellEffect::Quit => cx.quit(),
                ShellEffect::SettingChanged { settings, change } => {
                    self.apply_setting_change(cx, settings, &change);
                }
                ShellEffect::ResetSettings => self.reset_settings(cx),
                ShellEffect::ConfigChanged(change) => {
                    if matches!(change, ConfigChange::Binding { .. } | ConfigChange::KeymapPreset(_)) {
                        self.reload_bindings(cx.app());
                    }
                    self.save_config(cx, &change);
                }
                other => self.apply_effect(cx.app(), other),
            }
        }
        self.capture_gate.sync(self.state.capture());
    }

    /// Reload the keymap layer and publish the live app-level shortcuts.
    fn reload_bindings(&mut self, app: &App) {
        let table = self.state.key_config().binding_table();
        self.keybindings.reload(&app.proxy(), &table);
        let app_keys = table
            .entries()
            .filter(|(action, _)| action.is_app_level())
            .flat_map(|(action, shortcuts)| {
                shortcuts
                    .iter()
                    .filter_map(move |shortcut| crate::keys::presets::canonical_shortcut(shortcut).map(|s| (s, action)))
            })
            .collect();
        self.menu.set_app_keys(app_keys);
    }

    fn dispatch_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        let app = cx.app();
        let focus = self.state.focus_target();
        // Reloading places works from any workspace region, not just the grid.
        if action == Action::ReloadPlaces {
            if matches!(focus, FocusTarget::Workspace(_)) {
                self.reload_places(app);
            }
            return;
        }
        // History and toolbar actions work from the file region; history also
        // works while a toolbar control owns focus, superseding it.
        match action {
            Action::HistoryBack => {
                if matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar) {
                    self.navigate_history(app, false);
                }
                return;
            }
            Action::HistoryForward => {
                if matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar) {
                    self.navigate_history(app, true);
                }
                return;
            }
            Action::PathEditor => {
                if focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
                    let draft = self.browser.location().label();
                    self.apply_state_event(cx, ShellEvent::OpenPathEditor { draft });
                }
                return;
            }
            Action::Sort => {
                if focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
                    let selected = self.browser.preferences().sort;
                    self.apply_state_event(cx, ShellEvent::OpenSortMenu { selected });
                }
                return;
            }
            _ => {}
        }
        if !action.is_app_level() {
            match focus {
                FocusTarget::Workspace(WorkspaceRegion::Files) => {}
                FocusTarget::Workspace(WorkspaceRegion::Sidebar) => {
                    self.dispatch_sidebar_action(cx, action);
                    return;
                }
                _ => return,
            }
        }
        match action {
            Action::Quit => cx.quit(),
            Action::Menu | Action::Help => {
                let source = if action == Action::Help { MenuOpenSource::Help } else { MenuOpenSource::Escape };
                let settings = self.theme.request().settings();
                self.apply_state_event(cx, ShellEvent::OpenMenu { source, settings });
            }
            Action::ToggleTerminal => self.apply_state_event(cx, ShellEvent::ToggleTerminal),
            Action::TogglePreview => self.apply_state_event(cx, ShellEvent::TogglePreview),
            Action::MoveUp => self.dispatch_move(app, MoveDirection::Up, false),
            Action::MoveDown => self.dispatch_move(app, MoveDirection::Down, false),
            Action::MoveLeft => self.dispatch_move(app, MoveDirection::Left, false),
            Action::MoveRight => self.dispatch_move(app, MoveDirection::Right, false),
            Action::MoveFirst => self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::First)),
            Action::MoveLast => self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::Last)),
            Action::PageUp => {
                let count = self.page_size();
                self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::ByCount { count, backwards: true }));
            }
            Action::PageDown => {
                let count = self.page_size();
                self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::ByCount { count, backwards: false }));
            }
            Action::RangeUp => self.dispatch_move(app, MoveDirection::Up, true),
            Action::RangeDown => self.dispatch_move(app, MoveDirection::Down, true),
            Action::RangeLeft => self.dispatch_move(app, MoveDirection::Left, true),
            Action::RangeRight => self.dispatch_move(app, MoveDirection::Right, true),
            Action::RangeFirst => self.apply_browser_event(app, BrowserEvent::ExtendFocus(FocusMove::First)),
            Action::RangeLast => self.apply_browser_event(app, BrowserEvent::ExtendFocus(FocusMove::Last)),
            Action::Open => self.apply_browser_event(app, BrowserEvent::OpenFocused),
            Action::ToggleSelection => self.apply_browser_event(app, BrowserEvent::ToggleSelection),
            Action::SelectAll => self.apply_browser_event(app, BrowserEvent::SelectAll),
            Action::Parent => self.apply_browser_event(app, BrowserEvent::GoToParent),
            Action::Home => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.show_notice(app, "the home directory is not set".to_owned()),
            },
            Action::ToggleHidden => self.apply_browser_event(app, BrowserEvent::ToggleHiddenFiles),
            Action::SwitchView => self.apply_browser_event(app, BrowserEvent::ToggleView),
            Action::RefreshListing => self.apply_browser_event(app, BrowserEvent::Refresh),
            Action::ZoomIn => self.apply_browser_event(app, BrowserEvent::ZoomIn),
            Action::ZoomOut => self.apply_browser_event(app, BrowserEvent::ZoomOut),
            Action::ReverseSort => self.apply_browser_event(app, BrowserEvent::ReverseSort),
            other => self.show_notice(app, format!("{} is not available yet", other.label())),
        }
    }

    /// Route one action while the sidebar owns focus.
    ///
    /// The shared movement bindings steer the place cursor; left and right
    /// hand focus back to the file area. Selection-only actions are consumed
    /// as no-ops: the sidebar has no selection model.
    fn dispatch_sidebar_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        let app = cx.app();
        let movement = match action {
            Action::MoveUp | Action::RangeUp => Some(places::MoveCursor::Previous),
            Action::MoveDown | Action::RangeDown => Some(places::MoveCursor::Next),
            Action::MoveFirst | Action::RangeFirst => Some(places::MoveCursor::First),
            Action::MoveLast | Action::RangeLast => Some(places::MoveCursor::Last),
            Action::PageUp => Some(places::MoveCursor::Page { count: self.sidebar_page_size(), backwards: true }),
            Action::PageDown => Some(places::MoveCursor::Page { count: self.sidebar_page_size(), backwards: false }),
            _ => None,
        };
        if let Some(movement) = movement {
            let effects = self.places.transition(places::Event::Move(movement));
            self.apply_places_effects(app, effects);
            return;
        }
        match action {
            Action::Open => {
                let effects = self.places.transition(places::Event::Activate);
                self.apply_places_effects(app, effects);
            }
            Action::MoveLeft | Action::MoveRight | Action::RangeLeft | Action::RangeRight => {
                self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
            }
            _ => {}
        }
    }

    /// One page of place rows, from the real sidebar viewport.
    fn sidebar_page_size(&self) -> usize {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let (_, height) = layout.sidebar_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        usize::from(height).max(1)
    }

    fn handle_place_click(&mut self, cx: &mut Cx<'_>, index: usize) {
        // Focus first so the cursor handoff runs, then let the click place
        // the cursor exactly where the pointer landed.
        self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        let effects = self.places.transition(places::Event::Click(index));
        self.apply_places_effects(cx.app(), effects);
    }

    /// Reload the place sources and rebuild the sidebar.
    fn reload_places(&mut self, app: &App) {
        let Some(environment) = self.places_environment.clone() else {
            self.show_notice(app, "the home directory is not set; places are unavailable".to_owned());
            return;
        };
        // A reload keeps the last known devices; the probe refreshes them.
        let data = places::load(&environment).with_devices(self.places.data().devices().to_vec());
        let effects =
            self.places.transition(places::Event::Loaded { data, visibility: self.state.sidebar().visibility() });
        self.show_notice(app, "Places reloaded".to_owned());
        // Applied after the reload notice so a cursor repair outranks it.
        self.apply_places_effects(app, effects);
        if self.devices_probe {
            self.probe_devices(&app.proxy());
        }
    }

    /// Start one device probe on a worker thread with a hard deadline.
    ///
    /// The thread is detached: a wedged `lsblk` is killed at the deadline,
    /// a send after the app closed is dropped, and process exit reaps the
    /// thread. A newer probe supersedes an older one by generation.
    fn probe_devices(&mut self, proxy: &AppProxy) {
        self.device_generation = self.device_generation.saturating_add(1);
        let generation = self.device_generation;
        let proxy = proxy.clone();
        let mut command = std::process::Command::new("lsblk");
        command.args(["-P", "-o", "NAME,PATH,RM,TRAN,LABEL,FSTYPE,MOUNTPOINTS,PKNAME"]);
        let _ = std::thread::Builder::new().name("tfm-devices".to_owned()).spawn(move || {
            let outcome = probe_with(command, Duration::from_secs(10));
            let _ = proxy.send(RuntimeEvent::DevicesProbed { generation, outcome });
        });
    }

    /// Apply one settled probe, dropping stale generations and failures.
    fn apply_device_probe(&mut self, app: &App, generation: u64, outcome: DeviceProbe) {
        if generation != self.device_generation {
            return;
        }
        match outcome {
            DeviceProbe::Found(devices) => {
                let effects = self.places.transition(places::Event::DevicesChanged(devices));
                self.apply_places_effects(app, effects);
            }
            // A failed probe keeps the previous list; it never reads as
            // "every drive vanished".
            DeviceProbe::Failed => {}
        }
    }

    fn apply_places_effects(&mut self, app: &App, effects: Vec<places::Effect>) {
        for effect in effects {
            match effect {
                places::Effect::Changed => self.sync_sidebar(app),
                places::Effect::Navigate { target } => match target {
                    places::PlaceTarget::Openable(location) => self.navigate_fresh(app, location, None),
                    places::PlaceTarget::Unmounted { device } => {
                        self.show_notice(app, format!("mounting {device} is not available yet"));
                    }
                },
                places::Effect::CursorRepaired => {
                    if self.state.focus_target() == FocusTarget::Workspace(WorkspaceRegion::Sidebar) {
                        self.show_notice(app, "the selected place is no longer available".to_owned());
                    }
                }
            }
        }
    }

    /// Restore every setting to its default, live and on disk.
    fn reset_settings(&mut self, cx: &mut Cx<'_>) {
        let defaults = ThemeSettings::default();
        // The state already restored the defaults. Bring the mounted style
        // and mode fields along before republishing, or the surfaces keep
        // the old Outline/Force treatment.
        self.view.apply_ui_style(self.state.ui_style());
        self.view.apply_transparent_bg(self.state.transparent_bg());
        self.menu.apply_ui_style(self.state.ui_style());
        self.icon_runtime.set_transparent_bg(self.state.transparent_bg());
        for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(defaults.clone())) {
            if let ThemeEffect::Publish { resolution } = effect {
                self.publish_theme(cx, resolution.theme());
            }
        }
        for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(defaults)) {
            self.apply_effect(cx.app(), effect);
        }
        let preset = crate::keys::presets::KeymapPreset::default();
        self.browser.transition(BrowserEvent::ResetPreferences(preset.default_preferences()));
        self.reload_bindings(cx.app());
        let effects = self.places.transition(places::Event::VisibilityChanged(self.state.sidebar().visibility()));
        self.apply_places_effects(cx.app(), effects);
        let saved = match &self.writer {
            Some(writer) => writer.reset().map_err(|error| error.to_string()),
            None => Err("no config path was selected".to_owned()),
        };
        if let Err(error) = saved {
            self.show_notice(cx.app(), format!("config not saved: {error}"));
        } else {
            self.show_notice(cx.app(), "settings reset to defaults".to_owned());
        }
        self.sync_file_area(cx.app());
        self.sync_menu();
    }

    fn show_notice(&mut self, app: &App, message: String) {
        let notice = ShellNotice { message, kind: ShellNoticeKind::Operation };
        for effect in self.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
            self.apply_effect(app, effect);
        }
    }

    /// One page of entries in the active view, from the real content geometry.
    fn page_size(&self) -> usize {
        let viewport = self.state.viewport();
        let shell_layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let (width, height) =
            shell_layout.file_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        let layout = self.state.browser_layout();
        let page = match self.browser.preferences().view {
            ViewMode::Grid => {
                let metrics = tile_metrics(layout, self.browser.preferences().zoom);
                GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), layout.gap())
                    .page()
            }
            ViewMode::List => usize::from(height / layout.list_row_height().max(1)),
        };
        page.max(1)
    }

    fn apply_browser_event(&mut self, app: &App, event: BrowserEvent) {
        // A changed listing invalidates the hovered index: the same slot can
        // name a different entry under a stationary pointer.
        if matches!(
            event,
            BrowserEvent::Navigate { .. }
                | BrowserEvent::Refresh
                | BrowserEvent::ToggleHiddenFiles
                | BrowserEvent::ZoomIn
                | BrowserEvent::ZoomOut
                | BrowserEvent::SetSort(_)
                | BrowserEvent::ReverseSort
                | BrowserEvent::ResetPreferences(_)
                | BrowserEvent::ListingLoaded { .. }
                | BrowserEvent::ListingFailed { .. }
        ) {
            self.hovered = None;
        }
        let effect = self.browser.transition(event);
        self.sync_file_area(app);
        self.apply_browser_effect(app, effect);
    }

    /// Read one location: a real directory, or a virtual place store.
    ///
    /// A missing store is an empty listing, not an error. Without a home
    /// environment the virtual stores have nowhere to live and stay empty.
    fn read_location(
        &self,
        location: &Location,
    ) -> Result<Vec<crate::fs::listing::Entry>, crate::fs::listing::ListingError> {
        match location {
            Location::Directory(path) => read_directory(path),
            Location::Recent => {
                Ok(self.places_environment.as_ref().map(|env| read_recent(env.data_home())).unwrap_or_default())
            }
            Location::Starred => {
                Ok(self.places_environment.as_ref().map(|env| read_starred(env.state_home())).unwrap_or_default())
            }
        }
    }

    fn apply_browser_effect(&mut self, app: &App, effect: BrowserEffect) {
        match effect {
            BrowserEffect::Load { location, generation } => {
                let result = self.read_location(&location);
                match result {
                    Ok(entries) => self.apply_browser_event(app, BrowserEvent::ListingLoaded { generation, entries }),
                    Err(error) => self.apply_browser_event(app, BrowserEvent::ListingFailed { generation, error }),
                }
            }
            BrowserEffect::GoHome => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.show_notice(app, "the home directory is not set".to_owned()),
            },
            BrowserEffect::Navigate { location, selected } => self.navigate_fresh(app, location, selected),
            BrowserEffect::OpenFile { path } => match std::process::Command::new("xdg-open")
                .arg(&path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    // The desktop handler is the visible outcome. Reap the
                    // child on a detached thread so it cannot become a zombie.
                    let _ = std::thread::Builder::new().name("tfm-open".to_owned()).spawn(move || {
                        let mut child = child;
                        let _ = child.wait();
                    });
                }
                Err(error) => {
                    self.show_notice(app, format!("could not open {}: {error}", path_display::encode_path(&path)));
                }
            },
            BrowserEffect::CannotOpen { path } => {
                self.show_notice(
                    app,
                    format!("cannot open {}: not a file or directory", path_display::encode_path(&path)),
                );
            }
            BrowserEffect::None => {}
        }
    }

    /// The single entry point for fresh navigation.
    ///
    /// Every navigation source records a history visit through here. An open
    /// toolbar control is superseded without committing, the file views reset
    /// their scroll, and the browser loads the new location.
    fn navigate_fresh(&mut self, app: &App, location: Location, selected: Option<PathBuf>) {
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.history.transition(HistoryEvent::Visit { location: location.clone(), selected: selected.clone() });
        self.grid.reset_scroll();
        self.list.reset_scroll();
        self.click_state = ClickState::None;
        self.apply_browser_event(app, BrowserEvent::Navigate { location, selected });
    }

    /// Replay history without recording a new visit.
    fn navigate_history(&mut self, app: &App, forward: bool) {
        let event = if forward { HistoryEvent::Forward } else { HistoryEvent::Back };
        let HistoryEffect::Navigate { location, selected } = self.history.transition(event) else {
            return;
        };
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.grid.reset_scroll();
        self.list.reset_scroll();
        self.click_state = ClickState::None;
        self.apply_browser_event(app, BrowserEvent::Navigate { location, selected });
    }

    /// Sync the top bar from the live browser, history, and shell state.
    fn sync_top_bar(&mut self, app: &App) {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let resolved = self.published_theme;
        let resting_base = self.resting_icon_base(resolved.surface_base.bumped());
        let location = self.browser.location().clone();
        let home = self.places_environment.as_ref().map(|env| env.home().to_path_buf());
        let toolbar = self.state.toolbar_mode().cloned();
        let model = TopBarModel {
            location: &location,
            home: home.as_deref(),
            root_label: self.root_label.as_deref(),
            history: &self.history,
            sort: self.browser.preferences().sort,
            direction: self.browser.preferences().direction,
            toolbar: toolbar.as_ref(),
            ui_style: self.state.ui_style(),
            transparent_bg: self.state.transparent_bg(),
            viewport,
            layout,
            notice_visible: self.state.notice().is_some(),
        };
        let mut paint = TopBarPaint {
            app,
            icon_runtime: &mut self.icon_runtime,
            icons: self.state.icons(),
            resolved: &resolved,
            resting_base,
        };
        self.top_bar.sync(&model, &mut paint);
    }

    fn handle_top_bar_click(&mut self, cx: &mut Cx<'_>, click: TopBarClick) {
        match click {
            TopBarClick::Back => self.navigate_history(cx.app(), false),
            TopBarClick::Forward => self.navigate_history(cx.app(), true),
            TopBarClick::Sort => self.open_sort_menu(cx),
            TopBarClick::Crumb(target) => self.handle_crumb_click(cx, target),
            TopBarClick::SortRow(mode) => self.activate_sort_row(cx, mode),
        }
    }

    fn handle_top_bar_hover(&mut self, app: &App, target: TopBarHover, hovered: bool) {
        match target {
            TopBarHover::Back => self.top_bar.set_nav_hover(NavButton::Back, hovered),
            TopBarHover::Forward => self.top_bar.set_nav_hover(NavButton::Forward, hovered),
            TopBarHover::Sort => self.top_bar.set_sort_hover(hovered),
            TopBarHover::Crumb { generation, index } => self.top_bar.set_crumb_hover(generation, index, hovered),
            TopBarHover::SortRow(mode) => self.top_bar.set_row_hover(mode, hovered),
        }
        self.sync_top_bar(app);
    }

    /// Open the sort popup, superseding an open path editor first.
    fn open_sort_menu(&mut self, cx: &mut Cx<'_>) {
        if matches!(self.state.toolbar_mode(), Some(ToolbarMode::PathEditor { .. })) {
            self.apply_state_event(cx, ShellEvent::CloseToolbar);
        }
        let selected = self.browser.preferences().sort;
        self.apply_state_event(cx, ShellEvent::OpenSortMenu { selected });
    }

    fn handle_crumb_click(&mut self, cx: &mut Cx<'_>, target: Location) {
        // Focus the file region; this also closes an open path editor.
        self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
        if target == *self.browser.location() {
            // The current crumb is a no-op beyond restoring file focus.
            return;
        }
        self.navigate_fresh(cx.app(), target, None);
    }

    /// Activate one sort row: a different mode sets it, the active mode reverses.
    fn activate_sort_row(&mut self, cx: &mut Cx<'_>, mode: SortMode) {
        let event = if mode == self.browser.preferences().sort {
            BrowserEvent::ReverseSort
        } else {
            BrowserEvent::SetSort(mode)
        };
        self.apply_browser_event(cx.app(), event);
        self.apply_state_event(cx, ShellEvent::CloseToolbar);
    }

    fn handle_path_submit(&mut self, cx: &mut Cx<'_>, text: &str) {
        let home = self.places_environment.as_ref().map(|env| env.home().to_path_buf());
        let current = self.browser.location().clone();
        match resolve_target(text, &current, home.as_deref()) {
            Ok(location) => self.apply_state_event(cx, ShellEvent::CommitPathEditor { location }),
            Err(error) => self.show_notice(cx.app(), error.to_string()),
        }
    }

    fn handle_file_click(&mut self, app: &App, index: usize, modifiers: Modifiers) {
        let Some(path) = self.browser.visible_entries().get(index).map(|entry| entry.path.clone()) else {
            return;
        };
        if modifiers.contains(Modifiers::CTRL) {
            self.click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::ToggleAt { path });
            return;
        }
        if modifiers.contains(Modifiers::SHIFT) || modifiers.contains(Modifiers::ALT) {
            self.click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::RangeTo { path });
            return;
        }
        let now = Instant::now();
        let double_click = matches!(
            &self.click_state,
            ClickState::Armed { path: previous, at }
                if *previous == path && now.duration_since(*at) <= self.double_click_window()
        );
        self.apply_browser_event(app, BrowserEvent::Click { path: path.clone() });
        if double_click {
            self.click_state = ClickState::None;
            self.apply_browser_event(app, BrowserEvent::OpenFocused);
        } else {
            self.click_state = ClickState::Armed { path, at: now };
        }
    }

    /// The configured window in which a second plain click opens the entry.
    fn double_click_window(&self) -> Duration {
        Duration::from_millis(u64::from(self.state.double_click_ms()))
    }

    /// The grid column count from the real content geometry.
    fn grid_columns(&self) -> usize {
        let viewport = self.state.viewport();
        let shell_layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let (width, height) =
            shell_layout.file_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        let layout = self.state.browser_layout();
        let metrics = tile_metrics(layout, self.browser.preferences().zoom);
        usize::from(
            GridGeometry::new(width.saturating_sub(1), height, metrics.width(), metrics.height(), layout.gap())
                .columns(),
        )
        .max(1)
    }

    /// Directional movement: rows in the grid, entries in the list.
    ///
    /// Arrows never change the focused region; Tab owns focus switching.
    fn dispatch_move(&mut self, app: &App, direction: MoveDirection, extend: bool) {
        let (vertical, backwards) = match direction {
            MoveDirection::Up => (true, true),
            MoveDirection::Down => (true, false),
            MoveDirection::Left => (false, true),
            MoveDirection::Right => (false, false),
        };
        let step = match self.browser.preferences().view {
            ViewMode::Grid => {
                if vertical {
                    FocusMove::ByCount { count: self.grid_columns(), backwards }
                } else if backwards {
                    FocusMove::Previous
                } else {
                    FocusMove::Next
                }
            }
            ViewMode::List => {
                if !vertical {
                    return;
                }
                if backwards { FocusMove::Previous } else { FocusMove::Next }
            }
        };
        let event = if extend { BrowserEvent::ExtendFocus(step) } else { BrowserEvent::MoveFocus(step) };
        self.apply_browser_event(app, event);
    }

    /// Sync the active file view, the directory bar, and the status bar.
    fn sync_file_area(&mut self, app: &App) {
        let mode = self.browser.preferences().view;
        self.state.set_file_view(mode);
        match self.browser.phase() {
            Phase::Loading { .. } => self.view.set_file_message(Some("Loading…")),
            Phase::Failed { error } => self.view.set_file_message(Some(&error.to_string())),
            Phase::Ready { .. } => {
                self.view.set_file_message(None);
                self.view.set_active_view(mode);
                let resolved = self.published_theme;
                let icons = self.state.icons();
                let layout = self.state.browser_layout();
                // Solid tiles sit on the nudged canvas; the helper swaps in
                // the terminal backdrop under Force and the raw estimate
                // under Outline.
                let resting_base = self.resting_icon_base(resolved.surface_base.bumped());
                let viewport = self.state.viewport();
                let shell_layout = ShellLayout::calculate(
                    viewport,
                    self.state.sidebar_width(),
                    self.state.preview_open(),
                    self.state.preview_width(),
                );
                let (content_width, content_height) =
                    shell_layout.file_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
                self.grid.set_viewport_height(content_height);
                self.list.set_viewport_height(content_height);
                match mode {
                    ViewMode::Grid => {
                        let mut paint = super::grid::GridPaint {
                            app,
                            icon_runtime: &mut self.icon_runtime,
                            icons,
                            resolved: &resolved,
                            wheel_step: self.state.wheel_step(),
                            resting_base,
                        };
                        self.grid.sync(
                            &self.browser,
                            layout,
                            self.hovered,
                            (content_width, content_height),
                            &mut paint,
                        );
                    }
                    ViewMode::List => {
                        let mut paint = super::list::ListPaint {
                            app,
                            icon_runtime: &mut self.icon_runtime,
                            icons,
                            resolved: &resolved,
                            wheel_step: self.state.wheel_step(),
                            resting_base,
                        };
                        self.list.sync(
                            &self.browser,
                            layout,
                            self.hovered,
                            (content_width, content_height),
                            &mut paint,
                            SystemTime::now(),
                        );
                    }
                }
            }
        }

        self.sync_top_bar(app);

        let selected = self.browser.selection().len();
        let total = self.browser.visible_entries().len();
        let mut label = format!("{selected} selected of {total}");
        if selected > 0 {
            let bytes: u64 = self
                .browser
                .visible_entries()
                .iter()
                .filter(|entry| self.browser.selection().contains(&entry.path))
                .filter_map(|entry| entry.size)
                .sum();
            label.push_str(" (");
            label.push_str(&human_bytes(bytes));
            label.push(')');
        }
        self.view.set_status(label);
        self.sync_sidebar(app);
    }

    /// Sync the sidebar rows, chrome, and cursor scroll with the places state.
    fn sync_sidebar(&mut self, app: &App) {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
        );
        let area = layout.sidebar_content_size(viewport, self.state.terminal_open(), self.state.ui_style());
        self.sidebar.set_viewport_height(area.1);
        let resolved = self.published_theme;
        let selection_base = match self.state.ui_style() {
            UiStyle::Solid => resolved.surface_raised,
            // Outline resting surfaces are transparent; the theme background
            // is the best available backdrop estimate (TD-021).
            UiStyle::Outline => resolved.surface_base,
        };
        let resting_base = self.resting_icon_base(selection_base);
        let mut paint = SidebarPaint {
            app,
            icon_runtime: &mut self.icon_runtime,
            icons: self.state.icons(),
            resolved: &resolved,
            wheel_step: self.state.wheel_step(),
            section_titles: self.state.sidebar().section_titles(),
            title_position: self.state.sidebar().title_position(),
            resting_base,
            selection_base,
            area,
            current_location: self.browser.location(),
        };
        self.sidebar.sync(&self.places, &mut paint);
    }

    /// The surface resting icons flatten onto.
    ///
    /// Force uses the detected terminal background, falling back to the raw
    /// theme estimate until the terminal reports one. Off keeps the style's
    /// surface: the caller passes the Solid base (the nudged canvas for
    /// files, the sidebar chrome for places), and Outline keeps the raw
    /// theme background estimate (TD-021).
    fn resting_icon_base(&self, solid_base: Color) -> Color {
        match self.state.transparent_bg() {
            TransparentBg::Force => self.theme.terminal().background().unwrap_or(self.published_theme.surface_base),
            TransparentBg::Off => match self.state.ui_style() {
                UiStyle::Solid => solid_base,
                UiStyle::Outline => self.published_theme.surface_base,
            },
        }
    }

    /// Re-read the terminal's image capability and feed the icon runtime.
    ///
    /// The startup read happens before terminal setup, so it sees no graphics
    /// flags. The terminal's geometry reports arrive only after setup has
    /// processed its replies, so refreshing on those reports is where the
    /// runtime learns it can keep straight alpha under Force. An unchanged
    /// capability leaves the generation alone.
    fn refresh_graphics_support(&mut self, app: &App) {
        self.icon_runtime.set_graphics_support(graphics_support_from_app(app));
    }

    /// Re-present every icon surface after a metrics, theme, or setting change.
    fn repaint_icon_surfaces(&mut self, app: &App) {
        self.refresh_graphics_support(app);
        self.sync_menu();
        self.sync_file_area(app);
    }

    fn handle_theme(&mut self, cx: &mut Cx<'_>, event: &ThemeEvent) {
        let mut published = false;
        for effect in self.theme.transition_and_resolve(event.clone()) {
            if let ThemeEffect::Publish { resolution } = effect {
                self.publish_theme(cx, resolution.theme());
                published = true;
            }
        }
        // A preset theme does not re-publish on palette changes, but Force
        // flattens resting icons onto the detected terminal background, so
        // the observation alone must repaint the icon surfaces.
        if !published
            && matches!(event, ThemeEvent::TerminalPaletteObserved(_))
            && self.state.transparent_bg() == TransparentBg::Force
        {
            self.repaint_icon_surfaces(cx.app());
        }
        let settings = self.theme.request().settings();
        for effect in self.state.transition(ShellEvent::ThemeSettingsChanged(settings)) {
            self.apply_effect(cx.app(), effect);
        }
    }

    fn apply_setting_change(&mut self, cx: &mut Cx<'_>, settings: ThemeSettings, change: &ConfigChange) {
        match change {
            ConfigChange::ThemeName(_) | ConfigChange::ThemeMode(_) => {
                for effect in self.theme.transition_and_resolve(ThemeEvent::SettingsChanged(settings)) {
                    if let ThemeEffect::Publish { resolution } = effect {
                        self.publish_theme(cx, resolution.theme());
                    }
                }
            }
            ConfigChange::UiStyle(style) => {
                self.view.apply_ui_style(*style);
                self.menu.apply_ui_style(*style);
                // The file-area resting icon backdrop and the file geometry
                // both depend on the style. sync_file_area also resyncs the
                // sidebar, so one call covers every style-dependent surface.
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::TransparentBg(mode) => {
                self.view.apply_transparent_bg(*mode);
                // The mode changes the effective icon transparency, so the
                // runtime advances its generation and every icon re-presents.
                self.icon_runtime.set_transparent_bg(*mode);
                // The canvas base changed, so republish the current theme
                // through the mode-aware adapter. That also repaints every
                // icon surface with the new resting flatten base.
                let resolved = self.published_theme;
                self.publish_theme(cx, &resolved);
            }
            ConfigChange::IconStyle(_) | ConfigChange::ForcedGlyphs(_) => {
                self.icon_runtime.invalidate();
                self.repaint_icon_surfaces(cx.app());
            }
            ConfigChange::BrowserLayout(_) => {
                // The shell state already applied the layout; repaint the
                // file views with the new sizes and the Settings rows.
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarWidth(_) => {
                self.apply_effect(cx.app(), ShellEffect::Layout);
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarSectionTitles(_) | ConfigChange::SidebarTitlePosition(_) => {
                self.sync_sidebar(cx.app());
                self.sync_menu();
            }
            ConfigChange::SidebarShowRecent(_)
            | ConfigChange::SidebarShowStarred(_)
            | ConfigChange::SidebarShowTrash(_)
            | ConfigChange::SidebarShowUserDirs(_)
            | ConfigChange::SidebarShowBookmarks(_)
            | ConfigChange::SidebarShowDevices(_) => {
                let effects =
                    self.places.transition(places::Event::VisibilityChanged(self.state.sidebar().visibility()));
                self.apply_places_effects(cx.app(), effects);
                self.sync_menu();
            }
            ConfigChange::DoubleClickMs(_) => self.sync_menu(),
            ConfigChange::WheelStep(_) | ConfigChange::PreviewWidth(_) | ConfigChange::PreviewEnabled(_) => {
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::KeymapPreset(preset) => {
                self.reload_bindings(cx.app());
                self.browser.transition(BrowserEvent::SetView(preset.browser_view()));
                self.sync_file_area(cx.app());
                self.sync_menu();
            }
            ConfigChange::Binding { .. } => self.reload_bindings(cx.app()),
        }

        self.save_config(cx, change);
    }

    /// Persist one change atomically and report a failed save visibly.
    fn save_config(&mut self, cx: &mut Cx<'_>, change: &ConfigChange) {
        let result = match &self.writer {
            Some(writer) => writer.save(change).map_err(|error| error.to_string()),
            None => Err("no config path was selected".to_owned()),
        };
        let event = match result {
            Ok(()) => ShellEvent::SaveSucceeded,
            Err(error) => ShellEvent::SaveFailed(format!("config not saved: {error}")),
        };
        for effect in self.state.transition(event) {
            match effect {
                ShellEffect::Quit => cx.quit(),
                ShellEffect::SettingChanged { .. } | ShellEffect::ConfigChanged(_) => {}
                other => self.apply_effect(cx.app(), other),
            }
        }
    }

    fn sync_menu(&mut self) {
        let state = self.state.menu_view().cloned();
        let settings = self.state.menu_settings().cloned();
        let context = self.state.settings_context();
        let save_error = self.state.save_error().map(str::to_owned);
        let close_button = self.state.close_button_state();
        self.menu.sync(
            state.as_ref(),
            settings.as_ref(),
            &context,
            save_error.as_deref(),
            close_button,
            self.state.capture(),
        );

        let selected = match state.as_ref() {
            Some(MenuState::Root { selected }) => *selected,
            _ => None,
        };
        let close_tint = match close_button {
            CloseButtonState::Resting => self.published_theme.text_muted,
            CloseButtonState::Hovered => self.published_theme.text_base,
        };
        let close_background = match close_button {
            CloseButtonState::Resting => self.published_theme.surface_raised,
            CloseButtonState::Hovered => self.published_theme.surface_high,
        };
        let _ = self.icon_runtime.present_semantic(
            self.menu.close_icon(),
            IconSemanticRequest::new(CLOSE_ROLE, MENU_ICON_SLOT, context.icons(), close_tint, close_background, true),
        );
        for item in RootMenuItem::ALL {
            let is_selected = selected == Some(item);
            let tint = if is_selected { self.published_theme.text_selected } else { self.published_theme.text_base };
            let background =
                if is_selected { self.published_theme.surface_selected } else { self.published_theme.surface_raised };
            let Some(icon) = self.menu.root_icon(item) else {
                continue;
            };
            let _ = self.icon_runtime.present_semantic(
                icon,
                IconSemanticRequest::new(item.icon_role(), MENU_ICON_SLOT, context.icons(), tint, background, true),
            );
        }
        let _ = self.icon_runtime.present_semantic(
            self.menu.footer_icon(),
            IconSemanticRequest::new(
                INFORMATION_ROLE,
                SETTINGS_FOOTER_ICON_SLOT,
                context.icons(),
                self.published_theme.text_muted,
                self.published_theme.surface_raised,
                true,
            ),
        );
    }

    fn publish_theme(&mut self, cx: &mut Cx<'_>, resolved: &ResolvedTheme) {
        let changed_colors = self
            .published_theme
            .colors()
            .zip(resolved.colors())
            .filter(|(old, new)| old != new)
            .map(|(old, new)| ColorChange::new(old, new))
            .collect::<Vec<_>>();
        self.icon_runtime.theme_changed(&changed_colors);

        let open_theme = theme_adapter::to_opentui(resolved, self.state.transparent_bg());
        cx.app().set_theme(open_theme);
        self.view.apply_theme(open_theme);
        self.menu.apply_theme(open_theme);
        self.grid.apply_theme(&open_theme);
        self.list.apply_theme(&open_theme);
        self.sidebar.apply_theme(&open_theme);
        self.top_bar.apply_theme(open_theme);
        self.published_theme = *resolved;
        self.repaint_icon_surfaces(cx.app());
    }

    fn handle_menu_key(&mut self, cx: &mut Cx<'_>, key: MenuKey) {
        let Some(view) = self.state.menu_view() else {
            return;
        };
        let event = match view {
            MenuState::Root { selected } => match key {
                MenuKey::Up => Some(ShellEvent::MoveRoot(MenuDirection::Previous)),
                MenuKey::Down => Some(ShellEvent::MoveRoot(MenuDirection::Next)),
                MenuKey::Enter => selected.map(ShellEvent::ActivateRoot),
                MenuKey::Left | MenuKey::Right | MenuKey::Tab | MenuKey::BackTab => None,
            },
            MenuState::Settings { pane, .. } => match (pane, key) {
                (SettingsPane::Category { .. }, MenuKey::Up) => {
                    Some(ShellEvent::MoveCategory(SettingDirection::Previous))
                }
                (SettingsPane::Category { .. }, MenuKey::Down) => {
                    Some(ShellEvent::MoveCategory(SettingDirection::Next))
                }
                (SettingsPane::Category { .. }, MenuKey::Enter | MenuKey::Right) => Some(ShellEvent::FocusRow),
                // Tab cycling must stay reachable from every pane, including
                // Category, so it is matched before the Category catch-all.
                (_, MenuKey::Tab) => Some(match pane {
                    SettingsPane::Search { .. } => ShellEvent::FocusCategory,
                    SettingsPane::Category { .. } => ShellEvent::FocusRow,
                    SettingsPane::Row { .. } | SettingsPane::NoResults => ShellEvent::FocusSearch,
                }),
                (_, MenuKey::BackTab) => Some(match pane {
                    SettingsPane::Row { .. } => ShellEvent::FocusCategory,
                    _ => ShellEvent::FocusSearch,
                }),
                (SettingsPane::Category { .. }, _) => None,
                (_, MenuKey::Up) => Some(ShellEvent::MoveSettingsRow(SettingDirection::Previous)),
                (_, MenuKey::Down) => Some(ShellEvent::MoveSettingsRow(SettingDirection::Next)),
                (_, MenuKey::Left) => selected_settings_row(view)
                    .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Previous }),
                (_, MenuKey::Right) => selected_settings_row(view)
                    .map(|row| ShellEvent::AdjustSetting { row, direction: SettingDirection::Next }),
                (_, MenuKey::Enter) => match pane {
                    SettingsPane::Search { .. } => Some(ShellEvent::FocusCategory),
                    SettingsPane::Row { .. } => selected_settings_row(view).map(ShellEvent::ActivateRow),
                    SettingsPane::NoResults => Some(ShellEvent::FocusSearch),
                    SettingsPane::Category { .. } => None,
                },
            },
            MenuState::Help | MenuState::About => None,
        };
        if let Some(event) = event {
            self.apply_state_event(cx, event);
        }
    }

    fn apply_effect(&mut self, app: &App, effect: ShellEffect) {
        match effect {
            ShellEffect::Focus(target) => {
                let previous = self.view.focus_adapter().target();
                self.view.set_focus(target);
                let sidebar = FocusTarget::Workspace(WorkspaceRegion::Sidebar);
                if target == sidebar && previous != sidebar {
                    let current_location = self.browser.location().clone();
                    let effects = self.places.transition(places::Event::FocusTaken { current_location });
                    self.apply_places_effects(app, effects);
                } else if previous == sidebar && target != sidebar {
                    let effects = self.places.transition(places::Event::FocusLeft);
                    self.apply_places_effects(app, effects);
                }
                if target == FocusTarget::Menu {
                    self.sync_menu();
                }
                if target == FocusTarget::Toolbar {
                    self.top_bar.focus_toolbar(self.state.toolbar_mode());
                }
            }
            ShellEffect::Layout => {
                let layout = ShellLayout::calculate(
                    self.state.viewport(),
                    self.state.sidebar_width(),
                    self.state.preview_open(),
                    self.state.preview_width(),
                );
                self.view.apply_layout(layout);
                self.menu.apply_layout(self.state.viewport(), menu_panel_kind(self.state.menu_view()));
                self.sync_sidebar(app);
            }
            ShellEffect::TerminalVisibility(visible) => {
                self.view.set_terminal_visible(visible);
                // The drawer changes the workspace height, so every scroll
                // viewport must re-derive its explicit height.
                self.sync_file_area(app);
            }
            ShellEffect::Notice(notice) => {
                self.view.set_notice(notice.as_ref());
                // The notice row shifts the bar down, so an open sort popup
                // must re-anchor below the bar's new row.
                self.sync_top_bar(app);
            }
            ShellEffect::MenuChanged => {
                self.sync_menu();
            }
            ShellEffect::ToolbarChanged => self.sync_top_bar(app),
            ShellEffect::SortChosen(mode) => {
                let event = if mode == self.browser.preferences().sort {
                    BrowserEvent::ReverseSort
                } else {
                    BrowserEvent::SetSort(mode)
                };
                self.apply_browser_event(app, event);
            }
            ShellEffect::NavigatePath(location) => self.navigate_fresh(app, location, None),
            // ResetSettings and ConfigChanged are handled where the Cx is
            // available; they never reach this widget-only path.
            ShellEffect::ResetSettings
            | ShellEffect::ConfigChanged(_)
            | ShellEffect::SettingChanged { .. }
            | ShellEffect::Quit => {}
        }
    }
}

fn selected_settings_row(view: &MenuState) -> Option<SettingsRowId> {
    let MenuState::Settings { pane, .. } = view else {
        return None;
    };
    match pane {
        SettingsPane::Search { selected }
        | SettingsPane::Category { selected, .. }
        | SettingsPane::Row { selected } => Some(*selected),
        SettingsPane::NoResults => None,
    }
}

fn menu_panel_kind(view: Option<&MenuState>) -> MenuPanelKind {
    match view {
        Some(MenuState::Root { .. }) | None => MenuPanelKind::Root,
        Some(MenuState::Settings { .. }) => MenuPanelKind::Settings,
        Some(MenuState::Help) => MenuPanelKind::Help,
        Some(MenuState::About) => MenuPanelKind::About,
    }
}

/// Seed the navigation history with the launch location as its first entry.
fn seed_history(target: &Target) -> History {
    let mut history = History::new();
    history.transition(HistoryEvent::Visit {
        location: Location::Directory(target.directory.clone()),
        selected: target.selected.clone(),
    });
    history
}

/// Load the place sources once at startup.
///
/// Without a home environment the places stay empty and the runtime
/// announces the miss; the sidebar never reads the machine's real home in
/// tests because they inject an environment.
fn bootstrap_places(
    places: Option<PlacesEnvironment>,
    visibility: places::SectionVisibility,
) -> (PlacesState, Option<PlacesEnvironment>) {
    let environment = places.or_else(|| PlacesEnvironment::from_process().ok());
    let data = match &environment {
        Some(environment) => places::load(environment),
        None => places::PlacesData::new(places::HomePlace::NotSet, Vec::new(), Vec::new(), places::TrashPlace::Absent),
    };
    (PlacesState::new(data, visibility), environment)
}

/// Run one device probe command under a hard deadline.
///
/// A wedged helper is killed at the deadline instead of stalling the probe
/// forever. Success parses the pairs output; every other outcome is a
/// failed probe, which keeps the previous device list.
fn probe_with(mut command: std::process::Command, deadline: Duration) -> DeviceProbe {
    use crate::places::parse_lsblk_pairs;
    let Ok(mut child) = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return DeviceProbe::Failed;
    };
    let deadline = Instant::now() + deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return DeviceProbe::Failed;
                }
                let Some(mut stdout) = child.stdout.take() else {
                    return DeviceProbe::Failed;
                };
                let mut bytes = Vec::new();
                if std::io::Read::read_to_end(&mut stdout, &mut bytes).is_err() {
                    return DeviceProbe::Failed;
                }
                return DeviceProbe::Found(parse_lsblk_pairs(&String::from_utf8_lossy(&bytes)));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return DeviceProbe::Failed;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return DeviceProbe::Failed,
        }
    }
}

/// The startup inputs for installing the shell.
pub(super) struct ShellInstall<'a> {
    /// The validated theme settings.
    pub(super) settings: &'a ThemeSettings,
    /// The validated interface settings.
    pub(super) ui: crate::config::UiSettings,
    /// The validated places sidebar settings.
    pub(super) sidebar: crate::config::SidebarSettings,
    /// The validated icon settings.
    pub(super) icons: IconSettings,
    /// The validated browser settings.
    pub(super) browser: BrowserSettings,
    /// The validated interaction thresholds.
    pub(super) behavior: crate::config::BehaviorSettings,
    /// The validated preview settings.
    pub(super) preview: crate::config::PreviewSettings,
    /// The validated keybinding settings.
    pub(super) keys: KeyConfig,
    /// The startup warnings.
    pub(super) startup_warnings: Vec<String>,
    /// The config location for atomic saves.
    pub(super) config_location: Option<ConfigLocation>,
    /// The injected place source environment, when one is selected.
    pub(super) places: Option<PlacesEnvironment>,
    /// The source of the root crumb's label.
    pub(super) root_label: RootLabel,
    /// Whether the device probe runs; injected environments skip it.
    pub(super) devices_probe: bool,
}

/// Install the app shell and return a handle for later runtime changes.
pub(super) fn install(app: &App, target: &Target, options: ShellInstall<'_>) -> ShellHandle {
    let ShellInstall {
        settings,
        ui,
        sidebar,
        icons,
        browser,
        behavior,
        preview,
        keys,
        startup_warnings,
        config_location,
        places,
        root_label,
        devices_probe,
    } = options;
    let proxy = app.proxy();
    let startup_notice = startup_warnings.first().map(String::as_str);
    let mut runtime = ShellRuntime::new(
        app,
        target,
        &proxy,
        ShellStartup {
            settings,
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            keys,
            startup_notice,
            config_location,
            places,
            root_label,
            devices_probe,
        },
    );
    let menu_input = runtime.menu.input_adapter();
    let toolbar_input = runtime.top_bar.input_adapter();
    let focus = runtime.view.focus_adapter();
    let gate = runtime.capture_gate.clone();
    install_input_handlers(app, &proxy, &menu_input, &toolbar_input, focus, runtime.keybindings.keymap(), gate);
    runtime.reload_bindings(app);
    if runtime.devices_probe {
        runtime.probe_devices(&proxy);
    }

    let mouse_proxy = proxy.clone();
    let mouse_toolbar = toolbar_input.clone();
    app.on_mouse(move |_, event| {
        if event.kind == MouseEventKind::Up(MouseButton::Left) {
            if menu_input.is_active() {
                let _ = mouse_proxy.send(RuntimeEvent::State(ShellEvent::CloseMenu));
            } else if mouse_toolbar.is_active() {
                // Top-bar widget clicks stop propagation, so a click reaching
                // this fallback landed outside the toolbar (TD-018).
                let _ = mouse_proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
            }
        }
    });

    let resize_proxy = proxy.clone();
    app.on_resize(move |_, width, height| {
        let _ = resize_proxy.send(RuntimeEvent::TerminalResized { width, height });
    });

    let resolution_proxy = proxy.clone();
    app.on_pixel_resolution(move |_, resolution| {
        let _ =
            resolution_proxy.send(RuntimeEvent::PixelResolution { width: resolution.width, height: resolution.height });
    });

    let mode_proxy = proxy.clone();
    app.on_theme_mode(move |_, mode| {
        let mode = match mode {
            OpenThemeMode::Dark => ResolvedMode::Dark,
            OpenThemeMode::Light => ResolvedMode::Light,
        };
        let _ = mode_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalModeObserved(mode)));
    });

    let palette_proxy = proxy.clone();
    app.on_palette(move |_, palette| {
        let terminal = theme_adapter::terminal_input(Some(palette), None);
        let _ = palette_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)));
    });

    app.on_color_scheme(|cx| cx.app().refresh_palette());

    app.on_message(move |cx, event: &RuntimeEvent| runtime.handle(cx, event));

    ShellHandle { proxy, startup_warnings }
}

/// The icon graphics support the live session reports right now.
///
/// The graphics flags settle from terminal setup replies, which only run once
/// `App::run` takes over the terminal, so a startup snapshot sees none of them.
/// Reading the live session lets the caller pick up the real capability after
/// the terminal reports itself.
fn graphics_support_from_app(app: &App) -> GraphicsSupport {
    let term = std::env::var("TERM").ok();
    let capabilities = app.session().capabilities().ok();
    graphics_support_for_session(term.as_deref(), capabilities.as_ref())
}

fn install_input_handlers(
    app: &App,
    proxy: &AppProxy,
    menu_input: &MenuInputAdapter,
    toolbar_input: &ToolbarInputAdapter,
    focus: ShellFocusAdapter,
    keymap: Keymap<()>,
    gate: CaptureGate,
) {
    let key_proxy = proxy.clone();
    let key_menu_input = menu_input.clone();
    let key_toolbar = toolbar_input.clone();
    app.on_key_capture(move |cx, key| {
        match gate.mode() {
            CaptureMode::Capturing => {
                cx.prevent_default();
                if key.matches("escape") {
                    let _ = key_proxy.send(RuntimeEvent::Capture(CaptureEvent::Cancel));
                } else if !matches!(
                    key.code,
                    opentui::prelude::KeyCode::Other(_)
                        | opentui::prelude::KeyCode::CapsLock
                        | opentui::prelude::KeyCode::ScrollLock
                        | opentui::prelude::KeyCode::NumLock
                ) {
                    let shortcut = opentui::keymap::Stroke::from_event(key).to_string();
                    let _ = key_proxy.send(RuntimeEvent::CapturePress(shortcut));
                }
                return;
            }
            CaptureMode::Conflict => {
                cx.prevent_default();
                let event = if key.matches("escape") {
                    Some(CaptureEvent::Cancel)
                } else if key.matches("s") {
                    Some(CaptureEvent::Swap)
                } else if key.matches("k") {
                    Some(CaptureEvent::KeepBoth)
                } else {
                    None
                };
                if let Some(event) = event {
                    let _ = key_proxy.send(RuntimeEvent::Capture(event));
                }
                return;
            }
            CaptureMode::Off => {}
        }
        // The active toolbar mode owns input before the global menu and the
        // workspace routing.
        if handle_toolbar_key(cx, key, &key_toolbar, &key_menu_input, &key_proxy) {
            return;
        }
        if key_menu_input.is_active() {
            if key.matches("escape") {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::State(ShellEvent::CloseMenu));
            } else if let Some(menu_key) = menu_key(key) {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::MenuKey(menu_key));
            } else if let Some(action) =
                key_menu_input.app_action(&opentui::keymap::Stroke::from_event(key).to_string())
            {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::Action(action));
            }
            return;
        }

        if key.matches("escape") {
            if focus.target() != FocusTarget::Terminal {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::OpenMenu(MenuOpenSource::Escape));
            }
            return;
        }

        // Region cycling stays structural; every other key, including quit,
        // help, and terminal, resolves through the live binding table.
        let event = if key.matches("shift+tab") {
            Some(ShellEvent::FocusPrevious)
        } else if key.matches("tab") {
            Some(ShellEvent::FocusNext)
        } else {
            None
        };
        if let Some(event) = event {
            cx.prevent_default();
            let _ = key_proxy.send(RuntimeEvent::State(event));
            return;
        }

        let result = keymap.handle_key(key);
        if result.prevent_default {
            cx.prevent_default();
        }
    });
}

/// Route one key while a toolbar control owns input. Returns whether the
/// toolbar consumed the key path. The path editor delegates typing to the
/// focused Input; the sort popup owns its cursor keys.
fn handle_toolbar_key(
    cx: &mut Cx<'_>,
    key: &opentui::prelude::KeyEvent,
    toolbar: &ToolbarInputAdapter,
    menu_input: &MenuInputAdapter,
    proxy: &AppProxy,
) -> bool {
    if !toolbar.is_active() {
        return false;
    }
    let stroke = opentui::keymap::Stroke::from_event(key).to_string();
    if toolbar.path_editor() {
        if key.matches("escape") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::State(ShellEvent::CancelPathEditor));
        } else if key.matches("tab") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
        } else if let Some(action) = menu_input.app_action(&stroke) {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::Action(action));
        }
        // Every other key reaches the focused Input untouched.
        return true;
    }
    if key.matches("escape") {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
    } else if key.matches("enter") {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::ActivateSortMenu));
    } else if let Some(direction) = super::top_bar::sort_move_for_key(key) {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::MoveSortMenu(direction)));
    } else if key.matches("tab") {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
    } else if let Some(action) = menu_input.app_action(&stroke) {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::Action(action));
    } else {
        cx.prevent_default();
    }
    true
}

fn menu_key(key: &opentui::prelude::KeyEvent) -> Option<MenuKey> {
    if key.matches("up") {
        Some(MenuKey::Up)
    } else if key.matches("down") {
        Some(MenuKey::Down)
    } else if key.matches("left") {
        Some(MenuKey::Left)
    } else if key.matches("right") {
        Some(MenuKey::Right)
    } else if key.matches("enter") {
        Some(MenuKey::Enter)
    } else if key.matches("shift+tab") {
        Some(MenuKey::BackTab)
    } else if key.matches("tab") {
        Some(MenuKey::Tab)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{PlacesEnvironment, RootLabel, ShellRuntime, ShellStartup};
    use crate::config::browser::BrowserSettings;
    use crate::icons::runtime::GraphicsSupport;
    use crate::icons::view::IconSlotPresentation;
    use crate::icons::{IconMode, IconSettings, IconStyle, IconTransparency};
    use crate::keys::config::KeyConfig;
    use crate::launch::Target;
    use crate::places;
    use crate::shell::state::{MenuOpenSource, RootMenuItem, ShellEvent};
    use crate::theme::ThemeSettings;
    use opentui::testing::TestApp;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// An injected empty directory, so tests never browse the machine's real paths.
    struct TempTree {
        root: PathBuf,
        places_home: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-runtime-test-{}-{id}", std::process::id()));
            let places_home = std::env::temp_dir().join(format!("tfm-runtime-test-{}-{id}-home", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            std::fs::create_dir_all(places_home.join(".config"))
                .expect("the places config directory should be created");
            Self { root, places_home }
        }

        fn places(&self) -> PlacesEnvironment {
            PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
        }

        fn target(&self) -> Target {
            Target { directory: self.root.clone(), selected: None, explicit: false }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
            let _ = std::fs::remove_dir_all(&self.places_home);
        }
    }

    #[test]
    fn the_hostname_is_trimmed_and_empty_names_are_absent() {
        assert_eq!(super::hostname_from("cachyos\n"), Some("cachyos".to_owned()));
        assert_eq!(super::hostname_from("  box  \n"), Some("box".to_owned()));
        assert_eq!(super::hostname_from("\n"), None);
        assert_eq!(super::hostname_from("   "), None);
    }

    #[test]
    fn a_probe_parses_canned_pairs_output() {
        let sample = concat!(
            "NAME=\"sdb\" PATH=\"/dev/sdb\" RM=\"0\" TRAN=\"usb\" LABEL=\"\" FSTYPE=\"\" MOUNTPOINTS=\"\" PKNAME=\"\"\n",
            "NAME=\"sdb1\" PATH=\"/dev/sdb1\" RM=\"0\" TRAN=\"\" LABEL=\"Stick\" FSTYPE=\"exfat\" MOUNTPOINTS=\"/media/stick\" PKNAME=\"sdb\"\n",
        );
        let mut command = std::process::Command::new("printf");
        command.args(["%s", sample]);
        let outcome = super::probe_with(command, Duration::from_secs(5));
        let places::DeviceProbe::Found(places) = outcome else {
            panic!("the canned probe should succeed: {outcome:?}");
        };
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Stick");
        assert_eq!(places[0].icon, places::PlaceIcon::Usb);
    }

    #[test]
    fn a_failing_or_wedged_probe_is_a_failure_not_an_empty_list() {
        let failing = super::probe_with(std::process::Command::new("false"), Duration::from_secs(5));
        assert_eq!(failing, places::DeviceProbe::Failed);

        let missing = super::probe_with(std::process::Command::new("tfm-no-such-probe-binary"), Duration::from_secs(5));
        assert_eq!(missing, places::DeviceProbe::Failed);

        let start = Instant::now();
        let mut wedged_command = std::process::Command::new("sleep");
        wedged_command.arg("30");
        let wedged = super::probe_with(wedged_command, Duration::from_millis(100));
        assert_eq!(wedged, places::DeviceProbe::Failed);
        assert!(start.elapsed() < Duration::from_secs(5), "the deadline kills the wedged helper");
    }

    #[test]
    fn a_stale_probe_generation_cannot_replace_newer_devices() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.device_generation = 7;
        let drive = places::Place {
            label: "Stick".to_owned(),
            target: places::PlaceTarget::Openable(Location::Directory(PathBuf::from("/media/stick"))),
            icon: places::PlaceIcon::Usb,
        };

        runtime.apply_device_probe(&app, 6, places::DeviceProbe::Found(vec![drive.clone()]));
        assert!(!app.render().text().contains("Stick"), "the stale generation changes nothing");

        runtime.apply_device_probe(&app, 7, places::DeviceProbe::Found(vec![drive]));
        assert!(app.render().text().contains("Stick"), "the current generation lands");

        runtime.apply_device_probe(&app, 7, places::DeviceProbe::Failed);
        assert!(app.render().text().contains("Stick"), "a failed probe keeps the previous list");
    }

    #[test]
    fn an_unmounted_partition_renders_and_activation_reports_honestly() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.device_generation = 1;
        let partition = places::Place {
            label: "Windows".to_owned(),
            target: places::PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            icon: places::PlaceIcon::HardDisk,
        };
        runtime.apply_device_probe(&app, 1, places::DeviceProbe::Found(vec![partition]));
        assert!(app.render().text().contains("Windows"), "the unmounted partition renders");

        runtime.apply_places_effects(
            &app,
            vec![places::Effect::Navigate {
                target: places::PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            }],
        );
        let text = app.render().text();
        assert!(text.contains("mounting /dev/sda4 is not available yet"), "activation is honest:\n{text}");
    }

    #[test]
    fn the_sidebar_places_use_runtime_rasters() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.sync_sidebar(&app);

        let text = app.render().text();
        assert!(text.contains("Home"), "the home place is on the frame:\n{text}");
        assert!(text.contains("This Device"), "the root device place is on the frame:\n{text}");
        assert!(!text.contains("Places are not loaded"), "the placeholder is gone:\n{text}");
        assert_eq!(runtime.sidebar.place_icon_presentation(0), Some(IconSlotPresentation::Raster));
        assert_eq!(runtime.sidebar.place_icon_presentation(1), Some(IconSlotPresentation::Raster));
    }

    #[test]
    fn the_settings_description_marker_is_a_runtime_raster() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        runtime.sync_menu();

        assert!(runtime.menu.footer_icon_has_image());
        assert_eq!(runtime.menu.footer_icon_presentation(), IconSlotPresentation::Raster);
        assert_eq!(runtime.menu.footer_icon_raster_size(), Some((16, 16)));
        assert!(!app.render().text().contains('ⓘ'));
    }

    #[test]
    fn the_escape_menu_uses_runtime_rasters_for_the_close_button_and_root_items() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.sync_menu();

        assert_eq!(runtime.menu.close_icon_presentation(), IconSlotPresentation::Raster);
        for item in RootMenuItem::ALL {
            assert_eq!(runtime.menu.root_icon_presentation(item), Some(IconSlotPresentation::Raster));
        }
        assert!(!app.render().text().contains('X'));
    }

    #[test]
    fn forced_glyph_mode_explicitly_mounts_the_settings_marker_as_a_glyph() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        runtime.sync_menu();

        assert!(!runtime.menu.footer_icon_has_image());
        assert_eq!(runtime.menu.footer_icon_presentation(), IconSlotPresentation::Glyph('\u{f05a}'));
    }

    #[test]
    fn outline_style_changes_the_restyleable_escape_menu_glyphs() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Outline, IconTransparency::Flatten, IconMode::ForcedGlyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.sync_menu();

        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Settings),
            Some(IconSlotPresentation::Glyph('\u{f423}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Help),
            Some(IconSlotPresentation::Glyph('\u{f29c}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::About),
            Some(IconSlotPresentation::Glyph('\u{f02fd}'))
        );
        assert_eq!(runtime.menu.close_icon_presentation(), IconSlotPresentation::Glyph('\u{f467}'));
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Quit),
            Some(IconSlotPresentation::Glyph('\u{f011}'))
        );
    }

    #[test]
    fn forced_glyph_mode_explicitly_mounts_the_menu_icons_as_glyphs() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.sync_menu();

        assert_eq!(runtime.menu.close_icon_presentation(), IconSlotPresentation::Glyph('\u{f467}'));
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Settings),
            Some(IconSlotPresentation::Glyph('\u{f013}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Help),
            Some(IconSlotPresentation::Glyph('\u{f059}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::About),
            Some(IconSlotPresentation::Glyph('\u{f05a}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Quit),
            Some(IconSlotPresentation::Glyph('\u{f011}'))
        );
    }

    #[test]
    fn the_graphics_refresh_reads_the_live_session_and_only_invalidates_on_change() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );

        // Startup already fed the live session's capability; a refresh with the
        // same stable headless capability must not churn the generation.
        let session_support = super::graphics_support_from_app(&app);
        assert_eq!(runtime.icon_runtime.graphics_support(), session_support);
        let stable = runtime.icon_runtime.generation();
        runtime.refresh_graphics_support(&app);
        assert_eq!(runtime.icon_runtime.generation(), stable, "an unchanged capability does not re-present");

        // A diverged capability is reconciled back to the live session on the
        // next refresh, which is how a late setup reply reaches the runtime.
        let diverged =
            GraphicsSupport::RasterCapable { capabilities: opentui::native::CapabilityFlags::KITTY_GRAPHICS };
        runtime.icon_runtime.set_graphics_support(diverged);
        assert!(runtime.icon_runtime.generation() > stable, "the diverged capability re-presents");
        runtime.refresh_graphics_support(&app);
        assert_eq!(runtime.icon_runtime.graphics_support(), session_support, "the refresh feeds the live session");
        assert!(runtime.icon_runtime.generation() > stable, "reconciling re-presents again");
    }

    use crate::fs::location::Location;
    use crate::shell::layout::SORT_ICON_WIDTH;
    use crate::shell::top_bar::{CrumbEmphasis, NavButton};

    fn top_bar_runtime(app: &TestApp, tree: &TempTree) -> ShellRuntime {
        let settings = ThemeSettings::default();
        ShellRuntime::new(
            app,
            &tree.target(),
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        )
    }

    #[test]
    fn the_top_bar_renders_navigation_crumbs_and_sort() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.sync_top_bar(&app);

        assert_eq!(runtime.top_bar.nav_presentation(NavButton::Back), IconSlotPresentation::Raster);
        assert_eq!(runtime.top_bar.nav_presentation(NavButton::Forward), IconSlotPresentation::Raster);
        let labels = runtime.top_bar.visible_crumb_labels();
        let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
        assert!(labels.iter().any(|label| label == &base), "the current crumb shows: {labels:?}");
        assert_eq!(runtime.top_bar.sort_control_width(), SORT_ICON_WIDTH, "the sort control is icon-only");
        assert!(!runtime.top_bar.popup_visible());
    }

    #[test]
    fn the_base_crumb_carries_its_icon_and_the_current_crumb_stays_lit() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.sync_top_bar(&app);

        // The tree lives outside the injected home, so the base crumb is the
        // root crumb and it keeps the machine icon.
        assert!(runtime.top_bar.crumb_has_icon(0), "the root crumb carries its icon");
        assert_eq!(runtime.top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Parent));

        // The home directory is one crumb, and it keeps its home icon even
        // though it is also the current location.
        runtime.navigate_fresh(&app, Location::Directory(tree.places_home.clone()), None);
        assert_eq!(runtime.top_bar.crumb_count(), 1, "the home directory is one crumb");
        assert!(runtime.top_bar.crumb_has_icon(0), "the home crumb keeps its icon as the current crumb");
        assert_eq!(runtime.top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Current));

        // A path below home keeps the home crumb muted and the leaf lit.
        runtime.navigate_fresh(&app, Location::Directory(child), None);
        let last = runtime.top_bar.crumb_count().saturating_sub(1);
        assert_eq!(runtime.top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Parent));
        assert_eq!(runtime.top_bar.crumb_emphasis(last), Some(CrumbEmphasis::Current));
        assert!(!runtime.top_bar.crumb_has_icon(last), "a path segment stays text-only");
    }

    #[test]
    fn back_and_forward_follow_the_live_history() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);

        assert!(!runtime.top_bar.nav_enabled(NavButton::Back), "back starts disabled");
        assert!(!runtime.top_bar.nav_enabled(NavButton::Forward), "forward starts disabled");

        runtime.navigate_fresh(&app, Location::Directory(child.clone()), None);
        assert!(runtime.top_bar.nav_enabled(NavButton::Back), "a fresh visit enables back");
        assert!(!runtime.top_bar.nav_enabled(NavButton::Forward));

        runtime.navigate_history(&app, false);
        assert!(!runtime.top_bar.nav_enabled(NavButton::Back), "back at the start disables again");
        assert!(runtime.top_bar.nav_enabled(NavButton::Forward), "back enables forward");
        assert_eq!(runtime.browser.location(), &Location::Directory(tree.root.clone()));

        runtime.navigate_history(&app, true);
        assert_eq!(runtime.browser.location(), &Location::Directory(child));
        assert!(runtime.top_bar.nav_enabled(NavButton::Back));
        assert!(!runtime.top_bar.nav_enabled(NavButton::Forward));
    }

    #[test]
    fn a_fresh_visit_after_back_forks_the_history() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);
        for name in ["a", "b", "c"] {
            let dir = tree.root.join(name);
            std::fs::create_dir(&dir).expect("the directory should be created");
            runtime.navigate_fresh(&app, Location::Directory(dir), None);
        }
        runtime.navigate_history(&app, false);
        runtime.navigate_history(&app, false);

        let fork = tree.root.join("fork");
        std::fs::create_dir(&fork).expect("the fork directory should be created");
        runtime.navigate_fresh(&app, Location::Directory(fork), None);

        assert!(!runtime.history.can_forward(), "the forward branch is truncated");
        assert!(runtime.history.can_back());
    }

    #[test]
    fn the_path_editor_projects_the_draft_and_a_commit_navigates() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenPathEditor { draft: tree.root.to_string_lossy().into_owned() });
        runtime.sync_top_bar(&app);
        assert_eq!(runtime.top_bar.input_value(), tree.root.to_string_lossy().into_owned());

        runtime.state.transition(ShellEvent::ChangePathDraft { draft: child.to_string_lossy().into_owned() });
        runtime.sync_top_bar(&app);
        assert_eq!(runtime.top_bar.input_value(), child.to_string_lossy().into_owned());

        let effects =
            runtime.state.transition(ShellEvent::CommitPathEditor { location: Location::Directory(child.clone()) });
        assert!(effects.iter().any(|effect| matches!(effect, super::ShellEffect::NavigatePath(_))));
        assert!(runtime.state.toolbar_mode().is_none());
    }

    #[test]
    fn the_sort_popup_opens_and_chooses_a_mode() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.top_bar.popup_visible());

        let effects = runtime.state.transition(ShellEvent::ActivateSortMenu);
        assert!(effects.contains(&super::ShellEffect::SortChosen(crate::browser::SortMode::Name)));
        runtime.sync_top_bar(&app);
        assert!(!runtime.top_bar.popup_visible());
    }

    #[test]
    fn every_sort_mode_row_carries_its_own_icon() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &tree.target(),
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
            },
        );

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.top_bar.popup_visible());

        // Forced glyph mode shows the exact codepoint of every row's icon.
        let expected = [
            (crate::browser::SortMode::Name, '\u{f002c}'),
            (crate::browser::SortMode::Size, '\u{f05a1}'),
            (crate::browser::SortMode::Modified, '\u{f00f0}'),
            (crate::browser::SortMode::Type, '\u{f04f9}'),
        ];
        for (mode, glyph) in expected {
            assert_eq!(
                runtime.top_bar.sort_row_presentation(mode),
                IconSlotPresentation::Glyph(glyph),
                "the row presents its own icon"
            );
        }
    }

    #[test]
    fn the_sort_popup_icons_follow_their_row() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.top_bar.popup_visible());

        // The selected row and the resting row carry their own tint and their
        // own surface.
        let theme = runtime.published_theme;
        let (selected_tint, selected_flatten, _) =
            runtime.top_bar.sort_row_icon(crate::browser::SortMode::Name).expect("the selected row has an icon");
        assert_eq!(selected_tint, theme.text_selected, "the selected icon uses the selected text color");
        assert_eq!(selected_flatten, theme.surface_selected, "the selected icon flattens onto the selection");
        let (resting_tint, resting_flatten, _) =
            runtime.top_bar.sort_row_icon(crate::browser::SortMode::Size).expect("the resting row has an icon");
        assert_eq!(resting_tint, theme.text_base, "a resting icon uses the primary text color");
        assert_eq!(resting_flatten, theme.surface_raised, "a resting icon flattens onto the popup surface");
    }

    #[test]
    fn the_sort_popup_keeps_the_longest_label_clear_of_the_arrow() {
        for style in [crate::config::UiStyle::Solid, crate::config::UiStyle::Outline] {
            let app = TestApp::new(120, 24);
            let proxy = app.proxy();
            let tree = TempTree::new();
            let settings = ThemeSettings::default();
            let mut runtime = ShellRuntime::new(
                &app,
                &tree.target(),
                &proxy,
                ShellStartup {
                    settings: &settings,
                    ui: crate::config::UiSettings::new(style, crate::config::TransparentBg::Off),
                    sidebar: crate::config::SidebarSettings::default(),
                    icons: IconSettings::default(),
                    browser: BrowserSettings::default(),
                    behavior: crate::config::BehaviorSettings::default(),
                    preview: crate::config::PreviewSettings::default(),
                    keys: KeyConfig::default(),
                    startup_notice: None,
                    config_location: None,
                    places: Some(tree.places()),
                    root_label: RootLabel::Fixed("Root".to_owned()),
                    devices_probe: false,
                },
            );
            runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
            runtime.sync_top_bar(&app);
            assert!(runtime.top_bar.popup_visible(), "the popup opens in {style:?}");

            let frame = app.render();
            // The longest label stays whole in both styles.
            assert!(frame.text().contains("Modified"), "the popup keeps the whole label in {style:?}");

            // The arrow owns the right edge of the active row, two cells
            // clear of the longest label.
            let name_row =
                (0..frame.height).find(|row| frame.row(*row).contains("Name")).expect("the name row should be visible");
            let modified_row = (0..frame.height)
                .find(|row| frame.row(*row).contains("Modified"))
                .expect("the modified row should be visible");
            let modified_x = column_of(&frame, modified_row, "Modified").expect("the label should be visible");
            let arrow_x = (0..frame.width)
                .rev()
                .find(|x| frame.cell(*x, name_row).is_some_and(|cell| cell.symbol == "↑"))
                .expect("the active row should show the direction arrow");
            let modified_end = modified_x + u32::try_from("Modified".len()).unwrap_or(0);
            assert!(arrow_x >= modified_end + 2, "the arrow keeps two cells from the longest label in {style:?}");
        }
    }

    /// The display column of one text in a frame row, mapping bytes to cells.
    fn column_of(frame: &opentui::testing::Capture, row: u32, needle: &str) -> Option<u32> {
        let byte = frame.row(row).find(needle)?;
        let mut start = 0;
        for column in 0..frame.width {
            let cell = frame.cell(column, row)?;
            let end = start + cell.symbol.len();
            if byte >= start && byte < end {
                return Some(column);
            }
            start = end;
        }
        None
    }

    #[test]
    fn the_sort_control_stays_icon_only_at_every_width() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);
        assert_eq!(runtime.top_bar.sort_control_width(), SORT_ICON_WIDTH);

        runtime.state.transition(ShellEvent::ViewportResized { width: 20, height: 24 });
        runtime.sync_top_bar(&app);
        assert_eq!(runtime.top_bar.sort_control_width(), SORT_ICON_WIDTH, "the narrow bar keeps the icon-only sort");
        assert_eq!(runtime.top_bar.nav_presentation(NavButton::Back), IconSlotPresentation::Raster);
    }

    #[test]
    fn a_stale_crumb_hover_cannot_paint_a_rebuilt_crumb() {
        use crate::shell::top_bar::TopBarHover;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.sync_top_bar(&app);

        // The first sync builds generation 1; its hover lands.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 1, index: 0 }, true);
        assert!(runtime.top_bar.crumb_hovered(0), "the current generation hovers");

        // A rebuild resets every crumb to resting and advances the generation.
        runtime.navigate_fresh(&app, Location::Directory(child), None);
        assert!(!runtime.top_bar.crumb_hovered(0), "rebuilt crumbs start resting");

        // A late hover from the old generation must not paint a replacement.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 1, index: 2 }, true);
        assert!(!runtime.top_bar.crumb_hovered(2), "a stale hover changes nothing");

        // The new generation still hovers its own crumb.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 2, index: 2 }, true);
        assert!(runtime.top_bar.crumb_hovered(2), "the current generation still hovers");
    }
}
