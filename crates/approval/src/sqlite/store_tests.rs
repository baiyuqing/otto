//! Store settings, managed policy, review lease and claim tests, and the
//! request fixtures shared with `commit_tests`.

use super::*;

pub(super) fn scope() -> Scope {
    Scope {
        workspace: "/w".into(),
        session_id: "s".into(),
        task_id: String::new(),
        run_id: String::new(),
    }
}

pub(super) fn root() -> Scope {
    Scope {
        session_id: String::new(),
        ..scope()
    }
}

/// A pending bounded authorization without review metadata.
pub(super) fn request(id: &str) -> Request {
    Request {
        options: vec![],
        schema_version: 1,
        id: id.into(),
        revision: 1,
        kind: Kind::Authorization,
        authority: Authority::Bounded,
        scope: scope(),
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: String::new(),
            source: "sandbox".into(),
            id: format!("operation-{id}"),
            version: "1".into(),
            details: "exact command".into(),
        },
        title: "Review fixture".into(),
        reason: "scope".into(),
        persistent: false,
        blocking: true,
        created_at: chrono::Utc::now().timestamp() - 100,
        expires_at: None,
        state: State::Pending,
        decision: None,
        application: ApplicationState::NotStarted,
        application_error: String::new(),
        review: None,
    }
}

pub(super) fn review(revision: u64, evidence: &str, policy: &str) -> ReviewMetadata {
    ReviewMetadata {
        status: ReviewStatus::Queued,
        assessment: None,
        settings_revision: revision,
        evidence_digest: evidence.into(),
        policy_digest: policy.into(),
    }
}

pub(super) fn decision(transport: &str) -> Decision {
    Decision {
        option_id: "approve".into(),
        feedback: String::new(),
        actor: "fixture".into(),
        transport: transport.into(),
        decided_at: chrono::Utc::now().timestamp(),
    }
}

/// The policy digest the store assumes when no policy epoch row exists.
pub(super) fn default_digest() -> String {
    crate::digest(&serde_json::to_string(&otto_config::ApprovalConfig::default()).unwrap())
}

/// Persists `request` as the current body of its id.
pub(super) fn stored(store: &Store, request: &Request) -> Request {
    let (stored, created) = store
        .create(&format!("key:{}", request.id), request)
        .unwrap();
    assert!(created);
    stored
}

fn settings(policy: ApprovalPolicy, reviewer: ApprovalReviewer, revision: u64) -> ApprovalSettings {
    ApprovalSettings {
        policy,
        reviewer,
        revision,
    }
}

#[test]
fn mode_is_absent_until_set_and_then_reads_the_stored_mode() {
    let store = Store::in_memory().unwrap();
    assert_eq!(store.mode(&scope()).unwrap(), None);
    store.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    assert_eq!(store.mode(&scope()).unwrap(), Some(ApprovalMode::Manual));
    store.set_mode(&scope(), ApprovalMode::Yolo).unwrap();
    assert_eq!(store.mode(&scope()).unwrap(), Some(ApprovalMode::Yolo));
}

#[test]
fn set_mode_writes_the_next_revision_after_the_current_one() {
    let store = Store::in_memory().unwrap();
    // No row reads as the default settings, revision 1.
    store.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    assert_eq!(
        store.settings(&scope()).unwrap(),
        Some(settings(
            ApprovalPolicy::OnRequest,
            ApprovalReviewer::User,
            2
        ))
    );
    store.set_mode(&scope(), ApprovalMode::Yolo).unwrap();
    assert_eq!(
        store.settings(&scope()).unwrap(),
        Some(settings(
            ApprovalPolicy::OnRequest,
            ApprovalReviewer::Bypass,
            3
        ))
    );
}

#[test]
fn set_settings_requires_both_the_current_and_the_next_revision() {
    let store = Store::in_memory().unwrap();
    let never = |revision| settings(ApprovalPolicy::Never, ApprovalReviewer::User, revision);
    // A stale expected revision with a next revision one above it.
    assert!(matches!(
        store.set_settings(&scope(), 5, never(6)),
        Err(Error::Conflict)
    ));
    // The current revision with a next revision that skips one.
    assert!(matches!(
        store.set_settings(&scope(), 1, never(3)),
        Err(Error::Conflict)
    ));
    assert_eq!(store.settings(&scope()).unwrap(), None);
    assert_eq!(store.set_settings(&scope(), 1, never(2)).unwrap(), never(2));
    assert_eq!(store.settings(&scope()).unwrap(), Some(never(2)));
}

#[test]
fn policy_config_keeps_the_revision_for_the_same_digest_and_bumps_it_for_a_new_one() {
    let store = Store::in_memory().unwrap();
    let defaults = ApprovalSettings::from_mode(ApprovalMode::Manual);
    let expected = |revision| settings(ApprovalPolicy::OnRequest, ApprovalReviewer::User, revision);
    store.policy_config("/w", defaults, "digest-1").unwrap();
    assert_eq!(store.settings(&root()).unwrap(), Some(expected(1)));
    store.policy_config("/w", defaults, "digest-1").unwrap();
    assert_eq!(store.settings(&root()).unwrap(), Some(expected(1)));
    store.policy_config("/w", defaults, "digest-2").unwrap();
    assert_eq!(store.settings(&root()).unwrap(), Some(expected(2)));
}

#[test]
fn managed_policy_writes_the_workspace_root_settings_when_none_exist() {
    let store = Store::in_memory().unwrap();
    let forced = otto_config::ApprovalConfig {
        policy: Some(ApprovalPolicy::Never),
        ..Default::default()
    };
    store.managed_policy("/w", &forced).unwrap();
    assert_eq!(
        store.settings(&root()).unwrap(),
        Some(settings(
            ApprovalPolicy::Never,
            ApprovalReviewer::AutoReview,
            1
        ))
    );
}

#[test]
fn managed_policy_bumps_the_revision_of_a_session_whose_policy_alone_changes() {
    let store = Store::in_memory().unwrap();
    store.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let forced = otto_config::ApprovalConfig {
        policy: Some(ApprovalPolicy::Never),
        ..Default::default()
    };
    store.managed_policy("/w", &forced).unwrap();
    let changed = settings(ApprovalPolicy::Never, ApprovalReviewer::User, 3);
    assert_eq!(store.settings(&scope()).unwrap(), Some(changed));
    // The same managed policy again changes nothing.
    store.managed_policy("/w", &forced).unwrap();
    assert_eq!(store.settings(&scope()).unwrap(), Some(changed));
}

#[test]
fn settings_that_differ_from_a_managed_policy_in_one_field_are_refused() {
    let store = Store::in_memory().unwrap();
    let policy_only = otto_config::ApprovalConfig {
        policy: Some(ApprovalPolicy::Never),
        ..Default::default()
    };
    store.managed_policy("/w", &policy_only).unwrap();
    assert!(matches!(
        store.set_mode(&scope(), ApprovalMode::Manual),
        Err(Error::Invalid(
            "approval settings conflict with managed policy"
        ))
    ));
    // The session still reads the workspace root settings the managed
    // policy wrote.
    assert_eq!(
        store.settings(&scope()).unwrap(),
        Some(settings(
            ApprovalPolicy::Never,
            ApprovalReviewer::AutoReview,
            1
        ))
    );

    let store = Store::in_memory().unwrap();
    let reviewer_only = otto_config::ApprovalConfig {
        reviewer: Some(ApprovalReviewer::User),
        ..Default::default()
    };
    store.managed_policy("/x", &reviewer_only).unwrap();
    let other = Scope {
        workspace: "/x".into(),
        ..scope()
    };
    assert!(matches!(
        store.set_mode(&other, ApprovalMode::Auto),
        Err(Error::Invalid(
            "approval settings conflict with managed policy"
        ))
    ));
    store.set_mode(&other, ApprovalMode::Manual).unwrap();
    assert_eq!(store.mode(&other).unwrap(), Some(ApprovalMode::Manual));
}

fn lease(owner: &str, expires_at: i64) -> ReviewLease {
    let (pid, started) = otto_process::process_identity::current_process();
    ReviewLease {
        owner: owner.into(),
        pid,
        started,
        expires_at,
    }
}

fn lease_owner(store: &Store, id: &str) -> Option<String> {
    store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT owner FROM approval_review_leases WHERE approval_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
}

#[test]
fn a_review_lease_is_refused_for_a_decided_or_expired_request() {
    let store = Store::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let mut rejected = request("rejected");
    rejected.state = State::Rejected;
    rejected.decision = Some(decision("local"));
    let rejected = stored(&store, &rejected);
    assert!(
        !store
            .take_review_lease(&rejected, &lease("process:a", now + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "rejected"), None);

    let mut expired = request("expired");
    expired.expires_at = Some(now - 10);
    let expired = stored(&store, &expired);
    assert!(
        !store
            .take_review_lease(&expired, &lease("process:a", now + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "expired"), None);

    let mut open = request("open");
    open.expires_at = Some(now + 600);
    let open = stored(&store, &open);
    assert!(
        store
            .take_review_lease(&open, &lease("process:a", now + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "open").as_deref(), Some("process:a"));
}

#[test]
fn a_live_review_lease_blocks_another_owner_until_it_is_released() {
    let store = Store::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let pending = stored(&store, &request("live"));
    assert!(
        store
            .take_review_lease(&pending, &lease("process:a", now + 30))
            .unwrap()
    );
    assert!(
        !store
            .take_review_lease(&pending, &lease("process:b", now + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "live").as_deref(), Some("process:a"));
    // Releasing with another owner leaves the lease in place.
    store.release_review_lease("live", "process:b").unwrap();
    assert_eq!(lease_owner(&store, "live").as_deref(), Some("process:a"));
    store.release_review_lease("live", "process:a").unwrap();
    assert_eq!(lease_owner(&store, "live"), None);
    assert!(
        store
            .take_review_lease(&pending, &lease("process:b", now + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "live").as_deref(), Some("process:b"));
}

#[test]
fn a_review_lease_of_an_exited_process_or_at_its_expiry_is_replaced() {
    let store = Store::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let pending = stored(&store, &request("dead"));
    // The current pid with another start time is a process that has exited.
    let exited = ReviewLease {
        started: "2000-01-01T00:00:00Z".into(),
        ..lease("process:exited", now + 600)
    };
    assert_eq!(
        otto_process::process_identity::process_matches(exited.pid, &exited.started),
        Some(false)
    );
    assert!(store.take_review_lease(&pending, &exited).unwrap());
    assert!(
        store
            .take_review_lease(&pending, &lease("process:b", now + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "dead").as_deref(), Some("process:b"));

    let pending = stored(&store, &request("due"));
    let due = chrono::Utc::now().timestamp();
    assert!(
        store
            .take_review_lease(&pending, &lease("process:a", due))
            .unwrap()
    );
    // A lease whose expiry is the current second no longer holds.
    assert!(
        store
            .take_review_lease(&pending, &lease("process:b", due + 30))
            .unwrap()
    );
    assert_eq!(lease_owner(&store, "due").as_deref(), Some("process:b"));
}

#[test]
fn a_started_claim_reads_back_its_recovery_kind() {
    let store = Store::in_memory().unwrap();
    for (id, native) in [("native", true), ("domain", false)] {
        let pending = stored(&store, &request(id));
        let mut rejected = pending.clone();
        rejected.state = State::Rejected;
        rejected.decision = Some(decision("local"));
        let claim = Claim {
            owner: format!("process:{id}"),
            pid: 7,
            started: "2026-01-01T00:00:00Z".into(),
            native,
        };
        store
            .commit(
                &pending,
                &rejected,
                ClaimChange::Start(claim.clone()),
                false,
            )
            .unwrap();
        assert_eq!(store.claim(id).unwrap(), Some(claim));
    }
}

#[test]
fn a_commit_of_unknown_outcome_is_reported_as_such() {
    assert!(matches!(
        storage_error(otto_storage::Error::CommitUnknown),
        Error::CommitUnknown
    ));
    assert!(matches!(
        storage_error(otto_storage::Error::Constraint("fixture".into())),
        Error::Unavailable
    ));
}
