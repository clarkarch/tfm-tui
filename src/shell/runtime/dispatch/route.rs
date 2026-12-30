//! The runtime event router.

use super::super::{RuntimeEvent, ShellRuntime};
use crate::shell::tab_strip_view::TabInput;
use opentui::prelude::Cx;
use std::sync::Arc;

impl ShellRuntime {
    #[allow(clippy::too_many_lines, reason = "one exhaustive router over every runtime event")]
    pub(in crate::shell::runtime) fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::Theme(event) => super::theme::handle(self, cx, event),
            RuntimeEvent::State(event) => super::input::state(self, cx, event),
            RuntimeEvent::Action(action) => super::input::action(self, cx, *action),
            RuntimeEvent::Tab { side, input } => {
                let (side, input) = (*side, *input);
                // A hover only paints the chip under the pointer: it must not
                // leave the hovered pane owning the keyboard. Every other tab
                // input is a deliberate click, so that pane becomes active.
                let restore = matches!(input, TabInput::Hover { .. });
                self.in_pane(cx.app(), side, restore, |this| super::tabs::input(this, cx, input));
            }
            RuntimeEvent::KeyChange(change) => super::input::key_change(self, cx, change),
            RuntimeEvent::CapturePress(shortcut) => super::input::capture_press(self, cx, shortcut),
            RuntimeEvent::Capture(event) => super::input::capture(self, cx, event),
            RuntimeEvent::FileHover { side, index } => {
                let (side, index) = (*side, *index);
                self.in_pane(cx.app(), side, true, |this| super::files::hover(this, cx, index));
            }
            RuntimeEvent::FileViewScrolled { side, view } => {
                let (side, view) = (*side, *view);
                self.in_pane(cx.app(), side, true, |this| super::files::view_scrolled(this, cx, view));
            }
            RuntimeEvent::FileEmptyClick { side } => {
                if self.file_transition_running(*side) {
                    return;
                }
                let side = *side;
                self.in_pane(cx.app(), side, false, |this| super::files::empty_click(this, cx));
            }
            RuntimeEvent::FilePress { side, index, modifiers, column, row } => {
                if self.file_transition_running(*side) {
                    return;
                }
                let (side, index, modifiers, column, row) = (*side, *index, *modifiers, *column, *row);
                self.in_pane(cx.app(), side, false, |this| {
                    super::gesture::press(this, cx, index, modifiers, column, row);
                });
            }
            RuntimeEvent::FileDrag { side, column, row } => {
                if self.file_transition_running(*side) {
                    return;
                }
                let (side, column, row) = (*side, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::gesture::drag(this, cx, column, row));
            }
            RuntimeEvent::FileRelease { side, column, row } => {
                // A release always reaches the gesture machine: it may be the
                // one event that clears a freeze started before the transition.
                let (side, column, row) = (*side, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::gesture::release(this, cx, column, row));
            }
            RuntimeEvent::BackgroundPress { side, column, row } => {
                if self.file_transition_running(*side) {
                    return;
                }
                let (side, column, row) = (*side, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::gesture::background_press(this, cx, column, row));
            }
            RuntimeEvent::RegionPress { column, row } => super::gesture::region_press(self, cx, *column, *row),
            RuntimeEvent::BackgroundDrag { side, column, row } => {
                if self.file_transition_running(*side) {
                    return;
                }
                let (side, column, row) = (*side, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::gesture::background_drag(this, cx, column, row));
            }
            RuntimeEvent::BackgroundRelease { side, column, row } => {
                let (side, column, row) = (*side, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::gesture::background_release(this, cx, column, row));
            }
            RuntimeEvent::GestureCancel => super::gesture::cancel(self, cx),
            RuntimeEvent::ResizePress { edge, column, row } => {
                self.resize_press(cx, *edge, *column, *row);
            }
            RuntimeEvent::ResizeDrag { column, row } => self.resize_drag(cx, *column, *row),
            RuntimeEvent::ResizeRelease { column, row } => self.resize_release(cx, *column, *row),
            RuntimeEvent::TerminalGripHover => self.terminal_grip_hover(),
            RuntimeEvent::DndReply(reply) => super::super::dnd::reply(self, cx, reply),
            RuntimeEvent::DndTimer { token } => super::super::dnd::timer(self, cx, *token),
            RuntimeEvent::DndServeChunk { generation, frames, label, done } => {
                super::super::dnd_remote::serve_chunk(self, cx.app(), *generation, frames, label, *done);
            }
            RuntimeEvent::DragEdgeScroll => super::gesture::edge_scroll(self, cx),
            RuntimeEvent::RemoteTimer { token } => super::super::dnd_remote::timeout(self, cx.app(), *token),
            RuntimeEvent::ContextClick { side, index, column, row } => {
                let (side, index, column, row) = (*side, *index, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::context::click(this, cx, index, column, row));
            }
            RuntimeEvent::ContextEmptyClick { side, column, row } => {
                let (side, column, row) = (*side, *column, *row);
                self.in_pane(cx.app(), side, false, |this| super::context::empty_click(this, cx, column, row));
            }
            RuntimeEvent::ContextPlaceClick { index, column, row } => {
                super::context::place_click(self, cx, *index, *column, *row);
            }
            RuntimeEvent::CloseContextMenu => super::context::close(self, cx),
            RuntimeEvent::ContextRetarget { column, row } => super::context::retarget(self, cx, *column, *row),
            RuntimeEvent::ContextPassThrough { column, row, modifiers } => {
                super::context::passthrough(self, cx, *column, *row, *modifiers);
            }
            RuntimeEvent::ContextMenuMove(direction) => super::context::menu_move(self, cx, *direction),
            RuntimeEvent::ContextMenuHover { area, index } => {
                super::context::menu_hover(self, cx, *area, *index);
            }
            RuntimeEvent::ContextMenuType(character) => super::context::menu_type(self, cx, *character),
            RuntimeEvent::ContextMenuBackspace => super::context::menu_backspace(self, cx),
            RuntimeEvent::ContextMenuEscape => super::context::menu_escape(self, cx),
            RuntimeEvent::ContextMenuActivate { area, index } => {
                super::context::menu_activate(self, cx, *area, *index);
            }
            RuntimeEvent::ContextMenuOpenSelected => super::context::menu_open_selected(self, cx),
            RuntimeEvent::ContextMenuCloseSubmenu => super::context::menu_close_submenu(self, cx),
            RuntimeEvent::DialogMove(direction) => super::dialog::move_cursor(self, cx, *direction),
            RuntimeEvent::DialogFocus(down) => super::dialog::focus(self, cx, *down),
            RuntimeEvent::DialogText { field, value } => super::dialog::text(self, cx, *field, value),
            RuntimeEvent::DialogType(character) => super::dialog::type_char(self, cx, *character),
            RuntimeEvent::DialogBackspace => super::dialog::backspace(self, cx),
            RuntimeEvent::DialogActivate(index) => super::dialog::activate(self, cx, *index),
            RuntimeEvent::DialogEscape => super::dialog::escape(self, cx),
            RuntimeEvent::ChoiceQuery(value) => super::dialog::choice_query(self, cx, value),
            RuntimeEvent::ChoiceRetry => super::dialog::choice_retry(self, cx),
            RuntimeEvent::PickerApps { generation, outcome } => {
                super::dialog::picker_apps(self, cx, *generation, outcome.clone());
            }
            RuntimeEvent::DialogStem(stem) => super::dialog::stem(self, cx, stem),
            RuntimeEvent::DialogStyle(style) => super::dialog::style(self, cx, *style),
            RuntimeEvent::DialogCycleStyle(backwards) => super::dialog::cycle_style(self, cx, *backwards),
            RuntimeEvent::DialogCopy => super::dialog::copy(self, cx),
            RuntimeEvent::OpenCommandEditor(id) => super::dialog::open_command_editor(self, cx, *id),
            RuntimeEvent::CommandTested { generation, output } => {
                super::dialog::command_tested(self, cx, *generation, output);
            }
            RuntimeEvent::UpdateChecked { generation, outcome } => {
                super::super::about::checked(self, cx.app(), *generation, outcome.clone());
            }
            RuntimeEvent::UpdateInstalled { generation, latest, result } => {
                super::super::about::installed(self, cx.app(), *generation, latest, result.clone());
            }
            RuntimeEvent::DesktopChecked { generation, offer } => {
                super::super::desktop::checked(self, cx.app(), *generation, *offer);
            }
            RuntimeEvent::DesktopAnswerSettled { generation, result } => {
                super::super::desktop::settled(self, cx.app(), *generation, result.clone());
            }
            RuntimeEvent::InlineCopy => super::inline::copy(self, cx),
            RuntimeEvent::InlineChanged(draft) => super::inline::changed(self, cx, draft),
            RuntimeEvent::InlineType(character) => super::inline::type_char(self, cx, *character),
            RuntimeEvent::InlineBackspace => super::inline::backspace(self, cx),
            RuntimeEvent::InlinePaste(text) => super::inline::paste(self, cx, text),
            RuntimeEvent::StatusBarClick => super::status::click(self, cx),
            RuntimeEvent::StatusBarTransientExpired { side, generation } => {
                let (side, generation) = (*side, *generation);
                self.in_pane(cx.app(), side, true, |this| {
                    super::status::bar_transient_expired(this, cx.app(), generation);
                });
            }

            RuntimeEvent::PlaceClick { index } => super::places::click(self, cx, *index),
            RuntimeEvent::PlaceHover(key) => super::places::hover(self, cx, key.as_ref()),
            RuntimeEvent::DevicesProbed { generation, outcome } => {
                super::places::devices_probed(self, cx, *generation, outcome);
            }
            RuntimeEvent::OpenMenu(source) => super::menu::open(self, cx, *source),
            RuntimeEvent::MenuKey(key) => super::menu::key(self, cx, *key),
            RuntimeEvent::TerminalResized { width, height } => super::terminal::resized(self, cx, *width, *height),
            RuntimeEvent::PixelResolution { width, height } => {
                super::terminal::pixel_resolution(self, cx, *width, *height);
            }
            RuntimeEvent::TopBarClick { side, click } => {
                let (side, click) = (*side, click.clone());
                self.in_pane(cx.app(), side, false, |this| super::topbar::click(this, cx, click));
            }
            RuntimeEvent::SortRightClick { side } => {
                let side = *side;
                self.in_pane(cx.app(), side, false, |this| super::topbar::sort_right_click(this, cx));
            }
            RuntimeEvent::TopBarHover { side, target, hovered } => {
                let (side, target, hovered) = (*side, *target, *hovered);
                self.in_pane(cx.app(), side, true, |this| super::topbar::hover(this, cx, target, hovered));
            }
            RuntimeEvent::ToolbarChanged(value) => super::topbar::toolbar_changed(self, cx, value),
            RuntimeEvent::ToolbarSubmit(value) => super::topbar::toolbar_submit(self, cx, value),
            RuntimeEvent::SearchTyped(character) => super::search::type_char(self, cx, *character),
            RuntimeEvent::SearchSubmit => super::search::submit(self, cx),
            RuntimeEvent::SpinnerTick { side, pane_generation } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                self.in_pane(cx.app(), side, true, |this| {
                    let frame = this.active_pane().spinner_frame;
                    super::status::tick_progress(this, cx.app(), frame);
                    super::view::spinner_tick(this, cx.app());
                });
            }
            RuntimeEvent::ThumbnailSettled(result) => super::view::thumbnail_settled(self, cx.app(), result),
            RuntimeEvent::PreviewDue { generation } => self.preview_due(cx.app(), *generation),
            RuntimeEvent::PreviewLoadingDue { generation } => self.preview_loading_due(*generation),
            RuntimeEvent::PreviewSettled(outcome) => self.preview_settled(cx.app(), outcome),
            RuntimeEvent::RasterSettled(result) => super::view::raster_settled(self, cx.app(), result),
            RuntimeEvent::DiskSettled(result) => super::view::disk_settled(self, cx.app(), result),
            RuntimeEvent::ProtocolSettled => self.settle_protocol(cx.app()),
            RuntimeEvent::ProtocolDeadline => self.protocol_deadline(cx.app()),
            RuntimeEvent::PathResolved { generation, result } => {
                super::config::path_resolved(self, cx, *generation, result);
            }
            RuntimeEvent::ConfigSaved { generation, result } => {
                super::config::saved(self, cx, *generation, result);
            }
            RuntimeEvent::ConfigWatch => super::config::watch(self, cx),
            RuntimeEvent::ConfigRetry => super::config::retry(self, cx),
            RuntimeEvent::SessionSaveDue { generation } => super::session::save_due(self, cx, *generation),
            RuntimeEvent::SessionSaved { generation, result } => {
                super::session::saved(self, cx, *generation, result);
            }
            RuntimeEvent::JournalSaved { generation, result } => {
                super::journal::saved(self, cx, *generation, result);
            }
            RuntimeEvent::FolderPoll { side, pane_generation, generation } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let generation = *generation;
                self.in_pane(cx.app(), side, true, |this| super::super::watch::poll(this, cx.app(), generation));
            }
            RuntimeEvent::FolderChangedDue { side, pane_generation, generation, kind } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (generation, kind) = (*generation, *kind);
                self.in_pane(cx.app(), side, true, |this| super::super::watch::due(this, cx.app(), generation, kind));
            }
            RuntimeEvent::SearchDue { side, pane_generation, epoch, generation } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (epoch, generation) = (*epoch, *generation);
                self.in_pane(cx.app(), side, true, |this| super::search::due(this, cx, epoch, generation));
            }
            RuntimeEvent::FilterRanked { pane_generation, epoch, generation, listing_generation, paths } => {
                let Some(side) = super::search::owning_side(self, *pane_generation) else {
                    return;
                };
                let (epoch, generation, listing_generation) = (*epoch, *generation, *listing_generation);
                self.in_pane(cx.app(), side, true, |this| {
                    super::search::filter_ranked(this, cx, epoch, generation, listing_generation, paths);
                });
            }
            RuntimeEvent::SearchBatch { pane_generation, epoch, generation, hits, visited } => {
                let Some(side) = super::search::owning_side(self, *pane_generation) else {
                    return;
                };
                let (epoch, generation, hits, visited) = (*epoch, *generation, hits.clone(), *visited);
                self.in_pane(cx.app(), side, true, |this| {
                    super::search::batch(this, cx, epoch, generation, hits, visited);
                });
            }
            RuntimeEvent::SearchSettled { pane_generation, epoch, generation, outcome } => {
                let Some(side) = super::search::owning_side(self, *pane_generation) else {
                    return;
                };
                let (epoch, generation) = (*epoch, *generation);
                self.in_pane(cx.app(), side, true, |this| {
                    super::search::settled(this, cx, epoch, generation, outcome);
                });
            }
            RuntimeEvent::ListingBatch { side, pane_generation, epoch, generation, entries, done } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (epoch, generation, done) = (*epoch, *generation, *done);
                self.in_pane(cx.app(), side, true, |this| {
                    super::listing::listing_batch(this, cx, epoch, generation, entries, done);
                });
            }
            RuntimeEvent::ListingFailed { side, pane_generation, epoch, generation, error } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (epoch, generation) = (*epoch, *generation);
                self.in_pane(cx.app(), side, true, |this| {
                    super::listing::listing_failed(this, cx, epoch, generation, error);
                });
            }
            RuntimeEvent::LoadingPlaceholderDue { side, pane_generation, epoch, generation } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (epoch, generation) = (*epoch, *generation);
                self.in_pane(cx.app(), side, true, |this| {
                    super::listing::loading_placeholder_due(this, cx, epoch, generation);
                });
            }
            RuntimeEvent::StatsDue { side, pane_generation, epoch, generation } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (epoch, generation) = (*epoch, *generation);
                self.in_pane(cx.app(), side, true, |this| super::listing::stats_due(this, cx, epoch, generation));
            }
            RuntimeEvent::StatsSettled { side, pane_generation, epoch, generation, updates, full } => {
                let side = super::search::owning_side(self, *pane_generation).unwrap_or(*side);
                let (epoch, generation, full) = (*epoch, *generation, *full);
                let updates = updates.clone();
                self.in_pane(cx.app(), side, true, |this| {
                    super::listing::stats_settled(this, cx, epoch, generation, &updates, full);
                });
            }
            RuntimeEvent::ToastPush(draft) => super::notify::push(self, cx.app(), draft.clone()),
            RuntimeEvent::ToastProgressStart { verb, unit, total, control } => {
                super::notify::progress_start(self, cx.app(), verb.clone(), *unit, *total, Arc::clone(control));
            }
            RuntimeEvent::ToastDismissAll => super::notify::dismiss_all(self, cx.app()),
            RuntimeEvent::ToastDismissNewest => super::notify::dismiss_newest(self, cx.app()),
            RuntimeEvent::ToastHover { id, hovered } => super::notify::hover(self, cx.app(), *id, *hovered),
            RuntimeEvent::ToastClick(id) => super::notify::click(self, cx.app(), *id),
            RuntimeEvent::ToastExpire { id, generation } => {
                super::notify::expire(self, cx.app(), *id, *generation);
            }
            RuntimeEvent::ToastCollapse { id, generation } => {
                super::notify::collapse(self, cx.app(), *id, *generation);
            }
            RuntimeEvent::ToastFadeFinished { id, token } => {
                super::notify::fade_finished(self, cx.app(), *id, *token);
            }
            RuntimeEvent::ToastProgress { id, action } => super::notify::progress(self, cx.app(), *id, *action),
            RuntimeEvent::TerminalFocus(focused) => super::window::terminal_focus(self, cx.app(), *focused),
            RuntimeEvent::TerminalExited { id, status } => super::terminal::exited(self, cx, *id, *status),
            RuntimeEvent::TerminalPaneFocus => super::terminal::pane_focus(self, cx),
            RuntimeEvent::CredentialProbe { generation, outcome } => {
                self.credential_probe(cx.app(), *generation, outcome.clone());
            }
            RuntimeEvent::CredentialValidated { generation, outcome } => {
                self.credential_validated(cx.app(), *generation, outcome);
            }
            RuntimeEvent::OpenSettled { generation, path, app_name, result } => {
                self.open_settled(cx.app(), *generation, path, app_name.as_deref(), result);
            }
            RuntimeEvent::ClipboardRead { token, outcome } => {
                self.handle_clipboard_read(cx.app(), *token, outcome);
            }
            RuntimeEvent::Op(event) => super::notify::op(self, cx.app(), event),
            RuntimeEvent::OpToastDue { batch, generation } => {
                super::notify::op_toast_due(self, cx.app(), *batch, *generation);
            }
            RuntimeEvent::PropsChoice(choice) => super::dialog::props_choice(self, cx, *choice),
            RuntimeEvent::PropsSettled { generation, outcome } => {
                super::dialog::props_settled(self, cx, *generation, outcome.clone());
            }
            RuntimeEvent::RestartFailed { error } => super::super::effects::restart::failed(self, cx.app(), error),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::panes::layout::PaneSide;
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::state::ShellEvent;
    use crate::shell::tab_strip_view::TabInput;
    use opentui::testing::TestApp;
    use std::time::Duration;

    #[test]
    fn hovering_a_chip_in_the_inactive_pane_keeps_the_active_pane() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let _ = runtime.state.transition(ShellEvent::ViewportResized { width: 120, height: 24 });
            runtime.set_dual_pane(&app, true);
        }
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "the first pane starts active");
        let first_location = runtime.borrow().pane(PaneSide::First).tabs.browser().location().clone();
        let second_location = runtime.borrow().pane(PaneSide::Second).tabs.browser().location().clone();

        app.proxy()
            .send(RuntimeEvent::Tab { side: PaneSide::Second, input: TabInput::Hover { index: 0, hovered: true } })
            .expect("the hover sends");
        app.advance(Duration::ZERO);

        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "a hover never steals the keyboard");
        assert_eq!(runtime.borrow().pane(PaneSide::Second).tab_hovered, Some(0), "the hovered pane still paints it");
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.browser().location(), &first_location);
        assert_eq!(runtime.borrow().pane(PaneSide::Second).tabs.browser().location(), &second_location);
    }
}
