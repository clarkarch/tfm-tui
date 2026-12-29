//! The embedded terminal behind the drawer: its widget, PTY adapter, and paste seam.
//!
//! ## Ownership
//!
//! [`EmbeddedTerminal`] owns the mounted [`TerminalView`], one [`Session`], and
//! one [`Shell`] spawn seam. The session machine lives in
//! [`crate::terminal::session`]; this module only executes its effects against
//! the widget and the PTY. It is the framework boundary, so it may hold the
//! widget's `Rc`-backed handle.
//!
//! ## Invariants
//!
//! - Only a visible drawer with a running shell is a drop target, so a closed
//!   drawer never swallows a drop.
//! - A late exit is settled by session id: the handler reports the id it was
//!   spawned with, and the session ignores any other id.
//! - A spawn failure is never reported as running: the session enters
//!   `Failed` only after the spawn call returned an error.
//! - One paste line is one shell-quoted word per path, joined by spaces, and a
//!   drop appends one space so the command stays editable.

use super::RuntimeEvent;
use crate::config::{TerminalSettings, TransparentBg};
use crate::terminal::palette::osc_palette;
use crate::terminal::paste::paste_text;
use crate::terminal::session::{Effect, Event, Exit, Phase, Session};
use crate::theme::ResolvedTheme;
use opentui::prelude::{App, AppProxy, TerminalView, Widget};
use opentui::pty::{self, Pty};
#[cfg(test)]
use std::cell::Cell;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

/// What a fresh shell resets before it starts: leave the alternate screen,
/// disable mouse and bracketed-paste modes, show the cursor, reset attributes,
/// and clear the screen with its scrollback.
const SESSION_RESET: &[u8] =
    b"\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?25h\x1b[0m\x1b[2J\x1b[3J\x1b[H";

/// The terminal a drop can paste into.
pub(crate) trait TerminalHost {
    /// Whether the drawer is open with a running shell.
    fn is_open(&self) -> bool;
    /// Paste these paths into the terminal; `false` when nothing can take them.
    fn paste_paths(&mut self, paths: &[PathBuf]) -> bool;
}

/// One notice the adapter could not deliver itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    /// The error text.
    pub(crate) message: String,
}

/// The one spawn boundary for a terminal session.
///
/// Production uses [`ForkShell`]; tests use a recording double, so the default
/// suite never forks a shell.
pub(crate) trait Shell {
    /// Start a shell in `cwd` for session `id`.
    fn spawn(&mut self, cwd: &Path, id: u64) -> Result<(), String>;
    /// Write bytes to the shell's input.
    fn write(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Hang up the shell's process group.
    fn kill(&mut self);
    /// Use this program for the next spawn, or `$SHELL` for `None`.
    fn set_program(&mut self, _program: Option<&str>) {}
}

/// The real shell: the PTY wired to a [`TerminalView`].
///
/// The adapter owns the [`Pty`] handle rather than leaving it inside the
/// widget: closing takes and drops the handle, so a closed session retains no
/// process handle, and each exit callback carries the id it was spawned with.
struct ForkShell {
    app: App,
    view: TerminalView,
    exit_proxy: AppProxy,
    program: Option<PathBuf>,
    pty: Rc<RefCell<Option<(u64, Pty)>>>,
    next: u64,
}

impl ForkShell {
    fn new(app: &App, proxy: &AppProxy, view: TerminalView, program: Option<PathBuf>) -> Self {
        let pty: Rc<RefCell<Option<(u64, Pty)>>> = Rc::new(RefCell::new(None));
        let input: Weak<RefCell<Option<(u64, Pty)>>> = Rc::downgrade(&pty);
        view.on_data(move |_cx, bytes, _source| {
            if let Some(slot) = input.upgrade()
                && let Some((_, pty)) = slot.borrow().as_ref()
            {
                let _ = pty.write(bytes);
            }
        });
        let resized: Weak<RefCell<Option<(u64, Pty)>>> = Rc::downgrade(&pty);
        view.on_terminal_resize(move |_cx, cols, rows| {
            if let Some(slot) = resized.upgrade()
                && let Some((_, pty)) = slot.borrow().as_ref()
            {
                let _ = pty.resize(cols, rows);
            }
        });
        Self { app: app.clone(), view, exit_proxy: proxy.clone(), program, pty, next: 0 }
    }
}

impl Shell for ForkShell {
    fn spawn(&mut self, cwd: &Path, id: u64) -> Result<(), String> {
        let mut command = match &self.program {
            Some(program) => std::process::Command::new(program),
            None => pty::shell(),
        };
        command.current_dir(cwd);
        self.next = self.next.saturating_add(1);
        let seq = self.next;
        // A failed spawn leaves no old handle behind either.
        *self.pty.borrow_mut() = None;
        let (cols, rows) = self.view.terminal_size();
        let output = self.view.clone();
        let proxy = self.exit_proxy.clone();
        let slot: Weak<RefCell<Option<(u64, Pty)>>> = Rc::downgrade(&self.pty);
        let pty = Pty::spawn(&self.app, command, cols, rows)
            .map_err(|error| error.to_string())?
            .on_output(move |_cx, bytes| {
                output.write(bytes);
            })
            .on_exit(move |_cx, status| {
                if let Some(slot) = slot.upgrade() {
                    let mut current = slot.borrow_mut();
                    if current.as_ref().is_some_and(|(live, _)| *live == seq) {
                        *current = None;
                    }
                }
                let _ = proxy.send(RuntimeEvent::TerminalExited { id, status: Exit::from_status(status) });
            });
        *self.pty.borrow_mut() = Some((seq, pty));
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let pty = self.pty.borrow();
        match pty.as_ref() {
            Some((_, pty)) => pty.write(bytes).map_err(|error| error.to_string()),
            None => Err("The shell isn't running.".to_owned()),
        }
    }

    fn kill(&mut self) {
        let handle = { self.pty.borrow_mut().take() };
        if let Some((_, pty)) = handle {
            let _ = pty.kill();
            drop(pty);
        }
    }

    fn set_program(&mut self, program: Option<&str>) {
        self.program = program.map(PathBuf::from);
    }
}

/// The drawer's real terminal session.
#[allow(clippy::struct_excessive_bools, reason = "visibility, theme sync, and paste are independent")]
pub(crate) struct EmbeddedTerminal {
    view: TerminalView,
    session: Session,
    shell: Box<dyn Shell>,
    visible: bool,
    /// Whether a theme publish also writes the shell palette.
    theme_sync: bool,
    /// Whether a drawer drop pastes quoted paths.
    paste_on_drop: bool,
    /// The last palette and transparency pushed into the widget, for tests.
    #[cfg(test)]
    last_sync: Cell<Option<(ResolvedTheme, TransparentBg)>>,
}

impl EmbeddedTerminal {
    /// Build the production adapter around one mounted terminal view.
    pub(super) fn new(
        proxy: &AppProxy,
        app: &App,
        view: TerminalView,
        visible: bool,
        settings: &TerminalSettings,
    ) -> Self {
        let shell = ForkShell::new(
            app,
            proxy,
            view.clone(),
            (!settings.shell().is_empty()).then(|| PathBuf::from(settings.shell())),
        );
        let mut terminal = Self::with_shell(proxy, view, Box::new(shell), visible);
        terminal.theme_sync = settings.theme_sync();
        terminal.paste_on_drop = settings.paste_on_drop();
        terminal
    }

    /// Build an adapter around one spawn seam.
    fn with_shell(proxy: &AppProxy, view: TerminalView, shell: Box<dyn Shell>, visible: bool) -> Self {
        let focus_proxy = proxy.clone();
        view.on_focus(move |_cx, focused| {
            if focused {
                let _ = focus_proxy.send(RuntimeEvent::TerminalPaneFocus);
            }
        });
        Self {
            view,
            session: Session::new(),
            shell,
            visible,
            theme_sync: true,
            paste_on_drop: true,
            #[cfg(test)]
            last_sync: Cell::new(None),
        }
    }

    /// Follow the drawer's visibility without touching the session.
    pub(crate) const fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Open or refocus a shell in `cwd`.
    pub(crate) fn open(&mut self, cwd: PathBuf) -> Vec<Notice> {
        let effects = self.session.transition(Event::Open { cwd });
        self.apply(effects)
    }

    /// Close the session and hang up its process group.
    pub(crate) fn close(&mut self) -> Vec<Notice> {
        let effects = self.session.transition(Event::Close);
        self.apply(effects)
    }

    /// Report one shell exit, settled by id.
    pub(crate) fn exited(&mut self, id: u64, status: Exit) -> Vec<Notice> {
        let effects = self.session.transition(Event::Exited { id, status });
        self.apply(effects)
    }

    /// Give the terminal widget focus.
    pub(crate) fn focus(&self) {
        self.view.focus();
    }

    /// Write bytes to the running shell.
    pub(crate) fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        if !self.session.phase().is_running() {
            return Err("The shell isn't running.".to_owned());
        }
        self.shell.write(bytes)
    }

    /// Write text to the running shell through the terminal's paste encoder.
    pub(crate) fn paste(&mut self, text: &str) -> Result<(), String> {
        let bytes = self.view.encode_paste(text);
        self.write(&bytes)
    }

    /// Write the OSC palette when theme sync is on and follow the background mode.
    pub(crate) fn sync_theme(&self, theme: &ResolvedTheme, transparent_bg: TransparentBg) {
        if self.theme_sync {
            let background = crate::shell::theme_adapter::canvas_color(theme, transparent_bg);
            self.view.write(osc_palette(theme, background).as_bytes());
        }
        self.view.transparent_background(transparent_bg == TransparentBg::Force);
        #[cfg(test)]
        self.last_sync.set(Some((*theme, transparent_bg)));
    }

    /// Follow the live terminal settings that need no remount.
    pub(crate) fn apply_settings(&mut self, settings: &TerminalSettings) {
        self.theme_sync = settings.theme_sync();
        self.paste_on_drop = settings.paste_on_drop();
        self.shell.set_program((!settings.shell().is_empty()).then_some(settings.shell()));
    }

    /// Whether a shell process is live. Tests observe this; the runtime
    /// reads the session phase directly.
    #[cfg(test)]
    pub(crate) const fn is_running(&self) -> bool {
        self.session.phase().is_running()
    }

    /// Whether the kept final screen belongs to an exited shell.
    pub(crate) const fn is_exited(&self) -> bool {
        matches!(self.session.phase(), Phase::Exited { .. })
    }

    /// Execute one effect list, recursing through spawn settlement.
    fn apply(&mut self, effects: Vec<Effect>) -> Vec<Notice> {
        let mut notices = Vec::new();
        for effect in effects {
            match effect {
                Effect::Spawn { id, cwd } => {
                    // A new shell reuses the emulator, so the old shell's
                    // screen, scrollback, and modes must not survive it.
                    self.view.write(SESSION_RESET);
                    let settled = match self.shell.spawn(&cwd, id) {
                        Ok(()) => Event::Spawned { id },
                        Err(message) => Event::SpawnFailed { id, message },
                    };
                    let next = self.session.transition(settled);
                    notices.append(&mut self.apply(next));
                }
                Effect::Teardown => self.shell.kill(),
                Effect::Focus => self.focus(),
                Effect::Notice { message } => notices.push(Notice { message }),
            }
        }
        notices
    }

    /// The drawer header: the starting directory, or how the shell ended.
    pub(crate) fn title(&self) -> String {
        match self.session.phase() {
            Phase::Closed => "Terminal".to_owned(),
            Phase::Starting { cwd, .. } | Phase::Running { cwd, .. } => format!("Terminal · {}", cwd.display()),
            Phase::Exited { status, .. } => format!("Terminal · {}", status.label()),
            Phase::Failed { message, .. } => format!("Terminal · couldn't start: {message}"),
        }
    }
}

#[cfg(test)]
impl EmbeddedTerminal {
    /// Replace the spawn seam so a runtime test never forks a shell.
    pub(crate) fn replace_shell(&mut self, shell: Box<dyn Shell>) {
        self.shell = shell;
    }

    /// The last palette and transparency pushed into the widget.
    pub(crate) fn last_theme_sync(&self) -> Option<(ResolvedTheme, TransparentBg)> {
        self.last_sync.get()
    }
}

/// A spawn seam for runtime tests: every call succeeds and nothing is kept.
#[cfg(test)]
pub(crate) struct TestShell;

#[cfg(test)]
impl Shell for TestShell {
    fn spawn(&mut self, _cwd: &Path, _id: u64) -> Result<(), String> {
        Ok(())
    }

    fn write(&mut self, _bytes: &[u8]) -> Result<(), String> {
        Ok(())
    }

    fn kill(&mut self) {}
}

impl TerminalHost for EmbeddedTerminal {
    fn is_open(&self) -> bool {
        self.visible && self.session.phase().is_running()
    }

    fn paste_paths(&mut self, paths: &[PathBuf]) -> bool {
        if paths.is_empty() || !self.is_open() || !self.paste_on_drop {
            return false;
        }
        let line = format!("{} ", paste_text(paths));
        if self.paste(&line).is_err() {
            return false;
        }
        self.focus();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{EmbeddedTerminal, ForkShell, Shell, TerminalHost};
    use crate::config::TransparentBg;
    use crate::shell::runtime::RuntimeEvent;
    use crate::terminal::session::{Exit, Phase};
    use opentui::prelude::TerminalView;
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Duration;

    #[derive(Default)]
    struct Recorded {
        spawns: Vec<PathBuf>,
        writes: Vec<Vec<u8>>,
        kills: usize,
        fail: Option<String>,
        program: Option<String>,
    }

    struct RecordingShell {
        recorded: Rc<RefCell<Recorded>>,
    }

    impl Shell for RecordingShell {
        fn spawn(&mut self, cwd: &Path, _id: u64) -> Result<(), String> {
            let mut recorded = self.recorded.borrow_mut();
            if let Some(message) = recorded.fail.take() {
                return Err(message);
            }
            recorded.spawns.push(cwd.to_path_buf());
            Ok(())
        }

        fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
            self.recorded.borrow_mut().writes.push(bytes.to_vec());
            Ok(())
        }

        fn kill(&mut self) {
            self.recorded.borrow_mut().kills += 1;
        }

        fn set_program(&mut self, program: Option<&str>) {
            self.recorded.borrow_mut().program = program.map(str::to_owned);
        }
    }

    fn test_terminal(app: &TestApp, recorded: &Rc<RefCell<Recorded>>) -> EmbeddedTerminal {
        let view = TerminalView::new(app);
        EmbeddedTerminal::with_shell(
            &app.proxy(),
            view,
            Box::new(RecordingShell { recorded: Rc::clone(recorded) }),
            true,
        )
    }

    #[test]
    fn opening_spawns_then_focuses_and_runs() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        let notices = terminal.open(PathBuf::from("/tmp/work"));
        assert_eq!(notices, Vec::<super::Notice>::new());
        assert_eq!(recorded.borrow().spawns, vec![PathBuf::from("/tmp/work")]);
        assert!(matches!(terminal.session.phase(), Phase::Running { id: 1, .. }));
        assert!(terminal.is_open());
    }

    #[test]
    fn a_second_open_reuses_the_live_shell() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/one"));
        terminal.open(PathBuf::from("/tmp/two"));
        assert_eq!(recorded.borrow().spawns, vec![PathBuf::from("/tmp/one")]);
    }

    #[test]
    fn a_spawn_error_becomes_a_failed_phase_and_one_notice() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded { fail: Some("no pty".to_owned()), ..Recorded::default() }));
        let mut terminal = test_terminal(&app, &recorded);
        let notices = terminal.open(PathBuf::from("/tmp/work"));
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].message, "no pty");
        assert!(matches!(terminal.session.phase(), Phase::Failed { id: 1, .. }));
        assert!(!terminal.is_open(), "a failed spawn is never open");
    }

    #[test]
    fn a_late_exit_from_an_old_session_is_ignored() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/one"));
        terminal.close();
        terminal.open(PathBuf::from("/tmp/two"));
        assert_eq!(recorded.borrow().kills, 1);
        terminal.exited(1, Exit::Code(0));
        assert!(matches!(terminal.session.phase(), Phase::Running { id: 2, .. }), "the old exit changes nothing");
        terminal.exited(2, Exit::Code(3));
        assert_eq!(terminal.title(), "Terminal · exited with 3");
    }

    #[test]
    fn closing_kills_exactly_once() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        terminal.close();
        terminal.close();
        assert_eq!(recorded.borrow().kills, 1);
        assert!(matches!(terminal.session.phase(), Phase::Closed));
    }

    #[test]
    fn a_drop_pastes_quoted_paths_with_a_trailing_space_and_focuses() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        assert!(terminal.paste_paths(&[PathBuf::from("/t/a b")]));
        assert_eq!(recorded.borrow().writes, vec![b"'/t/a b' ".to_vec()]);

        let closed = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &closed);
        assert!(!terminal.paste_paths(&[PathBuf::from("/t/a")]), "a closed drawer refuses");
        assert_eq!(closed.borrow().writes, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_new_shell_clears_the_old_screen_and_scrollback() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.view.write("old output\r\nmore old output");
        assert_ne!(terminal.view.screen().lines, Vec::<String>::new(), "old output is on screen");

        terminal.open(PathBuf::from("/tmp/work"));

        assert!(terminal.view.screen().lines.is_empty(), "the new shell starts on a clean screen");
    }

    #[test]
    fn an_empty_drop_writes_nothing() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        assert!(!terminal.paste_paths(&[]), "an empty payload is not a paste");
        assert_eq!(recorded.borrow().writes, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn live_settings_gate_a_drop_and_reach_the_spawn_seam() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        terminal.apply_settings(&crate::config::TerminalSettings::new(
            12,
            10,
            false,
            true,
            false,
            false,
            String::new(),
            true,
            true,
        ));
        assert!(!terminal.theme_sync);
        assert!(!terminal.paste_paths(&[PathBuf::from("/t/a")]), "paste on drop is off");
        assert_eq!(recorded.borrow().writes, Vec::<Vec<u8>>::new());

        terminal.apply_settings(&crate::config::TerminalSettings::new(
            12,
            10,
            true,
            true,
            true,
            false,
            "/bin/fish".to_owned(),
            true,
            true,
        ));
        assert_eq!(recorded.borrow().program.as_deref(), Some("/bin/fish"));
    }

    #[test]
    fn transparency_follows_the_mode_even_when_palette_writes_are_off() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        let theme = *crate::theme::ThemeController::new(
            &crate::theme::ThemeSettings::default(),
            crate::theme::TerminalThemeInput::new(),
        )
        .theme()
        .theme();

        terminal.sync_theme(&theme, TransparentBg::Force);
        assert_eq!(terminal.last_theme_sync(), Some((theme, TransparentBg::Force)), "force reaches the widget");
        terminal.apply_settings(&crate::config::TerminalSettings::new(
            12,
            10,
            false,
            true,
            true,
            false,
            String::new(),
            true,
            true,
        ));
        terminal.sync_theme(&theme, TransparentBg::Off);
        assert_eq!(terminal.last_theme_sync(), Some((theme, TransparentBg::Off)), "off stays opaque");
    }

    #[test]
    fn a_write_to_a_stale_session_is_rejected() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        terminal.exited(1, Exit::Code(0));
        assert!(terminal.write(b"echo hi\n").is_err());
        assert_eq!(recorded.borrow().writes, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_control_path_pastes_as_printable_shell_text() {
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        assert!(terminal.paste_paths(&[PathBuf::from("/t/a\nb")]));
        let writes = recorded.borrow().writes.concat();
        assert_eq!(writes, b"'/t/a'\"$(printf '\\012\\142')\" ".to_vec());
        assert!(!writes.contains(&b'\n'), "the terminal's paste encoder never sees a newline: {writes:?}");
    }

    #[test]
    fn a_bracketed_paste_terminates_once_even_when_the_path_holds_one() {
        use std::os::unix::ffi::OsStringExt;
        let app = TestApp::new(80, 24);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let mut terminal = test_terminal(&app, &recorded);
        terminal.open(PathBuf::from("/tmp/work"));
        terminal.view.write("\x1b[?2004h");
        let path = PathBuf::from(std::ffi::OsString::from_vec(b"/t/a\x1b[201~b".to_vec()));
        assert!(terminal.paste_paths(&[path]));
        let writes = recorded.borrow().writes.concat();
        assert!(writes.starts_with(b"\x1b[200~"), "the paste opens a bracket: {writes:?}");
        assert!(writes.ends_with(b"\x1b[201~"), "the paste closes its bracket: {writes:?}");
        let inner = writes.get(6..writes.len().saturating_sub(6)).unwrap_or(&[]);
        assert!(!inner.contains(&0x1b), "no ESC inside the paste can close it early: {inner:?}");
        let end_count = writes.windows(6).filter(|window| *window == b"\x1b[201~").count();
        assert_eq!(end_count, 1, "only the encoder's terminator ends the paste");
    }
    #[test]
    fn closing_releases_the_owned_pty_and_exits_carry_their_session_id() {
        let app = TestApp::new(80, 24);
        let exited = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&exited);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::TerminalExited { id, .. } = event {
                seen.borrow_mut().push(*id);
            }
        });
        let view = TerminalView::new(&app);
        let mut shell = ForkShell::new(&app, &app.proxy(), view.clone(), Some("/bin/sh".into()));
        shell.spawn(Path::new("/tmp"), 1).expect("the shell spawns");
        assert!(shell.pty.borrow().is_some(), "the adapter holds the live pty");
        assert!(view.pty().is_none(), "the widget does not keep a second handle");
        shell.kill();
        assert!(shell.pty.borrow().is_none(), "closing drops the pty handle");
        assert!(view.pty().is_none());

        let mut shell = ForkShell::new(&app, &app.proxy(), TerminalView::new(&app), Some("/bin/true".into()));
        shell.spawn(Path::new("/tmp"), 7).expect("the exiting shell spawns");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                !exited.borrow().is_empty()
            }),
            "the exit arrives"
        );
        assert_eq!(exited.borrow().as_slice(), &[7], "the exit reports the session id it was spawned with");
    }
}
