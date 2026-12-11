use super::*;
use crate::terminal::tui::app::workflow::{Activity, LIST_SURFACE, RUN_SURFACE};
use crossterm::event::KeyModifiers;
use otto_runtime::workflow::observer::{RunList, RunSummary};

pub(super) fn take(app: &mut App, surface: u64) -> (Ticket, Request) {
    let index = app
        .requests
        .iter()
        .position(|(ticket, _)| ticket.surface == surface)
        .unwrap();
    app.requests.remove(index)
}

pub(super) fn request(app: &mut App, surface: u64) -> Ticket {
    take(app, surface).0
}

pub(super) fn has(app: &App, surface: u64) -> bool {
    app.requests.iter().any(|(t, _)| t.surface == surface)
}

pub(super) fn count(app: &App, surface: u64) -> usize {
    app.requests
        .iter()
        .filter(|(t, _)| t.surface == surface)
        .count()
}

pub(super) fn runs(ids: &[&str], running: usize, waiting: usize) -> Reply {
    Reply::WorkflowRuns(RunList {
        runs: ids
            .iter()
            .map(|id| RunSummary {
                id: (*id).into(),
                workflow: "pipeline".into(),
                status: "running".into(),
                created_at: "2026-11-30T00:00:00Z".into(),
                elapsed_secs: 0,
            })
            .collect(),
        running,
        waiting,
        truncated: false,
    })
}

pub(super) fn complete(app: &mut App, ticket: Ticket, result: Result<Reply, String>) -> bool {
    app.apply_completion(Completion {
        ticket,
        mutation: false,
        result,
    })
}

#[test]
fn workflow_list_limit_is_zero_on_chat_and_100_while_the_page_is_open() {
    let (mut app, remote) = app();
    app.poll_workflow();
    let (chat, chat_request) = take(&mut app, LIST_SURFACE);
    assert!(matches!(chat_request, Request::WorkflowRuns { limit: 0 }));
    // No run is selected on chat, so no detail is read.
    assert!(!has(&app, RUN_SURFACE));
    press(&mut app, &remote, KeyCode::F(7));
    // The chat read is replaced by a page read.
    assert!(!complete(&mut app, chat, Ok(runs(&[], 0, 0))));
    let (page, page_request) = take(&mut app, LIST_SURFACE);
    assert!(matches!(page_request, Request::WorkflowRuns { limit: 100 }));
    assert!(!has(&app, RUN_SURFACE));
    let original = app.composer.input.clone();
    assert!(complete(&mut app, page, Ok(runs(&["a"], 1, 0))));
    assert_eq!(
        app.workflow.activity,
        Activity::Known {
            running: 1,
            waiting: 0
        }
    );
    // The selected run is read immediately after the list arrives.
    let (_, run_request) = take(&mut app, RUN_SURFACE);
    assert!(matches!(run_request, Request::WorkflowRun(id) if id == "a"));
    press(&mut app, &remote, KeyCode::Esc);
    assert!(app.workflow_page().is_none());
    assert_eq!(app.composer.input, original);
    assert!(!has(&app, RUN_SURFACE));
    app.poll_workflow();
    let (_, closed_request) = take(&mut app, LIST_SURFACE);
    assert!(matches!(closed_request, Request::WorkflowRuns { limit: 0 }));
    assert!(!has(&app, RUN_SURFACE));
}

#[test]
fn workflow_close_reopen_and_scope_change_discard_stale_reads() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let stale = request(&mut app, LIST_SURFACE);
    press(&mut app, &remote, KeyCode::F(7));
    press(&mut app, &remote, KeyCode::F(7));
    let fresh = request(&mut app, LIST_SURFACE);
    assert!(!complete(&mut app, stale, Err("stale".into())));
    assert!(complete(&mut app, fresh, Err("fresh".into())));
    assert_eq!(app.workflow.activity, Activity::Unknown);
    app.info.workspace = "/another-workspace".into();
    app.poll_workflow();
    assert_eq!(app.workflow.activity, Activity::Unknown);
    let new_scope = request(&mut app, LIST_SURFACE);
    assert_eq!(new_scope.workspace, app.info.workspace);
    assert!(complete(&mut app, new_scope, Ok(runs(&[], 0, 0))));
}

#[test]
fn workflow_activity_transitions_and_failed_reads_hide_hint() {
    let (mut app, remote) = app();
    app.poll_workflow();
    let first = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, first, Ok(runs(&[], 1, 1))));
    assert!(
        crate::terminal::tui::render::footer_text(&app).contains("workflow waiting · F7 to view")
    );
    app.workflow.list_refreshed = None;
    app.poll_workflow();
    let second = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, second, Ok(runs(&[], 0, 0))));
    assert!(!crate::terminal::tui::render::footer_text(&app).contains("workflow waiting"));
    app.workflow.list_refreshed = None;
    app.poll_workflow();
    let third = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, third, Err("unavailable".into())));
    assert_eq!(app.workflow.activity, Activity::Unknown);
    press(&mut app, &remote, KeyCode::F(7));
    assert!(app.workflow_page().is_some());
}

#[test]
fn workflow_page_list_error_is_shown_and_polls_no_detail() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let list = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, list, Err("db unavailable".into())));
    assert!(app.workflow_page().is_some());
    assert!(!has(&app, RUN_SURFACE));
}

#[test]
fn workflow_reads_coalesce_and_session_operations_invalidate_queued_reads() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let list = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, list, Ok(runs(&["a"], 1, 0))));
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert_eq!(count(&app, RUN_SURFACE), 1);
    assert_eq!(count(&app, LIST_SURFACE), 0);
    app.workflow.list_refreshed = None;
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert_eq!(count(&app, LIST_SURFACE), 1);
    let stale_run = request(&mut app, RUN_SURFACE);
    app.enqueue(0, Request::Command(backend::Command::NewSession));
    // Both surfaces are invalidated by the session operation.
    assert!(!has(&app, LIST_SURFACE) && !has(&app, RUN_SURFACE));
    assert!(!complete(&mut app, stale_run, Err("old session".into())));
    app.session_changes.clear();
    app.poll_workflow();
    assert_eq!(count(&app, LIST_SURFACE), 1);
    // The new page has no selected run until its list arrives.
    assert!(!has(&app, RUN_SURFACE));
    assert_eq!(app.workflow.activity, Activity::Unknown);
}

#[test]
fn workflow_f6_returns_to_existing_observer_and_legacy_f7_still_toggles_it() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    press(&mut app, &remote, KeyCode::F(6));
    assert!(app.workflow_page().is_none());
    assert!(matches!(&app.screen, Screen::Observer));
    app.observer.bindings = crate::terminal::tui::observer::bindings::Bindings::parse(
        &otto_core::config::ui::ObserverBindings {
            toggle: "F7".into(),
            ..Default::default()
        },
    )
    .unwrap();
    press(&mut app, &remote, KeyCode::F(7));
    assert!(app.workflow_page().is_none());
    assert!(matches!(&app.screen, Screen::Chat));
}

#[test]
fn workflow_run_switch_coalesces_and_rejects_old_selection_response() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let list = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, list, Ok(runs(&["a", "b"], 2, 0))));
    // A detail read for a is already in flight when the picker chooses b.
    let old = request(&mut app, RUN_SURFACE);
    press(&mut app, &remote, KeyCode::Char('r'));
    press(&mut app, &remote, KeyCode::Down);
    press(&mut app, &remote, KeyCode::Enter);
    assert_eq!(
        app.workflow_page().unwrap().selected_run().as_deref(),
        Some("b")
    );
    assert!(!complete(
        &mut app,
        old,
        Ok(Reply::WorkflowRun {
            run: "a".into(),
            detail: None
        })
    ));
    app.poll_workflow();
    assert!(
        app.requests
            .iter()
            .any(|(_, r)| matches!(r, Request::WorkflowRun(id) if id == "b"))
    );
}

#[test]
fn workflow_detail_reply_for_another_run_is_not_applied() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let list = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, list, Ok(runs(&["a"], 1, 0))));
    let (ticket, _) = take(&mut app, RUN_SURFACE);
    // The reply names a run other than the selected one; the page ignores it.
    let reply = Reply::WorkflowRun {
        run: "other".into(),
        detail: None,
    };
    assert!(complete(&mut app, ticket, Ok(reply)));
    assert_eq!(
        app.workflow_page().unwrap().selected_run().as_deref(),
        Some("a")
    );
}

#[test]
fn workflow_does_not_capture_approval_surface_keys() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    app.sync_shared_approval(&[approval("workflow-approval")]);
    assert!(app.has_surface());
    press(&mut app, &remote, KeyCode::Esc);
    assert!(app.workflow_page().is_some());
    assert!(!app.has_surface());
}

#[test]
fn workflow_fixed_f7_coexists_with_custom_subagent_toggle() {
    let config = otto_core::config::ui::ObserverBindings {
        toggle: "F8".into(),
        ..Default::default()
    };
    let (mut app, remote) = app();
    app.observer.bindings =
        crate::terminal::tui::observer::bindings::Bindings::parse(&config).unwrap();
    press(&mut app, &remote, KeyCode::F(8));
    assert!(matches!(&app.screen, Screen::Observer));
    assert!(app.workflow_page().is_none());
    app.handle_key(
        KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE),
        &Backend::Attach(&remote),
        &CancellationToken::new(),
    );
    assert!(app.workflow_page().is_some());
    assert!(matches!(&app.screen, Screen::Workflow(_)));
}
