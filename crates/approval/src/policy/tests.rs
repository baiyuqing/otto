//! Tests for the human gate and the authorization constraint on review outcomes.

use super::*;
use otto_core::approval::{ApplicationState, Scope, State, Subject};

fn request(kind: Kind, authority: Authority, source: &str, persistent: bool) -> Request {
    Request {
        options: Vec::new(),
        schema_version: 1,
        id: "policy-fixture".into(),
        revision: 1,
        kind,
        authority,
        scope: Scope {
            workspace: "/policy-fixture".into(),
            session_id: "root".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            source: source.into(),
            id: "fixture".into(),
            version: "1".into(),
            tool_call_id: "fixture".into(),
            details: "{}".into(),
        },
        title: "Fixture".into(),
        reason: String::new(),
        persistent,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: State::Pending,
        decision: None,
        application: ApplicationState::NotStarted,
        application_error: String::new(),
        review: None,
    }
}

#[test]
fn human_gate_covers_confirmations_consent_unclassified_reads_and_durable_non_native_domains() {
    let cases = [
        // A confirmation is a human gate whatever its declared authority.
        (Kind::Confirmation, Authority::Boundary, "sandbox", true),
        (Kind::Confirmation, Authority::Bounded, "mcp", true),
        (
            Kind::Authorization,
            Authority::Unclassified,
            "sandbox",
            true,
        ),
        (Kind::Authorization, Authority::Consent, "sandbox", true),
        (
            Kind::Authorization,
            Authority::Boundary,
            "sandbox_read",
            true,
        ),
        (
            Kind::Authorization,
            Authority::Boundary,
            "sandbox_read_path",
            true,
        ),
        (Kind::Authorization, Authority::Bounded, "approval", true),
        (Kind::Authorization, Authority::Boundary, "sandbox", false),
        (Kind::Authorization, Authority::Bounded, "mcp", false),
        // Durable authority outside the native domains stays human.
        (Kind::Authorization, Authority::Durable, "sandbox", true),
        (Kind::Authorization, Authority::Durable, "mcp", true),
        (Kind::Authorization, Authority::Durable, "skill", false),
        (Kind::Authorization, Authority::Durable, "config", false),
        (Kind::Authorization, Authority::Durable, "profile", false),
        (Kind::Authorization, Authority::Durable, "schedule", false),
        (Kind::Authorization, Authority::Durable, "delivery", false),
    ];
    for (kind, authority, source, gate) in cases {
        assert_eq!(
            human_gate(&request(kind, authority, source, false)),
            gate,
            "{kind:?} {authority:?} {source}"
        );
    }
}

const INSUFFICIENT: &str =
    "The requested content or operation lacks sufficient user authorization.";

fn assessment(risk: RiskLevel, authorization: UserAuthorization) -> ReviewAssessment {
    ReviewAssessment {
        risk,
        user_authorization: authorization,
        outcome: ReviewOutcome::Allow,
        reason: "Fixture reviewer reason.".into(),
    }
}

#[test]
fn constrained_allows_only_with_enough_user_authorization_for_risk_and_persistence() {
    use RiskLevel::{High, Low as LowRisk, Medium as MediumRisk};
    use UserAuthorization::{High as Exact, Low, Medium, Unknown};
    // (risk, authorization, authority, persistent, outcome after the constraint)
    let cases = [
        (
            MediumRisk,
            Medium,
            Authority::Boundary,
            false,
            ReviewOutcome::Allow,
        ),
        (
            LowRisk,
            Medium,
            Authority::Bounded,
            false,
            ReviewOutcome::Allow,
        ),
        (
            MediumRisk,
            Low,
            Authority::Boundary,
            false,
            ReviewOutcome::Ask,
        ),
        (
            MediumRisk,
            Unknown,
            Authority::Boundary,
            false,
            ReviewOutcome::Ask,
        ),
        (High, Medium, Authority::Boundary, false, ReviewOutcome::Ask),
        (
            High,
            Exact,
            Authority::Boundary,
            false,
            ReviewOutcome::Allow,
        ),
        (
            MediumRisk,
            Medium,
            Authority::Boundary,
            true,
            ReviewOutcome::Ask,
        ),
        (
            MediumRisk,
            Exact,
            Authority::Boundary,
            true,
            ReviewOutcome::Allow,
        ),
        (
            MediumRisk,
            Medium,
            Authority::Durable,
            false,
            ReviewOutcome::Ask,
        ),
        (
            MediumRisk,
            Exact,
            Authority::Durable,
            false,
            ReviewOutcome::Allow,
        ),
    ];
    for (risk, authorization, authority, persistent, outcome) in cases {
        let input = assessment(risk, authorization);
        let actual = constrained(
            input.clone(),
            &request(Kind::Authorization, authority, "sandbox", persistent),
        );
        let expected = if outcome == ReviewOutcome::Allow {
            input
        } else {
            ReviewAssessment {
                outcome,
                reason: INSUFFICIENT.into(),
                ..input
            }
        };
        assert_eq!(
            actual, expected,
            "{risk:?} {authorization:?} {authority:?} persistent={persistent}"
        );
    }
}

#[test]
fn constrained_denies_critical_risk_and_keeps_deny_and_ask_outcomes() {
    let plain = request(Kind::Authorization, Authority::Boundary, "sandbox", false);
    let critical = constrained(
        assessment(RiskLevel::Critical, UserAuthorization::High),
        &plain,
    );
    assert_eq!(critical.outcome, ReviewOutcome::Deny);
    assert_eq!(critical.reason, "Fixture reviewer reason.");
    for outcome in [ReviewOutcome::Deny, ReviewOutcome::Ask] {
        let input = ReviewAssessment {
            outcome,
            ..assessment(RiskLevel::High, UserAuthorization::Unknown)
        };
        assert_eq!(constrained(input.clone(), &plain), input);
    }
}
