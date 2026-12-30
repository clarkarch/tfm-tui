//! Shell installation.

use super::input;
use super::theme_adapter;
use super::{
    DesktopStartup, ListingBackend, RootLabel, RuntimeEvent, ShellHandle, ShellRuntime, ShellStartup,
    SystemListingBackend,
};
use crate::config::{ConfigLocation, SidebarSettings, UiSettings};
use crate::icons::IconSettings;
use crate::icons::runtime::{IconRuntime, IconRuntimeDiagnostics};
use crate::keys::config::KeyConfig;
use crate::launch::Target;
use crate::places::PlacesEnvironment;
use crate::shell::state::ShellEvent;
use crate::theme::{ResolvedMode, ThemeEvent};
use opentui::prelude::{App, MouseButton, MouseEventKind};
use std::sync::Arc;
use std::time::Duration;

/// The startup inputs for installing the shell.
pub(crate) struct ShellInstall<'a> {
    /// The validated theme settings.
    pub(crate) settings: &'a crate::theme::ThemeSettings,
    /// The validated interface settings.
    pub(crate) ui: UiSettings,
    /// The validated places sidebar settings.
    pub(crate) sidebar: SidebarSettings,
    /// The validated icon settings.
    pub(crate) icons: IconSettings,
    /// The validated browser settings.
    pub(crate) browser: crate::config::browser::BrowserSettings,
    /// The validated interaction thresholds.
    pub(crate) behavior: crate::config::BehaviorSettings,
    /// The validated preview settings.
    pub(crate) preview: crate::config::PreviewSettings,
    /// The validated embedded-terminal settings.
    pub(crate) terminal: crate::config::TerminalSettings,
    /// The validated status bar settings.
    pub(crate) status_bar: crate::config::StatusBarSettings,
    /// The validated diagnostics settings.
    pub(crate) advanced: crate::config::AdvancedSettings,
    /// The validated performance settings.
    pub(crate) performance: crate::config::PerformanceSettings,
    /// The validated notification settings.
    pub(crate) notifications: crate::config::NotificationSettings,
    /// The validated right-click menu document.
    pub(crate) context_menu: crate::config::ContextMenuSettings,
    /// The validated keybinding settings.
    pub(crate) keys: KeyConfig,
    /// The validated per-surface animation settings.
    pub(crate) animations: crate::config::AnimationSettings,
    /// The validated post-processing settings.
    pub(crate) fun: crate::config::FunSettings,
    /// The startup warnings.
    pub(crate) startup_warnings: Vec<String>,
    /// The config location for atomic saves.
    pub(crate) config_location: Option<ConfigLocation>,
    /// The injected place source environment, when one is selected.
    pub(crate) places: Option<PlacesEnvironment>,
    /// The source of the root crumb's label.
    pub(crate) root_label: RootLabel,
    /// Whether the device probe runs; injected environments skip it.
    pub(crate) devices_probe: bool,
    /// The listing backend, when a test injects one.
    pub(crate) listing_backend: Option<Arc<dyn ListingBackend>>,
    /// The desktop integration startup; disabled unless supplied.
    pub(crate) desktop: DesktopStartup,
}

impl Default for ShellInstall<'_> {
    /// Every field at its default, with one shared default theme snapshot.
    fn default() -> Self {
        static DEFAULT_THEME: std::sync::OnceLock<crate::theme::ThemeSettings> = std::sync::OnceLock::new();
        Self {
            settings: DEFAULT_THEME.get_or_init(crate::theme::ThemeSettings::default),
            ui: UiSettings::default(),
            sidebar: SidebarSettings::default(),
            icons: IconSettings::default(),
            browser: crate::config::browser::BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            terminal: crate::config::TerminalSettings::default(),
            status_bar: crate::config::StatusBarSettings::default(),
            advanced: crate::config::AdvancedSettings::default(),
            performance: crate::config::PerformanceSettings::default(),
            notifications: crate::config::NotificationSettings::default(),
            context_menu: crate::config::ContextMenuSettings::default(),
            keys: KeyConfig::default(),
            animations: crate::config::AnimationSettings::default(),
            fun: crate::config::FunSettings::default(),
            startup_warnings: Vec::new(),
            config_location: None,
            places: None,
            root_label: RootLabel::Machine,
            devices_probe: true,
            listing_backend: None,
            desktop: DesktopStartup::disabled(),
        }
    }
}

/// Install the app shell and return a handle for later runtime changes.
pub(crate) fn install(app: &App, target: &Target, options: ShellInstall<'_>) -> ShellHandle {
    install_with_icon_setup(app, target, options, |_| {})
}

/// The first wait for the terminal's pixel size.
const PROTOCOL_DEADLINE: Duration = Duration::from_millis(150);

/// The wait at which the gate gives up and settles with the nominal cell.
///
/// A raster keyed to the nominal cell misses the box the report replaces, so a
/// boot slower than the first deadline must not burn a whole pass on it. A
/// silent terminal settles here instead.
const PROTOCOL_DEADLINE_FALLBACK: Duration = Duration::from_millis(300);

/// Settle at the first deadline if the pixel size is known, and at the last
/// one regardless.
pub(super) fn arm_protocol_deadline(app: &App, proxy: opentui::prelude::AppProxy) {
    let check_proxy = proxy.clone();
    app.set_timeout(PROTOCOL_DEADLINE, move |_| {
        let _ = check_proxy.send(RuntimeEvent::ProtocolDeadline);
    });
    app.set_timeout(PROTOCOL_DEADLINE_FALLBACK, move |_| {
        let _ = proxy.send(RuntimeEvent::ProtocolSettled);
    });
}

#[allow(clippy::too_many_lines, reason = "one install sequence keeps every mount and guard in order")]
pub(super) fn install_with_icon_setup(
    app: &App,
    target: &Target,
    options: ShellInstall<'_>,
    configure_icons: impl FnOnce(&mut IconRuntime),
) -> ShellHandle {
    let ShellInstall {
        settings,
        ui,
        sidebar,
        icons,
        browser,
        behavior,
        preview,
        terminal,
        status_bar,
        advanced,
        performance,
        notifications,
        context_menu,
        keys,
        animations,
        fun,
        mut startup_warnings,
        config_location,
        places,
        root_label,
        devices_probe,
        listing_backend,
        desktop,
    } = options;
    let proxy = app.proxy();
    // A terminal that answers no query still gets icons after this deadline.
    // Glyph starts mount at once, so only the image modes arm it.
    if !icons.uses_glyphs() {
        arm_protocol_deadline(app, proxy.clone());
    }
    let startup_notice = startup_warnings.first().map(String::as_str);
    let archive_index_cache_mode = performance.archive_index_cache();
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
            terminal,
            status_bar,
            advanced,
            performance,
            notifications,
            context_menu,
            keys,
            startup_notice,
            config_location,
            places,
            root_label,
            devices_probe,
            animations,
            fun,
            listing_backend: listing_backend
                .unwrap_or_else(|| Arc::new(SystemListingBackend::new(archive_index_cache_mode))),
            desktop,
        },
    );
    configure_icons(&mut runtime.icon_runtime);
    if let IconRuntimeDiagnostics::Unavailable(error) = runtime.icon_runtime.diagnostics() {
        let message = format!("Icons unavailable: {}", super::notify_ops::ended(&error.to_string()));
        crate::log::debug("icons", &message);
        startup_warnings.insert(0, message.clone());
        runtime.show_notice(app, message);
    }
    if runtime.state.log_console() && crate::log::enabled() {
        runtime.set_console(app, true);
    }
    let menu_input = runtime.menu.input_adapter();
    // The toolbar mode is shell-global, so both bars share one input adapter
    // and the key closure always sees the bar that owns the open control.
    let toolbar_input = runtime.active_pane_mut().top_bar.input_adapter();
    let other = runtime.active_side().other();
    runtime.pane_mut(other).top_bar.share_input_adapter(&toolbar_input);
    let focus = runtime.view.focus_adapter();
    let gate = runtime.capture_gate.clone();
    let repeat = runtime.repeat_gate.clone();
    let type_search = runtime.type_search_gate.clone();
    let search_arrows = runtime.search_arrow_gate.clone();
    let pane_stops = runtime.pane_stops_gate.clone();
    let toast_gate = runtime.toast_gate.clone();
    let gesture_gate = runtime.gesture_gate.clone();
    let context_gate = runtime.context_gate.clone();
    let dialog_gate = runtime.dialog_gate.clone();
    input::install_input_handlers(
        app,
        &proxy,
        &menu_input,
        &toolbar_input,
        focus,
        runtime.keybindings.keymap(),
        gate,
        repeat,
        type_search,
        search_arrows,
        pane_stops,
        toast_gate,
        gesture_gate,
        context_gate,
        dialog_gate,
    );
    runtime.reload_bindings(app);
    if runtime.devices_probe {
        runtime.probe_devices(&proxy);
    }

    let mouse_proxy = proxy.clone();
    let mouse_toolbar = toolbar_input.clone();
    let mouse_context = runtime.context_gate.clone();
    app.on_mouse(move |_, event| {
        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            let _ = mouse_proxy.send(RuntimeEvent::RegionPress { column: event.x, row: event.y });
        }
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) && mouse_context.open() {
            let _ = mouse_proxy.send(RuntimeEvent::CloseContextMenu);
            return;
        }
        if event.kind == MouseEventKind::Up(MouseButton::Left) {
            if mouse_context.open() {
                let _ = mouse_proxy.send(RuntimeEvent::CloseContextMenu);
            } else if menu_input.is_active() {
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
        let _ = resolution_proxy.send(RuntimeEvent::ProtocolSettled);
    });

    let mode_proxy = proxy.clone();
    app.on_theme_mode(move |_, mode| {
        let mode = match mode {
            opentui::prelude::ThemeMode::Dark => ResolvedMode::Dark,
            opentui::prelude::ThemeMode::Light => ResolvedMode::Light,
        };
        let _ = mode_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalModeObserved(mode)));
    });

    let palette_proxy = proxy.clone();
    app.on_palette(move |_, palette| {
        let terminal = theme_adapter::terminal_input(Some(palette), None);
        let _ = palette_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)));
    });

    app.on_color_scheme(|cx| cx.app().refresh_palette());

    let focus_proxy = proxy.clone();
    app.on_terminal_focus(move |_, focused| {
        let _ = focus_proxy.send(RuntimeEvent::TerminalFocus(focused));
    });

    let paste_proxy = proxy.clone();
    app.on_paste(move |_, text| {
        let _ = paste_proxy.send(RuntimeEvent::InlinePaste(text.to_owned()));
    });

    let reply_proxy = proxy.clone();
    app.on_reply(move |cx, bytes| {
        let graphics = super::icons::graphics_support_from_app(cx.app());
        // The protocol alone is not enough: a raster keyed to the nominal cell
        // would miss the box the report is about to describe. The deadline
        // still covers a terminal that reports no pixel size at all.
        if super::icons::reports_graphics(graphics) && cx.app().pixel_resolution().is_some() {
            let _ = reply_proxy.send(RuntimeEvent::ProtocolSettled);
        }
        let _ = reply_proxy.send(RuntimeEvent::DndReply(bytes.to_vec()));
    });
    app.defer(|cx| {
        for frame in crate::dnd::protocol::enable_frames(&crate::dnd::machine_id::machine_id()) {
            let label = if frame.starts_with(b"\x1b]72;t=o") { "enable drag" } else { "enable drop" };
            let failed = !cx.app().write(&frame);
            crate::log::debug(
                "dnd",
                &format!("write {label} {} bytes{}", frame.len(), if failed { " failed" } else { "" }),
            );
        }
    });

    let settled = Arc::clone(&runtime.settled);
    let focus = Arc::clone(&runtime.focus);
    let icons_pending = Arc::clone(&runtime.icons_pending);
    let desktop_sent = Arc::clone(&runtime.desktop_sent);
    app.on_message(move |cx, event: &RuntimeEvent| runtime.handle(cx, event));

    ShellHandle { proxy, startup_warnings, settled, icons_pending, desktop_sent, focus }
}
