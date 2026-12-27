//! Right-click menu opening, activation, and painting.
//!
//! The browser or sidebar freezes the targets, the pure model builds the rows,
//! and this module only wires the layers. Activation closes first, then runs.
//!
//! ## Invariants
//!
//! - A right click on an unselected item replaces the selection; a selected
//!   item keeps it.
//! - A background right click keeps the selection and focuses the file area.
//! - Only one frozen target set exists.
//! - Activation closes the menu before any command runs.
//! - A passthrough click reaches the region under the pointer: the terminal,
//!   the tab strip, a file row, a sidebar place, the top bar, the status bar,
//!   the preview, or the empty file area.
//! - A built-in action runs against the frozen target set.

use super::ShellRuntime;
use super::input::TerminalIntent;
use crate::config::context_menu::{BuiltinCommand, MenuSurface};
use crate::fs::location::Location;
use crate::places::PlaceTarget;
use crate::shell::context_menu::{Activation, Build, ContextMenu, MenuTargets};
use crate::shell::properties::PropsTarget;
use crate::shell::state::ShellEvent;
use crate::shell::tab_strip_view::TabInput;
use opentui::prelude::{App, Cx};
use std::time::Duration;

impl ShellRuntime {
    /// Handles one right click while a menu is open.
    pub(super) fn handle_context_retarget(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !self.state.context_settings().enabled() {
            return;
        }
        let inside = self.context_menu_contains(cx, column, row);
        if inside {
            for effect in self.state.transition(ShellEvent::CloseContextMenu) {
                self.apply_effect(cx.app(), effect);
            }
            return;
        }
        for effect in self.state.transition(ShellEvent::CloseContextMenu) {
            self.apply_effect(cx.app(), effect);
        }
        if let Some(index) = self.active_pane_mut().grid.index_for_point(column, row) {
            self.handle_context_click(cx, index, column, row);
        } else if let Some(index) = self.active_pane_mut().list.index_for_point(column, row) {
            self.handle_context_click(cx, index, column, row);
        } else if let Some(index) = self.sidebar.place_for_point(column, row) {
            self.handle_context_place(cx, index, column, row);
        } else if let Some(click) = self.active_pane_mut().top_bar.control_for_point(column, row) {
            self.handle_top_bar_click(cx, click);
        } else if self.view.status_contains_point(column, row).is_some() {
            super::dispatch::status::bar_click(self, cx.app());
        } else if self.active_pane_mut().grid.contains_point(column, row)
            || self.active_pane_mut().list.contains_point(column, row)
        {
            self.handle_context_empty(cx, column, row);
        }
    }

    fn context_menu_contains(&self, cx: &Cx<'_>, column: u16, row: u16) -> bool {
        self.state.context_menu().is_some_and(|menu| {
            crate::shell::context_menu_view::menu_contains(
                menu,
                self.state.context_settings(),
                self.state.ui_style(),
                cx.app().size(),
                column,
                row,
            )
        })
    }

    /// Handles one left click outside the open menu: dismiss it, then let the
    /// click reach the widget under the pointer instead of only closing.
    pub(super) fn handle_context_passthrough(
        &mut self,
        cx: &mut Cx<'_>,
        column: u16,
        row: u16,
        modifiers: opentui::prelude::Modifiers,
    ) {
        if self.context_menu_contains(cx, column, row) {
            for effect in self.state.transition(ShellEvent::CloseContextMenu) {
                self.apply_effect(cx.app(), effect);
            }
            return;
        }
        for effect in self.state.transition(ShellEvent::CloseContextMenu) {
            self.apply_effect(cx.app(), effect);
        }
        if self.view.terminal_contains_point(column, row) {
            self.apply_state_event(cx, ShellEvent::FocusTerminal);
        } else if let Some(index) = self.active_pane_mut().tab_strip.chip_at(column, row) {
            self.handle_tab_input(cx, TabInput::Activate { index });
        } else if let Some(index) = self.active_pane_mut().grid.index_for_point(column, row) {
            self.handle_file_click(cx, index, modifiers, column, row);
        } else if let Some(index) = self.active_pane_mut().list.index_for_point(column, row) {
            self.handle_file_click(cx, index, modifiers, column, row);
        } else if let Some(index) = self.sidebar.place_for_point(column, row) {
            self.handle_place_click(cx, index);
        } else if let Some(click) = self.active_pane_mut().top_bar.control_for_point(column, row) {
            self.handle_top_bar_click(cx, click);
        } else if self.view.status_contains_point(column, row).is_some() {
            super::dispatch::status::bar_click(self, cx.app());
        } else if self.view.preview_contains_point(column, row) {
            self.apply_state_event(cx, ShellEvent::FocusRegion(super::WorkspaceRegion::Preview));
        } else if self.active_pane_mut().grid.contains_point(column, row)
            || self.active_pane_mut().list.contains_point(column, row)
        {
            self.apply_state_event(cx, ShellEvent::FocusRegion(super::WorkspaceRegion::Files));
            self.apply_browser_event(cx.app(), crate::browser::Event::EmptyAreaClick);
        }
    }

    /// Handles one right click on a file tile or row.
    ///
    /// A right click during a navigation can land on a row that was already
    /// unmounted, so the entry is resolved from the pressed cell too.
    pub(super) fn handle_context_click(&mut self, cx: &mut Cx<'_>, index: usize, column: u16, row: u16) {
        if !self.state.context_settings().enabled() {
            return;
        }
        // An archive member is read-only and its path is synthetic, so the
        // file-area right-click menu has nothing valid to offer there.
        if self.active_pane_mut().tabs.browser().location().is_archive().is_some() {
            return;
        }
        let Some(path) = self.pressed_entry(index, column, row) else {
            self.open_empty_context(cx, column, row);
            return;
        };
        let clicked_dir = self
            .active_pane()
            .tabs
            .browser()
            .visible_entries()
            .iter()
            .find(|entry| entry.path == path)
            .is_some_and(|entry| entry.is_directory());
        self.apply_browser_event(cx.app(), crate::browser::Event::ContextClick { path: path.clone() });
        let trash = self.current_directory_is_trash();
        let surface = if trash { MenuSurface::Trash } else { MenuSurface::Files };
        // Keep the clicked item first so Open targets it, and so the menu
        // actions list the clicked item before the rest of the selection.
        let mut items: Vec<_> =
            self.active_pane_mut().tabs.browser().selection().iter().filter(|entry| **entry != path).cloned().collect();
        items.insert(0, path.clone());
        let title = title_for(&items);
        self.open_context(cx, surface, MenuTargets::Items(items), Some(path), clicked_dir, title, (column, row));
    }

    /// Handles one right click on the empty file-area background.
    pub(super) fn handle_context_empty(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        if !self.state.context_settings().enabled() {
            return;
        }
        // No file-area menu inside an archive: the background is read-only too.
        if self.active_pane_mut().tabs.browser().location().is_archive().is_some() {
            return;
        }
        self.open_empty_context(cx, column, row);
    }

    fn open_empty_context(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        self.apply_state_event(cx, ShellEvent::FocusRegion(super::WorkspaceRegion::Files));
        // A background right click keeps the selection (Nautilus behavior);
        // the left click is the one that clears it.
        let location = self.active_pane().tabs.browser().location().clone();
        let (surface, directory, title) = match location {
            Location::Directory(path) => {
                if self.current_directory_is_trash() {
                    (MenuSurface::Trash, Some(path.clone()), "Trash".to_owned())
                } else {
                    (MenuSurface::Background, Some(path.clone()), path.display().to_string())
                }
            }
            Location::Recent => (MenuSurface::Background, None, "Recent".to_owned()),
            Location::Starred => (MenuSurface::Background, None, "Starred".to_owned()),
            other @ Location::Archive { .. } => (MenuSurface::Background, None, super::files::location_name(&other)),
        };
        self.open_context(cx, surface, MenuTargets::EmptyArea { directory }, None, false, title, (column, row));
    }

    /// Handles one right click on a sidebar place.
    pub(super) fn handle_context_place(&mut self, cx: &mut Cx<'_>, index: usize, column: u16, row: u16) {
        if !self.state.context_settings().enabled() {
            return;
        }
        let Some(place) = self.places.place_at(index) else {
            return;
        };
        self.apply_state_event(cx, ShellEvent::FocusRegion(super::WorkspaceRegion::Sidebar));
        let (open, destination, trash, device) = match &place.target {
            PlaceTarget::Unmounted { device } => (None, None, false, Some(device.clone())),
            PlaceTarget::Openable(location) => {
                let trash = matches!(location, Location::Directory(path) if self.is_trash_path(path));
                // Trash gets Empty Trash instead of Paste, like the old app:
                // a pasted file would land without trash metadata.
                let destination = if let Location::Directory(path) = location
                    && !trash
                    && crate::sys::stat::writable(path).unwrap_or(false)
                {
                    Some(path.clone())
                } else {
                    None
                };
                (Some(location.clone()), destination, trash, None)
            }
        };
        let title = place.label.clone();
        self.open_context(
            cx,
            MenuSurface::Sidebar,
            MenuTargets::Place { open, destination, trash, device },
            None,
            false,
            title,
            (column, row),
        );
    }

    #[allow(clippy::too_many_arguments, reason = "one surface, target, click, and anchor describe the menu")]
    fn open_context(
        &mut self,
        cx: &mut Cx<'_>,
        surface: MenuSurface,
        targets: MenuTargets,
        clicked: Option<std::path::PathBuf>,
        clicked_dir: bool,
        title: String,
        anchor: (u16, u16),
    ) {
        if !self.state.context_settings().enabled() {
            return;
        }
        // The inline editor is a separate layer, so replacing the mode alone
        // would leave it painted and inert. Cancel it (and drop a create
        // placeholder) before the menu opens.
        if self.state.inline_edit().is_some() {
            for effect in self.state.transition(ShellEvent::CancelInline) {
                self.apply_effect(cx.app(), effect);
            }
        }
        let viewport = cx.app().size();
        let read_only = self.active_pane().tabs.browser().location().is_archive().is_some();
        let built = ContextMenu::build(Build {
            document: self.state.context_settings(),
            bindings: self.state.key_config(),
            surface,
            targets,
            clicked,
            clicked_dir,
            title,
            anchor,
            viewport,
            clipboard_len: self.clipboard.as_ref().map_or(0, crate::shell::runtime::notify_ops::Clipboard::len),
            read_only,
        });
        let mut menu = built.menu;
        menu.set_anchor(anchor.0, anchor.1, viewport.0);
        for effect in self.state.transition(ShellEvent::OpenContextMenu { menu }) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Paints the open menu.
    pub(super) fn sync_context_menu(&mut self, app: &App) {
        let Some(menu) = self.state.context_menu().cloned() else {
            self.context_view.hide();
            self.context_gate.set(false);
            return;
        };
        self.context_gate.set(true);
        let document = self.state.context_settings().clone();
        let resolved = self.published_theme;
        let settings = self.state.icons();
        let viewport = app.size();
        // Split the borrows the view needs: the icon engine and the view are
        // independent fields.
        let icons = &mut self.icon_runtime;
        let phase = self.state.context_menu_phase().unwrap_or(crate::shell::state::OverlayPhase::Open);
        self.context_view.set_phase(phase);
        self.context_view.set_animation_spec(self.state.animation_spec(crate::config::AnimationSurface::ContextMenu));
        self.context_view.sync(app, &menu, &document, &resolved, icons, settings, &self.proxy, viewport);
    }

    /// Hides the menu layer.
    pub(super) fn hide_context_menu(&mut self) {
        self.context_view.hide();
        self.context_gate.set(false);
    }

    /// Moves, hovers, or selects the context menu cursor.
    pub(super) fn context_state(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        for effect in self.state.transition(event) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Activates a row: close first, then run.
    pub(super) fn activate_context(
        &mut self,
        cx: &mut Cx<'_>,
        area: crate::shell::context_menu::MenuArea,
        index: Option<usize>,
    ) {
        if self.state.context_menu_phase().is_some_and(crate::shell::state::OverlayPhase::is_closing) {
            return;
        }
        let Some(menu) = self.state.context_menu_mut() else {
            return;
        };
        let activation = menu.activate(area, index);
        let Some(activation) = activation else {
            self.sync_context_menu(cx.app());
            return;
        };
        if let Activation::Submenu(_) = activation {
            self.sync_context_menu(cx.app());
            return;
        }
        for effect in self.state.transition(ShellEvent::CloseContextMenu) {
            self.apply_effect(cx.app(), effect);
        }
        self.run_activation(cx, activation);
    }

    fn run_activation(&mut self, cx: &mut Cx<'_>, activation: Activation) {
        match activation {
            Activation::Builtin(command, targets) => self.run_builtin(cx, command, &targets),
            Activation::Custom(id, targets) => self.run_custom_command(cx, id, &targets),
            Activation::Submenu(_) => {}
            Activation::Customize(surface) => self.open_menu_editor(cx, surface),
        }
    }

    /// Runs one built-in against frozen menu targets.
    pub(super) fn run_context_builtin(&mut self, cx: &mut Cx<'_>, command: BuiltinCommand, targets: &MenuTargets) {
        self.run_builtin(cx, command, targets);
    }

    fn open_menu_editor(&mut self, cx: &mut Cx<'_>, surface: MenuSurface) {
        let settings = self.theme.request().settings();
        for effect in self.state.transition(ShellEvent::OpenMenu { source: super::MenuOpenSource::Help, settings }) {
            self.apply_effect(cx.app(), effect);
        }
        for effect in self.state.transition(ShellEvent::ActivateRoot(crate::shell::state::RootMenuItem::Settings)) {
            self.apply_effect(cx.app(), effect);
        }
        for effect in
            self.state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::ContextMenu))
        {
            self.apply_effect(cx.app(), effect);
        }
        // The editor is opened for this category, so put the row pane in focus
        // instead of leaving the category list as the keyboard target.
        for effect in self.state.transition(ShellEvent::FocusRow) {
            self.apply_effect(cx.app(), effect);
        }
        for effect in self.state.transition(ShellEvent::SetContextSurface(surface)) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Opens one menu target.
    ///
    /// `Open With Default App` always hands the target to the desktop handler.
    /// Plain Open stays tfm-first: a place navigates, and a clicked entry runs
    /// the browser open, which navigates a directory and lets a tfm-owned
    /// viewer claim a file before the desktop handler.
    /// Route the two archive rows after applying their clicked targets.
    fn run_archive_builtin(&mut self, cx: &mut Cx<'_>, command: BuiltinCommand, targets: &MenuTargets) {
        self.apply_targets(cx.app(), targets);
        match command {
            BuiltinCommand::Extract => self.extract_action(cx),
            BuiltinCommand::Compress => self.compress_action(cx),
            _ => {}
        }
    }

    fn open_target(&mut self, app: &App, command: BuiltinCommand, targets: &MenuTargets) {
        if command == BuiltinCommand::OpenWithDefault {
            if let Some(path) = click_target(targets) {
                self.open_in_default_app(app, &path);
            }
        } else if let MenuTargets::Place { open: Some(location), .. } = targets {
            self.navigate_fresh(app, location.clone(), None);
        } else if let Some(path) = click_target(targets) {
            self.apply_browser_event(app, crate::browser::Event::Click { path });
            self.apply_browser_event(app, crate::browser::Event::OpenFocused);
        }
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive builtin table keeps every row together")]
    fn run_builtin(&mut self, cx: &mut Cx<'_>, command: BuiltinCommand, targets: &MenuTargets) {
        let app = cx.app();
        match command {
            BuiltinCommand::Open | BuiltinCommand::OpenWithDefault => self.open_target(app, command, targets),
            BuiltinCommand::Preview => {
                if !self.state.preview_open() {
                    for effect in self.state.transition(ShellEvent::TogglePreview) {
                        self.apply_effect(app, effect);
                    }
                }
                self.apply_state_event(cx, ShellEvent::FocusRegion(crate::shell::state::WorkspaceRegion::Files));
            }
            BuiltinCommand::Copy => {
                self.apply_targets(app, targets);
                self.mark_clipboard(app, crate::desktop::clipboard::ClipboardMode::Copy);
            }
            BuiltinCommand::Cut => {
                self.apply_targets(app, targets);
                self.mark_clipboard(app, crate::desktop::clipboard::ClipboardMode::Cut);
            }
            BuiltinCommand::Paste => {
                if let MenuTargets::Place { destination: Some(path), .. } = targets {
                    self.navigate_fresh(app, Location::Directory(path.clone()), None);
                }
                self.paste_clipboard(app);
            }
            BuiltinCommand::Duplicate => {
                self.apply_targets(app, targets);
                self.duplicate_selection(app);
            }
            BuiltinCommand::Trash => {
                self.apply_targets(app, targets);
                self.trash_or_delete(cx);
            }
            BuiltinCommand::NewFile | BuiltinCommand::NewFolder => {
                self.create_inline(
                    cx,
                    if command == BuiltinCommand::NewFile {
                        crate::shell::inline_edit::CreateKind::File
                    } else {
                        crate::shell::inline_edit::CreateKind::Folder
                    },
                );
            }
            BuiltinCommand::SelectAll => self.apply_browser_event(app, crate::browser::Event::SelectAll),
            BuiltinCommand::Restore => self.restore_selection(cx),
            BuiltinCommand::DeleteForever => {
                self.apply_targets(app, targets);
                self.delete_forever_selection(cx);
            }
            BuiltinCommand::EmptyTrash => self.empty_trash_confirm(cx),
            BuiltinCommand::Rename => {
                self.apply_targets(app, targets);
                self.rename_selection(cx);
            }
            BuiltinCommand::Extract | BuiltinCommand::Compress => self.run_archive_builtin(cx, command, targets),
            BuiltinCommand::OpenWithOther => {
                if let Some(path) = click_target(targets) {
                    self.open_picker(cx, path);
                }
            }
            BuiltinCommand::OpenInNewTab => {
                if let Some(path) = click_target(targets) {
                    let app = cx.app();
                    self.open_tab_at(app, Location::Directory(path), None);
                }
            }
            BuiltinCommand::OpenInNewPane => {
                if let Some(path) = click_target(targets) {
                    let other = self.open_location_in_other_pane(cx.app(), Location::Directory(path), None);
                    self.apply_state_event(cx, ShellEvent::FocusPane(other));
                }
            }
            BuiltinCommand::Properties => match targets {
                MenuTargets::EmptyArea { directory: Some(path) }
                | MenuTargets::Place { destination: Some(path), .. } => {
                    self.open_properties(cx, PropsTarget::Single(path.clone()));
                }
                MenuTargets::Items(many) => {
                    if let [one] = many.as_slice() {
                        self.open_properties(cx, PropsTarget::Single(one.clone()));
                    } else {
                        self.open_properties(cx, PropsTarget::Multi(many.clone().into()));
                    }
                }
                MenuTargets::EmptyArea { directory: None } | MenuTargets::Place { destination: None, .. } => {
                    self.push_info(app, "Can't show properties: this item has no path.");
                }
            },
            BuiltinCommand::Mount => {
                let effects = self.places.transition(crate::places::Event::Activate);
                self.apply_places_effects(app, effects);
            }
            BuiltinCommand::OpenInTerminal | BuiltinCommand::OpenTerminalHere | BuiltinCommand::RunInTerminal => {
                // A terminal opened from an archive starts in the archive
                // file's real parent; a member URI is never a cwd.
                let target = match self.active_pane_mut().tabs.browser().location().is_archive() {
                    Some((file, _)) => file.parent().map(|parent| (parent.to_path_buf(), TerminalRequest::Open)),
                    None => terminal_target(command, targets),
                };
                let Some((directory, request)) = target else {
                    self.push_info(app, "Can't open the terminal: the target has no folder.");
                    return;
                };
                self.navigate_fresh(app, Location::Directory(directory), None);
                let intent = match &request {
                    TerminalRequest::Open => TerminalIntent::Open,
                    TerminalRequest::Paste(path) => TerminalIntent::Paste(path),
                    TerminalRequest::Run(path) => TerminalIntent::Run(path),
                };
                self.open_terminal(cx, intent);
            }
            BuiltinCommand::Header | BuiltinCommand::NoActions | BuiltinCommand::Customize => {}
            _ => self.push_info(app, &format!("{} isn't available yet.", command.label())),
        }
    }

    fn run_custom_command(&mut self, cx: &mut Cx<'_>, id: crate::config::CustomCommandId, targets: &MenuTargets) {
        let Some(command) = self.state.context_settings().command(id).cloned() else {
            self.push_error(cx.app(), "Can't run the command: it was removed.");
            return;
        };
        let Some(home) = self.places_environment.as_ref().map(|environment| environment.home().to_owned()) else {
            self.push_error(cx.app(), "Couldn't run the command: the home folder is not set.");
            return;
        };
        let location = self.active_pane().tabs.browser().location().clone();
        let cwd = match location {
            Location::Directory(path) => path,
            Location::Recent | Location::Starred => home.clone(),
            Location::Archive { .. } => location.real_parent().unwrap_or_else(|| home.clone()),
        };
        let all: Vec<std::path::PathBuf> = match command.targets {
            crate::config::CommandTargets::None => vec![cwd.clone()],
            crate::config::CommandTargets::Folder => vec![
                click_target(targets)
                    .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
                    .unwrap_or_else(|| cwd.clone()),
            ],
            crate::config::CommandTargets::Each | crate::config::CommandTargets::All => targets.items().to_vec(),
        };
        if all.is_empty() {
            self.push_info(cx.app(), "The command was skipped: it needs an item.");
            return;
        }
        let runs: Vec<std::path::PathBuf> = if command.targets == crate::config::CommandTargets::All {
            all.first().cloned().into_iter().collect()
        } else {
            all.clone()
        };
        let mut specs = Vec::new();
        for path in runs {
            let expand = crate::config::context_menu::ExpandTarget {
                path,
                cwd: cwd.clone(),
                home: home.clone(),
                paths: all.clone(),
            };
            let expanded = if command.shell {
                crate::config::context_menu::expand_shell(&command, &expand)
            } else {
                crate::config::context_menu::expand_argv(&command, &expand)
            };
            let Ok(expanded) = expanded else {
                self.push_error(cx.app(), "Couldn't run the command: it has an unknown field.");
                return;
            };
            specs.push(crate::ops::CommandSpec::new(
                expanded.argv,
                expanded.directory,
                match command.mode {
                    crate::config::CommandMode::Background => crate::ops::CommandMode::Background,
                    crate::config::CommandMode::Capture => crate::ops::CommandMode::Capture,
                    crate::config::CommandMode::Detached => crate::ops::CommandMode::Detached,
                },
                Duration::from_millis(u64::from(command.timeout_ms)),
            ));
        }
        if command.confirm {
            let text = specs.first().map_or_else(String::new, |spec| {
                if command.shell {
                    spec.argv.get(2).map_or_else(String::new, |line| line.to_string_lossy().into_owned())
                } else {
                    spec.argv.iter().map(|word| word.to_string_lossy()).collect::<Vec<_>>().join(" ")
                }
            });
            self.pending_commands = Some(specs);
            self.open_confirm(cx, "Run this command?", &text, "Run", super::dialogs::DialogFollowup::Command);
            return;
        }
        self.submit_command_specs(cx.app(), specs, &command.label);
    }

    pub(super) fn submit_command_specs(&mut self, app: &App, specs: Vec<crate::ops::CommandSpec>, label: &str) {
        for spec in specs {
            let handle = self
                .ops
                .submit(crate::ops::Job::Command(crate::ops::CommandJob::new(spec)), crate::work::Priority::Visible(0));
            self.command_jobs.insert(handle.id(), label.to_owned());
        }
        self.push_info(app, &format!("Running '{label}' in the background."));
    }

    fn apply_targets(&mut self, app: &App, targets: &MenuTargets) {
        let MenuTargets::Items(paths) = targets else {
            return;
        };
        self.apply_browser_event(app, crate::browser::Event::SetSelection(paths.clone()));
    }

    fn current_directory_is_trash(&self) -> bool {
        matches!(self.active_pane().tabs.browser().location(), Location::Directory(path) if self.is_trash_path(path))
    }

    pub(super) fn is_trash_path(&self, path: &std::path::Path) -> bool {
        let Some(environment) = self.places_environment.as_ref() else {
            return false;
        };
        let home = environment.home();
        let data_home = environment.data_home();
        let Ok(table) = crate::sys::mounts::MountTable::read() else {
            return path == crate::fs::trash::TrashRoot::home(data_home).files;
        };
        crate::fs::trash::all_roots(home, data_home, &table)
            .iter()
            .any(|root| crate::fs::trash::is_root_path(root, path))
    }
}

fn click_target(targets: &MenuTargets) -> Option<std::path::PathBuf> {
    let MenuTargets::Items(paths) = targets else {
        return None;
    };
    paths.first().cloned()
}

/// What a terminal command does once the drawer is open.
enum TerminalRequest {
    /// Open or focus the shell only.
    Open,
    /// Paste the path without submitting it.
    Paste(std::path::PathBuf),
    /// Type the path and press Enter.
    Run(std::path::PathBuf),
}

/// The directory a terminal command opens in, and what it does with the path.
fn terminal_target(command: BuiltinCommand, targets: &MenuTargets) -> Option<(std::path::PathBuf, TerminalRequest)> {
    match targets {
        MenuTargets::Items(paths) => {
            let path = paths.first()?;
            let clicked_dir = crate::sys::stat::stat(path).is_ok_and(|stat| crate::sys::stat::is_dir(&stat));
            let directory = if clicked_dir {
                path.clone()
            } else {
                path.parent().map_or_else(|| path.clone(), std::path::Path::to_path_buf)
            };
            let request = match command {
                BuiltinCommand::RunInTerminal => TerminalRequest::Run(path.clone()),
                BuiltinCommand::OpenInTerminal => TerminalRequest::Paste(path.clone()),
                _ => TerminalRequest::Open,
            };
            Some((directory, request))
        }
        MenuTargets::EmptyArea { directory: Some(directory) }
        | MenuTargets::Place { destination: Some(directory), .. } => Some((directory.clone(), TerminalRequest::Open)),
        MenuTargets::EmptyArea { directory: None } | MenuTargets::Place { destination: None, .. } => None,
    }
}

fn title_for(paths: &[std::path::PathBuf]) -> String {
    match paths {
        [] => String::new(),
        [one] => one.file_name().map_or_else(|| one.display().to_string(), |name| name.to_string_lossy().into_owned()),
        many => format!("{} items", many.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::topbar::RootLabel;
    use super::{Build, ContextMenu, MenuTargets, ShellRuntime};
    use crate::config::MenuSurface;
    use crate::icons::runtime::GraphicsSupport;
    use crate::launch::Target;
    use crate::places::PlacesEnvironment;
    use crate::shell::runtime::{RuntimeEvent, ShellStartup, SystemListingBackend};
    use crate::shell::state::ShellEvent;
    use crate::theme::ThemeSettings;
    use opentui::prelude::{Modifiers, Widget};
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    /// A shell runtime over an injected empty directory, as the runtime tests
    /// build it.
    fn runtime(app: &TestApp, root: &Path, home: &Path) -> Rc<RefCell<ShellRuntime>> {
        let settings = ThemeSettings::default();
        let target = Target { directory: root.to_path_buf(), selected: None, explicit: false };
        let places = PlacesEnvironment::new(home.to_path_buf(), home.join(".config"));
        let runtime = Rc::new(RefCell::new(ShellRuntime::new(
            app,
            &target,
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: crate::icons::IconSettings::default(),
                browser: crate::config::browser::BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: crate::keys::config::KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(places),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
            },
        )));
        runtime.borrow_mut().terminal.replace_shell(Box::new(super::super::terminal::TestShell));
        let handler = Rc::clone(&runtime);
        app.on_message(move |cx, event| {
            if let Ok(mut runtime) = handler.try_borrow_mut() {
                runtime.handle(cx, event);
            }
        });
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
            runtime.refresh_thumbnail_policy(app);
        }
        for _ in 0..1000 {
            app.advance(Duration::from_millis(5));
            if matches!(runtime.borrow().active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        runtime
    }

    fn menu() -> ContextMenu {
        let document = crate::config::ContextMenuSettings::default();
        ContextMenu::build(Build {
            document: &document,
            bindings: &crate::keys::config::KeyConfig::default(),
            surface: MenuSurface::Files,
            targets: MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu
    }

    #[test]
    fn a_passthrough_click_reaches_the_tab_strip() {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("tfm-context-passthrough-{id}"));
        let home = std::env::temp_dir().join(format!("tfm-context-passthrough-{id}-home"));
        std::fs::create_dir_all(&root).expect("the root creates");
        std::fs::create_dir_all(home.join(".config")).expect("the places home creates");

        let app = TestApp::new(120, 24);
        let runtime = runtime(&app, &root, &home);
        runtime.borrow_mut().open_tab(&app);
        runtime.borrow_mut().open_tab(&app);
        let _ = app.render();
        let active = runtime.borrow().active_side();
        assert_eq!(runtime.borrow().pane(active).tabs.active_index(), 2);

        app.proxy().send(RuntimeEvent::State(ShellEvent::OpenContextMenu { menu: menu() })).expect("the menu opens");
        app.advance(Duration::ZERO);
        let _ = app.render();
        assert!(runtime.borrow().state.context_menu().is_some(), "the context menu is open");

        let (column, row) = {
            let runtime = runtime.borrow();
            let strip = &runtime.pane(active).tab_strip;
            let rect = strip.widget().rect();
            let row = crate::shell::layout::screen_cell(rect.screen_y);
            let start = crate::shell::layout::screen_cell(rect.screen_x);
            let end = start.saturating_add(crate::shell::layout::screen_cell(f64::from(rect.width)));
            (start..end)
                .find(|column| strip.chip_at(*column, row) == Some(0))
                .map(|column| (column, row))
                .expect("the first chip resolves a cell")
        };

        app.proxy()
            .send(RuntimeEvent::ContextPassThrough { column, row, modifiers: Modifiers::NONE })
            .expect("the passthrough sends");
        app.advance(Duration::ZERO);

        assert_eq!(runtime.borrow().pane(active).tabs.active_index(), 0, "the click reached the tab strip");

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(home);
    }
}
