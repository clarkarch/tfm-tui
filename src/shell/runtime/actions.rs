//! Action routing from the key layer into the workspace.
//!
//! The installed key closure in [`super::input`] owns the framework gates;
//! this module owns what an [`Action`] does once it is dispatched: contextual
//! routing, file-area actions, sidebar movement, and the terminal intents.

use super::ShellRuntime;
use super::files::MoveDirection;
use super::input::TerminalIntent;
use super::notify_ops::OperationPlace;
use super::terminal::TerminalHost;
use crate::browser::{Event as BrowserEvent, FocusMove};
use crate::fs::location::Location;
use crate::keys::action::Action;
use crate::keys::presets::canonical_shortcut;
use crate::panes::layout::PaneSide;
use crate::places;
use crate::shell::state::{FocusTarget, ShellEvent, WorkspaceRegion};
use opentui::prelude::{App, Cx};

impl ShellRuntime {
    /// Reload the keymap layer and publish the live app-level shortcuts.
    pub(super) fn reload_bindings(&mut self, app: &App) {
        let table = self.state.key_config().binding_table();
        let errors = self.keybindings.reload(&app.proxy(), &table);
        self.state
            .set_binding_errors(errors.into_iter().map(|error| (error.action(), error.message().to_owned())).collect());
        let app_keys = table
            .entries()
            .filter(|(action, _)| action.is_app_level())
            .flat_map(|(action, shortcuts)| {
                shortcuts.iter().filter_map(move |shortcut| canonical_shortcut(shortcut).map(|s| (s, action)))
            })
            .collect();
        self.menu.set_app_keys(app_keys);
        let nav = table
            .entries()
            .filter(|(action, _)| {
                matches!(
                    action,
                    Action::MoveUp
                        | Action::MoveDown
                        | Action::MoveLeft
                        | Action::MoveRight
                        | Action::PageUp
                        | Action::PageDown
                        | Action::Open
                )
            })
            .flat_map(|(action, shortcuts)| {
                shortcuts.iter().filter_map(move |shortcut| canonical_shortcut(shortcut).map(|s| (s, action)))
            })
            .collect();
        self.dialog_gate.set_nav(nav);
        let duplicates = table.conflicts();
        if !duplicates.is_empty() {
            self.push_info(
                app,
                &format!("Duplicate shortcuts: the first shortcut wins for {}.", duplicates.join("; ")),
            );
        }
    }

    pub(super) fn dispatch_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        if let Some(menu) = self.state.context_menu().cloned() {
            if let Some(command) = builtin_for_action(action) {
                let targets = menu.targets().clone();
                for effect in self.state.transition(ShellEvent::CloseContextMenu) {
                    self.apply_effect(cx.app(), effect);
                }
                self.run_context_builtin(cx, command, &targets);
                return;
            }
            if action == Action::Quit {
                super::effects::quit::quit(self, cx);
                return;
            }
        }
        let focus = self.state.focus_target();
        // Input waits while the active file area runs its exit or entrance.
        // Global keys still pass, and a sidebar or preview focus keeps its own
        // movement.
        if file_input_waits(focus, self.file_transition_running(self.active_side()), action) {
            return;
        }
        if self.dispatch_contextual(cx, action, focus) {
            return;
        }
        if !action.is_app_level() {
            match focus {
                FocusTarget::Workspace(WorkspaceRegion::Files) => {}
                FocusTarget::Toolbar
                    if self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search) => {}
                FocusTarget::Workspace(WorkspaceRegion::Sidebar) => {
                    self.dispatch_sidebar_action(cx, action);
                    return;
                }
                _ => return,
            }
        }
        self.dispatch_file_action(cx, action);
    }

    /// Open or close the log console, remembering the focus to restore.
    ///
    /// The console owns its visibility, so this reads it instead of keeping a
    /// second copy. Only the widget to refocus on close is stored.
    pub(super) fn set_console(&mut self, app: &App, wanted: bool) {
        let console = app.console();
        if wanted {
            if !console.is_visible() {
                self.console_return_focus = app.focused();
                // Focusing the body makes the overlay's own keys work.
                console.focus();
            }
        } else if console.is_visible() {
            console.hide();
            if let Some(widget) = self.console_return_focus.take() {
                app.focus(&widget);
            }
        }
    }

    /// Route the actions that have their own focus rule. Returns whether the
    /// action was handled here.
    fn dispatch_contextual(&mut self, cx: &mut Cx<'_>, action: Action, focus: FocusTarget) -> bool {
        let app = cx.app();
        // Reloading places works from any workspace region, not just the grid.
        if action == Action::ReloadPlaces {
            if matches!(focus, FocusTarget::Workspace(_)) {
                self.reload_places(app);
            }
            return true;
        }
        // The preview owns its scrolling while it has focus.
        if focus == FocusTarget::Workspace(WorkspaceRegion::Preview)
            && let Some(scroll) = super::preview::scroll_action(action)
        {
            self.scroll_preview(scroll);
            return true;
        }
        // History and toolbar actions work from the file region; history also
        // works while a toolbar control owns focus, superseding it.
        match action {
            Action::HistoryBack => {
                if matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar) {
                    self.navigate_history(app, false);
                }
            }
            Action::HistoryForward => {
                if matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar) {
                    self.navigate_history(app, true);
                }
            }
            Action::PathEditor => {
                if focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
                    let draft = self.active_pane_mut().tabs.browser().location().label();
                    self.apply_state_event(cx, ShellEvent::OpenPathEditor { draft });
                }
            }
            Action::Sort => {
                if focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
                    let selected = self.active_pane_mut().tabs.browser().preferences().sort;
                    self.apply_state_event(cx, ShellEvent::OpenSortMenu { selected });
                }
            }
            Action::Search => {
                let search_box = self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search);
                if focus.accepts_type_search() {
                    if search_box {
                        self.close_search(cx);
                    } else {
                        let recursive = self.state.recursive_search();
                        self.open_search(cx, String::new(), recursive);
                    }
                } else if focus == FocusTarget::Toolbar && search_box {
                    self.close_search(cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Focus the first entry when the listing has no focus at all.
    ///
    /// Launch, a sidebar navigation, and an empty-area click all leave the
    /// listing unfocused on purpose. A file action that needs an entry calls
    /// this first instead of showing a highlight before the user touched one.
    fn seed_file_focus(&mut self, app: &App) {
        if matches!(self.active_pane_mut().tabs.browser().focus(), crate::browser::Focus::None) {
            self.apply_browser_event(app, crate::browser::Event::FocusFirst);
        }
    }

    /// Route one action while the file area owns focus.
    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch over every file-area action")]
    fn dispatch_file_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        let app = cx.app();
        // A launch or an empty-area click leaves the listing unfocused. The
        // entry actions seed the first entry so they have something to act on.
        if matches!(
            action,
            Action::Open
                | Action::ToggleSelection
                | Action::Properties
                | Action::OpenWith
                | Action::Run
                | Action::Bookmark
        ) {
            self.seed_file_focus(app);
        }
        match action {
            Action::Quit => super::effects::quit::quit(self, cx),
            Action::Restart => super::effects::restart::request(self, cx),
            Action::Menu | Action::Help => {
                if action == Action::Help && matches!(self.state.menu_view(), Some(crate::shell::state::MenuView::Help))
                {
                    self.apply_state_event(cx, ShellEvent::CloseMenu);
                } else {
                    let source = if action == Action::Help {
                        super::MenuOpenSource::Help
                    } else {
                        super::MenuOpenSource::Escape
                    };
                    let settings = self.theme.request().settings();
                    self.apply_state_event(cx, ShellEvent::OpenMenu { source, settings });
                }
            }
            Action::ToggleTerminal => self.apply_state_event(cx, ShellEvent::ToggleTerminal),
            Action::Run => self.run_selected(cx),
            Action::RunInTerminal => self.run_in_terminal(cx),
            Action::Bookmark => self.toggle_focused_bookmark(app),
            Action::TogglePreview => self.apply_state_event(cx, ShellEvent::TogglePreview),
            Action::ToggleSidebar => self.apply_state_event(cx, ShellEvent::ToggleSidebar),
            Action::DebugOverlay => self.apply_state_event(cx, ShellEvent::ToggleDebugOverlay),
            Action::Console => {
                // The opentui console owns its visibility and focus; a copy in
                // ShellState would be parallel state. Only the focus to give
                // back on close is kept here.
                if crate::log::enabled() {
                    let wanted = !cx.app().console().is_visible();
                    self.set_console(cx.app(), wanted);
                } else {
                    self.push_info(cx.app(), "Logging is off. Set a log level to use the console.");
                }
            }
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
            Action::OpenWith => match self.open_with_target() {
                Some(path) => self.open_picker(cx, path),
                None => self.push_info(app, "Select one file first."),
            },
            Action::Properties => match self.props_target() {
                Some(target) => self.open_properties(cx, target),
                None => self.push_info(app, "Select a file or folder first."),
            },
            Action::Copy => self.mark_clipboard(app, crate::desktop::clipboard::ClipboardMode::Copy),
            Action::Cut => self.mark_clipboard(app, crate::desktop::clipboard::ClipboardMode::Cut),
            Action::Paste => self.paste_clipboard(app),
            Action::Duplicate => self.duplicate_selection(app),
            Action::Trash => self.trash_or_delete(cx),
            Action::DeleteForever => {
                if self.refuse_archive_write(app, "Delete") {
                    return;
                }
                if self.operation_place() == OperationPlace::Trash {
                    self.delete_forever_selection(cx);
                } else {
                    self.push_info(app, "Can't delete permanently: open the Trash first.");
                }
            }
            Action::EmptyTrash => self.empty_trash_confirm(cx),
            Action::Restore => {
                if self.operation_place() == OperationPlace::Trash {
                    self.restore_selection(cx);
                } else {
                    self.push_info(app, "Can't restore: open the Trash first.");
                }
            }
            Action::Rename => self.rename_selection(cx),
            Action::NewFile => self.create_inline(cx, crate::shell::inline_edit::CreateKind::File),
            Action::NewFolder => self.create_inline(cx, crate::shell::inline_edit::CreateKind::Folder),
            Action::ExtractHere => self.extract_action(cx),
            Action::CompressTo => self.compress_action(cx),
            Action::Undo => self.undo_batch(cx),
            Action::Redo => self.redo_batch(cx),
            Action::ToggleSelection => self.apply_browser_event(app, BrowserEvent::ToggleSelection),
            Action::SelectAll => self.apply_browser_event(app, BrowserEvent::SelectAll),
            Action::InvertSelection => self.apply_browser_event(app, BrowserEvent::InvertSelection),
            Action::Parent => self.apply_browser_event(app, BrowserEvent::GoToParent),
            Action::NewTab => self.open_tab(app),
            Action::CloseTab => self.close_tab(cx, None),
            Action::NextTab => self.next_tab(app),
            Action::PreviousTab => self.previous_tab(app),
            Action::ToggleDualPane => {
                // The setting is the durable owner: update it, persist it, and
                // apply the layout in the same step.
                let enabled = !self.state.dual_pane();
                let effects = self.state.apply_config_change(crate::config::writer::ConfigChange::DualPane(enabled));
                self.set_dual_pane(app, enabled);
                self.apply_shell_effects(cx, effects);
            }
            Action::CopyToOtherPane => self.transfer_to_other_pane(app, false),
            Action::MoveToOtherPane => self.transfer_to_other_pane(app, true),
            Action::OpenInOtherPane => self.open_in_other_pane(cx),
            Action::SwitchPane => {
                if self.layout.split_visible() {
                    let outgoing = self.layout.resolved_active();
                    let next = outgoing.other();
                    self.clear_pane_selection(app, outgoing);
                    self.apply_state_event(cx, ShellEvent::FocusPane(next));
                }
            }
            Action::Home => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.push_info(app, "Can't open home: no home folder is set."),
            },
            Action::ToggleHidden => self.apply_browser_event(app, BrowserEvent::ToggleHiddenFiles),
            Action::Palette => self.open_palette(cx),
            Action::SwitchView => self.apply_browser_event(app, BrowserEvent::ToggleView),
            Action::RefreshListing => self.apply_browser_event(app, BrowserEvent::Refresh),
            Action::ZoomIn => self.apply_browser_event(app, BrowserEvent::ZoomIn),
            Action::ZoomOut => self.apply_browser_event(app, BrowserEvent::ZoomOut),
            Action::ReverseSort => self.apply_browser_event(app, BrowserEvent::ReverseSort),
            Action::Eject | Action::Mount | Action::Disconnect => self.dispatch_device_action(cx, action),
            other => self.push_info(app, &format!("{} isn't available yet.", other.label())),
        }
    }

    /// Open the focused folder, or a file's parent, in the other pane.
    ///
    /// The split is enabled first (seeding only on the first enable), then the
    /// other pane navigates and takes the keyboard.
    fn open_in_other_pane(&mut self, cx: &mut Cx<'_>) {
        let (location, selected) = match self.active_pane().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => {
                if crate::sys::stat::stat(path).is_ok_and(|stat| crate::sys::stat::is_dir(&stat)) {
                    (Location::Directory(path.clone()), None)
                } else {
                    (Location::Directory(path.parent().unwrap_or(path).to_path_buf()), Some(path.clone()))
                }
            }
            crate::browser::Focus::None => (self.active_pane().tabs.browser().location().clone(), None),
        };
        let other = self.open_location_in_other_pane(cx.app(), location, selected);
        self.apply_state_event(cx, ShellEvent::FocusPane(other));
    }

    /// Enable the split when needed, open one location in the other pane, and
    /// return that pane so the caller can focus it. A second enable never
    /// reseeds the remembered pane.
    pub(super) fn open_location_in_other_pane(
        &mut self,
        app: &App,
        location: Location,
        selected: Option<std::path::PathBuf>,
    ) -> PaneSide {
        // Open in other pane is a keyboard switch: the pane it leaves loses
        // its selection, unlike a pointer click into the other pane.
        let outgoing = self.active_side();
        self.clear_pane_selection(app, outgoing);
        if self.layout.is_split() {
            self.set_dual_pane(app, true);
        } else {
            // Enabling the split from an action is the same user-visible
            // setting flip as the toggle action: state, layout, and the saved
            // config must agree when later UI reads dual-pane mode.
            let effects = self.state.apply_config_change(crate::config::writer::ConfigChange::DualPane(true));
            self.set_dual_pane(app, true);
            for effect in effects {
                self.apply_effect(app, effect);
            }
        }
        let other = self.active_side().other();
        self.in_pane(app, other, false, |this| this.navigate_fresh(app, location, selected));
        other
    }

    /// Run the focused executable, or offer to make an executable-looking
    /// file executable first.
    fn run_selected(&mut self, cx: &mut Cx<'_>) {
        let app = cx.app();
        let path = match self.active_pane_mut().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => path.clone(),
            crate::browser::Focus::None => {
                self.push_info(app, "Select a file first.");
                return;
            }
        };
        self.run_path(cx, &path);
    }

    /// Run one file path, asking to add execute bits when it only looks
    /// executable.
    pub(super) fn run_path(&mut self, cx: &mut Cx<'_>, path: &std::path::Path) {
        let app = cx.app();
        let stat = match crate::sys::stat::stat(path) {
            Ok(stat) => stat,
            Err(error) => {
                self.push_error(app, &format!("Couldn't run {}: {error}.", crate::notify::text::path_name(path)));
                return;
            }
        };
        if crate::sys::stat::is_dir(&stat) {
            self.push_info(app, "Select a file to run.");
            return;
        }
        let mode = stat.st_mode & 0o7777;
        if mode & 0o111 != 0 {
            self.spawn_executable(app, path);
            return;
        }
        if crate::shell::properties::runnable(path, false) {
            let name = path
                .file_name()
                .map_or_else(|| crate::notify::text::path_name(path), |name| name.to_string_lossy().into_owned());
            self.open_confirm(
                cx,
                "Make executable?",
                &format!("{name} doesn't have execute permission yet."),
                "Run",
                super::dialogs::DialogFollowup::MakeExecutableAndRun(path.to_path_buf()),
            );
        } else {
            self.push_info(app, &format!("{} isn't executable.", crate::notify::text::path_name(path)));
        }
    }

    /// Spawn one executable directly and reap it on the shared pool.
    fn spawn_executable(&mut self, app: &App, path: &std::path::Path) {
        let mut command = std::process::Command::new(path);
        if let Some(parent) = path.parent() {
            command.current_dir(parent);
        }
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        match command.spawn() {
            Ok(child) => {
                self.reap_child(child);
                self.push_success(app, &format!("Running {}.", crate::notify::text::path_name(path)));
            }
            Err(error) => {
                self.push_error(app, &format!("Couldn't run {}: {error}.", crate::notify::text::path_name(path)));
            }
        }
    }

    /// Add execute bits and then run the confirmed file.
    pub(super) fn make_executable_and_run(&mut self, cx: &mut Cx<'_>, path: &std::path::Path) {
        let app = cx.app();
        let result = crate::sys::stat::lstat(path).and_then(|stat| {
            let mode = crate::fs::props::execute_on(stat.st_mode & 0o7777);
            let fd = crate::sys::file::open_read(path)?;
            crate::sys::file::fchmod(&fd, rustix::fs::Mode::from_raw_mode(mode))
        });
        match result {
            Ok(()) => self.spawn_executable(app, path),
            Err(error) => {
                self.push_error(
                    app,
                    &format!("Couldn't make {} executable: {error}.", crate::notify::text::path_name(path)),
                );
            }
        }
    }

    /// Toggle the focused folder bookmark from the keyboard.
    fn toggle_focused_bookmark(&mut self, app: &App) {
        let path = match self.active_pane_mut().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => path.clone(),
            crate::browser::Focus::None => {
                self.push_info(app, "Select a folder first.");
                return;
            }
        };
        let is_dir = crate::sys::stat::stat(&path).is_ok_and(|stat| crate::sys::stat::is_dir(&stat));
        if !is_dir {
            self.push_info(app, "Bookmark needs a folder.");
            return;
        }
        self.toggle_bookmark(app, &path);
    }

    /// Open the drawer at the focused item's parent and type its quoted path.
    fn run_in_terminal(&mut self, cx: &mut Cx<'_>) {
        let app = cx.app();
        self.seed_file_focus(app);
        let path = match self.active_pane_mut().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => path.clone(),
            crate::browser::Focus::None => {
                self.push_info(app, "Select an item first.");
                return;
            }
        };
        self.open_terminal(cx, TerminalIntent::Run(&path));
    }

    /// Open the drawer, reusing a live shell, then act on the path.
    ///
    /// The path is absolute, so a reused shell does not need to start in the
    /// item's parent. Only a drawer with no live shell is closed and reopened.
    pub(super) fn open_terminal(&mut self, cx: &mut Cx<'_>, intent: TerminalIntent<'_>) {
        if !self.state.terminal().enabled() {
            return;
        }
        if self.state.terminal_open() && self.terminal.is_open() {
            self.apply_state_event(cx, ShellEvent::FocusTerminal);
        } else {
            if self.state.terminal_open() {
                self.apply_state_event(cx, ShellEvent::CloseTerminal);
            }
            self.apply_state_event(cx, ShellEvent::ToggleTerminal);
        }
        let (path, submit) = match intent {
            TerminalIntent::Open => return,
            TerminalIntent::Paste(path) => (path, false),
            TerminalIntent::Run(path) => (path, true),
        };
        let line = crate::terminal::paste::command_text(path, submit);
        if let Err(message) = self.terminal.write(line.as_bytes()) {
            self.push_error(cx.app(), &format!("Couldn't open the terminal: {}", super::notify_ops::ended(&message)));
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
            Action::OpenWith => match self.open_with_place() {
                Some(path) => self.open_picker(cx, path),
                None => self.push_info(app, "Select one file first."),
            },
            Action::Properties => match self.open_with_place() {
                Some(path) => self.open_properties(cx, crate::shell::properties::PropsTarget::Single(path)),
                None => self.push_info(app, "Select a file or folder first."),
            },
            Action::Bookmark => match self.open_with_place() {
                Some(path) => self.toggle_bookmark(app, &path),
                None => self.push_info(app, "Select a folder first."),
            },
            Action::Eject | Action::Mount | Action::Disconnect => self.dispatch_device_action(cx, action),
            Action::MoveLeft | Action::MoveRight | Action::RangeLeft | Action::RangeRight => {
                self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
                // A place click left the listing unfocused. Handing the keyboard
                // to the file area seeds its first entry so the file keys have a
                // start, while a click on empty space keeps it unfocused.
                self.seed_file_focus(app);
            }
            _ => {}
        }
    }
}

fn builtin_for_action(action: Action) -> Option<crate::config::BuiltinCommand> {
    use crate::config::BuiltinCommand;
    Some(match action {
        Action::Open => BuiltinCommand::Open,
        Action::Copy => BuiltinCommand::Copy,
        Action::Cut => BuiltinCommand::Cut,
        Action::Paste => BuiltinCommand::Paste,
        Action::Duplicate => BuiltinCommand::Duplicate,
        Action::Rename => BuiltinCommand::Rename,
        Action::Trash => BuiltinCommand::Trash,
        Action::Restore => BuiltinCommand::Restore,
        Action::DeleteForever => BuiltinCommand::DeleteForever,
        Action::EmptyTrash => BuiltinCommand::EmptyTrash,
        Action::NewFile => BuiltinCommand::NewFile,
        Action::NewFolder => BuiltinCommand::NewFolder,
        Action::SelectAll => BuiltinCommand::SelectAll,
        Action::Run => BuiltinCommand::Run,
        Action::Bookmark => BuiltinCommand::Bookmark,
        _ => return None,
    })
}

/// Whether one action must wait for the active file transition.
///
/// Only the file area and its toolbar wait. Global keys and another region's
/// movement keep working, and nothing waits once the transition settles.
fn file_input_waits(focus: FocusTarget, running: bool, action: Action) -> bool {
    running
        && !action.is_app_level()
        && matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar)
}

#[cfg(test)]
mod tests {
    use super::file_input_waits;
    use crate::keys::action::Action;
    use crate::shell::state::{FocusTarget, WorkspaceRegion};

    #[test]
    fn file_input_waits_for_the_transition_but_global_keys_do_not() {
        let files = FocusTarget::Workspace(WorkspaceRegion::Files);
        assert!(file_input_waits(files, true, Action::MoveDown), "navigation waits");
        assert!(file_input_waits(files, true, Action::NextTab), "a tab switch waits");
        assert!(!file_input_waits(files, true, Action::Quit), "a global key still runs");
        assert!(!file_input_waits(files, true, Action::Menu), "the menu still opens");
        assert!(!file_input_waits(files, false, Action::MoveDown), "the same key works after settle");
        assert!(
            !file_input_waits(FocusTarget::Workspace(WorkspaceRegion::Sidebar), true, Action::MoveDown),
            "the sidebar keeps its own movement"
        );
    }
    fn send_event(app: &opentui::testing::TestApp, event: crate::shell::runtime::RuntimeEvent) {
        app.proxy().send(event).expect("the event sends");
        app.advance(std::time::Duration::ZERO);
    }

    #[test]
    fn run_executes_an_executable_file() {
        use super::super::tests::{TempTree, thumbnail_runtime};
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;
        use opentui::testing::TestApp;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let marker = tree.root.join("ran");
        let script = tree.root.join("run.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).expect("script writes");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode set");
        let _runtime = thumbnail_runtime(&app, &tree);
        send_event(&app, RuntimeEvent::Action(Action::Run));
        assert!(app.wait_until(Duration::from_secs(2), || marker.exists()), "the script ran");
    }

    #[test]
    fn run_make_executable_confirm_chmods_then_runs() {
        use super::super::tests::{TempTree, thumbnail_runtime};
        use crate::keys::action::Action;
        use crate::shell::dialog::DialogKind;
        use crate::shell::runtime::RuntimeEvent;
        use opentui::testing::TestApp;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let marker = tree.root.join("ran");
        let script = tree.root.join("run.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).expect("script writes");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).expect("mode set");
        let runtime = thumbnail_runtime(&app, &tree);
        send_event(&app, RuntimeEvent::Action(Action::Run));
        assert!(
            matches!(
                runtime.borrow().state.dialog().map(crate::shell::dialog::Dialog::kind),
                Some(DialogKind::Confirm { .. })
            ),
            "the confirm opens for a runnable file without execute bits"
        );
        assert!(runtime.borrow().state.dialog().is_some());
        send_event(&app, RuntimeEvent::DialogActivate(1));
        assert!(app.wait_until(Duration::from_secs(2), || marker.exists()), "the script ran after chmod");
        let mode = std::fs::metadata(&script).expect("metadata").permissions().mode() & 0o777;
        assert_ne!(mode & 0o111, 0, "execute bits were added");
    }

    #[test]
    fn bookmark_action_toggles_the_focused_folder() {
        use super::super::tests::{TempTree, thumbnail_runtime};
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;
        use opentui::testing::TestApp;
        use std::time::Duration;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::create_dir(tree.root.join("folder")).expect("folder creates");
        let _runtime = thumbnail_runtime(&app, &tree);
        send_event(&app, RuntimeEvent::Action(Action::Bookmark));
        let bookmarks = tree.places().config_home().join("gtk-3.0/bookmarks");
        assert!(
            app.wait_until(Duration::from_secs(2), || std::fs::read_to_string(&bookmarks)
                .is_ok_and(|text| text.contains("folder"))),
            "bookmark file updated"
        );
        send_event(&app, RuntimeEvent::Action(Action::Bookmark));
        assert!(
            app.wait_until(Duration::from_secs(2), || std::fs::read_to_string(&bookmarks)
                .map_or(true, |text| !text.contains("folder"))),
            "bookmark removed"
        );
    }

    #[test]
    fn properties_and_open_with_seed_an_unfocused_listing() {
        use super::super::tests::{TempTree, thumbnail_runtime};
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;
        use opentui::testing::TestApp;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"x").expect("file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        send_event(&app, RuntimeEvent::Action(Action::Properties));
        assert!(
            runtime.borrow().state.dialog().and_then(crate::shell::dialog::Dialog::properties).is_some(),
            "Properties seeds the first entry instead of reporting no selection"
        );
        app.proxy().send(RuntimeEvent::State(crate::shell::state::ShellEvent::CloseDialog)).expect("close");
        app.advance(std::time::Duration::ZERO);
        send_event(&app, RuntimeEvent::Action(Action::OpenWith));
        assert!(
            runtime.borrow().state.dialog().and_then(crate::shell::dialog::Dialog::picker).is_some(),
            "Open With seeds the first entry too"
        );
    }

    #[test]
    fn device_actions_reach_the_place_handler_instead_of_the_generic_fallback() {
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;
        use opentui::testing::TestApp;
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        app.proxy().send(RuntimeEvent::Action(Action::Mount)).expect("mount sends");
        app.advance(std::time::Duration::ZERO);
        let runtime = runtime.borrow();
        let text = runtime
            .notify
            .model()
            .toasts()
            .iter()
            .map(|toast| format!("{} {}", toast.title(), toast.message()))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Select a place in the sidebar first") || text.contains("already mounted"), "{text}");
        assert!(!text.contains("Mount isn't available yet"), "{text}");
    }

    #[test]
    fn every_action_dispatches_without_the_unavailable_fallback() {
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;
        use opentui::testing::TestApp;
        for action in Action::all() {
            let app = TestApp::new(120, 24);
            let tree = super::super::tests::TempTree::new();
            let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
            runtime.borrow_mut().restart_exec = std::sync::Arc::new(|_plan| std::io::Error::other("test"));
            app.proxy().send(RuntimeEvent::Action(action)).expect("the action sends");
            app.advance(std::time::Duration::ZERO);
            let text = runtime
                .borrow()
                .notify
                .model()
                .toasts()
                .iter()
                .map(|toast| format!("{} {}", toast.title(), toast.message()))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!text.contains("isn't available yet"), "{} fell through: {text}", action.command_name());
        }
    }

    #[test]
    fn open_in_other_pane_syncs_the_dual_pane_setting() {
        use crate::fs::location::Location;
        use opentui::testing::TestApp;
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let _ = runtime.borrow_mut().open_location_in_other_pane(&app, Location::Directory(tree.root.clone()), None);
        assert!(runtime.borrow().layout.split_visible());
        assert!(runtime.borrow().state.dual_pane(), "the setting follows the layout");
    }
}
