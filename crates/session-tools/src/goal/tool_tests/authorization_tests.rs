//! The user reference that `draft`, `activate`, `pause`, `cancel` and
//! `resume` cite: `user_message_id` names a user message by message id or
//! input id, and that message's text contains the non-blank `user_quote`.

use super::*;

/// The refusal for a draft without a matching user reference.
const NO_USER_REFERENCE: &str = "reference the user message requesting the goal";

/// The words of the user message that requests the goal.
const REQUEST: &str = "Set a persistent goal: fix duplicate exports.";

/// A `draft` request citing `id` and `quote` where they are given.
fn draft_request(id: Option<&str>, quote: Option<&str>) -> serde_json::Value {
    let mut request = json!({
        "action": "draft",
        "objective": "Fix duplicate exports",
        "criteria": ["Repeating an export creates one file"]
    });
    if let Some(id) = id {
        request["user_message_id"] = json!(id);
    }
    if let Some(quote) = quote {
        request["user_quote"] = json!(quote);
    }
    request
}

#[tokio::test]
async fn draft_citing_the_user_request_is_saved_as_revision_one_with_two_retries() {
    let fixture = Fixture::new();
    fixture.user_says(REQUEST).await;
    let result = fixture
        .call(draft_request(Some(USER_ID), Some("Set a persistent goal")))
        .await;
    let goal = assert_updated(&result, &fixture.session);
    assert_eq!(goal.revision(), 1);
    assert_eq!(goal.phase(), &Phase::Draft);
    assert_eq!(goal.objective(), "Fix duplicate exports");
    assert_eq!(goal.criteria(), ["Repeating an export creates one file"]);
    // The manual: "The default allows two retries after the initial attempt".
    assert_eq!(goal.max_retries(), 2);
}

#[tokio::test]
async fn draft_without_a_matching_user_reference_is_refused() {
    for (id, quote, case) in [
        (None, None, "no reference"),
        (Some(USER_ID), None, "no quote"),
        (None, Some("Set a persistent goal"), "no message id"),
        (Some(USER_ID), Some(" "), "a blank quote"),
        (
            Some(USER_ID),
            Some("cancel everything"),
            "a quote the cited message does not contain",
        ),
        (
            Some("user-9"),
            Some("Set a persistent goal"),
            "a quote from a message that is not cited",
        ),
        (
            Some("assistant-1"),
            Some("record the goal"),
            "a quote from an assistant message",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.user_says(REQUEST).await;
        fixture
            .message(
                Role::Assistant,
                "assistant-1",
                "",
                "I can record the goal once you confirm.",
            )
            .await;
        let result = fixture.call(draft_request(id, quote)).await;
        assert!(result.is_error, "{case}: {}", result.content);
        assert_eq!(result.content, NO_USER_REFERENCE, "{case}");
        assert_eq!(fixture.session.goal(), None, "{case}");
    }
}

/// On a session holding `start` and the user message `words`, `request` is
/// refused without a user reference and accepted when it cites `words` by
/// the message's input id. Returns the accepted goal.
async fn assert_needs_user_reference(start: Goal, words: &str, request: serde_json::Value) -> Goal {
    let fixture = Fixture::with_goal(&start).await;
    fixture.user_says(words).await;
    let refused = fixture.call(request.clone()).await;
    assert_refused(&refused, INVALID_TRANSITION, &fixture.session, Some(&start));
    let mut cited = request;
    cited["user_message_id"] = json!(USER_INPUT_ID);
    cited["user_quote"] = json!(words);
    let goal = assert_updated(&fixture.call(cited).await, &fixture.session);
    assert_eq!(goal.revision(), start.revision() + 1);
    goal
}

#[tokio::test]
async fn activate_needs_a_user_reference() {
    let goal = assert_needs_user_reference(
        draft(&["Export tests pass"], 2),
        "Activate the export goal",
        json!({"action": "activate", "revision": 1}),
    )
    .await;
    assert_eq!(goal.open_execution(), Some(&OpenExecution::Ready));
}

#[tokio::test]
async fn pause_needs_a_user_reference() {
    let goal = assert_needs_user_reference(
        ready(&["Export tests pass"], 2),
        "Pause the export goal",
        json!({"action": "pause", "revision": 1, "note": "Paused at user request"}),
    )
    .await;
    assert_eq!(goal.open_execution(), Some(&OpenExecution::Paused));
}

#[tokio::test]
async fn cancel_needs_a_user_reference() {
    let goal = assert_needs_user_reference(
        ready(&["Export tests pass"], 2),
        "Cancel the export goal",
        json!({"action": "cancel", "revision": 1, "note": "The user dropped the export work"}),
    )
    .await;
    let Phase::Cancelled { note } = goal.phase() else {
        panic!("not cancelled: {:?}", goal.phase());
    };
    assert_eq!(note.as_str(), "The user dropped the export work");
}

#[tokio::test]
async fn resume_needs_a_user_reference() {
    let paused = ready(&["Export tests pass"], 2)
        .pause(String::new())
        .unwrap();
    let goal = assert_needs_user_reference(
        paused,
        "Resume the export goal",
        json!({"action": "resume", "revision": 1}),
    )
    .await;
    assert_eq!(goal.open_execution(), Some(&OpenExecution::Ready));
}
