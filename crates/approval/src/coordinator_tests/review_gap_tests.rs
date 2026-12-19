//! Tests for one reviewer pass: the review lease, the checks that skip a
//! review, the input and reason limits, the live-context check and the
//! scheduled reviews.

use super::*;
use otto_core::approval::{Change, ReviewStatus, Snapshot};
use repository::{ApprovalStore, Claim, ClaimChange, ReviewLease};
use std::sync::Mutex;
use std::time::Duration;

/// An in-memory SQLite store that records every review lease it grants and
/// can answer the next `load` with a prepared earlier copy of a request.
struct Recording {
    inner: sqlite::Store,
    leases: Mutex<Vec<ReviewLease>>,
    stale: Mutex<Option<Request>>,
}
impl ApprovalStore for Recording {
    fn mode(&self, scope: &Scope) -> Result<Option<ApprovalMode>> {
        self.inner.mode(scope)
    }
    fn set_mode(&self, scope: &Scope, mode: ApprovalMode) -> Result<()> {
        self.inner.set_mode(scope, mode)
    }
    fn settings(&self, scope: &Scope) -> Result<Option<ApprovalSettings>> {
        self.inner.settings(scope)
    }
    fn set_settings(&self, s: &Scope, r: u64, n: ApprovalSettings) -> Result<ApprovalSettings> {
        self.inner.set_settings(s, r, n)
    }
    fn review_context(&self, scope: &Scope, evidence: &str, policy: &str) -> Result<()> {
        self.inner.review_context(scope, evidence, policy)
    }
    fn review_snapshot(&self, scope: &Scope) -> Result<Option<(String, String)>> {
        self.inner.review_snapshot(scope)
    }
    fn policy_config(&self, w: &str, s: ApprovalSettings, digest: &str) -> Result<()> {
        self.inner.policy_config(w, s, digest)
    }
    fn review_denials(&self, scope: &Scope, evidence: &str) -> Result<u64> {
        self.inner.review_denials(scope, evidence)
    }
    fn authorization_current(&self, request: &Request) -> Result<bool> {
        self.inner.authorization_current(request)
    }
    fn managed_policy(&self, w: &str, forced: &otto_config::ApprovalConfig) -> Result<()> {
        self.inner.managed_policy(w, forced)
    }
    fn take_review_lease(&self, expected: &Request, lease: &ReviewLease) -> Result<bool> {
        let taken = self.inner.take_review_lease(expected, lease)?;
        if taken {
            self.leases.lock().unwrap().push(lease.clone());
        }
        Ok(taken)
    }
    fn release_review_lease(&self, id: &str, owner: &str) -> Result<()> {
        self.inner.release_review_lease(id, owner)
    }
    fn commit_review(&self, expected: &Request, next: &Request, owner: &str) -> Result<Request> {
        self.inner.commit_review(expected, next, owner)
    }
    fn create(&self, key: &str, request: &Request) -> Result<(Request, bool)> {
        self.inner.create(key, request)
    }
    fn load(&self, id: &str) -> Result<Request> {
        match self.stale.lock().unwrap().take() {
            Some(stale) => Ok(stale),
            None => self.inner.load(id),
        }
    }
    fn visible(&self, id: &str, workspace: &str, session: Option<&str>) -> Result<bool> {
        self.inner.visible(id, workspace, session)
    }
    fn pending(&self) -> Result<Vec<Request>> {
        self.inner.pending()
    }
    fn applications(&self, workspace: &str) -> Result<Vec<Request>> {
        self.inner.applications(workspace)
    }
    fn snapshot(&self, workspace: &str, session: Option<&str>) -> Result<Snapshot> {
        self.inner.snapshot(workspace, session)
    }
    fn events(&self, workspace: &str, session: Option<&str>, after: i64) -> Result<Vec<Change>> {
        self.inner.events(workspace, session, after)
    }
    fn claim(&self, id: &str) -> Result<Option<Claim>> {
        self.inner.claim(id)
    }
    fn take_claim(&self, id: &str, expected: &Claim, next: &Claim) -> Result<bool> {
        self.inner.take_claim(id, expected, next)
    }
    fn commit(&self, e: &Request, n: &Request, c: ClaimChange, automatic: bool) -> Result<Request> {
        self.inner.commit(e, n, c, automatic)
    }
}

fn recorded() -> (Arc<Service>, Arc<Recording>) {
    let store = Arc::new(Recording {
        inner: sqlite::Store::in_memory().unwrap(),
        leases: Mutex::new(Vec::new()),
        stale: Mutex::new(None),
    });
    (Arc::new(Service::from_store(store.clone()).unwrap()), store)
}

/// A reviewer that returns a fixed assessment once `release` has a permit.
struct Held {
    calls: AtomicUsize,
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
    assessment: ReviewAssessment,
}
impl Held {
    fn new(reason: &str, released: usize) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            entered: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(released),
            assessment: ReviewAssessment {
                risk: RiskLevel::Medium,
                user_authorization: UserAuthorization::High,
                outcome: ReviewOutcome::Allow,
                reason: reason.into(),
            },
        })
    }
}
#[async_trait::async_trait]
impl ReviewProvider for Held {
    async fn assess(
        &self,
        _: &Request,
        _: &ReviewContext,
        _: &CancellationToken,
    ) -> std::result::Result<ReviewAssessment, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.entered.add_permits(1);
        self.release.acquire().await.unwrap().forget();
        Ok(self.assessment.clone())
    }
}

const ALLOW_REASON: &str = "The exact fixture command matches the user's request.";

fn context(messages: Vec<String>) -> ReviewContext {
    let mut context = ReviewContext {
        trusted_user_messages: messages,
        instructions: vec!["Keep targets bounded.".into()],
        policy_digest: "instructions-v1".into(),
        ..Default::default()
    };
    context.refresh_digest();
    context
}

fn ready(service: &Service, provider: Arc<dyn ReviewProvider>) {
    let (workspace, session) = (scope().workspace, scope().session_id);
    service
        .register_reviewer(&workspace, &session, provider)
        .unwrap();
    service
        .set_review_context(&workspace, &session, context(vec!["Run it.".into()]))
        .unwrap();
}

/// Calls `review_once` until `done` holds. The four process-wide review
/// slots are shared with concurrently running tests, so a single call may
/// return without reviewing.
async fn review_until(service: &Service, request: &Request, done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "no review ran");
        service
            .review_once(request, &CancellationToken::new())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_review_lease_expires_thirty_five_seconds_after_it_is_taken() {
    let (service, store) = recorded();
    let provider = Held::new(ALLOW_REASON, 1);
    ready(&service, provider.clone());
    let request = service.create(proposal("lease")).unwrap();
    let before = chrono::Utc::now().timestamp();
    review_until(&service, &request, || {
        !store.leases.lock().unwrap().is_empty()
    })
    .await;
    let after = chrono::Utc::now().timestamp();
    let lease = store.leases.lock().unwrap()[0].clone();
    assert!(
        (before + 35..=after + 35).contains(&lease.expires_at),
        "lease expiry {} outside {}..={}",
        lease.expires_at,
        before + 35,
        after + 35
    );
    assert_eq!(
        service.store.load(&request.id).unwrap().state,
        State::Approved
    );
}

#[tokio::test]
async fn a_queued_request_under_manual_settings_is_not_sent_to_the_reviewer() {
    let (service, store) = recorded();
    let provider = Held::new(ALLOW_REASON, 1);
    ready(&service, provider.clone());
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let human = service.create(proposal("manual-queued")).unwrap();
    assert!(human.is_human_pending());
    // A persisted row that is still queued although the session is MANUAL.
    let mut queued = human.clone();
    queued.review.as_mut().unwrap().status = ReviewStatus::Queued;
    let queued = service
        .store
        .commit(&human, &queued, ClaimChange::None, false)
        .unwrap();
    review_until(&service, &queued, || {
        !store.leases.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert_eq!(service.store.load(&queued.id).unwrap(), queued);
}

#[tokio::test]
async fn a_queued_request_reviewed_under_another_live_context_is_not_sent_to_the_reviewer() {
    let (service, store) = recorded();
    let provider = Held::new(ALLOW_REASON, 1);
    ready(&service, provider.clone());
    let queued = service.create(proposal("other-context")).unwrap();
    assert_eq!(queued.review.as_ref().unwrap().status, ReviewStatus::Queued);
    // The live context no longer matches the digests the request carries.
    service
        .review_state
        .write()
        .unwrap()
        .contexts
        .get_mut(&(scope().workspace, scope().session_id))
        .unwrap()
        .evidence_digest = "changed-live-evidence".into();
    review_until(&service, &queued, || {
        !store.leases.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert_eq!(service.store.load(&queued.id).unwrap(), queued);
}

#[tokio::test]
async fn revalidation_does_not_expire_a_grant_whose_application_already_started() {
    let (service, store) = recorded();
    let mut proposed = proposal("started");
    proposed.authority = Authority::Bounded;
    proposed.expires_at = Some(chrono::Utc::now().timestamp() + 3600);
    let approved = service.create(proposed).unwrap();
    assert_eq!(approved.state, State::Approved);
    let applying = service
        .application(
            &approved.id,
            &approved.scope,
            ApplicationState::NotStarted,
            ApplicationState::Applying,
            "",
        )
        .unwrap();
    // The first load returns an earlier, expired and unstarted copy; the
    // stored row has started its application in the meantime.
    let now = chrono::Utc::now().timestamp();
    let mut stale = applying.clone();
    stale.application = ApplicationState::NotStarted;
    stale.created_at = now - 100;
    stale.expires_at = Some(now - 50);
    *store.stale.lock().unwrap() = Some(stale.clone());
    assert_eq!(service.revalidate_authorization(&stale).unwrap(), applying);
    assert_eq!(service.store.load(&applying.id).unwrap(), applying);
}

#[tokio::test]
async fn a_request_being_reviewed_is_stored_as_reviewing_and_routing_leaves_it_so() {
    let service = Arc::new(Service::in_memory().unwrap());
    let provider = Held::new(ALLOW_REASON, 0);
    ready(&service, provider.clone());
    let request = service.create(proposal("reviewing")).unwrap();
    assert_eq!(
        request.review.as_ref().unwrap().status,
        ReviewStatus::Queued
    );
    let (reviewer, input, held) = (service.clone(), request.clone(), provider.clone());
    let task = tokio::spawn(async move {
        review_until(&reviewer, &input, || held.calls.load(Ordering::SeqCst) > 0).await
    });
    tokio::time::timeout(Duration::from_secs(5), provider.entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let reviewing = service.store.load(&request.id).unwrap();
    assert_eq!(
        reviewing.review.as_ref().unwrap().status,
        ReviewStatus::Reviewing
    );
    assert_eq!(reviewing.revision, request.revision);
    assert_eq!(
        service.route_request(&request.id, &request.scope).unwrap(),
        reviewing
    );
    assert_eq!(service.store.load(&request.id).unwrap(), reviewing);
    provider.release.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    let approved = service.store.load(&request.id).unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(approved.decision.unwrap().transport, "auto-review");
}

#[tokio::test]
async fn a_review_result_is_discarded_when_either_live_context_digest_changed() {
    for changed_evidence in [true, false] {
        let service = Arc::new(Service::in_memory().unwrap());
        let provider = Held::new(ALLOW_REASON, 0);
        ready(&service, provider.clone());
        let request = service.create(proposal("context-changed")).unwrap();
        let (reviewer, input, held) = (service.clone(), request.clone(), provider.clone());
        let task = tokio::spawn(async move {
            review_until(&reviewer, &input, || held.calls.load(Ordering::SeqCst) > 0).await
        });
        tokio::time::timeout(Duration::from_secs(5), provider.entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        {
            // Change one live digest only; the persisted snapshot is kept.
            let mut state = service.review_state.write().unwrap();
            let live = state
                .contexts
                .get_mut(&(scope().workspace, scope().session_id))
                .unwrap();
            if changed_evidence {
                live.evidence_digest = "changed-live-evidence".into();
            } else {
                live.policy_digest = "changed-live-policy".into();
            }
        }
        provider.release.add_permits(1);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        let current = service.store.load(&request.id).unwrap();
        assert_eq!(current.state, State::Pending, "evidence={changed_evidence}");
        assert_eq!(current.decision, None);
        assert_eq!(current.review.unwrap().assessment, None);
    }
}

/// Creates a request whose serialized reviewer input (the request, the user
/// messages and the instructions) is exactly `size` bytes.
fn sized_request(service: &Service, size: usize, id: &str) -> Request {
    let request = service.create(proposal(id)).unwrap();
    let input_size = |messages: &[String]| {
        let mut reviewing = service.store.load(&request.id).unwrap();
        reviewing.review.as_mut().unwrap().status = ReviewStatus::Reviewing;
        let instructions = vec!["Keep targets bounded.".to_string()];
        serde_json::to_vec(&(&reviewing, messages, &instructions))
            .unwrap()
            .len()
    };
    let small = vec!["x".to_string()];
    let padding = size - input_size(&small);
    let messages = vec!["x".repeat(1 + padding)];
    let (workspace, session) = (scope().workspace, scope().session_id);
    service
        .set_review_context(&workspace, &session, context(messages.clone()))
        .unwrap();
    assert_eq!(input_size(&messages), size);
    service.store.load(&request.id).unwrap()
}

#[tokio::test]
async fn reviewer_input_up_to_sixty_four_kibibytes_is_reviewed_and_larger_input_is_not() {
    assert_eq!(reviewer::MAX_INPUT_BYTES, 65536);
    for (size, reviewed) in [
        (reviewer::MAX_INPUT_BYTES, true),
        (reviewer::MAX_INPUT_BYTES + 1, false),
    ] {
        let service = Service::in_memory().unwrap();
        let provider = Held::new(ALLOW_REASON, 1);
        ready(&service, provider.clone());
        let request = sized_request(&service, size, &format!("sized-{size}"));
        let current = service
            .wait_actionable(&request.id, &request.scope, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(provider.calls.load(Ordering::SeqCst), usize::from(reviewed));
        if reviewed {
            assert_eq!(current.state, State::Approved, "{size}");
        } else {
            assert!(current.is_human_pending(), "{size}");
            assert_eq!(current.review.unwrap().assessment, None);
        }
    }
}

#[tokio::test]
async fn an_assessment_reason_must_be_non_blank_and_at_most_2048_bytes() {
    for (reason, accepted) in [
        ("r".repeat(2048), true),
        ("r".repeat(2049), false),
        (" \n\t".to_string(), false),
    ] {
        let service = Service::in_memory().unwrap();
        let provider = Held::new(&reason, 1);
        ready(&service, provider.clone());
        let request = service.create(proposal("reason-limit")).unwrap();
        let current = service
            .wait_actionable(&request.id, &request.scope, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        let review = current.review.as_ref().unwrap();
        if accepted {
            assert_eq!(current.state, State::Approved);
            assert_eq!(review.assessment.as_ref().unwrap().reason, reason);
        } else {
            assert!(current.is_human_pending(), "reason length {}", reason.len());
            assert_eq!(review.status, ReviewStatus::HumanRequired);
            assert_eq!(review.assessment, None);
        }
    }
}

#[tokio::test]
async fn scheduled_reviews_decide_queued_requests_without_a_waiter() {
    let service = Arc::new(Service::in_memory().unwrap());
    let provider = Held::new(ALLOW_REASON, 1);
    ready(&service, provider.clone());
    let request = service.create(proposal("scheduled")).unwrap();
    assert_eq!(
        request.review.as_ref().unwrap().status,
        ReviewStatus::Queued
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while service.store.load(&request.id).unwrap().state == State::Pending {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no scheduled review"
        );
        service.schedule_reviews();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let approved = service.store.load(&request.id).unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(approved.decision.unwrap().transport, "auto-review");
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

/// A request under review whose reviewer is unregistered goes to a person
/// when it is routed, although its review basis is unchanged.
#[tokio::test]
async fn routing_a_request_under_review_after_its_reviewer_left_makes_it_human() {
    let service = Arc::new(Service::in_memory().unwrap());
    let provider = Held::new(ALLOW_REASON, 0);
    ready(&service, provider.clone());
    let request = service.create(proposal("reviewer-left")).unwrap();
    let (reviewer, input, held) = (service.clone(), request.clone(), provider.clone());
    let task = tokio::spawn(async move {
        review_until(&reviewer, &input, || held.calls.load(Ordering::SeqCst) > 0).await
    });
    tokio::time::timeout(Duration::from_secs(5), provider.entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let reviewing = service.store.load(&request.id).unwrap();
    assert_eq!(
        reviewing.review.as_ref().unwrap().status,
        ReviewStatus::Reviewing
    );
    let registered: Arc<dyn ReviewProvider> = provider.clone();
    service
        .unregister_reviewer(&scope().workspace, &scope().session_id, &registered)
        .unwrap();
    let routed = service.route_request(&request.id, &request.scope).unwrap();
    assert!(routed.is_human_pending());
    assert_eq!(routed.revision, reviewing.revision);
    let mut expected = reviewing.clone();
    expected.review.as_mut().unwrap().status = ReviewStatus::HumanRequired;
    assert_eq!(routed, expected);
    provider.release.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    // The finished review had no live context left and changed nothing.
    assert_eq!(service.store.load(&request.id).unwrap(), expected);
}
