//! One thin syscall layer over `rustix`.
//!
//! Every filesystem, directory, pipe, and process call in production code ends
//! up here. This is the only module that may name [`rustix::fs`],
//! [`rustix::event`], [`rustix::pipe`], [`rustix::process`], or
//! [`rustix::thread`]. Domain modules call `crate::sys` instead.
//!
//! Invariants:
//!
//! - Helpers are narrow and stateless. They own no cache and no worker.
//! - File descriptors come back as owned handles. Callers close by dropping.
//! - `*_at` helpers operate on an already-open directory fd, so a path is not
//!   resolved again per entry.
//! - Every unbounded read has a byte cap supplied by the helper or its caller.
//! - Errors are [`rustix::io::Errno`], or a typed error where the caller must
//!   tell cases apart. Conversion to [`std::io::Error`] happens at a boundary
//!   or in tests.
//! - A blocked syscall is not cancellable, so callers settle late results with
//!   a generation or token instead of expecting abort to stop the work.
//!
//! Aside from the non-Linux [`path::canonicalize`] fallback, no helper calls
//! `std::fs`.

pub mod block;
pub mod dir;
pub mod file;
pub mod mounts;
pub mod path;
pub mod proc;
pub mod stat;
pub mod time;
pub mod watch;
