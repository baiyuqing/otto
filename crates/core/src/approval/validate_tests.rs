//! Field limits of `ReviewMetadata::validate` and `Request::validate`, and the
//! frontend labels of `ApprovalMode`.
use super::*;

const INVALID_REVIEW: Result<(), &str> = Err("invalid approval review metadata");
const INVALID_REQUEST: Result<(), &str> = Err("invalid approval request");

fn review() -> ReviewMetadata {
    ReviewMetadata {
        status: ReviewStatus::Completed,
        assessment: None,
        settings_revision: 1,
        evidence_digest: "evidence".into(),
        policy_digest: "policy".into(),
    }
}

fn assessed(reason: String) -> ReviewMetadata {
    ReviewMetadata {
        assessment: Some(ReviewAssessment {
            risk: RiskLevel::Low,
            user_authorization: UserAuthorization::High,
            outcome: ReviewOutcome::Allow,
            reason,
        }),
        ..review()
    }
}

fn request() -> Request {
    Request {
        options: Vec::new(),
        schema_version: 1,
        id: "r".into(),
        revision: 1,
        kind: Kind::Authorization,
        authority: Authority::Bounded,
        scope: Scope {
            workspace: "/w".into(),
            session_id: "s".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: String::new(),
            source: "test".into(),
            id: "op".into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "Title".into(),
        reason: "Reason".into(),
        persistent: false,
        blocking: true,
        created_at: 10,
        expires_at: None,
        state: State::Pending,
        decision: None,
        application: ApplicationState::NotStarted,
        application_error: String::new(),
        review: None,
    }
}

#[test]
fn review_digests_may_hold_at_most_256_bytes() {
    let mut metadata = review();
    metadata.evidence_digest = "e".repeat(256);
    metadata.policy_digest = "p".repeat(256);
    assert_eq!(metadata.validate(), Ok(()));

    let mut long_evidence = review();
    long_evidence.evidence_digest = "e".repeat(257);
    assert_eq!(long_evidence.validate(), INVALID_REVIEW);

    let mut long_policy = review();
    long_policy.policy_digest = "p".repeat(257);
    assert_eq!(long_policy.validate(), INVALID_REVIEW);
}

#[test]
fn an_assessment_reason_may_hold_at_most_8192_bytes() {
    assert_eq!(assessed("r".repeat(8192)).validate(), Ok(()));
    assert_eq!(assessed("r".repeat(8193)).validate(), INVALID_REVIEW);
    assert_eq!(assessed(" \t".into()).validate(), INVALID_REVIEW);
}

type RequestEdit = fn(&mut Request);

#[test]
fn each_required_request_field_is_checked_on_its_own() {
    assert_eq!(request().validate(), Ok(()));
    let cases: [(&str, RequestEdit); 10] = [
        ("schema version", |r| r.schema_version = 2),
        ("revision", |r| r.revision = 0),
        ("id", |r| r.id.clear()),
        ("workspace", |r| r.scope.workspace.clear()),
        ("subject source", |r| r.subject.source.clear()),
        ("subject id", |r| r.subject.id.clear()),
        ("subject version", |r| r.subject.version.clear()),
        ("blank title", |r| r.title = "  ".into()),
        ("long title", |r| r.title = "t".repeat(4097)),
        ("long reason", |r| r.reason = "r".repeat(8193)),
    ];
    for (name, change) in cases {
        let mut invalid = request();
        change(&mut invalid);
        assert_eq!(invalid.validate(), INVALID_REQUEST, "{name}");
    }
    let mut long_details = request();
    long_details.subject.details = "d".repeat(65537);
    assert_eq!(long_details.validate(), INVALID_REQUEST);
}

#[test]
fn request_text_fields_may_fill_their_limits_exactly() {
    let mut at_limits = request();
    at_limits.title = "t".repeat(4096);
    at_limits.reason = "r".repeat(8192);
    at_limits.subject.details = "d".repeat(65536);
    assert_eq!(at_limits.validate(), Ok(()));
}

#[test]
fn an_expiry_must_be_strictly_after_creation() {
    let mut expiring = request();
    expiring.expires_at = Some(10);
    assert_eq!(
        expiring.validate(),
        Err("approval expiry must follow creation")
    );
    expiring.expires_at = Some(9);
    assert_eq!(
        expiring.validate(),
        Err("approval expiry must follow creation")
    );
    expiring.expires_at = Some(11);
    assert_eq!(expiring.validate(), Ok(()));
}

#[test]
fn only_a_persistent_confirmation_is_rejected() {
    let cases = [
        (
            Kind::Confirmation,
            true,
            Err("confirmation cannot establish persistent authority"),
        ),
        (Kind::Confirmation, false, Ok(())),
        (Kind::Authorization, true, Ok(())),
        (Kind::Authorization, false, Ok(())),
    ];
    for (kind, persistent, expected) in cases {
        let mut candidate = request();
        candidate.kind = kind;
        candidate.persistent = persistent;
        assert_eq!(candidate.validate(), expected, "{kind:?} {persistent}");
    }
}

#[test]
fn mode_labels_are_the_upper_case_names() {
    assert_eq!(ApprovalMode::Manual.label(), "MANUAL");
    assert_eq!(ApprovalMode::Auto.label(), "AUTO");
    assert_eq!(ApprovalMode::Yolo.label(), "YOLO");
}
