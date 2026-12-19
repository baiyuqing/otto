//! Tests for the review status a request is created with and for routing:
//! which requests a policy decides, which wait for a person and which are
//! queued for the registered reviewer.

use super::*;
use otto_core::approval::ReviewStatus;

/// The state and review status of every journal event of `request`, in order.
fn history(service: &Service, request: &Request) -> Vec<(State, Option<ReviewStatus>)> {
    service
        .events(&request.scope.workspace, Some(&request.scope.session_id), 0)
        .unwrap()
        .into_iter()
        .filter(|change| change.request.id == request.id)
        .map(|change| {
            (
                change.request.state,
                change.request.review.map(|review| review.status),
            )
        })
        .collect()
}

fn sandbox_rule(decision: RuleDecision) -> ApprovalRule {
    ApprovalRule {
        source: Some("sandbox".into()),
        tool: None,
        command_prefix: None,
        decision,
    }
}

fn printf_allow() -> ApprovalRule {
    ApprovalRule {
        source: None,
        tool: None,
        command_prefix: Some(vec!["printf".into()]),
        decision: RuleDecision::Allow,
    }
}

fn with_rule(service: &Service, rule: ApprovalRule) {
    service
        .set_policy_config(
            &scope().workspace,
            otto_config::ApprovalConfig {
                rules: vec![rule],
                ..Default::default()
            },
        )
        .unwrap();
}

const QUEUED_THEN: fn(State) -> Vec<(State, Option<ReviewStatus>)> = |state| {
    vec![
        (State::Pending, Some(ReviewStatus::Queued)),
        (state, Some(ReviewStatus::Completed)),
    ]
};
const HUMAN_ONLY: [(State, Option<ReviewStatus>); 1] =
    [(State::Pending, Some(ReviewStatus::HumanRequired))];

#[test]
fn a_deny_rule_in_manual_mode_rejects_without_a_human_pending_event() {
    let service = Service::in_memory().unwrap();
    with_rule(&service, sandbox_rule(RuleDecision::Deny));
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let request = service.create(proposal("manual-deny")).unwrap();
    assert_eq!(request.state, State::Rejected);
    assert_eq!(history(&service, &request), QUEUED_THEN(State::Rejected));
    let decision = request.decision.unwrap();
    assert_eq!(decision.transport, "approval-rule");
    assert_eq!(
        decision.feedback,
        "An explicit approval rule forbids this operation."
    );
    assert_eq!(request.review.unwrap().evidence_digest, "explicit-rule");
}

#[test]
fn a_bounded_request_without_a_reviewer_is_approved_without_a_human_pending_event() {
    let service = Service::in_memory().unwrap();
    let mut bounded = proposal("bounded-no-reviewer");
    bounded.authority = Authority::Bounded;
    let request = service.create(bounded).unwrap();
    assert_eq!(request.state, State::Approved);
    assert_eq!(history(&service, &request), QUEUED_THEN(State::Approved));
    let decision = request.decision.unwrap();
    assert_eq!(decision.transport, "bounded-authority");
    assert_eq!(
        decision.feedback,
        "The operation stays within existing confined authority."
    );
    assert_eq!(request.review.unwrap().evidence_digest, "existing-policy");
}

#[test]
fn an_allow_rule_in_manual_mode_decides_non_gated_requests_and_leaves_gates_to_a_person() {
    let service = Service::in_memory().unwrap();
    with_rule(&service, printf_allow());
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let allowed = service.create(proposal("manual-allow")).unwrap();
    assert_eq!(allowed.state, State::Approved);
    assert_eq!(history(&service, &allowed), QUEUED_THEN(State::Approved));
    assert_eq!(allowed.decision.unwrap().transport, "approval-rule");
    assert_eq!(allowed.review.unwrap().evidence_digest, "explicit-rule");
    let mut consent = proposal("manual-allow-consent");
    consent.authority = Authority::Consent;
    let gated = service.create(consent).unwrap();
    assert!(gated.is_human_pending());
    assert_eq!(history(&service, &gated), HUMAN_ONLY);
}

#[test]
fn an_ask_rule_sends_a_reviewable_request_to_a_person_or_rejects_it_under_never() {
    let (service, provider) = configured(ReviewOutcome::Allow);
    with_rule(&service, sandbox_rule(RuleDecision::Ask));
    let asked = service.create(proposal("ask-rule")).unwrap();
    assert!(asked.is_human_pending());
    assert_eq!(history(&service, &asked), HUMAN_ONLY);
    let settings = service.settings(&scope()).unwrap();
    service
        .set_settings(
            &scope(),
            settings.revision,
            ApprovalPolicy::Never,
            ApprovalReviewer::AutoReview,
        )
        .unwrap();
    let never = service.create(proposal("ask-rule-never")).unwrap();
    assert_eq!(never.state, State::Rejected);
    assert_eq!(history(&service, &never), QUEUED_THEN(State::Rejected));
    let decision = never.decision.unwrap();
    assert_eq!(decision.transport, "never-policy");
    assert_eq!(
        decision.feedback,
        "Additional authority is disabled by the NEVER policy."
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn manual_mode_with_a_ready_reviewer_creates_a_human_request() {
    let (service, provider) = configured(ReviewOutcome::Allow);
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let request = service.create(proposal("manual-ready")).unwrap();
    assert!(request.is_human_pending());
    assert_eq!(history(&service, &request), HUMAN_ONLY);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_human_gate_or_a_missing_reviewer_creates_a_human_request() {
    let (service, provider) = configured(ReviewOutcome::Allow);
    let mut consent = proposal("ready-gate");
    consent.authority = Authority::Consent;
    let gate = service.create(consent).unwrap();
    assert!(gate.is_human_pending());
    assert_eq!(history(&service, &gate), HUMAN_ONLY);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    // Root evidence is present, but no reviewer is registered.
    let unreviewed = Service::in_memory().unwrap();
    let mut context = ReviewContext {
        trusted_user_messages: vec!["Run the exact fixture command.".into()],
        policy_digest: "instructions-v1".into(),
        ..Default::default()
    };
    context.refresh_digest();
    unreviewed
        .set_review_context(&scope().workspace, &scope().session_id, context)
        .unwrap();
    let missing = unreviewed.create(proposal("no-reviewer")).unwrap();
    assert!(missing.is_human_pending());
    assert_eq!(history(&unreviewed, &missing), HUMAN_ONLY);
}

#[test]
fn switching_to_manual_moves_a_queued_request_to_a_person_with_a_new_revision() {
    let (service, provider) = configured(ReviewOutcome::Allow);
    let request = service.create(proposal("queued-then-manual")).unwrap();
    assert_eq!(
        history(&service, &request),
        [(State::Pending, Some(ReviewStatus::Queued))]
    );
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let current = service.store.load(&request.id).unwrap();
    assert!(current.is_human_pending());
    assert_eq!(
        current.review.as_ref().unwrap().status,
        ReviewStatus::HumanRequired
    );
    assert_eq!(current.revision, request.revision + 1);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn routing_after_an_ask_assessment_keeps_the_assessment() {
    let (service, provider) = configured(ReviewOutcome::Ask);
    let request = service.create(proposal("kept-assessment")).unwrap();
    let human = service
        .wait_actionable(&request.id, &request.scope, &CancellationToken::new())
        .await
        .unwrap();
    let expected = ReviewAssessment {
        risk: RiskLevel::Medium,
        user_authorization: UserAuthorization::High,
        outcome: ReviewOutcome::Ask,
        reason: "The exact fixture content and target match the user's request.".into(),
    };
    assert!(human.is_human_pending());
    assert_eq!(
        human.review.as_ref().unwrap().assessment.as_ref(),
        Some(&expected)
    );
    let routed = service.route_request(&human.id, &human.scope).unwrap();
    assert_eq!(routed, human);
    assert_eq!(service.store.load(&human.id).unwrap(), human);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn new_root_evidence_refreshes_a_manual_human_request_with_a_new_revision() {
    let (service, _) = configured(ReviewOutcome::Allow);
    service.set_mode(&scope(), ApprovalMode::Manual).unwrap();
    let request = service.create(proposal("manual-evidence")).unwrap();
    assert!(request.is_human_pending());
    let mut updated = ReviewContext {
        trusted_user_messages: vec!["A new exact fixture instruction.".into()],
        instructions: vec!["Keep targets bounded.".into()],
        policy_digest: "instructions-v1".into(),
        ..Default::default()
    };
    updated.refresh_digest();
    let evidence = updated.evidence_digest.clone();
    service
        .set_review_context(&scope().workspace, &scope().session_id, updated)
        .unwrap();
    let current = service.store.load(&request.id).unwrap();
    assert_eq!(current.revision, request.revision + 1);
    let review = current.review.as_ref().unwrap();
    assert_eq!(review.status, ReviewStatus::HumanRequired);
    assert_eq!(review.evidence_digest, evidence);
    assert_ne!(evidence, request.review.unwrap().evidence_digest);
}

fn new_evidence(service: &Service) {
    let mut updated = ReviewContext {
        trusted_user_messages: vec!["A later exact fixture instruction.".into()],
        instructions: vec!["Keep targets bounded.".into()],
        policy_digest: "instructions-v1".into(),
        ..Default::default()
    };
    updated.refresh_digest();
    service
        .set_review_context(&scope().workspace, &scope().session_id, updated)
        .unwrap();
}

/// After the review basis changes, each request stays with a person: a human
/// gate, a request an Ask rule covers, and a request without a reviewer.
#[tokio::test]
async fn requests_that_need_a_person_stay_human_after_the_review_basis_changes() {
    let (gated, gated_provider) = configured(ReviewOutcome::Allow);
    let mut consent = proposal("gate-basis");
    consent.authority = Authority::Consent;
    let gate = gated.create(consent).unwrap();
    let (asked, asked_provider) = configured(ReviewOutcome::Allow);
    with_rule(&asked, sandbox_rule(RuleDecision::Ask));
    let ask = asked.create(proposal("ask-basis")).unwrap();
    let unreviewed = Service::in_memory().unwrap();
    let mut context = ReviewContext {
        trusted_user_messages: vec!["Run the exact fixture command.".into()],
        policy_digest: "instructions-v1".into(),
        ..Default::default()
    };
    context.refresh_digest();
    unreviewed
        .set_review_context(&scope().workspace, &scope().session_id, context)
        .unwrap();
    let missing = unreviewed.create(proposal("no-reviewer-basis")).unwrap();
    for (service, request) in [(&gated, &gate), (&asked, &ask), (&unreviewed, &missing)] {
        assert_eq!(
            history(service, request),
            HUMAN_ONLY,
            "{}",
            request.subject.id
        );
        new_evidence(service);
        let current = service.store.load(&request.id).unwrap();
        assert_eq!(current.revision, request.revision + 1);
        assert_eq!(
            current.review.as_ref().unwrap().status,
            ReviewStatus::HumanRequired,
            "{}",
            request.subject.id
        );
        let waited = service
            .wait_actionable(&request.id, &request.scope, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(waited, current);
    }
    assert_eq!(gated_provider.calls.load(Ordering::SeqCst), 0);
    assert_eq!(asked_provider.calls.load(Ordering::SeqCst), 0);
}
