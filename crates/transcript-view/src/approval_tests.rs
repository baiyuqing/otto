//! `reduce` notices for `approval_changed` and `approval_requested` events.

use otto_core::approval::{
    ApplicationState, Authority, Decision, Kind, Request, Scope, State, Subject,
};

use super::*;

fn request(
    state: State,
    decision: Option<Decision>,
    application: ApplicationState,
    application_error: &str,
) -> Request {
    Request {
        options: Vec::new(),
        schema_version: 1,
        id: "ap_1".into(),
        revision: 1,
        kind: Kind::Authorization,
        authority: Authority::Bounded,
        scope: Scope {
            workspace: "<workspace>".into(),
            session_id: "s1".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: "c1".into(),
            source: "bash".into(),
            id: "cmd-1".into(),
            version: "1".into(),
            details: "cargo build --offline".into(),
        },
        title: "Run command".into(),
        reason: "Writes outside the sandbox".into(),
        persistent: false,
        blocking: true,
        created_at: 1_700_000_000,
        expires_at: None,
        state,
        decision,
        application,
        application_error: application_error.into(),
        review: None,
    }
}

fn decided_by(transport: &str) -> Option<Decision> {
    Some(Decision {
        option_id: "allow".into(),
        feedback: String::new(),
        actor: "local".into(),
        transport: transport.into(),
        decided_at: 1_700_000_005,
    })
}

/// The items `reduce` appends for an `approval_changed` event carrying `request`.
fn changed_notice(request: Request) -> Vec<Item> {
    let prior = vec![Item::User {
        text: "build it".into(),
        created_at: String::new(),
    }];
    let event = WireEvent {
        event_type: "approval_changed".into(),
        approval: Some(request),
        ..WireEvent::default()
    };
    let next = reduce(&prior, &event);
    assert_eq!(next[..1], prior[..], "earlier items are kept");
    next[1..].to_vec()
}

fn notice(text: &str) -> Vec<Item> {
    vec![Item::Notice { text: text.into() }]
}

#[test]
fn a_pending_approval_shows_title_id_details_and_reason() {
    assert_eq!(
        changed_notice(request(
            State::Pending,
            None,
            ApplicationState::NotStarted,
            ""
        )),
        notice(
            "Approval requested: Run command (ap_1)\ncargo build --offline\nReason: Writes outside the sandbox"
        )
    );
}

#[test]
fn a_decided_approval_shows_its_state_and_application() {
    assert_eq!(
        changed_notice(request(
            State::Approved,
            decided_by("human"),
            ApplicationState::Applied,
            ""
        )),
        notice("Approval ap_1: Approved · application Applied")
    );
    assert_eq!(
        changed_notice(request(
            State::Expired,
            None,
            ApplicationState::NotStarted,
            ""
        )),
        notice("Approval ap_1: Expired · application NotStarted")
    );
}

#[test]
fn an_auto_mode_decision_is_shown_as_automatically_approved() {
    assert_eq!(
        changed_notice(request(
            State::Approved,
            decided_by("auto-mode"),
            ApplicationState::Applied,
            ""
        )),
        notice("Approval ap_1: automatically approved · application Applied")
    );
    assert_eq!(
        changed_notice(request(
            State::Approved,
            decided_by("auto-mode"),
            ApplicationState::Failed,
            "exit status 101"
        )),
        notice("Approval ap_1: automatically approved · application Failed\nexit status 101")
    );
}

#[test]
fn an_approval_changed_event_without_a_request_changes_nothing() {
    let prior = vec![Item::Notice {
        text: "kept".into(),
    }];
    let next = reduce_json(&prior, r#"{"type":"approval_changed"}"#).expect("event decodes");
    assert_eq!(next, prior);
}

#[test]
fn an_approval_request_names_a_read_grant_only_when_it_carries_one() {
    // `read_path` is empty for an elevation and names the directory for a
    // persistent sandbox read grant.
    let elevation = reduce_json(
        &[],
        r#"{"type":"approval_requested","approval_id":"a1","command":"ls","justification":"list the build output"}"#,
    )
    .expect("event decodes");
    assert_eq!(
        elevation,
        notice(
            "Approval a1 requested for: ls\nReason: list the build output\n/approve a1 or /deny a1"
        )
    );

    let read_grant = reduce_json(
        &[],
        r#"{"type":"approval_requested","approval_id":"a2","command":"cat notes/plan.md","read_path":"notes"}"#,
    )
    .expect("event decodes");
    assert_eq!(
        read_grant,
        notice(concat!(
            "Approval a2 requested for: cat notes/plan.md\n",
            "Permanently allow reading: notes\n",
            "Saved to read_paths; commands stay sandboxed.\n",
            "/approve a2 or /deny a2"
        ))
    );
}
