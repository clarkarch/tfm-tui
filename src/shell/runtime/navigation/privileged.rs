//! Root listing retry after the shared credential gate grants authority.
//!
//! The waiter carries the original pane, epoch, generation, and location, so a
//! resolve after navigation or a tab switch is dropped unless all four still
//! name the live loading directory.

use super::super::ShellRuntime;
use crate::fs::listing::ListingError;
use crate::fs::location::Location;
use crate::panes::layout::PaneSide;
use crate::work::Priority;
use opentui::prelude::App;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The path and errno when a listing failed only for lack of privilege.
pub(super) fn privileged_listing_failure(error: &ListingError) -> Option<(PathBuf, rustix::io::Errno)> {
    match error {
        ListingError::Open { path, source } | ListingError::Read { path, source }
            if matches!(*source, rustix::io::Errno::ACCESS | rustix::io::Errno::PERM) =>
        {
            Some((path.clone(), *source))
        }
        _ => None,
    }
}

impl ShellRuntime {
    /// Start one root listing helper scan for a granted directory retry.
    pub(in crate::shell::runtime) fn start_privileged_listing(
        &mut self,
        app: &App,
        side: PaneSide,
        epoch: u64,
        generation: u64,
        location: &Location,
    ) {
        let Location::Directory(path) = location else {
            return;
        };
        let path = path.clone();
        self.in_pane(app, side, true, |this| {
            if this.active_pane().listing_epoch != epoch
                || this.active_pane().tabs.browser().listing_generation() != generation
                || this.active_pane().tabs.browser().location() != location
            {
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let pane_generation = this.active_pane().pane_generation;
            this.active_pane_mut().listing_cancel = Some(Arc::clone(&cancel));
            this.ensure_spinner(app);
            let context = Arc::new(super::super::listing::ListingContext {
                proxy: this.proxy.clone(),
                backend: Arc::clone(&this.listing_backend),
            });
            let Some(pool) = this.ensure_listing_pool() else {
                this.finish_listing_failed(
                    app,
                    epoch,
                    generation,
                    ListingError::Open { path, source: rustix::io::Errno::IO },
                );
                return;
            };
            pool.enqueue(
                super::super::listing::ListingJob::PrivilegedScan {
                    context,
                    location: path,
                    generation,
                    side,
                    pane_generation,
                    epoch,
                    cancel,
                    streamed: this.state.streamed_loading(),
                },
                Priority::Visible(0),
                super::super::listing::NO_DELAY,
            );
        });
    }
}
