use super::*;
use crate::approval::{Actor, Proposal, Service};
use otto_core::approval::ApprovalMode;
use std::sync::Arc;

fn fixture_proposal() -> Proposal {
    Proposal {
        kind: Kind::Authorization,
        authority: Authority::Boundary,
        scope: Scope {
            workspace: "/backup".into(),
            session_id: "root".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        subject: Subject {
            source: "sandbox".into(),
            id: "operation".into(),
            version: "1".into(),
            tool_call_id: "call".into(),
            details: "exact command".into(),
        },
        title: "Review fixture".into(),
        reason: "scope".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    }
}
#[test]
fn expired_review_tokens_cannot_commit_or_release_a_replacement_lease() {
    let store = Arc::new(Store::in_memory().unwrap());
    let service = Service::from_store(store.clone()).unwrap();
    let scope = fixture_proposal().scope;
    service.set_mode(&scope, ApprovalMode::Manual).unwrap();
    let expected = service.create(fixture_proposal()).unwrap();
    let (pid, started) = otto_platform::process_identity::current_process();
    let old = ReviewLease {
        owner: "process:old-review".into(),
        pid,
        started: started.clone(),
        expires_at: chrono::Utc::now().timestamp() - 1,
    };
    let replacement = ReviewLease {
        owner: "process:new-review".into(),
        pid,
        started,
        expires_at: chrono::Utc::now().timestamp() + 30,
    };
    assert!(store.take_review_lease(&expected, &old).unwrap());
    assert!(store.take_review_lease(&expected, &replacement).unwrap());
    store
        .release_review_lease(&expected.id, &old.owner)
        .unwrap();
    let actual: String = store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT owner FROM approval_review_leases WHERE approval_id=?1",
            [expected.id.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(actual, replacement.owner);
    service.set_mode(&scope, ApprovalMode::Yolo).unwrap();
    let current = store.load(&expected.id).unwrap();
    // Even an otherwise unchanged reviewer result cannot use an old token.
    assert!(matches!(
        store.commit_review(&current, &current, &old.owner),
        Err(Error::Conflict)
    ));
    store
        .release_review_lease(&expected.id, &replacement.owner)
        .unwrap();
}
#[test]
fn stale_snapshot_or_auto_mode_never_publishes_a_partial_decision() {
    let store = Arc::new(Store::in_memory().unwrap());
    let service = Service::from_store(store.clone()).unwrap();
    let scope = Scope {
        workspace: "/w".into(),
        session_id: "s".into(),
        task_id: String::new(),
        run_id: String::new(),
    };
    service.set_mode(&scope, ApprovalMode::Manual).unwrap();
    let pending = service
        .create(Proposal {
            kind: Kind::Authorization,
            authority: Authority::Bounded,
            scope: scope.clone(),
            subject: Subject {
                tool_call_id: String::new(),
                source: "plugin".into(),
                id: "plugin".into(),
                version: "1".into(),
                details: "review".into(),
            },
            title: "Review".into(),
            reason: "scope".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .unwrap();
    let mut next = pending.clone();
    next.state = State::Approved;
    assert!(matches!(
        store.commit(&pending, &next, ClaimChange::None, true),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load(&pending.id).unwrap(), pending);
    assert_eq!(store.events("/w", Some("s"), 0).unwrap().len(), 1);
    service
        .decide(&pending.id, &scope, 1, false, "", &Actor::local("test"))
        .unwrap();
    assert!(matches!(
        store.commit(&pending, &next, ClaimChange::None, false),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load(&pending.id).unwrap().state, State::Rejected);
    assert_eq!(store.events("/w", Some("s"), 0).unwrap().len(), 2);
}

#[test]
fn the_commit_fence_rechecks_the_persisted_mode_for_yolo_and_manual() {
    let store = Arc::new(Store::in_memory().unwrap());
    let service = Service::from_store(store.clone()).unwrap();
    let scope = Scope {
        workspace: "/w".into(),
        session_id: "s".into(),
        task_id: String::new(),
        run_id: String::new(),
    };
    // A consent request: the class AUTO may never decide.
    let review = Proposal {
        kind: Kind::Confirmation,
        authority: Authority::Consent,
        scope: scope.clone(),
        subject: Subject {
            tool_call_id: String::new(),
            source: "conversation".into(),
            id: "plan".into(),
            version: "1".into(),
            details: "review".into(),
        },
        title: "Review".into(),
        reason: "scope".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    };
    service.set_mode(&scope, ApprovalMode::Manual).unwrap();
    let pending = service.create(review).unwrap();
    assert_eq!(pending.state, State::Pending);
    let mut next = pending.clone();
    next.state = State::Approved;
    // MANUAL refuses it even though the service could compute the
    // decision, so the fence reads the persisted mode, not the caller.
    assert!(matches!(
        store.commit(&pending, &next, ClaimChange::None, true),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load(&pending.id).unwrap(), pending);
    // The same commit lands once the store itself is in YOLO. The store
    // port is used so the pending request is not swept by `set_mode`:
    // the fence, not the sweep, is what publishes this decision.
    store.set_mode(&scope, ApprovalMode::Yolo).unwrap();
    next.review.as_mut().unwrap().settings_revision =
        store.settings(&scope).unwrap().unwrap().revision;
    next.review.as_mut().unwrap().status = ReviewStatus::Completed;
    next.review.as_mut().unwrap().policy_digest = crate::approval::digest(
        &serde_json::to_string(&otto_core::config::ApprovalConfig::default()).unwrap(),
    );
    next.decision = Some(Decision {
        option_id: "approve".into(),
        feedback: "Explicit bypass preset.".into(),
        actor: "approval-policy".into(),
        transport: "yolo-mode".into(),
        decided_at: chrono::Utc::now().timestamp(),
    });
    let approved = store
        .commit(&pending, &next, ClaimChange::None, true)
        .unwrap();
    assert_eq!(approved.state, State::Approved);
}

#[test]
fn auto_mode_never_publishes_a_decision_for_a_request_it_cannot_decide() {
    let store = Arc::new(Store::in_memory().unwrap());
    let service = Service::from_store(store.clone()).unwrap();
    let scope = Scope {
        workspace: "/w".into(),
        session_id: "s".into(),
        task_id: String::new(),
        run_id: String::new(),
    };
    // AUTO is the default for a new session, so this fence is the only
    // thing standing between a plan review and an automatic decision.
    assert_eq!(service.mode(&scope).unwrap(), ApprovalMode::Auto);
    let pending = service
        .create(Proposal {
            kind: Kind::Confirmation,
            authority: Authority::Consent,
            scope: scope.clone(),
            subject: Subject {
                tool_call_id: String::new(),
                source: "conversation".into(),
                id: "plan".into(),
                version: "1".into(),
                details: "review".into(),
            },
            title: "Review".into(),
            reason: "scope".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .unwrap();
    assert_eq!(pending.state, State::Pending);
    let mut next = pending.clone();
    next.state = State::Approved;
    assert!(matches!(
        store.commit(&pending, &next, ClaimChange::None, true),
        Err(Error::Conflict)
    ));
    assert_eq!(store.load(&pending.id).unwrap(), pending);
    assert_eq!(store.events("/w", Some("s"), 0).unwrap().len(), 1);
}

#[test]
fn a_stored_managed_policy_row_with_fields_the_config_no_longer_has_still_reads() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("approvals.db")).unwrap();
    let connection = store.connection.lock().unwrap();
    // The row shape written while the row was a serialized ApprovalConfig.
    connection
        .execute(
            "INSERT INTO approval_managed_policy VALUES (?1,?2)",
            params![
                "/w",
                r#"{"policy":"never","reviewer":null,"reviewer_model":null,"reviewer_profile":null,"rules":[]}"#
            ],
        )
        .unwrap();
    let forced = read_managed(&connection, "/w").unwrap().unwrap();
    assert_eq!(forced.policy, Some(ApprovalPolicy::Never));
    assert_eq!(forced.reviewer, None);
}

#[test]
fn a_written_managed_policy_row_holds_only_policy_and_reviewer() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("approvals.db")).unwrap();
    let forced = otto_core::config::ApprovalConfig {
        policy: Some(ApprovalPolicy::Never),
        reviewer: Some(ApprovalReviewer::User),
        reviewer_model: Some("claude/review".into()),
        ..Default::default()
    };
    store.managed_policy("/w", &forced).unwrap();
    let body: String = store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT body FROM approval_managed_policy WHERE workspace=?1",
            ["/w"],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(body, r#"{"policy":"never","reviewer":"user"}"#);
}

#[test]
fn a_database_older_than_the_current_schema_version_is_rejected_unchanged() {
    for version in [1, 2, 3, 5] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.db");
        Store::open(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(&format!("PRAGMA user_version={version}"))
            .unwrap();
        drop(connection);
        let error = Store::open(&path).err().expect("the version is rejected");
        assert!(
            matches!(
                error,
                Error::Invalid("unsupported approval database version")
            ),
            "{version}: {error:?}"
        );
        let stored: i64 = Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", (), |row| row.get(0))
            .unwrap();
        assert_eq!(stored, version);
    }
}
