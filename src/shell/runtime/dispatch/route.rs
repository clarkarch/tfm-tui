//! The runtime event router.

use super::super::{RuntimeEvent, ShellRuntime};
use opentui::prelude::Cx;
use std::sync::Arc;

impl ShellRuntime {
    #[allow(clippy::too_many_lines, reason = "one exhaustive router over every runtime event")]
    pub(in crate::shell::runtime) fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::Theme(event) => super::theme::handle(self, cx, event),
            RuntimeEvent::State(event) => super::input::state(self, cx, event),
            RuntimeEvent::Action(action) => super::input::action(self, cx, *action),
            RuntimeEvent::KeyChange(change) => super::input::key_change(self, cx, change),
            RuntimeEvent::CapturePress(shortcut) => super::input::capture_press(self, cx, shortcut),
            RuntimeEvent::Capture(event) => super::input::capture(self, cx, event),
            RuntimeEvent::FileHover(index) => super::files::hover(self, cx, *index),
            RuntimeEvent::FileViewScrolled(view) => super::files::view_scrolled(self, cx, *view),
            RuntimeEvent::FileEmptyClick => super::files::empty_click(self, cx),
            RuntimeEvent::FilePress { index, modifiers, column, row } => {
                super::gesture::press(self, cx, *index, *modifiers, *column, *row);
            }
            RuntimeEvent::FileDrag { column, row } => super::gesture::drag(self, cx, *column, *row),
            RuntimeEvent::FileRelease { column, row } => super::gesture::release(self, cx, *column, *row),
            RuntimeEvent::BackgroundPress { column, row } => {
                super::gesture::background_press(self, cx, *column, *row);
            }
            RuntimeEvent::RegionPress { column, row } => super::gesture::region_press(self, cx, *column, *row),
            RuntimeEvent::BackgroundDrag { column, row } => super::gesture::background_drag(self, cx, *column, *row),
            RuntimeEvent::BackgroundRelease { column, row } => {
                super::gesture::background_release(self, cx, *column, *row);
            }
            RuntimeEvent::GestureCancel => super::gesture::cancel(self, cx),
            RuntimeEvent::DndReply(reply) => super::super::dnd::reply(self, cx, reply),
            RuntimeEvent::DndTimer { token } => super::super::dnd::timer(self, cx, *token),
            RuntimeEvent::DragEdgeScroll => super::gesture::edge_scroll(self, cx),
            RuntimeEvent::RemoteTimer { token } => super::super::dnd_remote::timeout(self, cx.app(), *token),
            RuntimeEvent::ContextClick { index, column, row } => {
                super::context::click(self, cx, *index, *column, *row);
            }
            RuntimeEvent::ContextEmptyClick { column, row } => {
                super::context::empty_click(self, cx, *column, *row);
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
            RuntimeEvent::InlineCopy => super::inline::copy(self, cx),
            RuntimeEvent::InlineChanged(draft) => super::inline::changed(self, cx, draft),
            RuntimeEvent::InlineType(character) => super::inline::type_char(self, cx, *character),
            RuntimeEvent::InlineBackspace => super::inline::backspace(self, cx),
            RuntimeEvent::InlinePaste(text) => super::inline::paste(self, cx, text),
            RuntimeEvent::StatusBarClick => super::status::click(self, cx),
            RuntimeEvent::StatusBarTransientExpired { generation } => {
                super::status::bar_transient_expired(self, cx.app(), *generation);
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
            RuntimeEvent::TopBarClick(click) => super::topbar::click(self, cx, click.clone()),
            RuntimeEvent::SortRightClick => super::topbar::sort_right_click(self, cx),
            RuntimeEvent::TopBarHover { target, hovered } => {
                super::topbar::hover(self, cx, *target, *hovered);
            }
            RuntimeEvent::ToolbarChanged(value) => super::topbar::toolbar_changed(self, cx, value),
            RuntimeEvent::ToolbarSubmit(value) => super::topbar::toolbar_submit(self, cx, value),
            RuntimeEvent::SearchTyped(character) => super::search::type_char(self, cx, *character),
            RuntimeEvent::SearchSubmit => super::search::submit(self, cx),
            RuntimeEvent::SpinnerTick => {
                super::status::tick_progress(self, cx.app(), self.spinner_frame);
                super::view::spinner_tick(self, cx.app());
            }
            RuntimeEvent::ThumbnailSettled(result) => super::view::thumbnail_settled(self, cx.app(), result),
            RuntimeEvent::PreviewDue { generation } => self.preview_due(cx.app(), *generation),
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
            RuntimeEvent::FolderPoll { generation } => super::super::watch::poll(self, cx.app(), *generation),
            RuntimeEvent::FolderChangedDue { generation, kind } => {
                super::super::watch::due(self, cx.app(), *generation, *kind);
            }
            RuntimeEvent::SearchDue { generation } => super::search::due(self, cx, *generation),
            RuntimeEvent::FilterRanked { generation, listing_generation, paths } => {
                super::search::filter_ranked(self, cx, *generation, *listing_generation, paths);
            }
            RuntimeEvent::SearchBatch { generation, hits, visited } => {
                super::search::batch(self, cx, *generation, hits.clone(), *visited);
            }
            RuntimeEvent::SearchSettled { generation, outcome } => {
                super::search::settled(self, cx, *generation, outcome);
            }
            RuntimeEvent::ListingBatch { generation, entries, done } => {
                super::listing::listing_batch(self, cx, *generation, entries, *done);
            }
            RuntimeEvent::ListingFailed { generation, error } => {
                super::listing::listing_failed(self, cx, *generation, error);
            }
            RuntimeEvent::LoadingPlaceholderDue { generation } => {
                super::listing::loading_placeholder_due(self, cx, *generation);
            }
            RuntimeEvent::StatsDue { generation } => super::listing::stats_due(self, cx, *generation),
            RuntimeEvent::StatsSettled { generation, updates, full } => {
                super::listing::stats_settled(self, cx, *generation, updates, *full);
            }
            RuntimeEvent::ToastPush(draft) => super::notify::push(self, cx.app(), draft.clone()),
            RuntimeEvent::ToastProgressStart { verb, unit, total, control } => {
                super::notify::progress_start(self, cx.app(), verb.clone(), *unit, *total, Arc::clone(control));
            }
            RuntimeEvent::ToastDismiss(id) => super::notify::dismiss(self, cx.app(), *id),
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
            RuntimeEvent::Op(event) => super::notify::op(self, cx.app(), event),
            RuntimeEvent::OpToastDue { batch, generation } => {
                super::notify::op_toast_due(self, cx.app(), *batch, *generation);
            }
            RuntimeEvent::PropsChoice(choice) => super::dialog::props_choice(self, cx, *choice),
            RuntimeEvent::PropsSettled { generation, outcome } => {
                super::dialog::props_settled(self, cx, *generation, outcome.clone());
            }
        }
    }
}
