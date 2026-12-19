//! Tests for supersede, mode input checks, decision feedback limits, change
//! notifications, expiry of pending requests and the expiry in a wait.

use super::application_tests::{
    SESSION, WORKSPACE, current, decide, manual, proposal, scope, sleep_past,
};
use super::*;

#[test]
fn supersede_replaces_an_unstarted_request_once_and_then_reports_it() {
    let service = manual(Service::in_memory().unwrap());
    let request = service.create(proposal("supersede")).unwrap();
    let superseded = service.supersede_unstarted(&request).unwrap();
    assert_eq!(superseded.state, State::Superseded);
    assert_eq!(
        superseded.review.as_ref().unwrap().status,
        ReviewStatus::Completed
    );
    // A repeated call with the same original request is a no-op.
    let again = service.supersede_unstarted(&request).unwrap();
    assert_eq!(again, superseded);
    // A different subject does not match the superseded request.
    let mut other = request.clone();
    other.subject.version = "2".into();
    assert!(matches!(
        service.supersede_unstarted(&other),
        Err(Error::Conflict)
    ));

    let request = service.create(proposal("supersede-approved")).unwrap();
    let approved = decide(&service, &request, true);
    assert_eq!(
        service.supersede_unstarted(&approved).unwrap().state,
        State::Superseded
    );
}

#[test]
fn supersede_refuses_a_changed_decided_or_started_request() {
    let service = manual(Service::in_memory().unwrap());
    let request = service.create(proposal("supersede-stale")).unwrap();
    let mut stale = request.clone();
    stale.title = "Another title".into();
    assert!(matches!(
        service.supersede_unstarted(&stale),
        Err(Error::Conflict)
    ));
    assert_eq!(current(&service, &request.id).state, State::Pending);
    // The request was decided after the caller read it.
    decide(&service, &request, true);
    assert!(matches!(
        service.supersede_unstarted(&request),
        Err(Error::Conflict)
    ));
    assert_eq!(current(&service, &request.id).state, State::Approved);

    let request = service.create(proposal("supersede-rejected")).unwrap();
    let rejected = decide(&service, &request, false);
    assert!(matches!(
        service.supersede_unstarted(&rejected),
        Err(Error::Conflict)
    ));
    assert_eq!(current(&service, &request.id).state, State::Rejected);

    let request = service.create(proposal("supersede-applying")).unwrap();
    decide(&service, &request, true);
    let applying = service
        .application(
            &request.id,
            &request.scope,
            ApplicationState::NotStarted,
            ApplicationState::Applying,
            "",
        )
        .unwrap();
    assert!(matches!(
        service.supersede_unstarted(&applying),
        Err(Error::Conflict)
    ));
    assert_eq!(current(&service, &request.id).state, State::Approved);
}

#[test]
fn set_mode_requires_a_workspace_and_a_root_session() {
    let service = Service::in_memory().unwrap();
    let mut no_workspace = scope();
    no_workspace.workspace.clear();
    let mut no_session = scope();
    no_session.session_id.clear();
    let mut child = scope();
    child.task_id = "child".into();
    for scope in [no_workspace, no_session, child] {
        assert!(
            matches!(
                service.set_mode(&scope, ApprovalMode::Yolo),
                Err(Error::Invalid("approval mode requires a session"))
            ),
            "{scope:?}"
        );
    }
    service.set_mode(&scope(), ApprovalMode::Yolo).unwrap();
    assert_eq!(service.mode(&scope()).unwrap(), ApprovalMode::Yolo);
}

#[test]
fn decision_feedback_is_limited_to_8192_bytes() {
    let service = manual(Service::in_memory().unwrap());
    let actor = Actor::local("test");
    let request = service.create(proposal("feedback")).unwrap();
    assert!(matches!(
        service.decide(
            &request.id,
            &request.scope,
            1,
            true,
            &"f".repeat(8193),
            &actor
        ),
        Err(Error::Invalid("invalid decision provenance or feedback"))
    ));
    let approved = service
        .decide(
            &request.id,
            &request.scope,
            1,
            true,
            &"f".repeat(8192),
            &actor,
        )
        .unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(approved.decision.unwrap().feedback, "f".repeat(8192));
}

#[test]
fn each_committed_decision_notifies_change_subscribers_once() {
    let service = manual(Service::in_memory().unwrap());
    let request = service.create(proposal("changes")).unwrap();
    let mut changes = service.changes();
    let before = *changes.borrow_and_update();
    assert!(!changes.has_changed().unwrap());
    decide(&service, &request, true);
    assert!(changes.has_changed().unwrap());
    assert_eq!(*changes.borrow_and_update(), before + 1);
}

#[test]
fn snapshot_expires_only_requests_whose_expiry_has_passed() {
    let service = manual(Service::in_memory().unwrap());
    let now = Utc::now().timestamp();
    let mut soon = proposal("expires-soon");
    soon.expires_at = Some(now + 2);
    let soon = service.create(soon).unwrap();
    let mut later = proposal("expires-later");
    later.expires_at = Some(now + 3600);
    let later = service.create(later).unwrap();
    sleep_past(now + 2);
    let snapshot = service.snapshot(WORKSPACE, Some(SESSION)).unwrap();
    let ids: Vec<_> = snapshot.requests.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, vec![later.id.clone()]);
    assert_eq!(current(&service, &soon.id).state, State::Expired);
    assert_eq!(current(&service, &later.id).state, State::Pending);
}

#[tokio::test]
async fn wait_returns_a_pending_request_with_a_future_expiry_to_its_reader() {
    let service = manual(Service::in_memory().unwrap());
    let mut proposal = proposal("wait-future-expiry");
    proposal.expires_at = Some(Utc::now().timestamp() + 3600);
    let request = service.create(proposal).unwrap();
    let read = tokio::time::timeout(
        Duration::from_secs(5),
        service.wait_actionable(&request.id, &request.scope, &CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(read.state, State::Pending);
    assert_eq!(read, current(&service, &request.id));
}

#[tokio::test]
async fn wait_expires_a_pending_request_when_its_expiry_passes() {
    let service = manual(Service::in_memory().unwrap());
    let mut proposal = proposal("wait-expiry");
    let expiry = Utc::now().timestamp() + 2;
    proposal.expires_at = Some(expiry);
    let request = service.create(proposal).unwrap();
    let finished = tokio::time::timeout(
        Duration::from_secs(10),
        service.wait(&request.id, &request.scope, &CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(Utc::now().timestamp() >= expiry);
    assert_eq!(finished.state, State::Expired);
    assert!(finished.decision.is_none());
    assert_eq!(current(&service, &request.id), finished);
}
