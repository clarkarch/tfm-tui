//! The outgoing OSC 72 adapter: answers terminal frames and applies effects.
//!
//! ## States
//!
//! The session phase lives in [`crate::dnd::Dnd`]. This adapter only reads it
//! (`offer_refusal`, `session_payload`) and feeds the machine; it owns the
//! timer handle and nothing else.
//!
//! ## Events
//!
//! [`reply`] routes one complete terminal sequence: an offer, an announced op,
//! a self hover or drop, a serve request, an end, an error, and the `E:OK` ack.
//! [`timer`] delivers an epilogue expiry.
//!
//! ## Invariants
//!
//! - Every decoded frame is logged, and so is every frame this adapter writes.
//! - Only a frame that parses as OSC 72 reaches the machine.
//! - An offer is declined while a menu, toolbar, dialog, or context menu is
//!   open, before the machine's own refusal reasons.
//! - A cell frame with a negative or absent coordinate resolves no target.
//! - A terminal drop pastes through the host: a refusal cancels the drop.
//! - The epilogue timer is remembered by id, so a second arm cancels the first.
//! - A serve failure answers its POSIX name and keeps the session alive.

use super::ShellRuntime;
use super::terminal::TerminalHost;
use crate::dnd::{DndEvent, FetchEvent, IncomingEvent, Op, Target, protocol, remote};
use crate::fs::location::Location;
use crate::sys;
use opentui::prelude::{App, Cx};
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The largest served file; a longer one answers `EFBIG`.
const SERVE_MAX: usize = 256 * 1024 * 1024;

/// Route one complete terminal OSC 72 reply.
pub(super) fn reply(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, bytes: &[u8]) {
    let app = cx.app();
    let Some((meta, payload)) = protocol::split_sequence(bytes) else {
        runtime.dnd.log(&format!("reply unparsed {} bytes", bytes.len()));
        return;
    };
    let meta = protocol::parse_meta(meta);
    runtime.dnd.log(&format!("reply kind={:?} len={}", meta.kind, bytes.len()));
    match meta.kind {
        protocol::MetaKind::Offer => offered(runtime, app),
        protocol::MetaKind::Op => {
            let op = match meta.op {
                Some(2) => Op::Move,
                Some(1) => Op::Copy,
                _ => Op::Unannounced,
            };
            runtime.dnd.log(&format!("terminal op {op:?}"));
            feed(runtime, app, DndEvent::Op(op));
        }
        protocol::MetaKind::Landed => {
            if runtime.dnd.session_payload().is_some() {
                let target = cell(&meta).and_then(|(column, row)| runtime.drop_target(column, row));
                let payload = runtime.dnd.session_payload().map(crate::dnd::Payload::paths).unwrap_or_default();
                runtime.dnd.log(&format!(
                    "self drop kind={:?} payload={payload:?} hovered={:?}",
                    target.as_ref().map(target_label),
                    runtime.dnd.hover().map(|t| t.path().map(Path::to_path_buf))
                ));
                feed(runtime, app, DndEvent::SelfDrop { target, at: cell(&meta) });
            } else {
                incoming_drop(runtime, app, &meta, payload);
            }
        }
        protocol::MetaKind::SendRequest => {
            let mime = meta.y.and_then(|y| u32::try_from(y).ok());
            runtime.dnd.log(&format!("send request mime={mime:?}"));
            if mime.is_some_and(|mime| mime != 0) {
                write_frame(runtime, app, &protocol::serve_error("EINVAL"), "send EINVAL");
                return;
            }
            let Some(payload) = runtime.dnd.session_payload().cloned() else {
                write_frame(runtime, app, &protocol::serve_error("EINVAL"), "send EINVAL");
                return;
            };
            let list = protocol::uri_list(&payload);
            for frame in protocol::serve_data("t=e:y=0", &list) {
                write_frame(runtime, app, &frame, "send uri list");
            }
        }
        protocol::MetaKind::Serve => {
            let index = meta.x.and_then(|x| u32::try_from(x).ok()).and_then(|x| x.checked_sub(1)).unwrap_or(u32::MAX);
            runtime.dnd.log(&format!("serve request x={:?}", meta.x));
            serve(runtime, app, index);
        }
        protocol::MetaKind::End => {
            let canceled = meta.y == Some(1);
            runtime.dnd.log(&format!("terminal end canceled={canceled}"));
            feed(runtime, app, DndEvent::End { canceled });
        }
        protocol::MetaKind::DragEvent => {
            runtime.dnd.log(&format!("terminal drag event x={:?}", meta.x));
        }
        kind if meta.is_hover() => incoming_hover(runtime, app, &meta, payload, kind),
        protocol::MetaKind::Request => incoming_data(runtime, app, &meta, payload),
        protocol::MetaKind::Continue => {
            let bytes = decode_chunk(runtime, payload);
            feed(
                runtime,
                app,
                DndEvent::Incoming(IncomingEvent::Continue { remote: meta.pixel_x == Some(1), more: meta.more, bytes }),
            );
        }
        protocol::MetaKind::Report => incoming_report(runtime, app, &meta, payload),
        protocol::MetaKind::Error => {
            if meta.acknowledged(payload) {
                runtime.dnd.log("terminal ack OK");
                if matches!(runtime.dnd.op(), Op::Unannounced) {
                    feed(runtime, app, DndEvent::Op(Op::Unannounced));
                }
                return;
            }
            let text = String::from_utf8_lossy(payload).into_owned();
            runtime.dnd.log(&format!("terminal error {text}"));
            let reason = if text.is_empty() { "the terminal refused it".to_owned() } else { text };
            runtime.push_error(app, &format!("Couldn't drop: {}", super::notify_ops::ended(&reason)));
            feed(runtime, app, DndEvent::Cancel);
        }
        other => runtime.dnd.log(&format!("ignored {other:?}")),
    }
}

/// One hover frame (`t=m`): a self hover while a session is live, otherwise an
/// incoming hover. A hover never requests data; the terminal answers `EPERM`
/// to a request before the drop.
fn incoming_hover(
    runtime: &mut ShellRuntime,
    app: &App,
    meta: &protocol::Meta,
    payload: &[u8],
    kind: protocol::MetaKind,
) {
    if runtime.dnd.session_payload().is_some() {
        let point = cell(meta);
        runtime.dnd_hover_crumb = point
            .and_then(|(column, row)| runtime.active_pane_mut().top_bar.droppable_crumb(column, row))
            .map(|(index, _)| index);
        let target = point.and_then(|(column, row)| runtime.drop_target(column, row));
        self_hover(runtime, app, target, point);
        match point {
            Some((column, row)) => runtime.follow_edge(app, column, row),
            None => runtime.stop_edge_scroll(app),
        }
        return;
    }
    if departing(meta) {
        runtime.dnd.log("incoming leave");
        feed(runtime, app, DndEvent::Incoming(IncomingEvent::Leave));
        return;
    }
    let index = offered_index(payload);
    runtime.dnd.log(&format!("incoming {kind:?} mime={index:?}"));
    let event = if kind == protocol::MetaKind::Enter {
        IncomingEvent::Enter { mime_index: index }
    } else {
        IncomingEvent::Hover { mime_index: index }
    };
    feed(runtime, app, DndEvent::Incoming(event));
}

/// One landed drop (`t=M`) of an incoming drag: it requests the data now.
fn incoming_drop(runtime: &mut ShellRuntime, app: &App, meta: &protocol::Meta, payload: &[u8]) {
    if departing(meta) {
        runtime.dnd.log("incoming leave");
        feed(runtime, app, DndEvent::Incoming(IncomingEvent::Leave));
        return;
    }
    let index = offered_index(payload);
    runtime.dnd.log(&format!("incoming drop mime={index:?}"));
    if !matches!(runtime.active_pane_mut().tabs.browser().location(), Location::Directory(_)) {
        runtime.dnd.log("incoming drop in a virtual location");
        write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
        feed(runtime, app, DndEvent::Incoming(IncomingEvent::Leave));
        runtime.push_info(app, "Can't drop: the target is not a folder.");
        return;
    }
    feed(runtime, app, DndEvent::Incoming(IncomingEvent::Landed { mime_index: index }));
}

/// Answer one terminal self hover and feed it to the session.
pub(super) fn self_hover(runtime: &mut ShellRuntime, app: &App, target: Option<Target>, at: Option<(u16, u16)>) {
    let frame = if target.is_some() { protocol::agree_self_drop() } else { protocol::reject_hover() };
    write_frame(runtime, app, &frame, if target.is_some() { "agree self drop" } else { "reject hover" });
    runtime.dnd.log(&format!("self hover kind={:?}", target.as_ref().map(target_label)));
    feed(runtime, app, DndEvent::SelfHover { target, at });
}

/// One incoming data frame, or one fetch response while a fetch is live.
fn incoming_data(runtime: &mut ShellRuntime, app: &App, meta: &protocol::Meta, payload: &[u8]) {
    let bytes = decode_chunk(runtime, payload);
    if runtime.dnd.incoming().is_fetching() {
        let keys = fetch_keys(meta);
        if bytes.is_empty() && !meta.more {
            runtime.dnd.log("fetch eof");
            feed(runtime, app, DndEvent::Fetch(FetchEvent::Eof { keys }));
            return;
        }
        feed(
            runtime,
            app,
            DndEvent::Fetch(FetchEvent::Chunk { keys, served: served(meta), more: meta.more, payload: bytes }),
        );
        return;
    }
    feed(
        runtime,
        app,
        DndEvent::Incoming(IncomingEvent::Data {
            mime_index: meta.x.and_then(|value| u32::try_from(value).ok()),
            remote: meta.pixel_x == Some(1),
            more: meta.more,
            bytes,
        }),
    );
}

/// One terminal error report, routed to the fetch while it is live.
fn incoming_report(runtime: &mut ShellRuntime, app: &App, meta: &protocol::Meta, payload: &[u8]) {
    let errno = String::from_utf8_lossy(payload).trim().to_owned();
    runtime.dnd.log(&format!("incoming report {errno}"));
    let event = if runtime.dnd.incoming().is_fetching() {
        let keys = fetch_keys(meta);
        DndEvent::Fetch(FetchEvent::Report { keys, errno, description: String::new() })
    } else {
        DndEvent::Incoming(IncomingEvent::Report { errno, description: String::new() })
    };
    feed(runtime, app, event);
}

/// The fetch keys one response frame echoes.
fn fetch_keys(meta: &protocol::Meta) -> remote::Keys {
    remote::Keys {
        index: meta.x.and_then(|value| u32::try_from(value).ok()),
        sub: meta.y.and_then(|value| u32::try_from(value).ok()),
        handle: meta.pixel_y.and_then(|value| u32::try_from(value).ok()),
    }
}

/// What one fetch response frame says the entry is.
fn served(meta: &protocol::Meta) -> remote::Served {
    match meta.pixel_x {
        Some(1) => remote::Served::Symlink,
        Some(handle) if handle > 1 => remote::Served::Directory(u32::try_from(handle).ok().unwrap_or(u32::MAX)),
        Some(_) | None => remote::Served::File,
    }
}

/// The one-based `text/uri-list` index of a MIME list payload.
fn offered_index(payload: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(payload).ok()?;
    text.split(' ')
        .filter(|mime| !mime.is_empty())
        .position(|mime| mime == protocol::MIME_URI_LIST)
        .and_then(|index| u32::try_from(index).ok())
        .map(|index| index.saturating_add(1))
}

/// Whether one metadata frame is the drag leaving the window.
fn departing(meta: &protocol::Meta) -> bool {
    meta.x == Some(-1) && meta.y == Some(-1)
}

/// One base64 chunk, logged and dropped when it does not decode.
fn decode_chunk(runtime: &mut ShellRuntime, payload: &[u8]) -> Vec<u8> {
    use base64::Engine;
    let Some(text) = std::str::from_utf8(payload).ok() else {
        runtime.dnd.log("chunk is not utf8");
        return Vec::new();
    };
    match base64::engine::general_purpose::STANDARD_NO_PAD.decode(text.trim_end_matches('=')) {
        Ok(bytes) => bytes,
        Err(error) => {
            runtime.dnd.log(&format!("chunk did not decode: {error}"));
            Vec::new()
        }
    }
}

/// Deliver one epilogue timer expiry.
pub(super) fn timer(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, token: u64) {
    let app = cx.app();
    runtime.dnd.log(&format!("timer {token}"));
    feed(runtime, app, DndEvent::TimerFired(token));
}

/// Disable the protocol and stop any live session before the app ends.
pub(super) fn shutdown(runtime: &mut ShellRuntime, app: &App) {
    for frame in protocol::disable_frames() {
        write_frame(runtime, app, &frame, "disable");
    }
    runtime.dnd.log("shutdown");
    let threshold = runtime.state.drag_threshold_cells();
    let effects = runtime.dnd.transition(DndEvent::Shutdown, threshold);
    runtime.apply_dnd_effects(app, effects);
    cancel_timer(runtime, app);
}

/// Write one frame with its label in the diagnostics log.
pub(super) fn write(runtime: &mut ShellRuntime, app: &App, frame: &[u8]) {
    write_frame(runtime, app, frame, frame_label(frame));
}

/// Serve one zero-based payload entry.
pub(super) fn serve(runtime: &mut ShellRuntime, app: &App, index: u32) {
    let item = runtime
        .dnd
        .session_payload()
        .and_then(|payload| usize::try_from(index).ok().and_then(|index| payload.items().get(index)));
    let Some(item) = item else {
        runtime.dnd.log(&format!("serve {index} out of range"));
        write_frame(runtime, app, &protocol::serve_error("EINVAL"), "serve EINVAL");
        return;
    };
    if item.is_member() {
        super::archive::refuse_member_serve(runtime, app, index);
        return;
    }
    let path = item.path.clone();
    let meta = format!("t=k:x={}", index.saturating_add(1));
    runtime.dnd.log(&format!("serve {index} {}", path.display()));
    serve_path(runtime, app, &path, &meta, "serve");
}

/// Route one finished self-drop to its target.
pub(super) fn self_drop(runtime: &mut ShellRuntime, app: &App, target: Option<Target>) {
    match target {
        None => {
            runtime.dnd.log("self drop rejected");
            write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
        }
        Some(Target::Terminal) => {
            let paths = runtime.dnd.session_payload().map(crate::dnd::Payload::paths).unwrap_or_default();
            runtime.dnd.log(&format!("self drop terminal {}", crate::terminal::paste::paste_text(&paths)));
            if runtime.terminal.paste_paths(&paths) {
                runtime.dnd.log("self drop pasted");
                write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
            } else {
                runtime.dnd.log("self drop terminal refused");
                runtime.push_info(app, "Can't drop: the terminal can't take it.");
                write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
            }
        }
        Some(Target::Tab { index, path }) => {
            write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
            runtime.dnd.log(&format!("self drop on tab {index} opens {}", path.display()));
            runtime.select_tab(app, index);
            runtime.navigate_fresh(app, Location::Directory(path), None);
        }
        Some(target) => {
            let Some(destination) = super::gesture::resolve_drop_target(runtime, &target) else {
                runtime.dnd.log("self drop target vanished");
                write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
                return;
            };
            runtime.activate_for_destination(app, &destination);
            let payload = runtime.dnd.session_payload().cloned().unwrap_or_default();
            if payload.any_member() {
                super::archive::member_self_drop(runtime, app, &target, &destination, &payload);
                return;
            }
            write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
            if target.is_trash() {
                runtime.dnd.log("self drop trashes");
                runtime.trash_paths(app, payload.paths(), None);
            } else if runtime.dnd.press_alt() {
                runtime.dnd.log(&format!("self drop copies into {}", destination.display()));
                runtime.copy_into(app, destination, &payload);
            } else {
                runtime.dnd.log(&format!("self drop into {}", destination.display()));
                runtime.move_into(app, destination, &payload);
            }
        }
    }
}

/// Arm one tokenized epilogue timer, replacing any previous one.
pub(super) fn arm_timer(runtime: &mut ShellRuntime, app: &App, token: u64, ms: u64) {
    cancel_timer(runtime, app);
    let proxy = runtime.proxy.clone();
    let timer = app.set_timeout(Duration::from_millis(ms), move |_| {
        let _ = proxy.send(super::RuntimeEvent::DndTimer { token });
    });
    runtime.dnd_timer = Some(timer);
}

/// Cancel the remembered epilogue timer.
pub(super) fn cancel_timer(runtime: &mut ShellRuntime, app: &App) {
    if let Some(timer) = runtime.dnd_timer.take() {
        app.cancel_timer(timer);
    }
}

/// Feed one machine event and apply its effects.
fn feed(runtime: &mut ShellRuntime, app: &App, event: DndEvent) {
    let threshold = runtime.state.drag_threshold_cells();
    let effects = runtime.dnd.transition(event, threshold);
    runtime.apply_dnd_effects(app, effects);
}

/// Feed one fetch event and apply its effects.
pub(super) fn fetch(runtime: &mut ShellRuntime, app: &App, event: remote::Event) {
    feed(runtime, app, DndEvent::Fetch(event));
}

/// Apply one incoming-drop effect.
pub(super) fn apply_incoming(runtime: &mut ShellRuntime, app: &App, effect: crate::dnd::IncomingEffect) {
    use crate::dnd::IncomingEffect;
    match effect {
        IncomingEffect::Write(frame) => write_frame(runtime, app, &frame, incoming_label(&frame)),
        IncomingEffect::ReportToast(message) => {
            runtime.push_error(app, &format!("Couldn't drop: {}", super::notify_ops::ended(&message)));
        }
        IncomingEffect::Cancel | IncomingEffect::Finish => {
            runtime.remote.clear_timeouts(app);
            runtime.remote.clear();
        }
        IncomingEffect::Drop(paths) => land(runtime, app, paths),
        IncomingEffect::Staged => {
            let paths = runtime.remote.take_staged();
            land(runtime, app, paths);
        }
        IncomingEffect::Fetch(effect) => super::dnd_remote::apply(runtime, app, effect),
    }
}

/// Land one decoded or staged drop in the current folder or the Trash.
fn land(runtime: &mut ShellRuntime, app: &App, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    if runtime.operation_place() == super::notify_ops::OperationPlace::Trash {
        let staging = runtime.remote.take_staging();
        runtime.dnd.log(&format!("incoming trashes {}", paths.len()));
        runtime.trash_paths(app, paths, staging);
        return;
    }
    let Location::Directory(cwd) = runtime.active_pane_mut().tabs.browser().location() else {
        runtime.push_info(app, "Can't drop: the target is not a folder.");
        return;
    };
    let cwd = cwd.clone();
    let mut claimed: Vec<PathBuf> = Vec::new();
    let mut pairs = Vec::with_capacity(paths.len());
    for from in paths {
        let Some(name) = from.file_name() else { continue };
        let mut attempt = 0_u32;
        let mut target = cwd.join(name);
        while sys::stat::lstat(&target).is_ok() || claimed.contains(&target) {
            attempt = attempt.saturating_add(1);
            target = cwd.join(crate::fs::name::copy_name(name, attempt));
        }
        claimed.push(target.clone());
        pairs.push((from, target));
    }
    if pairs.is_empty() {
        return;
    }
    runtime.dnd.log(&format!("incoming lands {} into {}", pairs.len(), cwd.display()));
    let staging = runtime.remote.take_staging();
    runtime.drop_paths(app, cwd, pairs, staging);
}

/// A short label for one written incoming frame.
fn incoming_label(frame: &[u8]) -> &'static str {
    if frame.starts_with(b"\x1b]72;t=m:o=1") {
        "agree incoming"
    } else if frame.starts_with(b"\x1b]72;t=r:o=1") {
        "finish incoming"
    } else if frame.starts_with(b"\x1b]72;t=r:o=0") {
        "cancel drop"
    } else {
        "incoming frame"
    }
}

/// Accept or decline a terminal offer.
fn offered(runtime: &mut ShellRuntime, app: &App) {
    if let Some(reason) = refusal(runtime) {
        runtime.dnd.log(&format!("offer declined: {reason}"));
        return;
    }
    runtime.dnd.log("offer accepted");
    let before = runtime.dnd.session_token();
    feed(runtime, app, DndEvent::Offer);
    runtime.dnd.log(&format!("session token {} -> {:?}", before.unwrap_or(0), runtime.dnd.session_token()));
}

/// Why an offer is refused, with the UI facts first.
fn refusal(runtime: &ShellRuntime) -> Option<&'static str> {
    if runtime.state.menu_view().is_some() {
        return Some("menu open");
    }
    if runtime.state.toolbar_mode().is_some() {
        return Some("toolbar open");
    }
    if runtime.state.dialog().is_some() {
        return Some("dialog open");
    }
    if runtime.state.context_menu().is_some() {
        return Some("context menu open");
    }
    runtime.dnd.offer_refusal()
}

/// The cell of one metadata frame, when both coordinates are non-negative.
fn cell(meta: &protocol::Meta) -> Option<(u16, u16)> {
    let column = meta.x.and_then(|value| u16::try_from(value).ok())?;
    let row = meta.y.and_then(|value| u16::try_from(value).ok())?;
    Some((column, row))
}

/// One short target name for the log.
fn target_label(target: &Target) -> &str {
    match target {
        Target::Folder { path, .. } => path.to_str().unwrap_or("folder"),
        Target::Place { key, .. } => key.label.as_str(),
        Target::Terminal => "terminal",
        Target::Tab { .. } => "tab",
    }
}

/// Classify one path and serve it, or answer its errno name.
fn serve_path(runtime: &mut ShellRuntime, app: &App, path: &Path, meta: &str, label: &str) {
    match sys::stat::lstat(path) {
        Ok(stat) if sys::stat::is_symlink(&stat) => match sys::dir::readlinkat(&rustix::fs::CWD, path) {
            Ok(target) => {
                serve_bytes(runtime, app, &format!("{meta}:X=1"), &target.into_bytes(), &format!("{label} symlink"));
            }
            Err(error) => serve_failure(runtime, app, error, label),
        },
        Ok(stat) if sys::stat::is_dir(&stat) => serve_dir(runtime, app, path.to_path_buf(), meta, label),
        Ok(stat) if sys::stat::is_file(&stat) => match sys::file::open_read(path) {
            Ok(fd) => match sys::file::read_capped(&fd, SERVE_MAX) {
                Ok(read) if read.truncated => {
                    runtime.dnd.log(&format!("{label} too large"));
                    write_frame(runtime, app, &protocol::serve_error("EFBIG"), &format!("{label} EFBIG"));
                }
                Ok(read) => serve_bytes(runtime, app, meta, &read.bytes, &format!("{label} file")),
                Err(error) => serve_failure(runtime, app, error, label),
            },
            Err(error) => serve_failure(runtime, app, error, label),
        },
        Ok(_) => {
            runtime.dnd.log(&format!("{label} is neither file nor directory"));
            write_frame(runtime, app, &protocol::serve_error("EIO"), &format!("{label} EIO"));
        }
        Err(error) => serve_failure(runtime, app, error, label),
    }
}

/// Serve one directory breadth-first, with fresh handles from two upward.
fn serve_dir(runtime: &mut ShellRuntime, app: &App, root: PathBuf, meta: &str, label: &str) {
    let mut queue: VecDeque<(PathBuf, String, u32)> = VecDeque::new();
    queue.push_back((root, meta.to_owned(), 2));
    let mut next = 3_u32;
    let mut buffer = Vec::new();
    while let Some((directory, meta, handle)) = queue.pop_front() {
        let fd = match sys::dir::open_dir(&directory) {
            Ok(fd) => fd,
            Err(error) => {
                serve_failure(runtime, app, error, label);
                return;
            }
        };
        let mut names = Vec::new();
        if let Err(error) = sys::dir::read_names(&fd, &mut buffer, &mut names) {
            serve_failure(runtime, app, error, label);
            return;
        }
        let mut children: Vec<(OsString, PathBuf, Kind)> = Vec::with_capacity(names.len());
        for entry in &names {
            let name = OsStr::from_bytes(entry.name().as_bytes()).to_os_string();
            let child = directory.join(&name);
            let kind = match sys::stat::lstat(&child) {
                Ok(stat) if sys::stat::is_symlink(&stat) => Kind::Path,
                Ok(stat) if sys::stat::is_dir(&stat) => Kind::Directory,
                Ok(stat) if sys::stat::is_file(&stat) => Kind::Path,
                Ok(_) | Err(_) => continue,
            };
            children.push((name, child, kind));
        }
        let mut joined = Vec::new();
        for (index, (name, _, _)) in children.iter().enumerate() {
            if index > 0 {
                joined.push(b'\0');
            }
            joined.extend_from_slice(name.as_bytes());
        }
        serve_bytes(runtime, app, &format!("{meta}:X={handle}"), &joined, &format!("{label} dir"));
        for (index, (_, child, kind)) in children.into_iter().enumerate() {
            let child_meta = format!("{meta}:Y={handle}:y={}", index.saturating_add(1));
            match kind {
                Kind::Directory => {
                    queue.push_back((child, child_meta, next));
                    next = next.saturating_add(1);
                }
                Kind::Path => serve_path(runtime, app, &child, &child_meta, label),
            }
        }
    }
}

/// What one served child is: a queued directory or a directly served path.
#[derive(Clone, Copy)]
enum Kind {
    Directory,
    Path,
}

/// Write every frame one payload produces, logging each.
fn serve_bytes(runtime: &mut ShellRuntime, app: &App, meta: &str, bytes: &[u8], label: &str) {
    for (index, frame) in protocol::serve_data(meta, bytes).into_iter().enumerate() {
        write_frame(runtime, app, &frame, &format!("{label} frame {}", index.saturating_add(1)));
    }
}

/// Answer one failed serve with its errno name.
fn serve_failure(runtime: &mut ShellRuntime, app: &App, error: rustix::io::Errno, label: &str) {
    let name = errno_name(error);
    runtime.dnd.log(&format!("{label} failed {name}"));
    write_frame(runtime, app, &protocol::serve_error(name), &format!("{label} {name}"));
}

/// Write one frame and log its label.
pub(super) fn write_frame(runtime: &mut ShellRuntime, app: &App, frame: &[u8], label: &str) {
    emit(&mut runtime.dnd, app, frame, label);
}

/// Write one frame with its label, for an adapter holding the log alone.
pub(super) fn emit(dnd: &mut crate::dnd::Dnd, app: &App, frame: &[u8], label: &str) {
    dnd.log(&format!("write {label} {} bytes", frame.len()));
    if !app.write(frame) {
        dnd.log(&format!("write {label} failed"));
    }
}

/// A short label for one outgoing frame, for the diagnostics log.
fn frame_label(frame: &[u8]) -> &'static str {
    if frame.starts_with(b"\x1b]72;t=o:o=3") {
        "agree"
    } else if frame.starts_with(b"\x1b]72;t=p:x=0") {
        "present"
    } else if frame.starts_with(b"\x1b]72;t=p:x=-1") {
        "badge"
    } else if frame.starts_with(b"\x1b]72;t=P:x=-1") {
        "start"
    } else if frame.starts_with(b"\x1b]72;t=E:y=-1") {
        "cancel drag"
    } else if frame.starts_with(b"\x1b]72;t=m:o=2") {
        "agree self drop"
    } else if frame.starts_with(b"\x1b]72;t=m:o=0") {
        "reject hover"
    } else if frame.starts_with(b"\x1b]72;t=r:o=2") {
        "finish self drop"
    } else if frame.starts_with(b"\x1b]72;t=r:o=0") {
        "cancel drop"
    } else {
        "frame"
    }
}

/// The POSIX name of one errno.
fn errno_name(error: rustix::io::Errno) -> &'static str {
    use rustix::io::Errno;
    if error == Errno::NOENT {
        "ENOENT"
    } else if error == Errno::ACCESS {
        "EACCES"
    } else if error == Errno::PERM {
        "EPERM"
    } else if error == Errno::NOTDIR {
        "ENOTDIR"
    } else if error == Errno::ISDIR {
        "EISDIR"
    } else if error == Errno::LOOP {
        "ELOOP"
    } else if error == Errno::NAMETOOLONG {
        "ENAMETOOLONG"
    } else if error == Errno::MFILE {
        "EMFILE"
    } else if error == Errno::NFILE {
        "ENFILE"
    } else if error == Errno::NOMEM {
        "ENOMEM"
    } else if error == Errno::FBIG {
        "EFBIG"
    } else {
        "EIO"
    }
}
