//! The `max_retries` bound of `draft`, the actions that move an open, ready
//! goal without a user reference (`blocked`, `retry_exhausted`,
//! `awaiting_user`, `failed`), and `achieved` on a goal that is not ready.

use super::*;
use otto_core::goal::Note;

/// A `draft` request citing the user request, with `max_retries`.
fn draft_with_retries(max_retries: u8) -> serde_json::Value {
    json!({
        "action": "draft",
        "objective": "Fix duplicate exports",
        "criteria": ["Export tests pass"],
        "user_message_id": USER_ID,
        "user_quote": "persistent goal",
        "max_retries": max_retries
    })
}

#[tokio::test]
async fn draft_accepts_max_retries_up_to_ten_and_refuses_eleven() {
    for max_retries in [0, 10] {
        let fixture = Fixture::new();
        fixture.user_says("Set a persistent goal").await;
        let result = fixture.call(draft_with_retries(max_retries)).await;
        let goal = assert_updated(&result, &fixture.session);
        assert_eq!(goal.max_retries(), max_retries);
    }
    let fixture = Fixture::new();
    fixture.user_says("Set a persistent goal").await;
    let result = fixture.call(draft_with_retries(11)).await;
    assert_refused(
        &result,
        "max_retries must be at most 10",
        &fixture.session,
        None,
    );
}

#[tokio::test]
async fn blocked_awaiting_user_and_failed_move_a_ready_goal_without_a_user_reference() {
    let note = "The fixture server is down";
    for (action, expected) in [
        (
            "blocked",
            Phase::Open {
                execution: OpenExecution::Blocked,
                note: note.into(),
            },
        ),
        (
            "awaiting_user",
            Phase::Open {
                execution: OpenExecution::AwaitingUser,
                note: note.into(),
            },
        ),
        (
            "failed",
            Phase::Failed {
                note: Note::new(note.into()).unwrap(),
            },
        ),
    ] {
        let fixture = Fixture::with_goal(&ready(&["Export tests pass"], 2)).await;
        let result = fixture
            .call(json!({"action": action, "revision": 1, "note": note}))
            .await;
        let goal = assert_updated(&result, &fixture.session);
        assert_eq!(goal.revision(), 2, "{action}");
        assert_eq!(goal.phase(), &expected, "{action}");
    }
}

#[tokio::test]
async fn retry_exhausted_is_recorded_only_at_the_retry_cap() {
    let request = json!({"action": "retry_exhausted", "revision": 1, "note": "No retries remain"});
    let below_cap = ready(&["Export tests pass"], 2);
    let fixture = Fixture::with_goal(&below_cap).await;
    let result = fixture.call(request.clone()).await;
    assert_refused(
        &result,
        INVALID_TRANSITION,
        &fixture.session,
        Some(&below_cap),
    );

    let fixture = Fixture::with_goal(&ready(&["Export tests pass"], 0)).await;
    let goal = assert_updated(&fixture.call(request).await, &fixture.session);
    let expected = Phase::Open {
        execution: OpenExecution::RetryExhausted,
        note: "No retries remain".into(),
    };
    assert_eq!(goal.phase(), &expected);
}

#[tokio::test]
async fn achieved_on_a_goal_that_is_not_ready_is_an_invalid_transition() {
    let blocked = ready(&["Export tests pass"], 2)
        .block("The fixture server is down".into())
        .unwrap();
    for start in [draft(&["Export tests pass"], 2), blocked] {
        let fixture = Fixture::with_goal(&start).await;
        let result = fixture
            .call(json!({"action": "achieved", "revision": 1}))
            .await;
        assert_refused(&result, INVALID_TRANSITION, &fixture.session, Some(&start));
    }
}
