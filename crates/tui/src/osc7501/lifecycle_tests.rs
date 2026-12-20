//! Local-event projection and the stdout entry points of [`Reporter`].

use super::*;

const WORKING: &str = "\u{1b}]7501;state=working:app=otto:msg=V29ya2luZw==\u{1b}\\";
const BLOCKED: &str =
    "\u{1b}]7501;state=blocked:kind=permission:app=otto:msg=V2FpdGluZyBmb3IgYXBwcm92YWw=\u{1b}\\";
const DONE: &str = "\u{1b}]7501;state=done:app=otto:msg=RmluaXNoZWQ=\u{1b}\\";

fn request(id: &str, state: ApprovalState) -> otto_core::approval::Request {
    otto_core::approval::Request {
        options: vec![],
        schema_version: 1,
        id: id.into(),
        revision: 1,
        kind: otto_core::approval::Kind::Confirmation,
        authority: otto_core::approval::Authority::Consent,
        scope: otto_core::approval::Scope {
            workspace: "/work".into(),
            session_id: "session".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: otto_core::approval::Subject {
            tool_call_id: String::new(),
            source: "test".into(),
            id: id.into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "Confirm".into(),
        reason: String::new(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state,
        decision: None,
        application: otto_core::approval::ApplicationState::NotRequired,
        application_error: String::new(),
        review: None,
    }
}

fn changed(request: otto_core::approval::Request) -> Event {
    Event::ApprovalChanged {
        request: Box::new(request),
    }
}

fn text(output: &[u8]) -> String {
    String::from_utf8(output.to_vec()).expect("utf8")
}

/// A writer whose every write fails.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("closed"))
    }
}

fn pending_ids(reporter: &Reporter) -> Vec<String> {
    reporter
        .inner
        .lock()
        .expect("reporter")
        .pending_approvals
        .iter()
        .cloned()
        .collect()
}

#[test]
fn a_local_agent_start_reports_working() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    reporter.observe(&mut output, &Event::AgentStarted);
    assert_eq!(text(&output), WORKING);
}

#[test]
fn a_human_pending_approval_blocks_and_its_decision_resumes_working() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    reporter.observe(&mut output, &changed(request("a1", ApprovalState::Pending)));
    assert_eq!(text(&output), BLOCKED);
    output.clear();
    reporter.observe(
        &mut output,
        &changed(request("a1", ApprovalState::Approved)),
    );
    assert_eq!(text(&output), WORKING);
}

#[test]
fn a_pending_approval_under_automatic_review_does_not_block() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    reporter.report(&mut output, State::Working);
    output.clear();
    let mut reviewing = request("a1", ApprovalState::Pending);
    reviewing.review = Some(otto_core::approval::ReviewMetadata {
        status: otto_core::approval::ReviewStatus::Reviewing,
        assessment: None,
        settings_revision: 1,
        evidence_digest: "evidence".into(),
        policy_digest: "policy".into(),
    });
    assert!(!reviewing.is_human_pending());
    reporter.observe(&mut output, &changed(reviewing));
    assert_eq!(text(&output), "", "no human action is awaited");
}

#[test]
fn one_local_decision_does_not_clear_another_pending_approval() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    for id in ["a1", "a2"] {
        reporter.observe(&mut output, &changed(request(id, ApprovalState::Pending)));
    }
    assert_eq!(
        text(&output),
        BLOCKED,
        "the second request repeats the state"
    );
    output.clear();
    reporter.observe(
        &mut output,
        &changed(request("a1", ApprovalState::Approved)),
    );
    assert_eq!(text(&output), "", "a2 still waits for the user");
    reporter.observe(
        &mut output,
        &changed(request("a2", ApprovalState::Rejected)),
    );
    assert_eq!(text(&output), WORKING);
}

#[test]
fn a_decision_after_a_terminal_state_reports_nothing() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    reporter.observe(&mut output, &changed(request("a1", ApprovalState::Pending)));
    reporter.report(&mut output, State::Done);
    output.clear();
    reporter.observe(
        &mut output,
        &changed(request("a1", ApprovalState::Withdrawn)),
    );
    assert_eq!(
        text(&output),
        "",
        "only a blocked root record resumes working"
    );
}

#[test]
fn a_new_state_forgets_the_approvals_of_the_previous_turn() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    reporter.observe(
        &mut output,
        &changed(request("old", ApprovalState::Pending)),
    );
    reporter.report(&mut output, State::Working);
    reporter.observe(
        &mut output,
        &changed(request("new", ApprovalState::Pending)),
    );
    output.clear();
    reporter.observe(
        &mut output,
        &changed(request("new", ApprovalState::Approved)),
    );
    assert_eq!(
        text(&output),
        WORKING,
        "the approval left over from before the report no longer blocks"
    );
    reporter.report(&mut output, State::Done);
    assert!(text(&output).ends_with(DONE));
}

#[test]
fn reporting_blocked_keeps_the_pending_approvals() {
    let reporter = Reporter::default();
    let mut output = Vec::new();
    for id in ["a1", "a2"] {
        reporter.observe(&mut output, &changed(request(id, ApprovalState::Pending)));
    }
    reporter.report(&mut output, State::BlockedPermission);
    output.clear();
    reporter.observe(
        &mut output,
        &changed(request("a1", ApprovalState::Approved)),
    );
    assert_eq!(text(&output), "", "a2 is still pending");
}

/// A failed write turns reporting off, so the stdout entry points write
/// nothing to the real stdout here. What remains observable is the set of
/// pending approvals each call updated.
#[test]
fn the_stdout_entry_points_update_the_pending_approvals() {
    let reporter = Reporter::default();
    reporter.report(&mut Broken, State::Idle);
    reporter.observe_wire_stdout(&WireEvent {
        event_type: APPROVAL_REQUESTED.into(),
        approval_id: "wire-1".into(),
        ..WireEvent::default()
    });
    assert_eq!(pending_ids(&reporter), ["wire-1"]);
    reporter.report_stdout(State::Working);
    assert!(
        pending_ids(&reporter).is_empty(),
        "a non-blocked report clears pending approvals"
    );
}
