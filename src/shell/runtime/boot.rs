//! Runtime construction.
//!
//! [`ShellRuntime::new`] mounts the shell and starts its initial work; the
//! router and the effect sink live in the parent module.
//!
//! The ops engine starts with a single worker, so every operation is
//! serialized behind the one ahead of it: a long copy delays a later trash,
//! rename, or create. This is deliberate for now (one ordered undo history and
//! one batch settle order); a second worker would need the batches to stop
//! assuming that order.

use super::{
    App, AppProxy, Arc, Browser, CaptureGate, ConfigWriter, Engine, GraphicsSupport, GridView, KeyBindings, ListView,
    Location, MenuView, NotificationApi, OpEventSink, ResolveState, RuntimeEvent, SaveState, ShellEvent, ShellNotice,
    ShellNoticeKind, ShellRuntime, ShellStartup, ShellState, ShellView, SidebarView, Target, ThemeController,
    ThumbnailState, ToastGate, ToastView, TopBarView, effects, icons, input, navigation, places, theme_adapter, topbar,
};
use crate::panes::layout::PaneSide;

impl ShellRuntime {
    #[allow(clippy::too_many_lines, reason = "one startup sequence keeps every mount and guard in order")]
    pub(super) fn new(app: &App, target: &Target, proxy: &AppProxy, startup: ShellStartup<'_>) -> Self {
        let ShellStartup {
            settings,
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            terminal: terminal_settings,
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
            listing_backend,
            desktop,
        } = startup;
        // Extra preview grammars register lazily; each query compiles the first
        // time a preview shows its language, never here at boot.
        crate::preview::syntax::register();
        let state = ShellState::new_with_settings(
            super::super::layout::ShellViewport { width: app.size().0, height: app.size().1 },
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            terminal_settings.clone(),
            keys.clone(),
            status_bar,
            advanced,
            performance,
            notifications,
            context_menu,
            animations,
            fun,
        );
        let palette = app.palette();
        let terminal = theme_adapter::terminal_input(palette.as_ref(), app.theme_mode());
        let theme = ThemeController::new(settings, terminal);
        let resolution = theme.theme();
        let resolved = *resolution.theme();
        let open_theme = theme_adapter::to_opentui(&resolved, state.transparent_bg());
        app.set_theme(open_theme);

        let mut view = ShellView::new(
            app,
            target,
            proxy,
            ui.style(),
            ui.transparent_bg(),
            resolved,
            status_bar,
            &terminal_settings,
        );
        view.apply_theme(open_theme);
        view.show_sidebar_title(state.sidebar().title());
        // The resize handles read the drawer's visibility, so it must be
        // mounted before the first layout, not after it.
        let terminal_open = state.terminal_open();
        view.set_terminal_visible(terminal_open);
        view.set_resize_enabled(state.resize_edges());
        view.apply_layout(state.layout(), state.viewport(), false);
        let embedded_terminal =
            super::terminal::EmbeddedTerminal::new(proxy, app, view.terminal_view(), terminal_open, &terminal_settings);
        // The launch theme must reach the shell before it spawns, through the
        // same path a live publish uses, or a fresh launch shows the default
        // terminal palette until the next theme switch.
        embedded_terminal.sync_theme(&resolved, state.transparent_bg());
        view.set_notice(state.notice());
        let initial_focus = state.focus_target();
        view.set_focus(initial_focus, PaneSide::First);

        let mut menu = MenuView::new(app, proxy, &open_theme, &keys, state.viewport(), ui.style());
        menu.apply_theme(open_theme);
        menu.set_visible(false);
        let mut context_view = super::super::context_menu_view::ContextMenuView::new(app, &open_theme);
        context_view.apply_ui_style(ui.style());
        super::super::context_menu_view::attach_outside(&context_view.root_view(), proxy);
        let context_gate = super::super::context_menu_view::ContextMenuGate::new();
        let mut dialog_view = super::super::dialog_view::DialogView::new(app, proxy, &open_theme);
        dialog_view.apply_ui_style(ui.style());
        let dialog_gate = super::super::dialog_view::DialogGate::new();

        let mut notify = NotificationApi::new(notifications);
        notify.set_focused(true);
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let _ = notify.set_border(crate::shell::notify_view::toast_border(ui.style()), &measure);
        let toasts = ToastView::new(app, proxy, ui.style());
        let desktop_sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let op_proxy = proxy.clone();
        let op_sink: OpEventSink = Arc::new(move |event| {
            // An op settle must never be dropped: a lost one leaves its batch
            // stuck forever, so retry while the bounded proxy queue is full.
            super::listing::send_must_deliver(&op_proxy, RuntimeEvent::Op(event));
        });
        let ops = Engine::new(1, op_sink);

        let icon_cache = performance.icon_cache();
        let mut icon_runtime = icons::build_icon_runtime(app, ui, icon_cache, resolved.accent);
        view.sync_terminal_close(&mut icon_runtime, icons);
        let icons_pending = icon_runtime.pending_counter();
        let graphics = icons::graphics_support_from_app(app);
        let cell = icon_runtime.metrics().cell();
        let mut thumbs = ThumbnailState::new(
            proxy,
            performance.thumbnails(),
            browser.thumbnail_fit(),
            performance.thumbnail_file_cap(),
            performance.thumbnail_cache(),
            icons.uses_glyphs(),
            matches!(graphics, GraphicsSupport::TextOnly),
        );
        thumbs.set_cell(cell.width(), cell.height());
        icon_runtime.set_raster_workers(thumbs.cpu(), proxy.clone());

        let grid = GridView::new(app, proxy, resolved, PaneSide::First);
        let list = ListView::new(app, proxy, resolved, PaneSide::First);
        view.mount_file_area(PaneSide::First, grid.widget(), list.widget());
        let sidebar_view = SidebarView::new(app, proxy);
        view.mount_sidebar(sidebar_view.widget());
        let top_bar = TopBarView::new(app, proxy, &open_theme, PaneSide::First);
        view.mount_top_bar(PaneSide::First, top_bar.widget());
        let tab_strip = crate::shell::tab_strip_view::TabStripView::new(app, proxy, PaneSide::First);
        view.mount_tab_strip(PaneSide::First, tab_strip.widget());
        let (browser_state, effect) = Browser::start_with_selection(
            Location::Directory(target.directory.clone()),
            browser.preferences(),
            target.selected.clone(),
        );
        let history = navigation::seed_history(target);
        let first_tabs = crate::panes::tabs::TabSet::new(browser_state, history);
        // The second pane starts as a full copy: its own tab set, views, and
        // jobs. The first enable seeds it from the active pane, and later
        // enables keep wherever the user took it.
        let second_tabs = first_tabs.clone();
        let second_grid = GridView::new(app, proxy, resolved, PaneSide::Second);
        let second_list = ListView::new(app, proxy, resolved, PaneSide::Second);
        view.mount_file_area(PaneSide::Second, second_grid.widget(), second_list.widget());
        let second_top_bar = TopBarView::new(app, proxy, &open_theme, PaneSide::Second);
        view.mount_top_bar(PaneSide::Second, second_top_bar.widget());
        let second_tab_strip = crate::shell::tab_strip_view::TabStripView::new(app, proxy, PaneSide::Second);
        view.mount_tab_strip(PaneSide::Second, second_tab_strip.widget());

        let (places_state, places_environment) = places::bootstrap_places(places, sidebar.visibility());

        // The root crumb shows the machine's name in production; an injected
        // label keeps the bar deterministic.
        let root_label = topbar::resolve_root_label(root_label);

        let writer = config_location.map(|location| Arc::new(ConfigWriter::new(location)));
        let save = SaveState::new(proxy.clone());
        let resolve = ResolveState::new();
        // The boot path calls `reload_bindings` below, which records the
        // registration diagnostics, so the initial list is discarded here.
        let (keybindings, _) = KeyBindings::new(proxy, &keys.binding_table());
        let post = effects::post::PostProcessing::new(app, state.fun(), view.post_layer_widget());
        let mut runtime = Self {
            app: app.clone(),
            state,
            view,
            terminal: embedded_terminal,
            menu,
            context_view,
            context_gate,
            dialog_view,
            dialog_gate,
            theme,
            published_theme: resolved,
            icon_runtime,
            thumbs,
            preview: super::preview::PreviewState::new(),
            writer,
            save,
            config_watch: None,
            config_retry: None,
            reset_save: None,
            session_timer: None,
            session_generation: 0,
            session_pool: None,
            config_signature: None,
            config_file_signature: None,
            config_watch_error: false,
            config_warnings: Vec::new(),
            resolve,
            panes: [
                super::pane::PaneRuntime::new(first_tabs, grid, list, top_bar, tab_strip),
                super::pane::PaneRuntime::new(second_tabs, second_grid, second_list, second_top_bar, second_tab_strip),
            ],
            layout: crate::panes::layout::PaneLayoutState::new(crate::panes::layout::PaneLayout::Single),
            pane_stops_gate: input::PaneStopsGate::new(crate::panes::layout::PaneStops::default()),
            places: places_state,
            places_environment,
            root_label,
            devices_probe,
            device_generation: 0,
            sidebar: sidebar_view,
            keybindings,
            dnd: crate::dnd::Dnd::new(),
            resize: crate::shell::resize::ResizeGesture::default(),
            remote: super::dnd_remote::Remote::default(),
            dnd_timer: None,
            dnd_hover: None,
            dnd_hover_crumb: None,
            edge_scroll_timer: None,
            edge_scroll_cell: None,
            capture_gate: CaptureGate::new(),
            console_return_focus: None,
            repeat_gate: input::RepeatGate::new(),
            type_search_gate: input::TypeSearchGate::new(browser.type_to_search()),
            search_arrow_gate: input::SearchArrowGate::new(browser.search_arrow_navigation()),
            proxy: proxy.clone(),
            listing_backend,
            settled: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            focus: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            device_pool: None,
            reaper: None,
            memory_timer: None,
            icons_pending,
            notify,
            toasts,
            toast_gate: ToastGate::new(),
            gesture_gate: super::gesture::GestureGate::new(),
            toast_expiry: std::collections::HashMap::new(),
            toast_collapse: std::collections::HashMap::new(),
            desktop_sent,
            ops,
            credential: crate::shell::credential::CredentialGate::new(),
            credential_pool: None,
            credential_probe_generation: 0,
            credential_validate_generation: 0,
            credential_cancel: None,
            credential_under: None,
            open_pool: None,
            open_generation: 0,
            open_pending: std::collections::HashSet::new(),
            batches: std::collections::HashMap::new(),
            next_batch: 1,
            restart: effects::restart::Request::default(),
            restart_exec: Arc::new(crate::restart::exec),
            last_archive_format: crate::fs::archive::write::CompressChoice::default_choice(),
            clipboard: None,
            next_clipboard: 0,
            clipboard_request: None,
            next_clipboard_request: 0,
            #[cfg(test)]
            last_clipboard_publication: None,
            undo_history: crate::ops::History::default(),
            clock: Arc::new(super::journal::epoch_ms),
            journal: super::journal::JournalPersistence::new(proxy.clone()),
            command_jobs: std::collections::HashMap::new(),
            pending_dialog: None,
            pending_entries: None,
            pending_commands: None,
            pending_create: Vec::new(),
            test_generation: 0,
            picker_generation: 0,
            picker_jobs: None,
            props_generation: 0,
            props_jobs: None,
            props_cancel: None,
            props_followup: None,
            props_pending_chmod: None,
            shut_down: false,
            post,
            update_runner: crate::update::run::UpdateRunner::system(),
            update_pool: None,
            desktop_environment: desktop.environment,
            desktop_runner: desktop.runner,
            desktop_executable: desktop.executable,
            desktop_pool: None,
            desktop_enabled: desktop.enabled,
        };
        runtime.state.set_binding_errors(Vec::new());
        runtime.publish_focus(initial_focus);
        runtime.start_config_watch(app);
        runtime.refresh_folder_hints(app);
        let (visible, corner) = (runtime.state.overlay().visible(), runtime.state.overlay().corner());
        effects::overlay::apply(&mut runtime, app, visible, corner);
        let _ = effects::post::refresh(&mut runtime);
        effects::icon::sync(&mut runtime, app);
        runtime.sync_file_area(app);
        runtime.sync_watch(app);
        let restored = runtime.state.restore_session() && !target.explicit && runtime.restore_session(app);
        if !restored {
            runtime.apply_browser_effect(app, effect);
        }
        // The setting is authoritative at startup: a restored split cannot
        // override a configured single pane, and a configured split shows the
        // remembered second pane after a single-pane session.
        runtime.set_dual_pane(app, runtime.state.dual_pane());
        runtime.journal_boot();
        runtime.sweep_orphan_temps();
        if runtime.places_environment.is_none() {
            runtime.show_notice(app, "No home folder is set; places are unavailable.".to_owned());
        }
        if let Some(message) = startup_notice {
            let notice = ShellNotice { message: message.to_owned(), kind: ShellNoticeKind::Startup };
            for effect in runtime.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
                runtime.apply_effect(app, effect);
            }
        }
        if runtime.desktop_enabled {
            runtime.start_desktop_offer(app);
        }
        runtime
    }
}
