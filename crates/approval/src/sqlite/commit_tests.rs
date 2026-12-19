//! Commit fence tests: request identity, automatic decision bases, human
//! decision bases, reauthorization and the application recheck.

use super::store_tests::{decision, default_digest, request, review, scope, stored};
use super::*;

fn allow() -> ReviewAssessment {
    ReviewAssessment {
        risk: RiskLevel::Low,
        user_authorization: UserAuthorization::High,
        outcome: ReviewOutcome::Allow,
        reason: "fixture assessment".into(),
    }
}

/// Stores a pending request reviewed at `revision` and commits an automatic
/// `bounded-authority` approval of it.
fn decide_bounded(
    store: &Store,
    id: &str,
    revision: u64,
    change: impl FnOnce(&mut Request),
) -> Result<Request> {
    let mut pending = request(id);
    pending.review = Some(review(revision, "evidence", &default_digest()));
    change(&mut pending);
    let pending = stored(store, &pending);
    let mut next = pending.clone();
    next.state = State::Approved;
    next.decision = Some(decision("bounded-authority"));
    next.review.as_mut().unwrap().status = ReviewStatus::Completed;
    store.commit(&pending, &next, ClaimChange::None, true)
}

#[test]
fn a_bounded_authority_decision_needs_a_bounded_transient_authorization() {
    let store = Store::in_memory().unwrap();
    assert_eq!(
        decide_bounded(&store, "ok", 1, |_| {}).unwrap().state,
        State::Approved
    );
    type Change = fn(&mut Request);
    let refused: [(&str, Change); 3] = [
        ("confirmation", |r| r.kind = Kind::Confirmation),
        ("boundary", |r| r.authority = Authority::Boundary),
        ("persistent", |r| r.persistent = true),
    ];
    for (id, change) in refused {
        assert!(
            matches!(decide_bounded(&store, id, 1, change), Err(Error::Conflict)),
            "{id}"
        );
        assert_eq!(store.load(id).unwrap().state, State::Pending, "{id}");
    }
}

#[test]
fn a_bounded_authority_decision_needs_an_automatic_policy() {
    let store = Store::in_memory().unwrap();
    // MANUAL: on-request policy with the user as reviewer.
    store.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    assert!(matches!(
        decide_bounded(&store, "manual", 2, |_| {}),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load("manual").unwrap().state, State::Pending);
    // The never policy decides automatically even with the user as reviewer.
    let never = ApprovalSettings {
        policy: ApprovalPolicy::Never,
        reviewer: ApprovalReviewer::User,
        revision: 3,
    };
    store.set_settings(&scope(), 2, never).unwrap();
    assert_eq!(
        decide_bounded(&store, "never", 3, |_| {}).unwrap().state,
        State::Approved
    );
}

#[test]
fn an_approval_rule_decision_needs_a_stored_policy_epoch() {
    let store = Store::in_memory().unwrap();
    let rule = |store: &Store, id: &str, policy: &str| {
        let mut pending = request(id);
        pending.review = Some(review(1, "evidence", policy));
        let pending = stored(store, &pending);
        let mut next = pending.clone();
        next.state = State::Approved;
        next.decision = Some(decision("approval-rule"));
        next.review.as_mut().unwrap().status = ReviewStatus::Completed;
        store.commit(&pending, &next, ClaimChange::None, true)
    };
    // Without a policy epoch row the default digest matches, but no rule
    // was evaluated against a stored policy.
    assert!(matches!(
        rule(&store, "unset", &default_digest()),
        Err(Error::Conflict)
    ));
    store
        .policy_config(
            "/w",
            ApprovalSettings::from_mode(ApprovalMode::Auto),
            "policy-1",
        )
        .unwrap();
    assert_eq!(
        rule(&store, "set", "policy-1").unwrap().state,
        State::Approved
    );
}

#[test]
fn the_never_policy_only_publishes_rejections() {
    let store = Store::in_memory().unwrap();
    let never = ApprovalSettings {
        policy: ApprovalPolicy::Never,
        reviewer: ApprovalReviewer::AutoReview,
        revision: 2,
    };
    store.set_settings(&scope(), 1, never).unwrap();
    for (id, state) in [("approve", State::Approved), ("reject", State::Rejected)] {
        let mut pending = request(id);
        pending.review = Some(review(2, "evidence", &default_digest()));
        let pending = stored(&store, &pending);
        let mut next = pending.clone();
        next.state = state;
        next.decision = Some(decision("never-policy"));
        next.review.as_mut().unwrap().status = ReviewStatus::Completed;
        let result = store.commit(&pending, &next, ClaimChange::None, true);
        if state == State::Approved {
            assert!(matches!(result, Err(Error::Conflict)));
            assert_eq!(store.load(id).unwrap().state, State::Pending);
        } else {
            assert_eq!(result.unwrap().state, State::Rejected);
        }
    }
}

#[test]
fn an_auto_review_decision_is_published_only_by_the_lease_owner() {
    let store = Store::in_memory().unwrap();
    store
        .review_context(&scope(), "evidence", "policy-1")
        .unwrap();
    let mut pending = request("auto");
    pending.review = Some(review(1, "evidence", "policy-1"));
    let pending = stored(&store, &pending);
    let mut next = pending.clone();
    next.state = State::Approved;
    next.decision = Some(decision("auto-review"));
    let metadata = next.review.as_mut().unwrap();
    metadata.status = ReviewStatus::Completed;
    metadata.assessment = Some(allow());
    // An automatic commit without a review owner is refused.
    assert!(matches!(
        store.commit(&pending, &next, ClaimChange::None, true),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load("auto").unwrap(), pending);
    let (pid, started) = otto_process::process_identity::current_process();
    let lease = ReviewLease {
        owner: "process:review".into(),
        pid,
        started,
        expires_at: chrono::Utc::now().timestamp() + 30,
    };
    assert!(store.take_review_lease(&pending, &lease).unwrap());
    assert_eq!(
        store
            .commit_review(&pending, &next, &lease.owner)
            .unwrap()
            .state,
        State::Approved
    );
}

#[test]
fn an_automatic_decision_is_refused_when_the_reviewer_is_the_user() {
    let store = Store::in_memory().unwrap();
    store.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let mut pending = request("manual");
    pending.review = Some(review(2, "evidence", &default_digest()));
    let pending = stored(&store, &pending);
    let mut next = pending.clone();
    next.state = State::Approved;
    next.decision = Some(decision("auto-review"));
    next.review.as_mut().unwrap().status = ReviewStatus::Completed;
    assert!(matches!(
        store.commit(&pending, &next, ClaimChange::None, true),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load("manual").unwrap(), pending);
}

fn decide_by_user(store: &Store, pending: &Request, state: State) -> Result<Request> {
    let mut next = pending.clone();
    next.state = state;
    next.decision = Some(decision("local"));
    store.commit(pending, &next, ClaimChange::None, false)
}

#[test]
fn a_user_decision_without_a_session_context_needs_the_missing_evidence_marker() {
    let store = Store::in_memory().unwrap();
    let mut reviewed = request("reviewed");
    reviewed.review = Some(review(1, "evidence", &default_digest()));
    let reviewed = stored(&store, &reviewed);
    assert!(matches!(
        decide_by_user(&store, &reviewed, State::Approved),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load("reviewed").unwrap(), reviewed);
    let mut missing = request("missing");
    missing.review = Some(review(1, "missing", &default_digest()));
    let missing = stored(&store, &missing);
    assert_eq!(
        decide_by_user(&store, &missing, State::Approved)
            .unwrap()
            .state,
        State::Approved
    );
}

#[test]
fn under_the_never_policy_a_user_may_reject_but_not_approve() {
    let store = Store::in_memory().unwrap();
    let never = ApprovalSettings {
        policy: ApprovalPolicy::Never,
        reviewer: ApprovalReviewer::User,
        revision: 2,
    };
    store.set_settings(&scope(), 1, never).unwrap();
    let approve = stored(&store, &request("approve"));
    assert!(matches!(
        decide_by_user(&store, &approve, State::Approved),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load("approve").unwrap(), approve);
    let reject = stored(&store, &request("reject"));
    assert_eq!(
        decide_by_user(&store, &reject, State::Rejected)
            .unwrap()
            .state,
        State::Rejected
    );
}

#[test]
fn a_commit_cannot_change_the_request_scope_subject_or_id() {
    let store = Store::in_memory().unwrap();
    let pending = stored(&store, &request("fixed"));
    let changes: [fn(&mut Request); 3] = [
        |r| r.scope.session_id = "other".into(),
        |r| r.subject.details = "another command".into(),
        |r| r.id = "renamed".into(),
    ];
    for change in changes {
        let mut next = pending.clone();
        next.state = State::Rejected;
        next.decision = Some(decision("local"));
        change(&mut next);
        assert!(matches!(
            store.commit(&pending, &next, ClaimChange::None, false),
            Err(Error::Conflict)
        ));
        assert_eq!(store.load("fixed").unwrap(), pending);
    }
}

fn completed(revision: u64, evidence: &str, policy: &str) -> ReviewMetadata {
    ReviewMetadata {
        status: ReviewStatus::Completed,
        assessment: Some(allow()),
        ..review(revision, evidence, policy)
    }
}

#[test]
fn only_an_unstarted_automatic_approval_may_take_a_new_revision_when_reopened() {
    let store = Store::in_memory().unwrap();
    // A rejected auto-review request is not a reauthorization: a new
    // revision is refused.
    let mut rejected = request("rejected");
    rejected.state = State::Rejected;
    rejected.decision = Some(decision("auto-review"));
    rejected.review = Some(completed(1, "evidence", "policy-1"));
    let rejected = stored(&store, &rejected);
    let mut next = rejected.clone();
    next.revision = 2;
    assert!(matches!(
        store.commit(&rejected, &next, ClaimChange::None, false),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load("rejected").unwrap(), rejected);

    // An approved auto-review request whose basis no longer holds (no review
    // context row) is reopened for the user at the next revision.
    let mut approved = request("approved");
    approved.state = State::Approved;
    approved.decision = Some(decision("auto-review"));
    approved.review = Some(completed(1, "evidence", "policy-1"));
    let approved = stored(&store, &approved);
    let mut reopened = approved.clone();
    reopened.revision = 2;
    reopened.state = State::Pending;
    reopened.decision = None;
    let metadata = reopened.review.as_mut().unwrap();
    metadata.status = ReviewStatus::HumanRequired;
    let reopened = store
        .commit(&approved, &reopened, ClaimChange::None, false)
        .unwrap();
    assert_eq!(store.load("approved").unwrap(), reopened);
}

#[test]
fn starting_an_automatic_approval_rechecks_its_authorization() {
    let store = Store::in_memory().unwrap();
    store
        .review_context(&scope(), "evidence", "policy-1")
        .unwrap();
    let approve = |store: &Store, id: &str| {
        let mut approved = request(id);
        approved.state = State::Approved;
        approved.decision = Some(decision("auto-review"));
        approved.review = Some(completed(1, "evidence", "policy-1"));
        stored(store, &approved)
    };
    let start = |store: &Store, approved: &Request| {
        let mut applying = approved.clone();
        applying.application = ApplicationState::Applying;
        store.commit(approved, &applying, ClaimChange::None, false)
    };
    let current = approve(&store, "current");
    assert_eq!(
        start(&store, &current).unwrap().application,
        ApplicationState::Applying
    );
    let stale = approve(&store, "stale");
    store.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    assert!(matches!(start(&store, &stale), Err(Error::Conflict)));
    assert_eq!(store.load("stale").unwrap(), stale);
}
