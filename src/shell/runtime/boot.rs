//! Runtime construction.
//!
//! [`ShellRuntime::new`] mounts the shell and starts its initial work; the
//! router and the effect sink live in the parent module.

use super::{
    App, AppProxy, Arc, Browser, CaptureGate, ClickState, ConfigWriter, Engine, GraphicsSupport, GridView, KeyBindings,
    ListView, Location, MenuView, NotificationApi, OpEventSink, ResolveState, RuntimeEvent, SaveState, ShellEvent,
    ShellLayout, ShellNotice, ShellNoticeKind, ShellRuntime, ShellStartup, ShellState, ShellView, SidebarView,
    StatusModel, Target, ThemeController, ThumbnailState, ToastGate, ToastView, TopBarView, effects, icons, input,
    navigation, places, theme_adapter, topbar, watch,
};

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
            listing_backend,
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
        view.apply_layout(ShellLayout::calculate(
            state.viewport(),
            state.sidebar_width(),
            state.preview_open(),
            state.preview_width(),
            state.terminal().height(),
        ));
        let terminal_open = state.terminal_open();
        view.set_terminal_visible(terminal_open);
        let embedded_terminal =
            super::terminal::EmbeddedTerminal::new(proxy, view.terminal_view(), terminal_open, &terminal_settings);
        // The launch theme must reach the shell before it spawns, through the
        // same path a live publish uses, or a fresh launch shows the default
        // terminal palette until the next theme switch.
        embedded_terminal.sync_theme(&resolved, state.transparent_bg());
        view.set_notice(state.notice());
        let initial_focus = state.focus_target();
        view.set_focus(initial_focus);

        let mut menu = MenuView::new(app, proxy, &open_theme, state.viewport(), ui.style());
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
            let _ = op_proxy.send(RuntimeEvent::Op(event));
        });
        let ops = Engine::new(1, op_sink);

        let icon_cache = performance.icon_cache();
        let mut icon_runtime = icons::build_icon_runtime(app, ui, icon_cache);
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

        let grid = GridView::new(app, proxy, resolved);
        let list = ListView::new(app, proxy, resolved);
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
        let history = navigation::seed_history(target);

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
        let mut runtime = Self {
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
            config_signature: None,
            config_file_signature: None,
            config_watch_error: false,
            resolve,
            browser: browser_state,
            places: places_state,
            places_environment,
            root_label,
            devices_probe,
            device_generation: 0,
            grid,
            list,
            sidebar: sidebar_view,
            keybindings,
            click_state: ClickState::None,
            dnd: crate::dnd::Dnd::new(),
            remote: super::dnd_remote::Remote::default(),
            dnd_timer: None,
            dnd_hover: None,
            dnd_hover_crumb: None,
            edge_scroll_timer: None,
            edge_scroll_cell: None,
            capture_gate: CaptureGate::new(),
            repeat_gate: input::RepeatGate::new(),
            type_search_gate: input::TypeSearchGate::new(browser.type_to_search()),
            search_arrow_gate: input::SearchArrowGate::new(browser.search_arrow_navigation()),
            proxy: proxy.clone(),
            search_timer: None,
            search_cancel: None,
            search_pool: None,
            listing_pool: None,
            listing_cancel: None,
            listing_backend,
            watch: watch::FolderWatch::off(),
            loading_timer: None,
            stats_timer: None,
            listing_generation: 0,
            stats_fetched: std::collections::BTreeSet::new(),
            stats_failed: std::collections::BTreeSet::new(),
            stats_in_flight: std::collections::BTreeSet::new(),
            stats_complete: false,
            stats_full_requested: false,
            stats_full_scan: false,
            stats_invalidated: false,
            settled: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            focus: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            device_pool: None,
            reaper: None,
            spinner_timer: None,
            spinner_frame: 0,
            hovered: None,
            history,
            top_bar,
            status: StatusModel::new(),
            status_timer: None,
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
            batches: std::collections::HashMap::new(),
            next_batch: 1,
            last_archive_format: crate::fs::archive::write::CompressChoice::default_choice(),
            clipboard: None,
            next_clipboard: 0,
            undo_history: crate::ops::History::default(),
            command_jobs: std::collections::HashMap::new(),
            pending_dialog: None,
            pending_entries: None,
            pending_commands: None,
            pending_create: None,
            test_generation: 0,
            picker_generation: 0,
            picker_jobs: None,
            props_generation: 0,
            props_jobs: None,
            props_followup: None,
            shut_down: false,
        };
        runtime.state.set_binding_errors(Vec::new());
        runtime.publish_focus(initial_focus);
        runtime.start_config_watch(app);
        runtime.refresh_folder_hints(app);
        let (visible, corner) = (runtime.state.overlay().visible(), runtime.state.overlay().corner());
        effects::overlay::apply(&mut runtime, app, visible, corner);
        runtime.sync_file_area(app);
        runtime.sync_watch(app);
        runtime.apply_browser_effect(app, effect);
        if runtime.places_environment.is_none() {
            runtime.show_notice(app, "No home folder is set; places are unavailable.".to_owned());
        }
        if let Some(message) = startup_notice {
            let notice = ShellNotice { message: message.to_owned(), kind: ShellNoticeKind::Startup };
            for effect in runtime.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
                runtime.apply_effect(app, effect);
            }
        }
        runtime
    }
}
