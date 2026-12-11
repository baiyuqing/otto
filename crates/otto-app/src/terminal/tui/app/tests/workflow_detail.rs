//! Step and timeline lanes of the workflow page.
use super::workflow::{complete, count, has, request, runs, take};
use super::*;
use crate::terminal::tui::app::workflow::{LIST_SURFACE, RUN_SURFACE};
use crate::terminal::tui::app::workflow_detail::{STEP_SURFACE, TIMELINE_SURFACE};
use crate::terminal::tui::workflow_observer::StepFetch;
use otto_runtime::workflow::observer::{
    AttemptSummary, Event, EventPage, Node, RunDetail, RunSummary, StepDetail,
};

pub(super) fn node(id: &str, needs: &[&str], status: &str) -> Node {
    Node {
        id: id.into(),
        kind: "agent".into(),
        needs: needs.iter().map(|s| (*s).into()).collect(),
        agent: "worker".into(),
        status: status.into(),
        attempt: 1,
        error: String::new(),
        started_at: Some("2026-11-30T00:00:00Z".into()),
        finished_at: None,
        elapsed_secs: Some(1),
        reused: false,
    }
}

pub(super) fn run_detail(run: &str, steps: Vec<Node>) -> Reply {
    Reply::WorkflowRun {
        run: run.into(),
        detail: Some(RunDetail {
            summary: RunSummary {
                id: run.into(),
                workflow: "pipeline".into(),
                status: "running".into(),
                created_at: "2026-11-30T00:00:00Z".into(),
                elapsed_secs: 1,
            },
            model: "m".into(),
            forked_from_run_id: None,
            input: String::new(),
            input_truncated: false,
            steps,
        }),
    }
}

fn step_reply(run: &str, step: &str, status: &str) -> Reply {
    Reply::WorkflowStep {
        run: run.into(),
        step: step.into(),
        detail: Some(StepDetail {
            run: run.into(),
            step: step.into(),
            kind: "agent".into(),
            status: status.into(),
            attempt: 1,
            prompt: String::new(),
            prompt_truncated: false,
            result: String::new(),
            result_truncated: false,
            source: None,
            attempts: vec![AttemptSummary {
                attempt: 1,
                status: status.into(),
                started_at: "2026-11-30T00:00:00Z".into(),
                finished_at: None,
                elapsed_secs: None,
                error: String::new(),
            }],
            attempts_truncated: false,
            approval: None,
            events: Vec::new(),
            events_truncated: false,
        }),
    }
}

fn events_reply(run: &str, seqs: &[i64], more: bool) -> Reply {
    Reply::WorkflowEvents {
        run: run.into(),
        page: Some(EventPage {
            events: seqs
                .iter()
                .map(|seq| Event {
                    seq: *seq,
                    occurred_at: "2026-11-30T00:00:00Z".into(),
                    kind: "step_started".into(),
                    step_id: "s1".into(),
                    status: "running".into(),
                })
                .collect(),
            next_after: seqs.last().copied().unwrap_or(0),
            more,
        }),
    }
}

/// Opens the page and applies a list and a run detail through the reply path.
pub(super) fn open_page(steps: Vec<Node>) -> (App, Remote) {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let list = request(&mut app, LIST_SURFACE);
    assert!(complete(&mut app, list, Ok(runs(&["a"], 1, 0))));
    let run = request(&mut app, RUN_SURFACE);
    assert!(complete(&mut app, run, Ok(run_detail("a", steps))));
    (app, remote)
}

fn step_request(request: &Request) -> Option<(&str, &str)> {
    match request {
        Request::WorkflowStep { run, step } => Some((run, step)),
        _ => None,
    }
}

fn long_ago(app: &mut App) {
    let past = Instant::now().checked_sub(Duration::from_secs(3)).unwrap();
    app.workflow.detail_lanes.step_requested = Some(past);
    app.workflow.detail_lanes.timeline_requested = Some(past);
}

#[test]
fn step_is_requested_when_the_first_detail_selects_a_step() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "running")]);
    assert_eq!(count(&app, STEP_SURFACE), 1);
    let (_, request) = take(&mut app, STEP_SURFACE);
    assert_eq!(step_request(&request), Some(("a", "s1")));
}

#[test]
fn running_step_is_requested_again_only_after_two_seconds() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "running")]);
    let ticket = request(&mut app, STEP_SURFACE);
    assert!(complete(
        &mut app,
        ticket,
        Ok(step_reply("a", "s1", "running"))
    ));
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert!(!has(&app, STEP_SURFACE));
    long_ago(&mut app);
    app.poll_workflow();
    assert_eq!(count(&app, STEP_SURFACE), 1);
    // The request is in flight, so more polls add none.
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert_eq!(count(&app, STEP_SURFACE), 1);
}

#[test]
fn settled_step_is_not_requested_again() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "succeeded")]);
    let ticket = request(&mut app, STEP_SURFACE);
    assert!(complete(
        &mut app,
        ticket,
        Ok(step_reply("a", "s1", "succeeded"))
    ));
    assert!(matches!(
        app.workflow_page().unwrap().step_fetch(),
        StepFetch::None
    ));
    long_ago(&mut app);
    for _ in 0..5 {
        app.poll_workflow();
    }
    assert!(!has(&app, STEP_SURFACE));
}

#[test]
fn failed_step_read_is_retried_after_two_seconds() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "running")]);
    let ticket = request(&mut app, STEP_SURFACE);
    assert!(complete(&mut app, ticket, Err("db busy".into())));
    assert!(!has(&app, STEP_SURFACE));
    long_ago(&mut app);
    app.poll_workflow();
    assert_eq!(count(&app, STEP_SURFACE), 1);
}

#[test]
fn selecting_another_step_replaces_a_pending_request() {
    let steps = vec![node("s1", &[], "running"), node("s2", &["s1"], "running")];
    let (mut app, remote) = open_page(steps);
    // The read for the first selected step is in flight.
    let old = request(&mut app, STEP_SURFACE);
    let first = step_fetch_target(&app);
    // Arrow keys move along the graph; try each direction until the step changes.
    for key in [KeyCode::Right, KeyCode::Down, KeyCode::Left, KeyCode::Up] {
        if step_fetch_target(&app) != first {
            break;
        }
        press(&mut app, &remote, key);
    }
    let second = step_fetch_target(&app);
    assert_ne!(first, second);
    let (_, request) = take(&mut app, STEP_SURFACE);
    assert_eq!(step_request(&request), Some(("a", second.as_str())));
    assert!(!complete(
        &mut app,
        old,
        Ok(step_reply("a", &first, "running"))
    ));
}

fn step_fetch_target(app: &App) -> String {
    match app.workflow_page().unwrap().step_fetch() {
        StepFetch::Now { step, .. } | StepFetch::Refresh { step, .. } => step,
        StepFetch::None => panic!("a step is selected"),
    }
}

#[test]
fn timeline_is_read_only_while_the_timeline_view_is_open() {
    let (mut app, remote) = open_page(vec![node("s1", &[], "succeeded")]);
    for _ in 0..5 {
        app.poll_workflow();
    }
    assert!(!has(&app, TIMELINE_SURFACE));
    press(&mut app, &remote, KeyCode::Char('t'));
    let (ticket, first) = take(&mut app, TIMELINE_SURFACE);
    assert!(matches!(first, Request::WorkflowEvents { run, after: 0 } if run == "a"));
    assert!(complete(
        &mut app,
        ticket,
        Ok(events_reply("a", &[1, 2], false))
    ));
    // Nothing more within two seconds.
    for _ in 0..5 {
        app.poll_workflow();
    }
    assert!(!has(&app, TIMELINE_SURFACE));
    long_ago(&mut app);
    app.poll_workflow();
    let (ticket, next) = take(&mut app, TIMELINE_SURFACE);
    assert!(matches!(next, Request::WorkflowEvents { after: 2, .. }));
    assert!(complete(
        &mut app,
        ticket,
        Ok(events_reply("a", &[], false))
    ));
    // Leaving the timeline stops the lane.
    press(&mut app, &remote, KeyCode::Esc);
    long_ago(&mut app);
    for _ in 0..5 {
        app.poll_workflow();
    }
    assert!(!has(&app, TIMELINE_SURFACE));
}

#[test]
fn timeline_page_with_more_is_followed_immediately_from_its_cursor() {
    let (mut app, remote) = open_page(vec![node("s1", &[], "succeeded")]);
    press(&mut app, &remote, KeyCode::Char('t'));
    let ticket = request(&mut app, TIMELINE_SURFACE);
    assert!(complete(
        &mut app,
        ticket,
        Ok(events_reply("a", &[1, 2, 3], true))
    ));
    let (ticket, next) = take(&mut app, TIMELINE_SURFACE);
    assert!(matches!(next, Request::WorkflowEvents { run, after: 3 } if run == "a"));
    // A page with `more` false ends the burst.
    assert!(complete(
        &mut app,
        ticket,
        Ok(events_reply("a", &[4], false))
    ));
    assert!(!has(&app, TIMELINE_SURFACE));
}

#[test]
fn replies_issued_before_close_or_scope_change_are_ignored() {
    let (mut app, remote) = open_page(vec![node("s1", &[], "running")]);
    press(&mut app, &remote, KeyCode::Char('t'));
    let step = request(&mut app, STEP_SURFACE);
    let timeline = request(&mut app, TIMELINE_SURFACE);
    press(&mut app, &remote, KeyCode::Esc);
    press(&mut app, &remote, KeyCode::Esc);
    assert!(app.workflow_page().is_none());
    assert!(!complete(
        &mut app,
        step,
        Ok(step_reply("a", "s1", "running"))
    ));
    assert!(!complete(
        &mut app,
        timeline,
        Ok(events_reply("a", &[1], false))
    ));
    app.poll_workflow();
    assert!(!has(&app, STEP_SURFACE) && !has(&app, TIMELINE_SURFACE));
    // A new scope discards reads of the old one.
    let (mut app, remote) = open_page(vec![node("s1", &[], "running")]);
    let step = request(&mut app, STEP_SURFACE);
    app.info.workspace = "/another-workspace".into();
    app.poll_workflow();
    assert!(!complete(
        &mut app,
        step,
        Ok(step_reply("a", "s1", "running"))
    ));
    drop(remote);
}
