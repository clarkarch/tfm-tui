//! The remote-fetch runtime adapter: staging, request timers, and cleanup.
//!
//! ## States
//!
//! [`crate::dnd::Fetch`] owns `Idle`, `Entries`, and `Children`. This adapter
//! owns the staging directory, the staged top-level paths, and one timeout
//! handle per armed request; the fetch machine owns every decision.
//!
//! ## Events
//!
//! [`apply`] consumes one [`FetchEffect`]; [`timeout`] delivers one request
//! timer; [`shutdown`] tears everything down for a quit.
//!
//! ## Invariants
//!
//! - The staging directory is created once, on the first request, and its name
//!   is unique per process and token.
//! - Every staged name is validated by the fetch machine; this adapter only
//!   dedupes an occupied name with [`crate::fs::name::copy_name`].
//! - A deduped top-level name is remembered so the children that follow it land
//!   under the deduped name instead of the original.
//! - Only top-level entries are recorded as staged paths.
//! - A request timeout replaces the previous one, because one request is
//!   pending at a time.
//! - The staging directory is removed on abort, on shutdown, and by the batch
//!   that takes it over.

use super::{RuntimeEvent, ShellRuntime};
use crate::dnd::{FetchEffect, remote};
use crate::sys;
use opentui::app::{App, AppProxy, TimerId};
use rustix::io::Errno;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The staging directory name token.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The remote fetch staging owned by one shell.
#[derive(Debug, Default)]
pub(super) struct Remote {
    staging: Option<PathBuf>,
    staged: Vec<PathBuf>,
    roots: HashMap<OsString, OsString>,
    timeouts: HashMap<u64, TimerId>,
}

/// Apply one fetch effect.
pub(super) fn apply(runtime: &mut ShellRuntime, app: &App, effect: FetchEffect) {
    let ShellRuntime { dnd, remote, proxy, .. } = runtime;
    remote.apply(dnd, proxy, app, effect);
}

/// Deliver one request timer.
pub(super) fn timeout(runtime: &mut ShellRuntime, app: &App, token: u64) {
    runtime.remote.timeouts.remove(&token);
    super::dnd::fetch(runtime, app, remote::Event::Timeout(token));
}

/// Cancel every request timer and remove the staging directory.
pub(super) fn shutdown(runtime: &mut ShellRuntime, app: &App) {
    runtime.remote.clear_timeouts(app);
    runtime.remote.clear();
}

impl Remote {
    /// Apply one fetch effect.
    pub(super) fn apply(&mut self, dnd: &mut crate::dnd::Dnd, proxy: &AppProxy, app: &App, effect: FetchEffect) {
        match effect {
            FetchEffect::Request(request) => {
                if self.staging.is_none() {
                    self.staging = Self::create_staging(dnd);
                }
                match request {
                    remote::Request::File { index, sub } => {
                        dnd.log(&format!("fetch file {index}/{sub}"));
                        super::dnd::emit(dnd, app, &crate::dnd::protocol::request_remote(index, sub), "fetch file");
                    }
                    remote::Request::Child { handle, number } => {
                        dnd.log(&format!("fetch child {handle}/{number}"));
                        super::dnd::emit(
                            dnd,
                            app,
                            &crate::dnd::protocol::request_remote_child(handle, number),
                            "fetch child",
                        );
                    }
                }
            }
            FetchEffect::ArmTimeout { token, ms } => {
                dnd.log(&format!("fetch timeout {token} {ms} ms"));
                self.clear_timeouts(app);
                let proxy = proxy.clone();
                let timer = app.set_timeout(Duration::from_millis(ms), move |_| {
                    let _ = proxy.send(RuntimeEvent::RemoteTimer { token });
                });
                self.timeouts.insert(token, timer);
            }
            FetchEffect::ReleaseHandle(handle) => {
                dnd.log(&format!("fetch release {handle}"));
                super::dnd::emit(dnd, app, &crate::dnd::protocol::release_remote_dir(handle), "fetch release");
            }
            FetchEffect::Entry { name, directory, kind, bytes } => {
                let entry = remote::Effect::Entry { name, directory, kind, bytes };
                self.staged_entry(dnd, &entry);
            }
            FetchEffect::Finish => dnd.log("fetch finished"),
            FetchEffect::Abort(message) => {
                dnd.log(&format!("fetch aborted: {message}"));
                self.clear_timeouts(app);
                self.clear();
            }
        }
    }

    /// Stage one entry and record it when it is top level.
    fn staged_entry(&mut self, dnd: &crate::dnd::Dnd, effect: &remote::Effect) {
        let remote::Effect::Entry { name, .. } = effect else {
            return;
        };
        if self.staging.is_none() {
            self.staging = Self::create_staging(dnd);
        }
        let Some(staging) = self.staging.as_ref() else {
            dnd.log("fetch stage has no staging directory");
            return;
        };
        let mut parts = name.iter();
        let Some(first) = parts.next() else {
            return;
        };
        // A repeated top-level name is stored under a free one, so the children
        // that follow it must land under the freed name too.
        let root = self.roots.get(first).cloned().unwrap_or_else(|| first.to_owned());
        let top = parts.as_path().as_os_str().is_empty();
        // `join` of an empty path leaves a trailing slash, which an exclusive
        // create rejects as a directory.
        let joined = if top { staging.join(&root) } else { staging.join(&root).join(parts.as_path()) };
        for attempt in 0_u32.. {
            let candidate = if attempt == 0 {
                joined.clone()
            } else {
                let Some(base) = joined.file_name() else {
                    return;
                };
                joined.with_file_name(crate::fs::name::copy_name(base, attempt))
            };
            match create(&candidate, effect) {
                Ok(()) => {
                    if top {
                        if let Some(actual) = candidate.file_name().map(ToOwned::to_owned) {
                            self.roots.insert(first.to_owned(), actual);
                        }
                        self.staged.push(candidate);
                    }
                    return;
                }
                Err(Errno::EXIST) => {}
                Err(error) => {
                    dnd.log(&format!("fetch stage failed {}: {error}", candidate.display()));
                    return;
                }
            }
        }
    }

    /// Create the unique staging directory, retried on a taken name.
    fn create_staging(dnd: &crate::dnd::Dnd) -> Option<PathBuf> {
        for _ in 0..16 {
            let token = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tfm-remote-{}-{token}", std::process::id()));
            match sys::dir::mkdir_exclusive_at(&rustix::fs::CWD, &path) {
                Ok(()) => {
                    dnd.log(&format!("staging {}", path.display()));
                    return Some(path);
                }
                Err(Errno::EXIST) => {}
                Err(error) => {
                    dnd.log(&format!("staging failed: {error}"));
                    return None;
                }
            }
        }
        None
    }

    /// The staging directory, taken so only the batch removes it.
    pub(super) fn take_staging(&mut self) -> Option<PathBuf> {
        self.roots.clear();
        self.staging.take()
    }

    /// Every staged top-level path, taken for the landing.
    pub(super) fn take_staged(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.staged)
    }

    /// Remove the staging directory and forget the staged paths.
    pub(super) fn clear(&mut self) {
        if let Some(staging) = self.staging.take() {
            super::notify_ops::remove_staging(&staging);
        }
        self.staged.clear();
        self.roots.clear();
    }

    /// Cancel every armed request timer.
    pub(super) fn clear_timeouts(&mut self, app: &App) {
        for (_, timer) in self.timeouts.drain() {
            app.cancel_timer(timer);
        }
    }

    /// The staging directory, for a direct invariant check.
    #[cfg(test)]
    pub(super) fn staging(&self) -> Option<&Path> {
        self.staging.as_deref()
    }
}

/// Create one staged entry.
fn create(path: &Path, effect: &remote::Effect) -> Result<(), Errno> {
    let remote::Effect::Entry { directory, kind, bytes, .. } = effect else {
        return Ok(());
    };
    if *directory {
        return sys::dir::mkdir_exclusive_at(&rustix::fs::CWD, path);
    }
    match kind {
        remote::EntryKind::Symlink => sys::dir::symlinkat(Path::new(OsStr::from_bytes(bytes)), &rustix::fs::CWD, path),
        remote::EntryKind::File | remote::EntryKind::Directory => {
            let fd = sys::file::create_exclusive_at(&rustix::fs::CWD, path)?;
            sys::file::write_all(&fd, bytes)
        }
    }
}
