//! The embedded terminal session phase machine.
//!
//! ## States
//!
//! [`Phase`] is exactly one of `Closed`, `Starting`, `Running`, `Exited`, or
//! `Failed`. Every live phase carries the session id of the shell it describes,
//! so a late spawn result or exit is settled by id instead of by arrival order.
//!
//! ## Events
//!
//! [`Event`] is `Open`, `Spawned`, `SpawnFailed`, `Exited`, or `Close`.
//! [`Session::transition`] is the only mutator of a session.
//!
//! ## Effects
//!
//! [`Effect`] is `Spawn`, `Teardown`, `Focus`, or `Notice`. The adapter at the
//! framework boundary executes them; this module never touches a widget or a
//! process.
//!
//! ## Invariants
//!
//! 1. `Open` from `Closed`, `Exited`, or `Failed` allocates a fresh id, enters
//!    `Starting`, and emits `Spawn` then `Focus`.
//! 2. `Open` from `Starting` or `Running` emits `Focus` only. There is never a
//!    second live shell.
//! 3. `Spawned` and `SpawnFailed` apply only to the id in `Starting`.
//! 4. `Exited` applies only to the id in `Running`. An exit for an old id is
//!    ignored.
//! 5. `SpawnFailed` enters `Failed`, emits one `Notice`, and holds no live
//!    handle.
//! 6. `Exited` enters `Exited`, keeps the final screen, and holds no live
//!    process.
//! 7. `Close` enters `Closed` and emits `Teardown` exactly once from
//!    `Starting`, `Running`, or `Exited`.
//! 8. Drawer visibility is not a phase input. Hiding the drawer does not close
//!    the session; only `Close` does.
//! 9. `Running` means the spawn call returned `Ok`, never merely that the
//!    widget is mounted.

use std::path::PathBuf;

/// How a shell ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exit {
    /// The shell exited with a status code.
    Code(i32),
    /// The shell was killed by a signal.
    Signal(i32),
}

impl Exit {
    /// Convert a process exit status into the portable summary.
    pub(crate) fn from_status(status: std::process::ExitStatus) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(signal) = status.signal() {
                return Self::Signal(signal);
            }
        }
        Self::Code(status.code().unwrap_or(-1))
    }

    /// The short header label for this exit.
    pub(crate) fn label(self) -> String {
        match self {
            Self::Code(code) => format!("exited with {code}"),
            Self::Signal(signal) => format!("stopped by signal {signal}"),
        }
    }
}

/// The one live phase of a terminal session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    /// No shell exists.
    Closed,
    /// A spawn was requested and has not settled.
    Starting {
        /// The session generation.
        id: u64,
        /// The directory the shell starts in.
        cwd: PathBuf,
    },
    /// The shell spawned successfully.
    Running {
        /// The session generation.
        id: u64,
        /// The directory the shell started in.
        cwd: PathBuf,
    },
    /// The shell ended and its final screen is kept.
    Exited {
        /// The session generation.
        id: u64,
        /// How it ended.
        status: Exit,
    },
    /// The spawn failed.
    Failed {
        /// The session generation.
        id: u64,
        /// The failure text.
        message: String,
    },
}

impl Phase {
    /// Whether a shell process is live.
    pub(crate) const fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

/// One event accepted by the session machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// Open and focus a shell in this directory.
    Open {
        /// The shell's starting directory.
        cwd: PathBuf,
    },
    /// The spawn call returned `Ok`.
    Spawned {
        /// The session generation.
        id: u64,
    },
    /// The spawn call returned an error.
    SpawnFailed {
        /// The session generation.
        id: u64,
        /// The failure text.
        message: String,
    },
    /// The shell process ended.
    Exited {
        /// The session generation.
        id: u64,
        /// How it ended.
        status: Exit,
    },
    /// Close the session and hang up its process group.
    Close,
}

/// One effect the adapter must execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Spawn a shell for this generation in this directory.
    Spawn {
        /// The session generation.
        id: u64,
        /// The shell's starting directory.
        cwd: PathBuf,
    },
    /// Hang up the process group and drop the live handle.
    Teardown,
    /// Give the terminal widget focus.
    Focus,
    /// Report one failure notice through the toast path.
    Notice {
        /// The notice text.
        message: String,
    },
}

/// The session phase and its generation counter.
#[derive(Debug)]
pub(crate) struct Session {
    phase: Phase,
    next_id: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// A closed session whose first shell takes id 1.
    pub(crate) const fn new() -> Self {
        Self { phase: Phase::Closed, next_id: 1 }
    }

    /// The current phase.
    pub(crate) const fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Apply one event and return the effects it produces.
    pub(crate) fn transition(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Open { cwd } => match self.phase {
                Phase::Closed | Phase::Exited { .. } | Phase::Failed { .. } => {
                    let id = self.next_id;
                    self.next_id = self.next_id.saturating_add(1);
                    self.phase = Phase::Starting { id, cwd: cwd.clone() };
                    vec![Effect::Spawn { id, cwd }, Effect::Focus]
                }
                Phase::Starting { .. } | Phase::Running { .. } => vec![Effect::Focus],
            },
            Event::Spawned { id } => {
                if let Phase::Starting { id: current, cwd } = &self.phase
                    && *current == id
                {
                    let cwd = cwd.clone();
                    self.phase = Phase::Running { id, cwd };
                }
                Vec::new()
            }
            Event::SpawnFailed { id, message } => {
                let applies = matches!(&self.phase, Phase::Starting { id: current, .. } if *current == id);
                if applies {
                    self.phase = Phase::Failed { id, message: message.clone() };
                    vec![Effect::Notice { message }]
                } else {
                    Vec::new()
                }
            }
            Event::Exited { id, status } => {
                let applies = matches!(&self.phase, Phase::Running { id: current, .. } if *current == id);
                if applies {
                    self.phase = Phase::Exited { id, status };
                }
                Vec::new()
            }
            Event::Close => {
                let teardown =
                    matches!(&self.phase, Phase::Starting { .. } | Phase::Running { .. } | Phase::Exited { .. });
                self.phase = Phase::Closed;
                if teardown { vec![Effect::Teardown] } else { Vec::new() }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Effect, Event, Exit, Phase, Session};
    use std::path::PathBuf;

    fn cwd() -> PathBuf {
        PathBuf::from("/tmp/work")
    }

    fn opened() -> Session {
        let mut session = Session::new();
        session.transition(Event::Open { cwd: cwd() });
        session
    }

    /// Invariant 1.
    #[test]
    fn open_from_a_resting_phase_allocates_a_fresh_id_and_spawns_then_focuses() {
        for phase in [
            Phase::Closed,
            Phase::Exited { id: 4, status: Exit::Code(0) },
            Phase::Failed { id: 5, message: "boom".to_owned() },
        ] {
            let mut session = Session { phase, next_id: 9 };
            let effects = session.transition(Event::Open { cwd: cwd() });
            assert_eq!(
                effects,
                vec![Effect::Spawn { id: 9, cwd: cwd() }, Effect::Focus],
                "the fresh id comes from the counter"
            );
            assert!(matches!(session.phase(), Phase::Starting { id: 9, .. }));
        }
    }

    /// Invariant 2.
    #[test]
    fn open_while_live_only_focuses() {
        let mut session = opened();
        assert_eq!(session.transition(Event::Open { cwd: cwd() }), vec![Effect::Focus]);
        session.transition(Event::Spawned { id: 1 });
        assert_eq!(session.transition(Event::Open { cwd: cwd() }), vec![Effect::Focus]);
        assert!(matches!(session.phase(), Phase::Running { id: 1, .. }), "no second shell is allocated");
    }

    /// Invariant 3.
    #[test]
    fn spawn_results_apply_only_to_the_starting_id() {
        let mut session = opened();
        session.transition(Event::Spawned { id: 2 });
        assert!(matches!(session.phase(), Phase::Starting { id: 1, .. }), "a stale spawn is ignored");
        let effects = session.transition(Event::SpawnFailed { id: 2, message: "late".to_owned() });
        assert!(effects.is_empty(), "a stale failure is ignored");
        assert!(matches!(session.phase(), Phase::Starting { id: 1, .. }));
    }

    /// Invariant 4.
    #[test]
    fn exit_applies_only_to_the_running_id() {
        let mut session = opened();
        session.transition(Event::Spawned { id: 1 });
        session.transition(Event::Exited { id: 1, status: Exit::Code(0) });
        assert!(matches!(session.phase(), Phase::Exited { id: 1, .. }));
        let mut session = opened();
        session.transition(Event::Spawned { id: 1 });
        session.transition(Event::Exited { id: 7, status: Exit::Code(0) });
        assert!(matches!(session.phase(), Phase::Running { id: 1, .. }), "an old exit is ignored");
    }

    /// Invariant 5.
    #[test]
    fn a_failed_spawn_enters_failed_with_one_notice() {
        let mut session = opened();
        let effects = session.transition(Event::SpawnFailed { id: 1, message: "no pty".to_owned() });
        assert_eq!(effects, vec![Effect::Notice { message: "no pty".to_owned() }]);
        assert!(matches!(session.phase(), Phase::Failed { message, .. } if message == "no pty"));
        assert!(!session.phase().is_running());
    }

    /// Invariant 6.
    #[test]
    fn an_exit_keeps_the_final_screen_and_the_status() {
        let mut session = opened();
        session.transition(Event::Spawned { id: 1 });
        session.transition(Event::Exited { id: 1, status: Exit::Signal(9) });
        assert!(matches!(session.phase(), Phase::Exited { status: Exit::Signal(9), .. }));
        assert!(!session.phase().is_running());
        assert_eq!(session.transition(Event::Exited { id: 1, status: Exit::Code(0) }), Vec::new());
        assert!(
            matches!(session.phase(), Phase::Exited { status: Exit::Signal(9), .. }),
            "a repeated exit changes nothing"
        );
    }

    /// Invariant 7.
    #[test]
    fn close_tears_down_exactly_once_from_every_live_phase() {
        for phase in [
            Phase::Starting { id: 1, cwd: cwd() },
            Phase::Running { id: 1, cwd: cwd() },
            Phase::Exited { id: 1, status: Exit::Code(0) },
        ] {
            let mut session = Session { phase, next_id: 2 };
            assert_eq!(session.transition(Event::Close), vec![Effect::Teardown]);
            assert!(matches!(session.phase(), Phase::Closed));
            assert_eq!(session.transition(Event::Close), Vec::new(), "the second close does nothing");
        }
        let mut failed = Session { phase: Phase::Failed { id: 1, message: "x".to_owned() }, next_id: 2 };
        assert_eq!(failed.transition(Event::Close), Vec::new(), "a failed spawn holds no handle");
    }

    /// Invariant 8.
    #[test]
    fn a_running_session_is_not_closed_by_anything_but_close() {
        let mut session = opened();
        session.transition(Event::Spawned { id: 1 });
        session.transition(Event::Open { cwd: PathBuf::from("/elsewhere") });
        assert!(session.phase().is_running(), "a second open keeps the session");
        assert!(
            matches!(session.phase(), Phase::Running { cwd: running, .. } if *running == cwd()),
            "the running cwd is unchanged"
        );
    }

    /// Invariant 9.
    #[test]
    fn running_requires_a_successful_spawn_result() {
        let session = opened();
        assert!(!session.phase().is_running(), "starting is not running");
        let mut session = opened();
        session.transition(Event::Spawned { id: 1 });
        assert!(session.phase().is_running());
    }
}
