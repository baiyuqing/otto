//! Tests for reviewer registration, review context, policy and settings
//! changes, the pending refresh and authorization revalidation.

use super::*;
use otto_core::approval::ReviewStatus;
use std::time::Duration;

/// Runs `call` on its own thread and fails the test when it does not return
/// within five seconds, so a retry loop that never ends still fails.
fn bounded<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(call());
    });
    receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("the call returns within five seconds")
}

fn bounded_proposal(id: &str) -> Proposal {
    let mut proposed = proposal(id);
    proposed.authority = Authority::Bounded;
    proposed
}

fn rules(decision: RuleDecision) -> otto_config::ApprovalConfig {
    otto_config::ApprovalConfig {
        rules: vec![ApprovalRule {
            source: Some("sandbox".into()),
            tool: None,
            command_prefix: None,
            decision,
        }],
        ..Default::default()
    }
}

fn context(message: &str) -> ReviewContext {
    let mut context = ReviewContext {
        trusted_user_messages: vec![message.into()],
        instructions: vec!["Keep targets bounded.".into()],
        policy_digest: "instructions-v1".into(),
        ..Default::default()
    };
    context.refresh_digest();
    context
}

fn status(service: &Service, request: &Request) -> ReviewStatus {
    service
        .store
        .load(&request.id)
        .unwrap()
        .review
        .unwrap()
        .status
}

#[test]
fn revalidation_rejects_a_request_whose_scope_or_subject_differs_from_the_stored_one() {
    let service = Service::in_memory().unwrap();
    let approved = service.create(bounded_proposal("fenced")).unwrap();
    assert_eq!(approved.state, State::Approved);
    let mut subject = approved.clone();
    subject.subject.id = "another-subject".into();
    assert!(matches!(
        service.revalidate_authorization(&subject),
        Err(Error::Conflict)
    ));
    let mut scope = approved.clone();
    scope.scope.run_id = "another-run".into();
    assert!(matches!(
        service.revalidate_authorization(&scope),
        Err(Error::Conflict)
    ));
    assert_eq!(
        service.revalidate_authorization(&approved).unwrap(),
        approved
    );
}

#[test]
fn revalidation_expires_an_unstarted_approval_whose_expiry_has_passed() {
    let service = Service::in_memory().unwrap();
    let mut proposed = bounded_proposal("expiring");
    proposed.expires_at = Some(chrono::Utc::now().timestamp() + 3600);
    let approved = service.create(proposed).unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(
        service.revalidate_authorization(&approved).unwrap(),
        approved
    );
    // Age the stored row so that its expiry lies in the past.
    let now = chrono::Utc::now().timestamp();
    let mut aged = approved.clone();
    aged.created_at = now - 100;
    aged.expires_at = Some(now - 50);
    let aged = service
        .store
        .commit(&approved, &aged, repository::ClaimChange::None, false)
        .unwrap();
    let expired = service.revalidate_authorization(&aged).unwrap();
    assert_eq!(expired.state, State::Expired);
    assert_eq!(expired.application, ApplicationState::NotStarted);
    assert_eq!(expired.decision, aged.decision);
    assert_eq!(service.store.load(&aged.id).unwrap(), expired);
}

#[test]
fn revalidation_rejects_an_unstarted_grant_under_never_policy_or_a_deny_rule() {
    let never = Service::in_memory().unwrap();
    let approved = never.create(bounded_proposal("never")).unwrap();
    assert_eq!(approved.state, State::Approved);
    let settings = never.settings(&scope()).unwrap();
    never
        .set_settings(
            &scope(),
            settings.revision,
            ApprovalPolicy::Never,
            ApprovalReviewer::AutoReview,
        )
        .unwrap();
    let denied = Service::in_memory().unwrap();
    let granted = denied.create(bounded_proposal("deny-rule")).unwrap();
    assert_eq!(granted.state, State::Approved);
    denied
        .set_policy_config(&scope().workspace, rules(RuleDecision::Deny))
        .unwrap();
    for (service, original, transport) in [
        (&never, &approved, "never-policy"),
        (&denied, &granted, "approval-rule"),
    ] {
        let current = service.revalidate_authorization(original).unwrap();
        assert_eq!(current.state, State::Rejected, "{transport}");
        assert_eq!(current.revision, original.revision + 1);
        let decision = current.decision.as_ref().unwrap();
        assert_eq!(decision.option_id, "reject");
        assert_eq!(decision.actor, "approval-policy");
        assert_eq!(decision.transport, transport);
        assert_eq!(
            decision.feedback,
            "Current approval policy forbids the unstarted operation."
        );
        let review = current.review.as_ref().unwrap();
        assert_eq!(review.status, ReviewStatus::Completed);
        assert_eq!(
            review.assessment.as_ref().unwrap().outcome,
            ReviewOutcome::Deny
        );
    }
}

#[test]
fn revalidation_returns_rule_rejections_and_human_approvals_unchanged() {
    let service = Arc::new(Service::in_memory().unwrap());
    service
        .set_policy_config(&scope().workspace, rules(RuleDecision::Deny))
        .unwrap();
    let rejected = service.create(proposal("rule-rejected")).unwrap();
    assert_eq!(rejected.state, State::Rejected);
    assert_eq!(
        rejected.decision.as_ref().unwrap().transport,
        "approval-rule"
    );
    // The policy changes after the rejection; a rejection is never reopened.
    service
        .set_policy_config(&scope().workspace, Default::default())
        .unwrap();
    let (current, input) = (service.clone(), rejected.clone());
    assert_eq!(
        bounded(move || current.revalidate_authorization(&input)).unwrap(),
        rejected
    );

    let manual = Arc::new(Service::in_memory().unwrap());
    manual.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let pending = manual.create(proposal("human-approved")).unwrap();
    assert!(pending.is_human_pending());
    let approved = manual
        .decide(
            &pending.id,
            &pending.scope,
            pending.revision,
            true,
            "",
            &Actor::local("fixture-cli"),
        )
        .unwrap();
    assert_eq!(approved.state, State::Approved);
    let (current, input) = (manual.clone(), approved.clone());
    assert_eq!(
        bounded(move || current.revalidate_authorization(&input)).unwrap(),
        approved
    );
}

#[test]
fn revalidation_returns_a_grant_whose_application_started_unchanged() {
    let service = Arc::new(Service::in_memory().unwrap());
    let approved = service.create(bounded_proposal("started-grant")).unwrap();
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
    // The policy changes after the application started; a started operation
    // is never reopened for a new authorization.
    service
        .set_policy_config(&scope().workspace, rules(RuleDecision::Ask))
        .unwrap();
    let (current, input) = (service.clone(), applying.clone());
    assert_eq!(
        bounded(move || current.revalidate_authorization(&input)).unwrap(),
        applying
    );
}

#[test]
fn reviewer_registration_and_review_context_require_a_root_session_and_digests() {
    let service = Service::in_memory().unwrap();
    for (workspace, session) in [("", "root"), ("/native-review", "")] {
        assert!(matches!(
            service.register_reviewer(workspace, session, Arc::new(Unavailable)),
            Err(Error::Invalid("reviewer requires a root session"))
        ));
        assert!(matches!(
            service.set_review_context(workspace, session, context("Run the fixture.")),
            Err(Error::Invalid("review context requires a root session"))
        ));
    }
    for (evidence, policy) in [("", "policy"), ("evidence", "")] {
        let incomplete = ReviewContext {
            trusted_user_messages: vec!["Run the fixture.".into()],
            evidence_digest: evidence.into(),
            policy_digest: policy.into(),
            ..Default::default()
        };
        assert!(matches!(
            service.set_review_context(&scope().workspace, &scope().session_id, incomplete),
            Err(Error::Invalid("review context requires digests"))
        ));
    }
    let state = service.review_state.read().unwrap();
    assert!(state.providers.is_empty());
    assert!(state.contexts.is_empty());
}

#[test]
fn registering_a_reviewer_requeues_only_its_own_unassessed_human_requests() {
    let service = Service::in_memory().unwrap();
    let other_session = Scope {
        session_id: "other".into(),
        ..scope()
    };
    let other_workspace = Scope {
        workspace: "/other-workspace".into(),
        ..scope()
    };
    let mut requests = Vec::new();
    for (index, target) in [scope(), other_session, other_workspace].iter().enumerate() {
        service
            .set_review_context(
                &target.workspace,
                &target.session_id,
                context("Run the fixture."),
            )
            .unwrap();
        let mut proposed = proposal(&format!("requeue-{index}"));
        proposed.scope = target.clone();
        let request = service.create(proposed).unwrap();
        // Without a registered reviewer the request waits for a person.
        assert!(request.is_human_pending());
        requests.push(request);
    }
    let mut gate = proposal("requeue-gate");
    gate.authority = Authority::Consent;
    let gate = service.create(gate).unwrap();
    assert!(gate.is_human_pending());
    service
        .register_reviewer(
            &scope().workspace,
            &scope().session_id,
            Arc::new(Unavailable),
        )
        .unwrap();
    assert_eq!(status(&service, &requests[0]), ReviewStatus::Queued);
    for other in &requests[1..] {
        assert_eq!(service.store.load(&other.id).unwrap(), *other);
    }
    assert_eq!(status(&service, &gate), ReviewStatus::HumanRequired);
}

#[test]
fn registering_a_reviewer_leaves_manual_session_requests_and_their_events_untouched() {
    let service = Service::in_memory().unwrap();
    service
        .set_review_context(
            &scope().workspace,
            &scope().session_id,
            context("Run the fixture."),
        )
        .unwrap();
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let request = service.create(proposal("manual-requeue")).unwrap();
    assert!(request.is_human_pending());
    let cursor = service
        .events(&scope().workspace, Some(&scope().session_id), 0)
        .unwrap()
        .last()
        .unwrap()
        .sequence;
    service
        .register_reviewer(
            &scope().workspace,
            &scope().session_id,
            Arc::new(Unavailable),
        )
        .unwrap();
    assert!(
        service
            .events(&scope().workspace, Some(&scope().session_id), cursor)
            .unwrap()
            .is_empty()
    );
    assert_eq!(service.store.load(&request.id).unwrap(), request);
}

#[test]
fn a_policy_change_republishes_the_digest_of_review_contexts_in_its_workspace_only() {
    let service = Service::in_memory().unwrap();
    let other = "/other-workspace";
    for workspace in [scope().workspace.as_str(), other] {
        service
            .set_review_context(workspace, &scope().session_id, context("Run the fixture."))
            .unwrap();
    }
    let digest_of = |workspace: &str| {
        service.review_state.read().unwrap().contexts[&(workspace.to_string(), scope().session_id)]
            .policy_digest
            .clone()
    };
    let (before, other_before) = (digest_of(&scope().workspace), digest_of(other));
    service
        .set_policy_config(&scope().workspace, rules(RuleDecision::Ask))
        .unwrap();
    let after = digest_of(&scope().workspace);
    assert_ne!(after, before);
    assert_eq!(after.len(), 64);
    assert_eq!(digest_of(other), other_before);
    // The persisted root snapshot carries the republished digest.
    assert_eq!(
        service.store.review_snapshot(&scope()).unwrap().unwrap().1,
        after
    );
}

#[test]
fn session_settings_require_a_root_session_scope() {
    let service = Service::in_memory().unwrap();
    for target in [
        Scope {
            workspace: String::new(),
            ..scope()
        },
        Scope {
            session_id: String::new(),
            ..scope()
        },
        Scope {
            task_id: "child-task".into(),
            ..scope()
        },
    ] {
        assert!(matches!(
            service.set_settings(
                &target,
                1,
                ApprovalPolicy::OnRequest,
                ApprovalReviewer::User
            ),
            Err(Error::Invalid("approval settings require a root session"))
        ));
    }
    assert_eq!(
        service.settings(&scope()).unwrap(),
        ApprovalSettings::default()
    );
}

#[test]
fn session_settings_may_not_contradict_a_managed_policy_or_reviewer() {
    let conflict = "approval settings conflict with managed policy";
    let policy = Service::in_memory().unwrap();
    policy
        .set_managed_policy(
            &scope().workspace,
            otto_config::ApprovalConfig {
                policy: Some(ApprovalPolicy::OnRequest),
                ..Default::default()
            },
        )
        .unwrap();
    let revision = policy.settings(&scope()).unwrap().revision;
    assert!(matches!(
        policy.set_settings(
            &scope(),
            revision,
            ApprovalPolicy::Never,
            ApprovalReviewer::User
        ),
        Err(Error::Invalid(message)) if message == conflict
    ));
    assert_eq!(
        policy
            .set_settings(
                &scope(),
                revision,
                ApprovalPolicy::OnRequest,
                ApprovalReviewer::User
            )
            .unwrap(),
        ApprovalSettings {
            policy: ApprovalPolicy::OnRequest,
            reviewer: ApprovalReviewer::User,
            revision: revision + 1,
        }
    );
    let reviewer = Service::in_memory().unwrap();
    reviewer
        .set_managed_policy(
            &scope().workspace,
            otto_config::ApprovalConfig {
                reviewer: Some(ApprovalReviewer::User),
                ..Default::default()
            },
        )
        .unwrap();
    let revision = reviewer.settings(&scope()).unwrap().revision;
    assert!(matches!(
        reviewer.set_settings(
            &scope(),
            revision,
            ApprovalPolicy::OnRequest,
            ApprovalReviewer::AutoReview
        ),
        Err(Error::Invalid(message)) if message == conflict
    ));
    assert_eq!(
        reviewer
            .set_settings(
                &scope(),
                revision,
                ApprovalPolicy::Never,
                ApprovalReviewer::User
            )
            .unwrap(),
        ApprovalSettings {
            policy: ApprovalPolicy::Never,
            reviewer: ApprovalReviewer::User,
            revision: revision + 1,
        }
    );
}

#[test]
fn a_session_settings_change_routes_only_requests_of_that_session() {
    let service = Service::in_memory().unwrap();
    let targets = [
        Scope {
            workspace: "/other-workspace".into(),
            ..scope()
        },
        Scope {
            session_id: "other".into(),
            ..scope()
        },
    ];
    let mut requests = Vec::new();
    for (index, target) in targets.iter().enumerate() {
        service.set_mode(target, ApprovalMode::Manual).unwrap();
        let mut proposed = proposal(&format!("unrouted-{index}"));
        proposed.scope = target.clone();
        let request = service.create(proposed).unwrap();
        assert!(request.is_human_pending());
        // Store YOLO settings without the service refresh, so only a later
        // routing of this request can approve it.
        let current = service.store.settings(target).unwrap().unwrap();
        service
            .store
            .set_settings(
                target,
                current.revision,
                ApprovalSettings {
                    policy: ApprovalPolicy::OnRequest,
                    reviewer: ApprovalReviewer::Bypass,
                    revision: current.revision + 1,
                },
            )
            .unwrap();
        requests.push(request);
    }
    let root = service.settings(&scope()).unwrap();
    service
        .set_settings(
            &scope(),
            root.revision,
            ApprovalPolicy::OnRequest,
            ApprovalReviewer::User,
        )
        .unwrap();
    for request in &requests {
        assert_eq!(service.store.load(&request.id).unwrap(), *request);
    }
    // Routing the request itself applies its stored settings.
    let routed = service
        .route_request(&requests[0].id, &requests[0].scope)
        .unwrap();
    assert_eq!(routed.state, State::Approved);
    assert_eq!(routed.decision.unwrap().transport, "yolo-mode");
}

/// The managed-policy check precedes the revision check: a conflicting
/// request with a stale revision reports the conflict, and one forced field
/// alone is enough for the conflict.
#[test]
fn a_managed_policy_conflict_is_reported_before_a_stale_revision() {
    let conflict = "approval settings conflict with managed policy";
    for forced in [
        otto_config::ApprovalConfig {
            policy: Some(ApprovalPolicy::OnRequest),
            ..Default::default()
        },
        otto_config::ApprovalConfig {
            reviewer: Some(ApprovalReviewer::User),
            ..Default::default()
        },
    ] {
        let service = Service::in_memory().unwrap();
        service
            .set_managed_policy(&scope().workspace, forced.clone())
            .unwrap();
        let stale = service.settings(&scope()).unwrap().revision + 7;
        let (policy, reviewer) = if forced.policy.is_some() {
            (ApprovalPolicy::Never, ApprovalReviewer::User)
        } else {
            (ApprovalPolicy::OnRequest, ApprovalReviewer::AutoReview)
        };
        assert!(matches!(
            service.set_settings(&scope(), stale, policy, reviewer),
            Err(Error::Invalid(message)) if message == conflict
        ));
        // Settings the managed policy allows reach the revision check.
        assert!(matches!(
            service.set_settings(
                &scope(),
                stale,
                ApprovalPolicy::OnRequest,
                ApprovalReviewer::User
            ),
            Err(Error::Conflict)
        ));
    }
}
