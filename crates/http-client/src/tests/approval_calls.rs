//! Tests for the shared approval queue, approval mode, approval dialogue and
//! in-turn approval decision calls.

use otto_core::approval::ApprovalMode;

use super::*;

/// `shared_approval` maps each ACP `_otto/approvals/*` method to its HTTP
/// route and returns the response body as JSON.
#[tokio::test]
async fn shared_approval_routes_each_method_and_returns_the_body() {
    let (client, seen, _dir) = stub(|method, target| {
        let body = match (method, target) {
            ("GET", "/v1/approvals?session_id=s1") => r#"{"requests":[],"cursor":3}"#,
            ("GET", "/v1/approvals/a1?session_id=s1") => r#"{"id":"a1","revision":2}"#,
            ("GET", "/v1/sessions/s1/approval-events?session_id=s1&after=4") => r#"[{"cursor":5}]"#,
            ("POST", "/v1/approvals/a1/decision") => r#"{"id":"a1","state":"approved"}"#,
            ("POST", "/v1/approvals/a1/withdraw") => r#"{"id":"a1","state":"withdrawn"}"#,
            _ => {
                return json_body(
                    StatusCode::NOT_FOUND,
                    r#"{"error":{"code":"approval_not_found","message":"no such approval"}}"#,
                );
            }
        };
        json_body(StatusCode::OK, body)
    });
    let call = |method: &'static str, id: &'static str, after: i64| {
        let client = client.clone();
        async move {
            client
                .shared_approval(method, "s1", id, 2, "approve", "looks fine", after)
                .await
        }
    };
    assert_eq!(
        call("_otto/approvals/list", "", 0).await.unwrap(),
        json!({"requests":[],"cursor":3})
    );
    assert_eq!(
        call("_otto/approvals/get", "a1", 0).await.unwrap(),
        json!({"id":"a1","revision":2})
    );
    assert_eq!(
        call("_otto/approvals/watch", "", 4).await.unwrap(),
        json!([{"cursor":5}])
    );
    assert_eq!(
        call("_otto/approvals/decide", "a1", 0).await.unwrap(),
        json!({"id":"a1","state":"approved"})
    );
    assert_eq!(
        call("_otto/approvals/withdraw", "a1", 0).await.unwrap(),
        json!({"id":"a1","state":"withdrawn"})
    );
    let error = call("_otto/approvals/get", "gone", 0).await.unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 404, code, .. } if code == "approval_not_found"),
        "{error}"
    );
    let lines: Vec<String> = (0..5).map(|index| request(&seen, index).0).collect();
    assert_eq!(
        lines,
        [
            "GET /v1/approvals?session_id=s1",
            "GET /v1/approvals/a1?session_id=s1",
            "GET /v1/sessions/s1/approval-events?session_id=s1&after=4",
            "POST /v1/approvals/a1/decision",
            "POST /v1/approvals/a1/withdraw",
        ]
    );
    let decision =
        json!({"session_id":"s1","revision":2,"option_id":"approve","feedback":"looks fine"});
    assert_eq!(request(&seen, 3).1, decision);
    assert_eq!(request(&seen, 4).1, decision);
}

/// `GET` reads the mode, `PUT` sends `{"mode"}`; a reply without `mode`
/// from an older server means AUTO when `automatic` is true, else MANUAL.
#[tokio::test]
async fn approval_mode_reads_and_sets_the_mode_and_reads_the_legacy_boolean() {
    let (client, seen, _dir) = stub(|method, target| match (method, target) {
        ("GET", "/v1/sessions/s1/approval-mode") => {
            json_body(StatusCode::OK, r#"{"automatic":true,"mode":"yolo"}"#)
        }
        ("PUT", "/v1/sessions/s1/approval-mode") => {
            json_body(StatusCode::OK, r#"{"automatic":false,"mode":"manual"}"#)
        }
        ("GET", "/v1/sessions/old/approval-mode") => {
            json_body(StatusCode::OK, r#"{"automatic":false}"#)
        }
        _ => json_body(
            StatusCode::NOT_FOUND,
            r#"{"error":{"code":"not_found","message":"session not found"}}"#,
        ),
    });
    assert_eq!(
        client.approval_mode("s1", None).await.unwrap(),
        ApprovalMode::Yolo
    );
    assert_eq!(
        client
            .approval_mode("s1", Some(ApprovalMode::Manual))
            .await
            .unwrap(),
        ApprovalMode::Manual
    );
    assert_eq!(
        client.approval_mode("old", None).await.unwrap(),
        ApprovalMode::Manual
    );
    assert_eq!(request(&seen, 0).0, "GET /v1/sessions/s1/approval-mode");
    assert_eq!(
        request(&seen, 1),
        (
            "PUT /v1/sessions/s1/approval-mode".into(),
            json!({"mode":"manual"})
        )
    );
    let error = client.approval_mode("gone", None).await.unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 404, code, .. } if code == "not_found"),
        "{error}"
    );
}

/// `POST /v1/sessions/{id}/approvals/message` returns `null` when no
/// approval waits, otherwise `{"text","queued"}`.
#[tokio::test]
async fn approval_message_posts_the_text_and_decodes_the_reply_or_null() {
    let (client, seen, _dir) = stub(|_, target| match target {
        "/v1/sessions/s1/approvals/message" => json_body(
            StatusCode::OK,
            r#"{"text":"The command runs the test suite.","queued":true}"#,
        ),
        "/v1/sessions/idle/approvals/message" => json_body(StatusCode::OK, "null"),
        _ => json_body(
            StatusCode::CONFLICT,
            r#"{"error":{"code":"approval_failed","message":"dialogue unavailable"}}"#,
        ),
    });
    let reply = client
        .approval_message("s1", "what does it do?")
        .await
        .unwrap()
        .expect("a waiting approval answers");
    assert_eq!(
        (reply.text.as_str(), reply.queued, reply.input_id),
        ("The command runs the test suite.", true, None)
    );
    assert_eq!(
        request(&seen, 0),
        (
            "POST /v1/sessions/s1/approvals/message".into(),
            json!({"text":"what does it do?"})
        )
    );
    assert!(
        client
            .approval_message("idle", "why?")
            .await
            .unwrap()
            .is_none()
    );
    let error = client.approval_message("busy", "why?").await.unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 409, code, .. } if code == "approval_failed"),
        "{error}"
    );
}

/// `POST /v1/sessions/{id}/approvals/{approval_id}` carries
/// `{"decision":"allow"}` or `{"decision":"deny"}`; a second decision is
/// `409 approval_decided`.
#[tokio::test]
async fn decide_approval_posts_allow_or_deny_and_reports_a_decided_approval() {
    let (client, seen, _dir) = stub(|_, target| {
        if target.ends_with("/decided") {
            json_body(
                StatusCode::CONFLICT,
                r#"{"error":{"code":"approval_decided","message":"already decided"}}"#,
            )
        } else {
            json_body(StatusCode::OK, r#"{"decision":"allow"}"#)
        }
    });
    client.decide_approval("s1", "ap1", true).await.unwrap();
    client.decide_approval("s1", "ap2", false).await.unwrap();
    assert_eq!(
        request(&seen, 0),
        (
            "POST /v1/sessions/s1/approvals/ap1".into(),
            json!({"decision":"allow"})
        )
    );
    assert_eq!(
        request(&seen, 1),
        (
            "POST /v1/sessions/s1/approvals/ap2".into(),
            json!({"decision":"deny"})
        )
    );
    let error = client
        .decide_approval("s1", "decided", true)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 409, code, message }
            if code == "approval_decided" && message == "already decided"),
        "{error}"
    );
}
