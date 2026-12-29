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
use crate::dnd::{DndEvent, DropSource, FetchEvent, IncomingEvent, Op, Payload, Target, protocol, remote};
use crate::fs::location::Location;
use crate::shell::state::ShellEffect;
use crate::sys;
use opentui::prelude::{App, Cx};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
            if runtime.dnd.is_session_live() {
                let target = cell(&meta).and_then(|(column, row)| runtime.drop_target(column, row));
                let payload = runtime.dnd.session_payload().map(Payload::paths).unwrap_or_default();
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
            super::dnd_remote::cancel_serve(runtime);
            feed(runtime, app, DndEvent::End { canceled });
        }
        protocol::MetaKind::DragEvent => {
            runtime.dnd.log(&format!("terminal drag event x={:?}", meta.x));
        }
        kind if meta.is_hover() => incoming_hover(runtime, app, &meta, payload, kind),
        protocol::MetaKind::Request => incoming_data(runtime, app, &meta, payload),
        protocol::MetaKind::Continue => {
            if let Some(bytes) = chunk_or_cancel(runtime, app, payload) {
                if runtime.dnd.incoming().is_fetching() {
                    fetch_frame(runtime, app, &meta, bytes);
                } else {
                    feed(
                        runtime,
                        app,
                        DndEvent::Incoming(IncomingEvent::Continue {
                            remote: meta.pixel_x == Some(1),
                            more: meta.more,
                            bytes,
                        }),
                    );
                }
            }
        }
        protocol::MetaKind::Report => incoming_report(runtime, app, &meta, payload),
        protocol::MetaKind::Error => protocol_error(runtime, app, &meta, payload),
        other => runtime.dnd.log(&format!("ignored {other:?}")),
    }
}

/// One terminal error frame: an ack, or an error routed to the live drop.
fn protocol_error(runtime: &mut ShellRuntime, app: &App, meta: &protocol::Meta, payload: &[u8]) {
    if meta.acknowledged(payload) {
        runtime.dnd.log("terminal ack OK");
        if matches!(runtime.dnd.op(), Op::Unannounced) {
            feed(runtime, app, DndEvent::Op(Op::Unannounced));
        }
        return;
    }
    let text = String::from_utf8_lossy(payload).into_owned();
    runtime.dnd.log(&format!("terminal error {text}"));
    let errno = text.trim().to_owned();
    if runtime.dnd.incoming().is_fetching() {
        let keys = fetch_keys(meta);
        feed(runtime, app, DndEvent::Fetch(FetchEvent::Report { keys, errno, description: String::new() }));
    } else if runtime.dnd.incoming().is_live() {
        feed(runtime, app, DndEvent::Incoming(IncomingEvent::Report { errno, description: String::new() }));
    } else {
        let reason = if text.is_empty() { "the terminal refused it".to_owned() } else { text };
        runtime.push_error(app, &format!("Couldn't drop: {}", super::notify_ops::ended(&reason)));
        feed(runtime, app, DndEvent::Cancel);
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
    if runtime.dnd.is_session_live() {
        if departing(meta) {
            runtime.dnd.log("outgoing drag left the window");
            feed(runtime, app, DndEvent::End { canceled: true });
            return;
        }
        let point = cell(meta);
        runtime.dnd_hover_crumb = point.and_then(|(column, row)| runtime.crumb_hover(column, row));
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
    // The drop belongs to the pane under the cell, not to whichever pane
    // happened to own the keyboard. Activating it here is what makes the
    // landing below read that pane's folder.
    if let Some((column, row)) = cell(meta)
        && let Some(side) = runtime.view.files_contains_point(column, row)
        && side != runtime.active_side()
    {
        runtime.dnd.log(&format!("incoming drop targets the {side:?} pane"));
        runtime.apply_effect(app, ShellEffect::ActivatePane(side));
    }
    // Snapshot the landing now: the remote fetch may run while the user
    // navigates the pane, and the drop still belongs to this folder.
    let Location::Directory(landing) = runtime.active_pane_mut().tabs.browser().location() else {
        runtime.dnd.log("incoming drop in a virtual location");
        write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
        feed(runtime, app, DndEvent::Incoming(IncomingEvent::Leave));
        runtime.push_info(app, "Can't drop: the target is not a folder.");
        return;
    };
    let landing = landing.clone();
    feed(runtime, app, DndEvent::Incoming(IncomingEvent::Landed { mime_index: index, landing: Some(landing) }));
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
    let Some(bytes) = chunk_or_cancel(runtime, app, payload) else {
        return;
    };
    if runtime.dnd.incoming().is_fetching() {
        fetch_frame(runtime, app, meta, bytes);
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

/// Apply one fetch response frame, keyed or keyless.
fn fetch_frame(runtime: &mut ShellRuntime, app: &App, meta: &protocol::Meta, bytes: Vec<u8>) {
    let keys = fetch_keys(meta);
    if bytes.is_empty() && !meta.more {
        runtime.dnd.log("fetch eof");
        // A typed terminator still names an empty entry's kind; feed it as the
        // first chunk before settling so an empty file or folder keeps it.
        if meta.pixel_x.is_some() {
            feed(
                runtime,
                app,
                DndEvent::Fetch(FetchEvent::Chunk { keys, served: served(meta), more: false, payload: Vec::new() }),
            );
        }
        feed(runtime, app, DndEvent::Fetch(FetchEvent::Eof { keys }));
        return;
    }
    feed(
        runtime,
        app,
        DndEvent::Fetch(FetchEvent::Chunk { keys, served: served(meta), more: meta.more, payload: bytes }),
    );
}

/// One terminal error report, routed to the fetch while it is live.
fn incoming_report(runtime: &mut ShellRuntime, app: &App, meta: &protocol::Meta, payload: &[u8]) {
    let errno = String::from_utf8_lossy(payload).trim().to_owned();
    runtime.dnd.log(&format!("incoming report {errno}"));
    let event = if runtime.dnd.incoming().is_fetching() {
        let keys = fetch_keys(meta);
        DndEvent::Fetch(FetchEvent::Report { keys, errno, description: String::new() })
    } else if runtime.dnd.incoming().is_live() {
        DndEvent::Incoming(IncomingEvent::Report { errno, description: String::new() })
    } else if runtime.dnd.is_session_live() || runtime.dnd.is_live() {
        let reason = if errno.is_empty() { "the terminal refused it".to_owned() } else { errno };
        runtime.push_error(app, &format!("Couldn't drop: {}", super::notify_ops::ended(&reason)));
        feed(runtime, app, DndEvent::Cancel);
        return;
    } else {
        return;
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

/// One base64 chunk, or the reason it did not decode.
///
/// One frame carries at most [`protocol::ENCODED_CHUNK_MAX`] base64
/// characters, so a hostile frame cannot allocate an unbounded decode buffer.
fn decode_chunk(payload: &[u8]) -> Result<Vec<u8>, String> {
    use base64::Engine;
    if payload.len() > protocol::ENCODED_CHUNK_MAX {
        return Err(format!("a chunk is over {} encoded bytes", protocol::ENCODED_CHUNK_MAX));
    }
    let text = std::str::from_utf8(payload).map_err(|error| error.to_string())?;
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(text.trim_end_matches('='))
        .map_err(|error| error.to_string())
}

/// One decoded chunk, or `None` after cancelling the drop it belongs to.
///
/// A frame that does not decode is not data: feeding an empty chunk would read
/// as the end of the payload and finish a truncated drop as success. A live
/// fetch aborts; an incoming reception is told to cancel.
fn chunk_or_cancel(runtime: &mut ShellRuntime, app: &App, payload: &[u8]) -> Option<Vec<u8>> {
    match decode_chunk(payload) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            runtime.dnd.log(&format!("chunk did not decode: {error}"));
            if runtime.dnd.incoming().is_fetching() {
                feed(runtime, app, DndEvent::Fetch(remote::Event::Abort));
            } else {
                write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
                feed(runtime, app, DndEvent::Incoming(IncomingEvent::Leave));
            }
            None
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
    super::dnd_remote::cancel_serve(runtime);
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
        .and_then(|payload| usize::try_from(index).ok().and_then(|index| payload.served_item(index)));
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
    super::dnd_remote::serve_path(runtime, app, &path, &meta, "serve");
}

/// Drop synthetic archive addresses: only a real path can be trashed.
///
/// A move epilogue trashes the drag sources after the payload was handed to
/// another application. A member URI is never a file (serving it is refused),
/// so it must not reach the trash writer.
pub(super) fn real_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.into_iter().filter(|path| !crate::fs::archive::scheme::is_archive_address(path)).collect()
}

/// Route one finished self-drop to its target.
///
/// A terminal session answers the wire handshake; a local gesture writes no
/// frames because the terminal never offered or started the drag.
pub(super) fn self_drop(
    runtime: &mut ShellRuntime,
    app: &App,
    source: DropSource,
    target: Option<Target>,
    payload: &Payload,
    copy: bool,
) {
    let wire = source == DropSource::Session;
    match target {
        None => {
            runtime.dnd.log("self drop rejected");
            if wire {
                write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
            }
        }
        Some(Target::Terminal) => {
            let paths = payload.paths();
            runtime.dnd.log(&format!("self drop terminal {}", crate::terminal::paste::paste_text(&paths)));
            if runtime.terminal.paste_paths(&paths) {
                runtime.dnd.log("self drop pasted");
                if wire {
                    write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
                }
            } else {
                runtime.dnd.log("self drop terminal refused");
                runtime.push_info(app, "Can't drop: the terminal can't take it.");
                if wire {
                    write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
                }
            }
        }
        Some(Target::Tab { pane, index, path }) => {
            if wire {
                write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
            }
            runtime.dnd.log(&format!("self drop on tab {index} opens {}", path.display()));
            runtime.in_pane(app, pane, true, |this| {
                this.select_tab(app, index);
                this.navigate_fresh(app, Location::Directory(path), None);
            });
        }
        Some(target) => {
            let Some(destination) = super::gesture::resolve_drop_target(runtime, &target) else {
                runtime.dnd.log("self drop target vanished");
                if wire {
                    write_frame(runtime, app, &protocol::cancel_drop(), "cancel drop");
                }
                return;
            };
            runtime.activate_for_destination(app, &destination);
            if payload.any_member() {
                super::archive::member_self_drop(runtime, app, &target, &destination, payload, wire);
                return;
            }
            if wire {
                write_frame(runtime, app, &protocol::finish_self_drop(), "finish self drop");
            }
            if target.is_trash() {
                runtime.dnd.log("self drop trashes");
                runtime.trash_paths(app, payload.paths(), None);
            } else if copy {
                runtime.dnd.log(&format!("self drop copies into {}", destination.display()));
                runtime.copy_into(app, destination, payload);
            } else {
                runtime.dnd.log(&format!("self drop into {}", destination.display()));
                runtime.move_into(app, destination, payload);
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
        IncomingEffect::Drop(paths) => land(runtime, app, paths, None),
        IncomingEffect::Staged(landing) => {
            let paths = runtime.remote.take_staged();
            land(runtime, app, paths, landing);
        }
        IncomingEffect::Fetch(effect) => super::dnd_remote::apply(runtime, app, effect),
    }
}

/// Land one decoded or staged drop in the current folder or the Trash.
///
/// A staged remote drop carries the landing directory it was accepted at, so
/// navigation during the fetch cannot retarget it. A local drop lands now and
/// uses the current folder.
fn land(runtime: &mut ShellRuntime, app: &App, paths: Vec<PathBuf>, landing: Option<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let snapshot_trash = landing.as_deref().is_some_and(|path| runtime.is_trash_path(path));
    let trashes = if landing.is_some() {
        snapshot_trash
    } else {
        runtime.operation_place() == super::notify_ops::OperationPlace::Trash
    };
    if trashes {
        let staging = runtime.remote.take_staging();
        runtime.dnd.log(&format!("incoming trashes {}", paths.len()));
        runtime.trash_paths(app, paths, staging);
        return;
    }
    let cwd = if let Some(landing) = landing {
        landing
    } else {
        let Location::Directory(cwd) = runtime.active_pane_mut().tabs.browser().location() else {
            runtime.push_info(app, "Can't drop: the target is not a folder.");
            return;
        };
        cwd.clone()
    };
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

#[cfg(test)]
mod tests {
    use super::super::tests::{TempTree, thumbnail_runtime};
    use super::decode_chunk;
    use crate::fs::location::Location;
    use crate::panes::layout::PaneSide;
    use crate::shell::runtime::RuntimeEvent;
    use opentui::prelude::Widget;
    use opentui::testing::TestApp;
    use std::path::Path;
    use std::time::Duration;

    #[test]
    fn a_base64_chunk_decodes_or_names_its_error() {
        assert_eq!(decode_chunk(b"YWJj"), Ok(b"abc".to_vec()));
        assert_eq!(decode_chunk(b"YWJj=="), Ok(b"abc".to_vec()), "padding is trimmed first");
        assert_eq!(decode_chunk(b""), Ok(Vec::new()), "the empty terminator is valid");
        assert!(decode_chunk(b"!!").is_err(), "an invalid alphabet is an error, not empty data");
        assert!(decode_chunk(&[0xff]).is_err(), "non UTF-8 is an error");
        assert!(decode_chunk(&vec![b'A'; super::protocol::ENCODED_CHUNK_MAX]).is_ok(), "the frame limit fits");
        assert!(
            decode_chunk(&vec![b'A'; super::protocol::ENCODED_CHUNK_MAX.saturating_add(1)]).is_err(),
            "one byte over the per-frame decode cap is rejected"
        );
    }

    #[test]
    fn a_move_epilogue_never_trashes_an_archive_member_address() {
        let real = std::path::PathBuf::from("/tmp/inner.txt");
        let member = std::path::PathBuf::from(crate::fs::archive::scheme::format(
            Path::new("/tmp/a.zip"),
            Path::new("inner.txt"),
        ));
        assert_eq!(super::real_paths(vec![real.clone(), member]), vec![real], "only the real path is trashable");
    }

    /// Inject one literal OSC 72 reply frame and settle it.
    fn reply(app: &TestApp, meta: &str) {
        let frame = format!("\x1b]72;{meta}\x1b\\").into_bytes();
        app.proxy().send(RuntimeEvent::DndReply(frame)).expect("the reply sends");
        app.advance(Duration::ZERO);
    }

    /// Drain every queued terminal write and return the OSC 72 frames in order.
    fn written(app: &TestApp) -> Vec<Vec<u8>> {
        let session = app.session();
        let mut output = Vec::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        while let Some(ticket) = session.read_output(&mut buffer).expect("the output reads") {
            let len = ticket.len();
            output.extend_from_slice(buffer.get(..len).expect("the read fits the buffer"));
            session.complete_output(ticket, true).expect("the output completes");
        }
        let mut frames = Vec::new();
        let mut index = 0;
        while let Some(offset) =
            output.get(index..).and_then(|rest| rest.windows(4).position(|pair| pair == b"\x1b]72"))
        {
            let start = index.saturating_add(offset);
            let Some(rest) = output.get(start..) else { break };
            let Some(end) = rest.windows(2).position(|pair| pair == b"\x1b\\") else { break };
            let frame = rest.get(..end.saturating_add(2)).expect("the frame end").to_vec();
            if frame.starts_with(b"\x1b]72;") {
                frames.push(frame);
            }
            index = start.saturating_add(end).saturating_add(2);
        }
        frames
    }

    /// The base64 of one frame payload.
    fn b64(payload: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(payload)
    }

    /// Drive one remote `text/uri-list` drop up to its first fetch response.
    fn begin_remote_file(app: &TestApp, uri: &[u8]) {
        reply(app, "t=m;text/uri-list text/plain");
        reply(app, "t=M;text/uri-list text/plain");
        reply(app, &format!("t=r:x=1:X=1:m=1;{}", b64(uri)));
        reply(app, "t=r:x=1:X=1:m=0;");
    }

    #[test]
    fn an_incoming_drag_during_the_ending_epilogue_is_not_a_self_hover() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let payload = crate::dnd::Payload::new(vec![crate::dnd::PendingItem::real(tree.root.join("x"), false)]);
            let _ = runtime.dnd.transition(
                crate::dnd::DndEvent::PressEntry {
                    payload,
                    collapse: None,
                    pending: None,
                    mods: crate::dnd::PressMods::default(),
                    at: (1, 1),
                },
                1,
            );
            let _ = runtime.dnd.transition(crate::dnd::DndEvent::Offer, 1);
            let _ = runtime.dnd.transition(crate::dnd::DndEvent::End { canceled: false }, 1);
        }
        assert!(runtime.borrow().dnd.session_payload().is_some(), "the epilogue keeps the payload");
        assert!(!runtime.borrow().dnd.is_session_live());
        let _ = written(&app);

        reply(&app, "t=m;text/uri-list");
        let frames = written(&app);
        assert!(
            frames.iter().any(|frame| frame.starts_with(b"\x1b]72;t=m:o=1")),
            "the hover is answered as an incoming one: {frames:?}"
        );
        reply(&app, "t=M;text/uri-list");
        let frames = written(&app);
        assert!(
            frames.iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:x=1")),
            "the drop requests its data instead of being swallowed: {frames:?}"
        );
    }

    #[test]
    fn a_departing_frame_clears_a_live_outgoing_session() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let payload = crate::dnd::Payload::new(vec![crate::dnd::PendingItem::real(tree.root.join("x"), false)]);
            let _ = runtime.dnd.transition(
                crate::dnd::DndEvent::PressEntry {
                    payload,
                    collapse: None,
                    pending: None,
                    mods: crate::dnd::PressMods::default(),
                    at: (1, 1),
                },
                1,
            );
            let _ = runtime.dnd.transition(crate::dnd::DndEvent::Offer, 1);
        }
        assert!(runtime.borrow().dnd.is_session_live());
        reply(&app, "t=m:x=-1:y=-1");
        assert!(!runtime.borrow().dnd.is_session_live(), "the drag left the window, so the session ends");
        assert_eq!(runtime.borrow().dnd.session_token(), None, "a later drag is not blocked");
    }

    #[test]
    fn a_keyless_fetch_continuation_is_not_dropped() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let _runtime = thumbnail_runtime(&app, &tree);
        begin_remote_file(&app, b"file:///far/x");

        reply(&app, &format!("t=r:x=1:y=1:m=1;{}", b64(b"first")));
        reply(&app, &format!("m=1;{}", b64(b"-second")));
        reply(&app, "m=0;");

        assert!(app.wait_until(Duration::from_secs(5), || tree.root.join("x").exists()), "the staged file lands");
        assert_eq!(
            std::fs::read(tree.root.join("x")).expect("the staged file lands"),
            b"first-second",
            "the keyless continuation extends the staged file"
        );
    }

    #[test]
    fn a_remote_drop_lands_where_it_was_accepted_after_navigation() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let elsewhere = tree.root.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("the other folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/x");
        reply(&app, &format!("t=r:x=1:y=1:m=1;{}", b64(b"first")));

        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |this| {
            this.navigate_fresh(&app, Location::Directory(elsewhere.clone()), None);
        });
        reply(&app, &format!("m=1;{}", b64(b"-second")));
        reply(&app, "m=0;");

        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("x").exists()),
            "the file lands at the accepted folder"
        );
        assert_eq!(std::fs::read(tree.root.join("x")).expect("the file lands"), b"first-second");
        assert!(!elsewhere.join("x").exists(), "navigation during the fetch does not retarget the drop");
    }

    #[test]
    fn an_incoming_drop_over_the_inactive_pane_targets_it() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let second = tree.root.join("second");
        std::fs::create_dir(&second).expect("the second folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.navigate_fresh(&app, Location::Directory(second.clone()), None);
        });
        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |_| {});
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        let _ = app.render();
        let rect = runtime.borrow().pane(PaneSide::Second).grid.widget().rect();
        let column = crate::shell::layout::screen_cell(rect.screen_x).saturating_add(2);
        let row = crate::shell::layout::screen_cell(rect.screen_y).saturating_add(1);

        reply(&app, "t=m;text/uri-list text/plain");
        reply(&app, &format!("t=M:x={column}:y={row};text/uri-list text/plain"));

        assert_eq!(
            runtime.borrow().layout.resolved_active(),
            PaneSide::Second,
            "the drop resolves to the pane under the cell"
        );
        assert_eq!(
            runtime.borrow().active_pane().tabs.browser().location().as_path(),
            Some(second.as_path()),
            "and lands in that pane's folder, not the previously active one"
        );
    }
    /// Drain OSC 72 frames until at least `count` arrived, or panic after five seconds.
    fn frames_until(app: &TestApp, count: usize) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let arrived = app.wait_until(Duration::from_secs(5), || {
            frames.extend(written(app));
            frames.len() >= count
        });
        assert!(arrived, "the expected frames arrived: got {frames:?}");
        frames
    }

    #[test]
    fn a_remote_empty_file_keeps_its_kind() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/empty");
        reply(&app, "t=r:x=1:y=1:X=0:m=1;");
        reply(&app, "t=r:x=1:y=1:X=0:m=0;");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(5));
                tree.root.join("empty").is_file()
            }),
            "an empty remote file lands"
        );
        assert_eq!(std::fs::read(tree.root.join("empty")).expect("the empty file reads"), b"");
        let _ = runtime;
    }

    #[test]
    fn a_remote_empty_file_with_a_typed_terminator_keeps_its_kind() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let _runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/empty");
        reply(&app, "t=r:x=1:y=1:X=0:m=0;");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(5));
                tree.root.join("empty").is_file()
            }),
            "a typed terminator still names an empty file"
        );
    }

    #[test]
    fn a_remote_empty_directory_keeps_its_kind() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let _runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/emptydir");
        reply(&app, "t=r:x=1:y=1:X=2:m=1;");
        reply(&app, "t=r:x=1:y=1:X=2:m=0;");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(5));
                tree.root.join("emptydir").is_dir()
            }),
            "an empty remote directory lands"
        );
        assert_eq!(
            std::fs::read_dir(tree.root.join("emptydir")).expect("the folder reads").count(),
            0,
            "the folder stays empty"
        );
    }

    #[test]
    fn a_terminal_error_frame_cancels_an_incoming_drop_with_a_cancel_frame() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = written(&app);
        reply(&app, "t=m;text/uri-list");
        reply(&app, "t=M;text/uri-list");
        reply(&app, "t=E;ENOENT");
        assert!(
            written(&app).iter().any(|frame| frame.as_slice() == b"\x1b]72;t=r:o=0\x1b\\".as_slice()),
            "an error report cancels a live incoming drop"
        );
        assert!(!runtime.borrow().dnd.incoming().is_live());
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Couldn't drop"));
    }

    #[test]
    fn a_terminal_error_frame_aborts_a_remote_fetch_and_clears_its_staging() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/x");
        let staging = runtime.borrow().remote.staging().map(Path::to_path_buf).expect("staging exists");
        reply(&app, "t=E;EPERM");
        assert!(
            written(&app).iter().any(|frame| frame.as_slice() == b"\x1b]72;t=r:o=0\x1b\\".as_slice()),
            "a fetch error cancels the drop"
        );
        assert!(!runtime.borrow().dnd.incoming().is_live());
        assert!(app.wait_until(Duration::from_secs(5), || !staging.exists()), "the fetch error removes staging");
    }

    #[test]
    fn a_stale_remote_timer_token_cannot_abort_the_next_fetch() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/x");
        let _ = written(&app);
        reply(&app, "t=m:x=-1:y=-1");
        assert!(!runtime.borrow().dnd.incoming().is_live());

        begin_remote_file(&app, b"file:///far/x");
        let staging = runtime.borrow().remote.staging().map(Path::to_path_buf).expect("second staging exists");
        let app_proxy = app.proxy();
        app_proxy.send(RuntimeEvent::RemoteTimer { token: 1 }).expect("the stale timer sends");
        app.advance(Duration::ZERO);
        assert!(runtime.borrow().dnd.incoming().is_fetching(), "the new fetch is still waiting");
        assert!(staging.is_dir());
        reply(&app, "t=r:x=1:y=1:X=0:m=1;");
        reply(&app, "t=r:x=1:y=1:X=0:m=0;");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(5));
                tree.root.join("x").is_file()
            }),
            "the second fetch completes"
        );
    }

    #[test]
    fn a_remote_drop_lands_in_the_snapshot_when_the_user_enters_the_trash() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let trash = tree.places().data_home().join("Trash").join("files");
        std::fs::create_dir_all(&trash).expect("the trash folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/snapshot");
        let _ = written(&app);
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(trash), None);
        reply(&app, "t=r:x=1:y=1:X=0:m=1;");
        reply(&app, "t=r:x=1:y=1:X=0:m=0;");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(5));
                tree.root.join("snapshot").is_file()
            }),
            "the drop lands in the folder accepted at, not the Trash opened later"
        );
    }

    #[test]
    fn a_remote_drop_accepted_in_the_trash_trashes_after_navigation() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let places = tree.places();
        let data_home = places.data_home();
        let trash = data_home.join("Trash").join("files");
        let info = data_home.join("Trash").join("info");
        std::fs::create_dir_all(&trash).expect("the trash folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(trash.clone()), None);
        let _ = app.render();
        begin_remote_file(&app, b"file:///far/trashed");
        let _ = written(&app);
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(tree.root.clone()), None);
        reply(&app, "t=r:x=1:y=1:X=0:m=1;");
        reply(&app, "t=r:x=1:y=1:X=0:m=0;");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(5));
                trash.join("trashed").is_file()
            }),
            "the drop accepted in the Trash lands there"
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || info.join("trashed.trashinfo").is_file()),
            "the Trash decision creates its metadata"
        );
    }

    #[test]
    fn consecutive_serve_requests_answer_in_fifo_order() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let one = tree.root.join("one");
        let two = tree.root.join("two");
        std::fs::write(&one, b"A").expect("one writes");
        std::fs::write(&two, b"B").expect("two writes");
        let runtime = thumbnail_runtime(&app, &tree);
        let payload = crate::dnd::Payload::new(vec![
            crate::dnd::PendingItem::real(one, false),
            crate::dnd::PendingItem::real(two, false),
        ]);
        {
            let mut rt = runtime.borrow_mut();
            let effects = rt.dnd.transition(
                crate::dnd::DndEvent::PressEntry {
                    payload,
                    collapse: None,
                    pending: None,
                    mods: crate::dnd::PressMods::default(),
                    at: (1, 1),
                },
                1,
            );
            rt.apply_dnd_effects(&app, effects);
            let effects = rt.dnd.transition(crate::dnd::DndEvent::Offer, 1);
            rt.apply_dnd_effects(&app, effects);
        }
        let _ = written(&app);
        reply(&app, "t=k:x=1");
        reply(&app, "t=k:x=2");
        let frames = frames_until(&app, 4);
        let first = frames.iter().position(|frame| frame.starts_with(b"\x1b]72;t=k:x=1:m=1;")).expect("first data");
        let first_end =
            frames.iter().position(|frame| frame.as_slice() == b"\x1b]72;t=k:x=1:m=0\x1b\\").expect("first end");
        let second = frames.iter().position(|frame| frame.starts_with(b"\x1b]72;t=k:x=2:m=1;")).expect("second data");
        let second_end =
            frames.iter().position(|frame| frame.as_slice() == b"\x1b]72;t=k:x=2:m=0\x1b\\").expect("second end");
        assert!(first < first_end && first_end < second && second < second_end, "FIFO order: {frames:?}");
    }

    #[test]
    fn a_drop_on_the_inactive_panes_tab_chip_targets_that_tab() {
        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let first = tree.root.join("a");
        let dest = tree.root.join("dest");
        std::fs::create_dir(&first).expect("the first folder");
        std::fs::create_dir(&dest).expect("the dest folder");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.navigate_fresh(&app, Location::Directory(tree.root.clone()), None);
            this.open_tab_at(&app, Location::Directory(first), None);
        });
        let mut cell = None;
        for _ in 0..100 {
            let _ = app.render();
            for row in 0..12 {
                for column in 0..120 {
                    if runtime.borrow().pane(PaneSide::Second).tab_strip.chip_at(column, row) == Some(1) {
                        cell = Some((column, row));
                        break;
                    }
                }
                if cell.is_some() {
                    break;
                }
            }
            if cell.is_some() {
                break;
            }
            app.advance(Duration::from_millis(20));
        }
        let cell = cell.expect("the second pane's second chip mounts");
        let payload = crate::dnd::Payload::new(vec![crate::dnd::PendingItem::real(dest.clone(), true)]);
        {
            let mut rt = runtime.borrow_mut();
            let effects = rt.dnd.transition(
                crate::dnd::DndEvent::PressEntry {
                    payload: payload.clone(),
                    collapse: None,
                    pending: None,
                    mods: crate::dnd::PressMods::default(),
                    at: (1, 1),
                },
                1,
            );
            rt.apply_dnd_effects(&app, effects);
        }
        let target = runtime.borrow().drop_target(cell.0, cell.1);
        assert!(
            matches!(&target, Some(crate::dnd::Target::Tab { pane: PaneSide::Second, index: 1, path }) if *path == dest),
            "the inactive pane's chip names its pane and index: {target:?}"
        );
        {
            let mut rt = runtime.borrow_mut();
            super::self_drop(&mut rt, &app, crate::dnd::DropSource::Local, target, &payload, false);
        }
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "the active pane stays put");
        assert_eq!(
            runtime.borrow().pane(PaneSide::Second).tabs.browser().location().as_path(),
            Some(dest.as_path()),
            "the drop opens the dragged folder in the inactive pane's tab"
        );
    }
}
