//! Transcript lane of the workflow page.
use super::workflow::{complete, count, has, request, take};
use super::workflow_detail::{node, open_page};
use super::*;
use crate::terminal::tui::app::workflow_detail::TRANSCRIPT_SURFACE;
use otto_runtime::workflow::observer::{StepTranscript, TranscriptState};

fn transcript_reply(run: &str, step: &str, attempt: u32) -> Reply {
    Reply::WorkflowTranscript {
        run: run.into(),
        step: step.into(),
        transcript: Some(StepTranscript {
            run: run.into(),
            step: step.into(),
            attempt,
            state: TranscriptState::Available,
            entries: Vec::new(),
            truncated: false,
        }),
    }
}

fn long_ago(app: &mut App) {
    let past = Instant::now().checked_sub(Duration::from_secs(3)).unwrap();
    app.workflow.detail_lanes.transcript_requested = Some(past);
}

#[test]
fn transcript_is_requested_at_once_for_the_selected_step() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "running")]);
    assert_eq!(count(&app, TRANSCRIPT_SURFACE), 1);
    let (_, request) = take(&mut app, TRANSCRIPT_SURFACE);
    assert!(matches!(
        request,
        Request::WorkflowTranscript { run, step } if (run.as_str(), step.as_str()) == ("a", "s1")
    ));
}

#[test]
fn running_step_transcript_is_requested_again_only_after_two_seconds() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "running")]);
    let ticket = request(&mut app, TRANSCRIPT_SURFACE);
    assert!(complete(
        &mut app,
        ticket,
        Ok(transcript_reply("a", "s1", 1))
    ));
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert!(!has(&app, TRANSCRIPT_SURFACE));
    long_ago(&mut app);
    app.poll_workflow();
    assert_eq!(count(&app, TRANSCRIPT_SURFACE), 1);
    // The request is in flight, so more polls add none.
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert_eq!(count(&app, TRANSCRIPT_SURFACE), 1);
}

#[test]
fn settled_step_transcript_is_not_requested_again() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "failed")]);
    let ticket = request(&mut app, TRANSCRIPT_SURFACE);
    assert!(complete(
        &mut app,
        ticket,
        Ok(transcript_reply("a", "s1", 1))
    ));
    long_ago(&mut app);
    for _ in 0..5 {
        app.poll_workflow();
    }
    assert!(!has(&app, TRANSCRIPT_SURFACE));
}

#[test]
fn failed_transcript_read_is_retried_after_two_seconds() {
    let (mut app, _remote) = open_page(vec![node("s1", &[], "failed")]);
    let ticket = request(&mut app, TRANSCRIPT_SURFACE);
    assert!(complete(&mut app, ticket, Err("db busy".into())));
    assert!(!has(&app, TRANSCRIPT_SURFACE));
    long_ago(&mut app);
    app.poll_workflow();
    assert_eq!(count(&app, TRANSCRIPT_SURFACE), 1);
}

#[test]
fn approval_steps_and_unstarted_steps_request_no_transcript() {
    let mut approval = node("s1", &[], "waiting");
    approval.kind = "approval".into();
    let mut unstarted = node("s2", &["s1"], "pending");
    unstarted.attempt = 0;
    let (mut app, _remote) = open_page(vec![approval, unstarted]);
    assert!(!has(&app, TRANSCRIPT_SURFACE));
    long_ago(&mut app);
    for _ in 0..5 {
        app.poll_workflow();
    }
    assert!(!has(&app, TRANSCRIPT_SURFACE));
}

#[test]
fn closing_the_page_drops_a_pending_transcript_reply() {
    let (mut app, remote) = open_page(vec![node("s1", &[], "running")]);
    let ticket = request(&mut app, TRANSCRIPT_SURFACE);
    press(&mut app, &remote, KeyCode::Esc);
    assert!(app.workflow_page().is_none());
    assert!(!complete(
        &mut app,
        ticket,
        Ok(transcript_reply("a", "s1", 1))
    ));
    app.poll_workflow();
    assert!(!has(&app, TRANSCRIPT_SURFACE));
}
