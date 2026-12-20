//! `SessionReviewer::assess` preflight and result checks: optional missing
//! files, the `push` detection for complete and incomplete commands, the
//! exact input limit, the reason length bounds and the high-risk downgrade.

use super::tests::{context, request, reviewer};
use super::*;

const ALLOW_LOW: &str =
    r#"{"risk":"low","user_authorization":"high","outcome":"allow","reason":"Allowed."}"#;
const FACTS_UNAVAILABLE: &str =
    "Required script, build or target facts are unavailable; human review is required.";
const INVALID_REASON: &str = "Authorization reviewer returned an invalid reason.";

/// Assesses `request` with `reply` and returns the result and the number of
/// provider requests it made.
async fn assess_with(reply: &str, request: &Request) -> (Result<ReviewAssessment, String>, usize) {
    let (reviewer, fake) = reviewer(reply);
    let result = reviewer
        .assess(request, &context(), &CancellationToken::new())
        .await;
    let sent = fake.requests.lock().unwrap().len();
    (result, sent)
}

fn with_details(details: serde_json::Value) -> Request {
    let mut request = request();
    request.subject.details = details.to_string();
    request
}

#[tokio::test]
async fn only_a_required_unavailable_file_stops_the_review() {
    for (file, reaches_provider) in [
        (
            serde_json::json!({"path":"a.py","unavailable":true,"optional":true}),
            true,
        ),
        (
            serde_json::json!({"path":"a.py","unavailable":false,"optional":false}),
            true,
        ),
        (serde_json::json!({"path":"a.py","unavailable":true}), false),
    ] {
        let request = with_details(serde_json::json!({"native_facts":{"files":[file]}}));
        let (result, sent) = assess_with(ALLOW_LOW, &request).await;
        if reaches_provider {
            assert_eq!(result.unwrap().outcome, ReviewOutcome::Allow, "{file}");
            assert_eq!(sent, 1, "{file}");
        } else {
            assert_eq!(result.unwrap_err(), FACTS_UNAVAILABLE, "{file}");
            assert_eq!(sent, 0, "{file}");
        }
    }
}

#[tokio::test]
async fn push_inside_a_complete_command_word_is_not_a_push() {
    let command = "echo pushover";
    let analysis = otto_approval::shell::analyze(command);
    assert!(
        analysis.complete,
        "precondition: {command} parses completely"
    );
    let request = with_details(serde_json::json!({
        "command": command,
        "native_facts": {"files": []}
    }));
    let (result, sent) = assess_with(ALLOW_LOW, &request).await;
    assert_eq!(result.unwrap().outcome, ReviewOutcome::Allow);
    assert_eq!(sent, 1);
}

#[tokio::test]
async fn push_text_in_an_incomplete_command_requires_the_git_facts() {
    let command = "git $SUBCOMMAND pushed";
    let analysis = otto_approval::shell::analyze(command);
    assert!(!analysis.complete, "precondition: {command} is incomplete");
    assert!(
        !analysis
            .segments
            .iter()
            .flatten()
            .any(|word| word == "push"),
        "precondition: no static push word in {:?}",
        analysis.segments
    );
    let without_facts = with_details(serde_json::json!({
        "command": command,
        "native_facts": {"files": []}
    }));
    let (result, sent) = assess_with(ALLOW_LOW, &without_facts).await;
    assert_eq!(result.unwrap_err(), FACTS_UNAVAILABLE);
    assert_eq!(sent, 0);

    let with_facts = with_details(serde_json::json!({
        "command": command,
        "native_facts": {
            "files": [],
            "git": {
                "branch": {"body": "feature"},
                "remotes": {"body": "origin"},
                "outgoing_diff": {"body": ""}
            }
        }
    }));
    let (result, sent) = assess_with(ALLOW_LOW, &with_facts).await;
    assert_eq!(result.unwrap().outcome, ReviewOutcome::Allow);
    assert_eq!(sent, 1);
}

/// The limit compares the system prompt plus the serialized input with
/// `MAX_INPUT_BYTES`: exactly the limit is reviewed, one byte more is not.
#[tokio::test]
async fn an_input_of_exactly_the_limit_is_reviewed_and_one_byte_more_is_refused() {
    // Details without the redacted secret, so the text the provider receives
    // is the serialized input byte for byte.
    let mut plain = request();
    plain.subject.details = "post task result".into();
    let assess = |message: String| {
        let plain = plain.clone();
        async move {
            let (reviewer, fake) = reviewer(ALLOW_LOW);
            let context = ReviewContext {
                trusted_user_messages: vec![message],
                ..Default::default()
            };
            let result = reviewer
                .assess(&plain, &context, &CancellationToken::new())
                .await;
            let sent = fake.requests.lock().unwrap().clone();
            (result, sent)
        }
    };
    let (result, sent) = assess("x".to_string()).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(sent[0].system_prompt, SYSTEM);
    let base = SYSTEM.len() + sent[0].messages[0].blocks[0].text.len() - 1;
    let exact = MAX_INPUT_BYTES - base;

    let (result, sent) = assess("x".repeat(exact)).await;
    assert_eq!(result.unwrap().outcome, ReviewOutcome::Allow);
    assert_eq!(
        SYSTEM.len() + sent[0].messages[0].blocks[0].text.len(),
        MAX_INPUT_BYTES
    );

    let (result, sent) = assess("x".repeat(exact + 1)).await;
    assert_eq!(
        result.unwrap_err(),
        "Authorization context exceeds the review limit; human review is required."
    );
    assert!(sent.is_empty());
}

#[tokio::test]
async fn the_reason_must_be_non_empty_and_at_most_1024_bytes() {
    let reply = |reason: &str| {
        format!(
            r#"{{"risk":"low","user_authorization":"high","outcome":"allow","reason":"{reason}"}}"#
        )
    };
    let longest = "a".repeat(1024);
    let (result, _) = assess_with(&reply(&longest), &request()).await;
    let assessment = result.unwrap();
    assert_eq!(assessment.reason, longest);
    assert_eq!(assessment.outcome, ReviewOutcome::Allow);

    let (result, _) = assess_with(&reply(&"a".repeat(1025)), &request()).await;
    assert_eq!(result.unwrap_err(), INVALID_REASON);

    let (result, _) = assess_with(&reply("   "), &request()).await;
    assert_eq!(result.unwrap_err(), INVALID_REASON);
}

#[tokio::test]
async fn only_high_risk_allow_without_high_authorization_is_downgraded_to_ask() {
    for (risk, authorization, outcome, expected) in [
        ("high", "high", "allow", ReviewOutcome::Allow),
        ("low", "medium", "allow", ReviewOutcome::Allow),
        ("medium", "low", "allow", ReviewOutcome::Allow),
        ("high", "medium", "deny", ReviewOutcome::Deny),
        ("high", "low", "ask", ReviewOutcome::Ask),
        ("high", "unknown", "allow", ReviewOutcome::Ask),
    ] {
        let reply = format!(
            r#"{{"risk":"{risk}","user_authorization":"{authorization}","outcome":"{outcome}","reason":"Bounded."}}"#
        );
        let (result, _) = assess_with(&reply, &request()).await;
        assert_eq!(
            result.unwrap().outcome,
            expected,
            "{risk} {authorization} {outcome}"
        );
    }
}
