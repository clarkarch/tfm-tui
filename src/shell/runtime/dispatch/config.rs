//! Path resolution and config save/watch events.

use super::super::ShellRuntime;
use crate::shell::state::ShellEvent;
use opentui::prelude::Cx;

pub(crate) fn path_resolved(
    runtime: &mut ShellRuntime,
    cx: &mut Cx<'_>,
    generation: u64,
    result: &Result<crate::fs::location::Location, String>,
) {
    if let Some(result) = runtime.resolve.settle(generation, result.clone()) {
        match result {
            Ok(location) => runtime.apply_state_event(cx, ShellEvent::CommitPathEditor { location }),
            Err(error) => {
                runtime.push_error(cx.app(), &format!("Couldn't open: {}", super::super::notify_ops::ended(&error)));
            }
        }
    }
}

pub(crate) fn saved(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64, result: &Result<(), String>) {
    if let Some(result) = runtime.save.settle(generation, result.clone()) {
        let error = runtime.save.last_error().map(str::to_owned);
        let event = match result {
            Ok(()) => match error {
                Some(error) => {
                    ShellEvent::SaveFailed(format!("Settings not saved: {}", super::super::notify_ops::ended(&error)))
                }
                None => ShellEvent::SaveSucceeded,
            },
            Err(error) => {
                ShellEvent::SaveFailed(format!("Settings not saved: {}", super::super::notify_ops::ended(&error)))
            }
        };
        runtime.apply_state_event(cx, event);
        // A retry only helps while a writer exists and the failure streak has
        // room left. Otherwise the error stays visible without a timer loop.
        if runtime.save.last_error().is_some() && runtime.save.retryable() {
            super::super::effects::quit::schedule_config_retry(runtime, cx.app());
        } else {
            super::super::effects::quit::cancel_config_retry(runtime, cx.app());
        }
    }
    // A reset's toast is owed only by its own settle, and only when the write
    // succeeded. A stale settle still clears the debt: the reset either landed
    // with its own job or was superseded by a newer write.
    if let Some(message) = reset_toast(&mut runtime.reset_save, generation, result) {
        runtime.push_success(cx.app(), message);
    }
    // The worker wrote the file even when a newer submission already made this
    // settle stale. Refresh both signatures so the watcher ignores the write.
    if result.is_ok() {
        runtime.refresh_written_config();
    }
}

pub(crate) fn watch(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    runtime.handle_config_watch(cx);
}

pub(crate) fn retry(runtime: &mut ShellRuntime, _cx: &mut Cx<'_>) {
    runtime.config_retry = None;
    runtime.save.retry();
}

/// The reset toast one save settle owes, clearing the debt it matches.
///
/// The toast is owed only by the reset's own generation and only on success,
/// so a failure reports through the save-error notice instead.
fn reset_toast(pending: &mut Option<u64>, generation: u64, result: &Result<(), String>) -> Option<&'static str> {
    if *pending != Some(generation) {
        return None;
    }
    *pending = None;
    result.is_ok().then_some("Settings reset to their defaults.")
}

#[cfg(test)]
mod tests {
    use super::reset_toast;
    use crate::fs::location::Location;
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::runtime::resolve::ResolveJob;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::state::ShellEvent;
    use opentui::testing::TestApp;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn a_writerless_session_starts_no_save() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(runtime.borrow().writer.is_none(), "the test runtime has no config file");

        runtime
            .borrow_mut()
            .save_config(&crate::config::writer::ConfigChange::ThemeMode(crate::theme::ThemeMode::Light));

        assert!(!runtime.borrow().save.is_saving(), "no job is started without a writer");
        assert_eq!(runtime.borrow().save.queued(), 0, "nothing reaches the save pool");
    }

    #[test]
    fn changing_the_path_draft_invalidates_a_submitted_resolve() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            // A processor that never settles, so the resolve stays in flight.
            runtime.resolve.replace_processor(Arc::new(|_job: ResolveJob| {}));
            let _ = runtime.state.transition(ShellEvent::OpenPathEditor { draft: "child".to_owned() });
        }
        let generation = runtime.borrow_mut().resolve.submit(
            "child".to_owned(),
            Location::Directory(tree.root.clone()),
            None,
            app.proxy(),
        );
        assert!(runtime.borrow().resolve.is_resolving(), "the submitted resolve is in flight");

        app.proxy()
            .send(RuntimeEvent::State(ShellEvent::ChangePathDraft { draft: "other".to_owned() }))
            .expect("the draft change sends");
        app.advance(Duration::ZERO);

        assert!(!runtime.borrow().resolve.is_resolving(), "a newer draft drops the older resolve");
        assert_eq!(
            runtime.borrow_mut().resolve.settle(generation, Ok(Location::Recent)),
            None,
            "the superseded result can neither navigate nor raise a notice"
        );
    }

    #[test]
    fn the_reset_toast_waits_for_its_own_successful_settle() {
        let mut pending = Some(7);
        assert_eq!(reset_toast(&mut pending, 6, &Ok(())), None, "another generation owes nothing");
        assert_eq!(pending, Some(7), "a foreign settle leaves the debt");
        assert_eq!(reset_toast(&mut pending, 7, &Err("denied".to_owned())), None, "a failed reset has no toast");
        assert_eq!(pending, None, "the failed settle still clears the debt");

        let mut pending = Some(9);
        assert_eq!(reset_toast(&mut pending, 9, &Ok(())), Some("Settings reset to their defaults."));
        assert_eq!(pending, None);
        assert_eq!(reset_toast(&mut pending, 9, &Ok(())), None, "the toast is pushed once");
    }

    #[test]
    fn leaving_the_editor_through_a_focus_change_invalidates_the_resolve() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.resolve.replace_processor(Arc::new(|_job: ResolveJob| {}));
            let _ = runtime.state.transition(ShellEvent::OpenPathEditor { draft: "child".to_owned() });
        }
        let generation = runtime.borrow_mut().resolve.submit(
            "child".to_owned(),
            Location::Directory(tree.root.clone()),
            None,
            app.proxy(),
        );
        assert!(runtime.borrow().resolve.is_resolving());
        app.proxy()
            .send(RuntimeEvent::State(ShellEvent::FocusRegion(crate::shell::state::WorkspaceRegion::Sidebar)))
            .expect("focus change sends");
        app.advance(Duration::ZERO);
        assert!(!runtime.borrow().resolve.is_resolving(), "closing the editor retires the resolve");
        assert!(runtime.borrow_mut().resolve.settle(generation, Ok(Location::Recent)).is_none());
    }
}
