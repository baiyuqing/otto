//! `Controller::resolve_shared_approval` outcomes.

use super::*;
use otto_approval::{Actor, Domain, Proposal};
use otto_core::approval::{ApprovalMode, Authority, Kind, State, Subject};
use std::sync::atomic::{AtomicUsize, Ordering};

fn proposal(scope: otto_core::approval::Scope, source: &str, id: &str) -> Proposal {
    Proposal {
        kind: Kind::Authorization,
        authority: Authority::Boundary,
        scope,
        subject: Subject {
            tool_call_id: "call".into(),
            source: source.into(),
            id: id.into(),
            version: "v1".into(),
            details: "exact call".into(),
        },
        title: "Run fixture".into(),
        reason: "Exact requested command".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    }
}

fn request(id: &str) -> ApprovalRequest {
    ApprovalRequest {
        approval_id: id.into(),
        tool_call_id: "call".into(),
        command: "git push".into(),
        justification: String::new(),
        read_path: String::new(),
    }
}

/// A controller whose approval mode is `mode`.
async fn fixture(mode: ApprovalMode) -> (Controller, tempfile::TempDir, tempfile::TempDir) {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    controller
        .approval_service()
        .set_mode(&controller.approval_scope(), mode)
        .unwrap();
    (controller, workspace, sessions)
}

#[tokio::test]
async fn no_record_for_the_request_id_is_absent() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Manual).await;
    let outcome = controller
        .resolve_shared_approval(&request("missing"), &CancellationToken::new())
        .await;
    assert_eq!(outcome, SharedApproval::Absent);
}

#[tokio::test]
async fn approved_record_is_decided_allow() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Yolo).await;
    let created = controller
        .approval_service()
        .create(proposal(controller.approval_scope(), "mcp", "approved"))
        .unwrap();
    let outcome = controller
        .resolve_shared_approval(&request(&created.id), &CancellationToken::new())
        .await;
    assert_eq!(outcome, SharedApproval::Decided(ApprovalDecision::Allow));
}

#[tokio::test]
async fn rejected_record_is_decided_deny() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Manual).await;
    let service = controller.approval_service();
    let created = service
        .create(proposal(controller.approval_scope(), "mcp", "rejected"))
        .unwrap();
    let rejected = service
        .decide(
            &created.id,
            &created.scope,
            created.revision,
            false,
            "",
            &Actor::local("test"),
        )
        .unwrap();
    assert_eq!(rejected.state, State::Rejected);
    let outcome = controller
        .resolve_shared_approval(&request(&created.id), &CancellationToken::new())
        .await;
    assert_eq!(outcome, SharedApproval::Decided(ApprovalDecision::Deny));
}

#[tokio::test]
async fn withdrawn_record_without_cancellation_is_decided_deny() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Manual).await;
    let service = controller.approval_service();
    let created = service
        .create(proposal(controller.approval_scope(), "mcp", "withdrawn"))
        .unwrap();
    service
        .withdraw(&created.id, &created.scope, created.revision)
        .unwrap();
    let outcome = controller
        .resolve_shared_approval(&request(&created.id), &CancellationToken::new())
        .await;
    assert_eq!(outcome, SharedApproval::Decided(ApprovalDecision::Deny));
}

#[tokio::test]
async fn cancellation_withdraws_the_pending_record_and_is_decided_cancelled() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Manual).await;
    let service = controller.approval_service();
    let created = service
        .create(proposal(controller.approval_scope(), "mcp", "cancelled"))
        .unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcome = controller
        .resolve_shared_approval(&request(&created.id), &cancel)
        .await;
    assert_eq!(
        outcome,
        SharedApproval::Decided(ApprovalDecision::Cancelled)
    );
    let stored = service
        .get(
            &created.id,
            &created.scope.workspace,
            Some(&created.scope.session_id),
        )
        .unwrap();
    assert_eq!(stored.state, State::Withdrawn);
}

/// Succeeds on the first `details` call and fails on every later one, so
/// `get` succeeds and the following `wait_actionable` fails.
struct FailsAfterFirstRead(AtomicUsize);

impl Domain for FailsAfterFirstRead {
    fn details(&self, _: &otto_core::approval::Request) -> otto_approval::Result<String> {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok("exact call".into())
        } else {
            Err(otto_approval::Error::Unavailable)
        }
    }

    fn apply(&self, _: &otto_core::approval::Request) -> otto_approval::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn failed_wait_is_decided_deny() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Manual).await;
    let service = controller.approval_service();
    let scope = controller.approval_scope();
    service
        .register_domain(
            &scope.workspace,
            "flaky",
            Arc::new(FailsAfterFirstRead(AtomicUsize::new(0))),
        )
        .unwrap();
    let created = service.create(proposal(scope, "flaky", "failing")).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcome = controller
        .resolve_shared_approval(&request(&created.id), &cancel)
        .await;
    assert_eq!(outcome, SharedApproval::Decided(ApprovalDecision::Deny));
}

#[tokio::test]
async fn record_pending_for_a_human_is_awaiting_human_with_that_record() {
    let (controller, _workspace, _sessions) = fixture(ApprovalMode::Manual).await;
    let created = controller
        .approval_service()
        .create(proposal(controller.approval_scope(), "mcp", "pending"))
        .unwrap();
    let outcome = controller
        .resolve_shared_approval(&request(&created.id), &CancellationToken::new())
        .await;
    match outcome {
        SharedApproval::AwaitingHuman(shared) => {
            assert_eq!(shared.id, created.id);
            assert_eq!(shared.revision, created.revision);
            assert!(shared.is_human_pending());
        }
        other => panic!("expected AwaitingHuman, got {other:?}"),
    }
}
