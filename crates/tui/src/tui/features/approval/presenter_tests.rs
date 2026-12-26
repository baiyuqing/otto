//! The approval panel and the approval activity collection: what a person is
//! asked to decide, and which backend command each decision sends.
use super::{Approval, Approvals};
use crate::tui::backend::{Command, Reply, Request};
use crate::tui::features::{Presenter, Transition};
use crate::tui::interaction::{Action, Activation, Row};
use otto_approval::{ApprovalActivity, ApprovalCounts};
use otto_core::approval::{
    ApplicationState, Authority, Kind, Request as ApprovalRequest, ReviewMetadata, ReviewStatus,
    Scope, State, Subject,
};

fn request(id: &str) -> ApprovalRequest {
    ApprovalRequest {
        options: vec![],
        schema_version: 1,
        id: id.into(),
        revision: 5,
        kind: Kind::Authorization,
        authority: Authority::Boundary,
        scope: Scope {
            workspace: "/work".into(),
            session_id: "session".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: "call-1".into(),
            source: "bash".into(),
            id: "bash".into(),
            version: "1".into(),
            details: "curl https://example.test".into(),
        },
        title: format!("Run {id}"),
        reason: "network access".into(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: State::Pending,
        decision: None,
        application: ApplicationState::NotRequired,
        application_error: String::new(),
        review: None,
    }
}

fn reviewing(id: &str) -> ApprovalRequest {
    ApprovalRequest {
        review: Some(ReviewMetadata {
            status: ReviewStatus::Reviewing,
            assessment: None,
            settings_revision: 1,
            evidence_digest: "evidence".into(),
            policy_digest: "policy".into(),
        }),
        ..request(id)
    }
}

fn action(id: &str) -> Activation {
    Activation::Action {
        id: id.into(),
        row: None,
        fields: Default::default(),
    }
}

fn decision_actions() -> Vec<Action> {
    vec![
        Action {
            id: "allow".into(),
            label: "Approve".into(),
            enabled: true,
            shortcut: Some('y'),
            ..Default::default()
        },
        Action {
            id: "deny".into(),
            label: "Deny".into(),
            enabled: true,
            shortcut: Some('n'),
            ..Default::default()
        },
    ]
}

#[test]
fn network_approval_never_defaults_to_extended_access() {
    let mut req = request("network");
    req.authority = Authority::Consent;
    req.subject.source = "sandbox".into();
    req.subject.details =
        r#"{"network_destination":"code.example:443","network_scopes":true}"#.into();
    for (id, scope) in [
        ("network_session", "session"),
        ("network_always", "persistent"),
    ] {
        req.options.push(otto_core::approval::Choice {
            id: id.into(),
            scope: scope.into(),
            label: id.into(),
        });
    }
    let mut local = Approval::shared(&req, true);
    let view = local.view();
    assert_eq!(view.default_action.as_deref(), Some("allow"));
    assert!(view.document.contains("code.example:443"));
    assert_eq!(view.actions.len(), 4);
    let mut remote = Approval::shared(&req, false);
    assert_eq!(remote.view().actions, decision_actions());
    for choice in ["network_session", "network_always"] {
        assert!(
            matches!(local.activate(action(choice)), Transition::Request(Request::Command(Command::NetworkDecision { id, revision: 5, option })) if id == "network" && option == choice)
        );
        assert!(matches!(remote.activate(action(choice)), Transition::Stay));
    }
}

#[test]
fn shared_approval_panel_shows_the_request_title_and_two_decisions() {
    let approval = Approval::shared(&request("a1"), true);
    assert_eq!(approval.key(), "approval:a1");
    let view = approval.view();
    assert_eq!(view.title, "Run a1");
    assert_eq!(
        view.description,
        "Waiting for a decision · No further application"
    );
    assert_eq!(view.actions, decision_actions());
    assert_eq!(view.default_action.as_deref(), Some("allow"));
    assert_eq!(
        view.approval_escape_hint.as_deref(),
        Some("Esc hides; still pending")
    );
}

#[test]
fn legacy_approval_sends_approve_for_allow_and_deny_for_deny() {
    let mut approval = Approval::legacy(
        "legacy-1".into(),
        "cat notes.txt".into(),
        "read outside the workspace".into(),
        "/data/notes".into(),
    );
    let view = approval.view();
    assert_eq!(view.title, "Permission approval");
    assert_eq!(
        view.document,
        "Command: cat notes.txt\n\nReason: read outside the workspace\n\n\
         Permanently allow reading: /data/notes\nSaved to read_paths; commands remain sandboxed."
    );
    assert_eq!(view.actions, decision_actions());
    assert!(matches!(
        approval.activate(action("allow")),
        Transition::Request(Request::Command(Command::Approve(id))) if id == "legacy-1"
    ));
    assert!(matches!(
        approval.activate(action("deny")),
        Transition::Request(Request::Command(Command::Deny(id))) if id == "legacy-1"
    ));
}

#[test]
fn shared_approval_decides_the_exact_revision_for_each_key() {
    let mut approval = Approval::shared(&request("a1"), true);
    assert!(matches!(
        approval.activate(action("deny")),
        Transition::Request(Request::Command(Command::DecideApproval {
            id,
            allow: false,
            feedback,
            revision: Some(5),
        })) if id == "a1" && feedback.is_empty()
    ));
    assert!(matches!(
        approval.activate(action("allow")),
        Transition::Request(Request::Command(Command::DecideApproval {
            id,
            allow: true,
            feedback,
            revision: Some(5),
        })) if id == "a1" && feedback.is_empty()
    ));
}

#[test]
fn approval_ignores_unknown_actions_and_decisions_after_it_is_resolved() {
    let mut pending = Approval::shared(&request("a1"), true);
    assert!(matches!(pending.activate(action("save")), Transition::Stay));
    assert!(matches!(
        pending.activate(Activation::Open("a1".into())),
        Transition::Stay
    ));

    let mut resolved = request("a1");
    resolved.state = State::Approved;
    let mut approval = Approval::shared(&resolved, true);
    assert!(approval.view().actions.is_empty());
    assert_eq!(
        approval.view().approval_escape_hint.as_deref(),
        Some("Esc closes")
    );
    for id in ["allow", "deny"] {
        assert!(matches!(approval.activate(action(id)), Transition::Stay));
    }
}

#[test]
fn approvals_collection_loads_activity_and_polls_periodically() {
    let mut approvals = Approvals::default();
    assert_eq!(approvals.key(), "approvals");
    assert!(approvals.periodic());
    assert!(matches!(
        approvals.refresh(),
        Some(Request::ApprovalActivity)
    ));
    assert!(matches!(approvals.start(), Some(Request::ApprovalActivity)));
    let empty = approvals.view();
    assert!(empty.collection);
    assert!(empty.loading);
    assert_eq!(empty.title, "Approvals");
    assert!(empty.rows.is_empty());

    let mut decided = request("decided");
    decided.state = State::Rejected;
    approvals.receive(Reply::ApprovalActivity(ApprovalActivity {
        requests: vec![request("pending")],
        cursor: 3,
        reviewing: vec![reviewing("review")],
        recent_decisions: vec![decided],
        counts: ApprovalCounts {
            human_pending: 1,
            reviewing: 1,
            application_failed: 0,
        },
    }));
    let view = approvals.view();
    assert!(view.collection);
    assert!(!view.loading);
    assert_eq!(view.title, "Approvals");
    assert_eq!(
        view.description,
        "1 human pending · 1 reviewing · 0 application failed"
    );
    let row = |id: &str, title: &str, detail: &str| Row {
        id: id.into(),
        cells: vec![title.into()],
        detail: detail.into(),
    };
    assert_eq!(
        view.rows,
        vec![
            row("pending", "Run pending", "Pending · network access"),
            row("review", "Run review", "Pending · network access"),
            row("decided", "Run decided", "Rejected · network access"),
        ]
    );
    // Periodic refresh keeps polling after the first reply.
    assert!(matches!(
        approvals.refresh(),
        Some(Request::ApprovalActivity)
    ));
}

#[test]
fn approvals_open_a_decision_panel_only_for_a_request_a_person_must_decide() {
    let mut decided = request("decided");
    decided.state = State::Rejected;
    let mut approvals = Approvals::default();
    approvals.receive(Reply::ApprovalActivity(ApprovalActivity {
        requests: vec![request("pending")],
        cursor: 1,
        reviewing: vec![reviewing("review")],
        recent_decisions: vec![decided],
        counts: ApprovalCounts::default(),
    }));

    let Transition::Push(pending) = approvals.activate(Activation::Open("pending".into())) else {
        panic!("a human-pending request opens its decision panel");
    };
    assert_eq!(pending.key(), "approval:pending");
    assert_eq!(pending.view().actions, decision_actions());

    let Transition::Push(review) = approvals.activate(Activation::Open("review".into())) else {
        panic!("a request under automatic review opens a read-only document");
    };
    assert_eq!(review.key(), "review:review");
    let view = review.view();
    assert_eq!(view.title, "Review in progress");
    assert_eq!(view.document, "Run review\ncurl https://example.test");
    assert!(view.actions.is_empty());

    let Transition::Push(resolved) = approvals.activate(Activation::Open("decided".into())) else {
        panic!("a decided request opens its record");
    };
    assert_eq!(resolved.key(), "approval:decided");
    assert!(resolved.view().actions.is_empty());

    assert!(matches!(
        approvals.activate(Activation::Open("missing".into())),
        Transition::Stay
    ));
}
