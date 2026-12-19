//! Tests for domain registration, detail hydration, application of decided
//! requests, application claims and the decision wait.

use super::*;
use otto_core::approval::{Authority, Subject};
use otto_storage::Connection;
use std::sync::Mutex;

pub(super) const WORKSPACE: &str = "/w";
pub(super) const SESSION: &str = "s";
const NATIVE_EXIT: &str =
    "The native review owner exited; verify its canonical result before continuing.";
const EXECUTION_EXIT: &str = "The execution owner exited; external effects cannot be established.";

pub(super) fn scope() -> Scope {
    Scope {
        workspace: WORKSPACE.into(),
        session_id: SESSION.into(),
        task_id: String::new(),
        run_id: String::new(),
    }
}

/// A boundary authorization: MANUAL mode leaves it pending for a person.
pub(super) fn proposal(id: &str) -> Proposal {
    Proposal {
        kind: Kind::Authorization,
        authority: Authority::Boundary,
        scope: scope(),
        subject: Subject {
            tool_call_id: String::new(),
            source: "fixture".into(),
            id: id.into(),
            version: "1".into(),
            details: "fixture operation".into(),
        },
        title: "Run fixture operation".into(),
        reason: "Requested fixture change".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    }
}

pub(super) fn manual(service: Service) -> Service {
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    service
}

pub(super) fn decide(service: &Service, request: &Request, allow: bool) -> Request {
    service
        .decide(
            &request.id,
            &request.scope,
            request.revision,
            allow,
            "",
            &Actor::local("test"),
        )
        .unwrap()
}

pub(super) fn current(service: &Service, id: &str) -> Request {
    service.store.load(id).unwrap()
}

/// Blocks until the wall-clock second reaches `expiry`; at most the few
/// seconds between creation and the expiry the test chose.
pub(super) fn sleep_past(expiry: i64) {
    while Utc::now().timestamp() < expiry {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[derive(Clone, Copy)]
enum Details {
    Current,
    Conflict,
    Unavailable,
}

type Hook = Box<dyn FnOnce(&Request) + Send>;

/// A domain whose detail lookup returns a configured result and which
/// records each request it applies, with the request state it saw.
struct Fixture {
    details: Details,
    applied: Mutex<Vec<(String, State)>>,
    before_details: Mutex<Option<Hook>>,
}
impl Fixture {
    fn new(details: Details) -> Arc<Self> {
        Arc::new(Self {
            details,
            applied: Mutex::new(Vec::new()),
            before_details: Mutex::new(None),
        })
    }
    fn applied(&self) -> Vec<(String, State)> {
        self.applied.lock().unwrap().clone()
    }
}
impl Domain for Fixture {
    fn details(&self, request: &Request) -> Result<String> {
        let hook = self.before_details.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(request);
        }
        match self.details {
            Details::Current => Ok("current fixture details".into()),
            Details::Conflict => Err(Error::Conflict),
            Details::Unavailable => Err(Error::Unavailable),
        }
    }
    fn apply(&self, request: &Request) -> Result<()> {
        self.applied
            .lock()
            .unwrap()
            .push((request.id.clone(), request.state));
        Ok(())
    }
}

fn registered(details: Details) -> (Service, Arc<Fixture>) {
    let service = manual(Service::in_memory().unwrap());
    let domain = Fixture::new(details);
    service
        .register_domain(WORKSPACE, "fixture", domain.clone())
        .unwrap();
    (service, domain)
}

#[test]
fn registered_domain_applies_an_approved_request_once() {
    let (service, domain) = registered(Details::Current);
    let request = service.create(proposal("apply")).unwrap();
    let approved = decide(&service, &request, true);
    assert_eq!(approved.application, ApplicationState::NotStarted);
    service.apply_available(WORKSPACE).unwrap();
    let applied = current(&service, &request.id);
    assert_eq!(applied.state, State::Approved);
    assert_eq!(applied.application, ApplicationState::Applied);
    assert_eq!(applied.application_error, "");
    assert_eq!(
        domain.applied(),
        vec![(request.id.clone(), State::Approved)]
    );
    // An applied request is not offered to the domain again.
    service.apply_available(WORKSPACE).unwrap();
    assert_eq!(domain.applied().len(), 1);
}

#[test]
fn rejected_request_is_applied_even_when_the_domain_reports_a_conflict() {
    // Only an approved unstarted request is superseded by a domain conflict;
    // a rejection is still delivered to the domain.
    let (service, domain) = registered(Details::Conflict);
    let request = service.create(proposal("rejected")).unwrap();
    decide(&service, &request, false);
    service.apply_available(WORKSPACE).unwrap();
    let applied = current(&service, &request.id);
    assert_eq!(applied.state, State::Rejected);
    assert_eq!(applied.application, ApplicationState::Applied);
    assert_eq!(domain.applied(), vec![(request.id, State::Rejected)]);
}

#[test]
fn approved_request_whose_domain_target_changed_is_superseded_without_applying() {
    let (service, domain) = registered(Details::Conflict);
    let request = service.create(proposal("changed-target")).unwrap();
    decide(&service, &request, true);
    service.apply_available(WORKSPACE).unwrap();
    let superseded = current(&service, &request.id);
    assert_eq!(superseded.state, State::Superseded);
    assert_eq!(superseded.application, ApplicationState::NotStarted);
    assert!(domain.applied().is_empty());
}

#[test]
fn concurrent_claim_between_conflict_check_and_supersede_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("approvals.db");
    let service = manual(Service::open(&path).unwrap());
    let other = Arc::new(Service::open(&path).unwrap());
    let domain = Fixture::new(Details::Conflict);
    service
        .register_domain(WORKSPACE, "fixture", domain.clone())
        .unwrap();
    let request = service.create(proposal("claimed-meanwhile")).unwrap();
    decide(&service, &request, true);
    // Another process claims the application while this one asks the
    // domain for the current target.
    let claimer = other.clone();
    *domain.before_details.lock().unwrap() = Some(Box::new(move |request: &Request| {
        claimer
            .application(
                &request.id,
                &request.scope,
                ApplicationState::NotStarted,
                ApplicationState::Applying,
                "",
            )
            .unwrap();
    }));
    service.apply_available(WORKSPACE).unwrap();
    let kept = current(&service, &request.id);
    assert_eq!(kept.state, State::Approved);
    assert_eq!(kept.application, ApplicationState::Applying);
    assert!(domain.applied().is_empty());
}

#[test]
fn source_domain_from_another_workspace_applies_only_when_its_details_resolve() {
    let service = manual(Service::in_memory().unwrap());
    let domain = Fixture::new(Details::Current);
    service
        .register_domain("/other", "fixture", domain.clone())
        .unwrap();
    service
        .register_domain("/other", "unrelated", Fixture::new(Details::Current))
        .unwrap();
    let request = service.create(proposal("fallback")).unwrap();
    decide(&service, &request, true);
    service.apply_available(WORKSPACE).unwrap();
    assert_eq!(
        current(&service, &request.id).application,
        ApplicationState::Applied
    );
    assert_eq!(domain.applied(), vec![(request.id, State::Approved)]);

    let service = manual(Service::in_memory().unwrap());
    let unresolved = Fixture::new(Details::Unavailable);
    service
        .register_domain("/other", "fixture", unresolved.clone())
        .unwrap();
    let request = service.create(proposal("fallback-unresolved")).unwrap();
    decide(&service, &request, true);
    service.apply_available(WORKSPACE).unwrap();
    assert_eq!(
        current(&service, &request.id).application,
        ApplicationState::NotStarted
    );
    assert!(unresolved.applied().is_empty());
}

#[test]
fn approved_request_that_expired_before_dispatch_is_applied_as_expired() {
    let (service, domain) = registered(Details::Current);
    let mut proposal = proposal("expired-approval");
    let expiry = Utc::now().timestamp() + 2;
    proposal.expires_at = Some(expiry);
    let request = service.create(proposal).unwrap();
    assert_eq!(decide(&service, &request, true).state, State::Approved);
    sleep_past(expiry);
    service.apply_available(WORKSPACE).unwrap();
    let expired = current(&service, &request.id);
    assert_eq!(expired.state, State::Expired);
    assert_eq!(expired.application, ApplicationState::Applied);
    // The domain receives the expiry, not the earlier approval.
    assert_eq!(domain.applied(), vec![(request.id, State::Expired)]);
}

#[test]
fn hydration_supersedes_a_pending_request_whose_domain_target_changed() {
    let (service, _) = registered(Details::Conflict);
    let request = service.create(proposal("hydrate-conflict")).unwrap();
    assert_eq!(request.state, State::Pending);
    let hydrated = service.get(&request.id, WORKSPACE, Some(SESSION)).unwrap();
    assert_eq!(hydrated.state, State::Superseded);
    assert_eq!(
        hydrated.review.as_ref().unwrap().status,
        ReviewStatus::Completed
    );
    assert_eq!(current(&service, &request.id), hydrated);
}

#[test]
fn hydration_reports_an_unavailable_domain_only_for_a_pending_request() {
    let (service, _) = registered(Details::Unavailable);
    let request = service.create(proposal("hydrate-unavailable")).unwrap();
    assert!(matches!(
        service.get(&request.id, WORKSPACE, Some(SESSION)),
        Err(Error::Unavailable)
    ));
    let approved = decide(&service, &request, true);
    let read = service.get(&request.id, WORKSPACE, Some(SESSION)).unwrap();
    assert_eq!(read, approved);
    assert_eq!(read.subject.details, "fixture operation");
}

#[test]
fn hydration_replaces_details_with_the_domain_view() {
    let (service, _) = registered(Details::Current);
    let request = service.create(proposal("hydrate-current")).unwrap();
    let read = service.get(&request.id, WORKSPACE, Some(SESSION)).unwrap();
    assert_eq!(read.subject.details, "current fixture details");
}

#[tokio::test(start_paused = true)]
async fn blocking_decision_returns_without_waiting_for_application() {
    let service = manual(Service::in_memory().unwrap());
    let request = service.create(proposal("blocking")).unwrap();
    let approved = decide(&service, &request, true);
    let start = tokio::time::Instant::now();
    let finished = service.finish_decision(approved).await.unwrap();
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(finished.application, ApplicationState::NotStarted);
}

#[tokio::test(start_paused = true)]
async fn non_blocking_decision_waits_five_seconds_for_an_unavailable_domain() {
    let service = manual(Service::in_memory().unwrap());
    let mut proposal = proposal("non-blocking");
    proposal.blocking = false;
    let request = service.create(proposal).unwrap();
    let approved = decide(&service, &request, true);
    let start = tokio::time::Instant::now();
    let finished = service.finish_decision(approved).await.unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_secs(5), "{elapsed:?}");
    assert!(elapsed < Duration::from_millis(5100), "{elapsed:?}");
    assert_eq!(finished.state, State::Approved);
    assert_eq!(finished.application, ApplicationState::NotStarted);
}

#[tokio::test(start_paused = true)]
async fn non_blocking_decision_returns_the_application_result_at_once() {
    let (service, domain) = registered(Details::Current);
    let mut proposal = proposal("non-blocking-applied");
    proposal.blocking = false;
    let request = service.create(proposal).unwrap();
    let approved = decide(&service, &request, true);
    let start = tokio::time::Instant::now();
    let finished = service.finish_decision(approved).await.unwrap();
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(finished.application, ApplicationState::Applied);
    assert_eq!(domain.applied().len(), 1);
}

#[tokio::test]
async fn started_worker_applies_an_approved_request() {
    let (service, domain) = registered(Details::Current);
    let service = Arc::new(service);
    let request = service.create(proposal("worker")).unwrap();
    decide(&service, &request, true);
    service.start();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while current(&service, &request.id).application != ApplicationState::Applied {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the worker did not apply within 5 s"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(domain.applied(), vec![(request.id, State::Approved)]);
}

fn kill_claim(path: &std::path::Path, id: &str) {
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE approval_claims SET pid=2147483000 WHERE approval_id=?1",
            [id],
        )
        .unwrap();
}

#[test]
fn claim_taken_with_a_pending_decision_recovers_as_a_native_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("approvals.db");
    let one = manual(Service::open(&path).unwrap());
    let request = one.create(proposal("native-claim")).unwrap();
    let claimed = one
        .decide_and_claim(&request.id, &request.scope, 1, true, &Actor::local("t"))
        .unwrap();
    assert_eq!(claimed.application, ApplicationState::Applying);
    kill_claim(&path, &request.id);
    let two = Service::open(&path).unwrap();
    two.apply_available(WORKSPACE).unwrap();
    let recovered = current(&two, &request.id);
    assert_eq!(recovered.application, ApplicationState::Unknown);
    assert_eq!(recovered.application_error, NATIVE_EXIT);
}

#[test]
fn claim_taken_after_the_decision_recovers_through_the_domain() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("approvals.db");
    let one = manual(Service::open(&path).unwrap());
    let request = one.create(proposal("domain-claim")).unwrap();
    decide(&one, &request, true);
    one.application(
        &request.id,
        &request.scope,
        ApplicationState::NotStarted,
        ApplicationState::Applying,
        "",
    )
    .unwrap();
    kill_claim(&path, &request.id);
    let two = Service::open(&path).unwrap();
    let domain = Fixture::new(Details::Current);
    two.register_domain(WORKSPACE, "fixture", domain.clone())
        .unwrap();
    two.apply_available(WORKSPACE).unwrap();
    let recovered = current(&two, &request.id);
    assert_eq!(recovered.application, ApplicationState::Applied);
    assert_eq!(
        domain.applied(),
        vec![(request.id.clone(), State::Approved)]
    );

    // Without a domain the same recovery cannot establish the effect.
    let three = manual(Service::open(&path).unwrap());
    let mut orphan = proposal("domain-claim-orphan");
    orphan.subject.source = "unregistered".into();
    let orphan = three.create(orphan).unwrap();
    decide(&three, &orphan, true);
    three
        .application(
            &orphan.id,
            &orphan.scope,
            ApplicationState::NotStarted,
            ApplicationState::Applying,
            "",
        )
        .unwrap();
    kill_claim(&path, &orphan.id);
    two.apply_available(WORKSPACE).unwrap();
    let orphan = current(&two, &orphan.id);
    assert_eq!(orphan.application, ApplicationState::Unknown);
    assert_eq!(orphan.application_error, EXECUTION_EXIT);
}

#[test]
fn only_the_claim_owner_finishes_an_application() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("approvals.db");
    let one = manual(Service::open(&path).unwrap());
    let two = Service::open(&path).unwrap();
    let request = one.create(proposal("owner-finish")).unwrap();
    decide(&one, &request, true);
    one.application(
        &request.id,
        &request.scope,
        ApplicationState::NotStarted,
        ApplicationState::Applying,
        "",
    )
    .unwrap();
    assert!(matches!(
        two.application(
            &request.id,
            &request.scope,
            ApplicationState::Applying,
            ApplicationState::Applied,
            "",
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(
        current(&one, &request.id).application,
        ApplicationState::Applying
    );
    let finished = one
        .application(
            &request.id,
            &request.scope,
            ApplicationState::Applying,
            ApplicationState::Applied,
            "",
        )
        .unwrap();
    assert_eq!(finished.application, ApplicationState::Applied);
}
