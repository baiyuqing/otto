//! Persisted envelope decoding and merging tests.

use super::*;
use otto_core::approval::{ReviewMetadata, ReviewStatus};
use serde_json::{Value, json};

/// A pending request envelope in the current wire schema.
fn envelope() -> Value {
    json!({
        "options": [],
        "schema_version": 1,
        "id": "a1",
        "revision": 1,
        "kind": "authorization",
        "authority": "bounded",
        "scope": {"workspace": "/w", "session_id": "s", "task_id": "", "run_id": ""},
        "subject": {
            "tool_call_id": "",
            "source": "sandbox",
            "id": "operation",
            "version": "1",
            "details": "exact command"
        },
        "title": "Review fixture",
        "reason": "scope",
        "persistent": false,
        "blocking": true,
        "created_at": 100,
        "expires_at": null,
        "state": "pending",
        "decision": null,
        "application": "not_started",
        "application_error": ""
    })
}

fn with_review(review: Value) -> String {
    let mut body = envelope();
    body["review"] = review;
    body.to_string()
}

#[test]
fn a_body_that_is_not_an_object_names_the_expected_envelope() {
    let error = match serde_json::from_str::<PersistedFields>("[]") {
        Ok(_) => panic!("a sequence is not an envelope"),
        Err(error) => error.to_string(),
    };
    assert_eq!(
        error,
        "invalid type: sequence, expected a persisted approval envelope at line 1 column 0"
    );
    assert!(matches!(
        decode_persisted("[]"),
        Err(Error::Invalid("invalid persisted approval envelope"))
    ));
}

#[test]
fn a_null_review_decodes_as_absent_and_unknown_review_fields_are_dropped() {
    let request = decode_persisted(&with_review(Value::Null)).unwrap();
    assert_eq!(request.review, None);
    let request = decode_persisted(&with_review(json!({
        "status": "queued",
        "assessment": null,
        "settings_revision": 3,
        "evidence_digest": "evidence",
        "policy_digest": "policy",
        "future_field": "ignored"
    })))
    .unwrap();
    assert_eq!(
        request.review,
        Some(ReviewMetadata {
            status: ReviewStatus::Queued,
            assessment: None,
            settings_revision: 3,
            evidence_digest: "evidence".into(),
            policy_digest: "policy".into(),
        })
    );
}

#[test]
fn merging_keeps_unknown_review_fields_of_the_stored_body() {
    let body = with_review(json!({
        "status": "queued",
        "assessment": null,
        "settings_revision": 3,
        "evidence_digest": "evidence",
        "policy_digest": "policy",
        "future_field": "kept"
    }));
    let mut next = decode_persisted(&body).unwrap();
    next.review.as_mut().unwrap().status = ReviewStatus::HumanRequired;
    let merged: Value = serde_json::from_str(&merge_persisted(&body, &next).unwrap()).unwrap();
    assert_eq!(
        merged["review"],
        json!({
            "status": "human_required",
            "assessment": null,
            "settings_revision": 3,
            "evidence_digest": "evidence",
            "policy_digest": "policy",
            "future_field": "kept"
        })
    );
}

#[test]
fn merging_review_metadata_into_a_body_with_a_null_review_writes_the_new_review() {
    let body = with_review(Value::Null);
    let mut next = decode_persisted(&body).unwrap();
    next.review = Some(ReviewMetadata {
        status: ReviewStatus::Queued,
        assessment: None,
        settings_revision: 3,
        evidence_digest: "evidence".into(),
        policy_digest: "policy".into(),
    });
    let merged = merge_persisted(&body, &next).unwrap();
    assert_eq!(decode_persisted(&merged).unwrap(), next);
    let merged: Value = serde_json::from_str(&merged).unwrap();
    assert_eq!(
        merged["review"],
        json!({
            "status": "queued",
            "assessment": null,
            "settings_revision": 3,
            "evidence_digest": "evidence",
            "policy_digest": "policy"
        })
    );
}
