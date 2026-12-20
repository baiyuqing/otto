//! The evidence `achieved` cites: as many references as criteria (the tool
//! checks the count, not which criterion a reference covers), each either
//! `operation:<tool-call id>` for a recorded operation that succeeded or
//! `user:<id>` for a user message with text, named by message id or input id.

use super::*;
use otto_core::model::{EffectCertainty, OperationId, OperationOutcome};
use otto_transcript::OperationFact;

/// The refusal for evidence that does not cover the criteria.
const NOT_EVIDENCE: &str =
    "each criterion needs an existing successful operation or user acceptance reference";

/// Records one attempt of tool call `call_id` and, when given, its outcome.
async fn record_operation(
    session: &MemorySession,
    call_id: &str,
    outcome: Option<OperationOutcome>,
) {
    let id = OperationId::new(format!("op-{call_id}")).unwrap();
    let attempt = OperationFact::attempt(id.clone(), 1, call_id, "bash");
    session.append_operation_fact(attempt).await.unwrap();
    if let Some(outcome) = outcome {
        let terminal = OperationFact::terminal(id, 1, call_id, "bash", outcome);
        session.append_operation_fact(terminal).await.unwrap();
    }
}

/// A ready goal with `criteria` on a session that holds:
/// - user message [`USER_ID`] (input [`USER_INPUT_ID`]) with text,
/// - assistant message `assistant-1` with text,
/// - user message `user-blank` whose text is only spaces,
/// - operations for tool calls `call-ok` (succeeded), `call-error` (ended in
///   an error) and `call-running` (no terminal outcome).
async fn evidence_fixture(criteria: &[&str]) -> Fixture {
    let fixture = Fixture::with_goal(&ready(criteria, 2)).await;
    fixture
        .user_says("The exports look right; I accept them.")
        .await;
    fixture
        .message(Role::Assistant, "assistant-1", "", "Export tests passed.")
        .await;
    fixture.message(Role::User, "user-blank", "", "   ").await;
    let succeeded = OperationOutcome {
        disposition: OperationDisposition::Succeeded,
        effect_certainty: EffectCertainty::Completed,
        stop_reason: None,
    };
    let failed = OperationOutcome {
        disposition: OperationDisposition::Error,
        effect_certainty: EffectCertainty::Completed,
        stop_reason: None,
    };
    record_operation(&fixture.session, "call-ok", Some(succeeded)).await;
    record_operation(&fixture.session, "call-error", Some(failed)).await;
    record_operation(&fixture.session, "call-running", None).await;
    fixture
}

fn achieved(evidence: &[&str]) -> serde_json::Value {
    json!({"action": "achieved", "revision": 1, "evidence": evidence})
}

#[tokio::test]
async fn achieved_accepts_one_successful_reference_per_criterion_and_records_them() {
    for evidence in [
        vec!["operation:call-ok"],
        vec!["user:user-1"],
        vec!["user:input-1"],
    ] {
        let fixture = evidence_fixture(&["Export tests pass"]).await;
        let goal = assert_updated(&fixture.call(achieved(&evidence)).await, &fixture.session);
        assert_eq!(goal.revision(), 2);
        let expected = Phase::Achieved {
            evidence: evidence.iter().map(|text| (*text).to_owned()).collect(),
            note: String::new(),
        };
        assert_eq!(goal.phase(), &expected);
    }
    let fixture = evidence_fixture(&["Export tests pass", "The owner accepts the export"]).await;
    let goal = assert_updated(
        &fixture
            .call(achieved(&["operation:call-ok", "user:user-1"]))
            .await,
        &fixture.session,
    );
    assert!(matches!(goal.phase(), Phase::Achieved { .. }));
}

#[tokio::test]
async fn achieved_refuses_a_reference_that_is_not_successful_evidence() {
    for (reference, case) in [
        (
            "operation:call-error",
            "an operation that ended in an error",
        ),
        (
            "operation:call-running",
            "an operation without a terminal outcome",
        ),
        (
            "operation:call-missing",
            "a tool call without a recorded operation",
        ),
        ("user:user-9", "a message id that is not in the session"),
        ("user:assistant-1", "an assistant message"),
        ("user:user-blank", "a user message without text"),
        ("call-ok", "a tool-call id without the operation: prefix"),
        ("user-1", "a message id without the user: prefix"),
    ] {
        let fixture = evidence_fixture(&["Export tests pass"]).await;
        let before = fixture.session.goal();
        let result = fixture.call(achieved(&[reference])).await;
        assert!(result.is_error, "{case}: {}", result.content);
        assert_eq!(result.content, NOT_EVIDENCE, "{case}");
        assert_eq!(fixture.session.goal(), before, "{case}");
    }
}

#[tokio::test]
async fn achieved_refuses_evidence_whose_count_differs_from_the_criteria() {
    let fixture = evidence_fixture(&["Export tests pass", "The owner accepts the export"]).await;
    let before = fixture.session.goal();
    for evidence in [
        vec!["operation:call-ok"],
        vec!["operation:call-ok", "user:user-1", "user:input-1"],
    ] {
        let result = fixture.call(achieved(&evidence)).await;
        assert_refused(&result, NOT_EVIDENCE, &fixture.session, before.as_ref());
    }
    for request in [
        json!({"action": "achieved", "revision": 1}),
        json!({"action": "achieved", "revision": 1, "evidence": []}),
    ] {
        let result = fixture.call(request).await;
        let reason = "one evidence reference per criterion is required";
        assert_refused(&result, reason, &fixture.session, before.as_ref());
    }
}
