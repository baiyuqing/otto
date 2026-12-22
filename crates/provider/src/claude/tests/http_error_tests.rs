//! Exercise safe Claude HTTP diagnostics through local provider requests.

use super::*;
use otto_core::diagnostics::{HttpErrorBody, HttpFailure, Observer};
use otto_faults::http::{Script, Step};
use std::sync::Mutex;

#[derive(Default)]
struct Reports(Mutex<Vec<HttpFailure>>);

impl Observer for Reports {
    fn http_failure(&self, failure: HttpFailure) {
        self.0.lock().unwrap().push(failure);
    }
}

#[tokio::test]
async fn completion_reports_only_allowlisted_error_details() {
    let body = concat!(
        r#"{"type":"error","error":{"type":"billing_error","details":{"#,
        r#""error_code":"linked_organization_spend_limit_reached","private":"fixture"},"#,
        r#""message":"private body"},"request_id":"private id"}"#,
    );
    let server = http::spawn(move |_| response(402, body)).await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    let reports = Reports::default();
    let result = client
        .complete_observed(&request(), &mut |_| {}, &CancellationToken::new(), &reports)
        .await;
    assert_eq!(result.attempts, 1);
    assert_eq!(
        result.result.unwrap_err().to_string(),
        concat!(
            "Claude HTTP 402; model=fixture-claude; request=completion; ",
            "type=billing_error; code=linked_organization_spend_limit_reached"
        )
    );
    assert_eq!(
        *reports.0.lock().unwrap(),
        [HttpFailure {
            status: 402,
            body: HttpErrorBody::Classified,
            error_type: Some("billing_error"),
            code: Some("linked_organization_spend_limit_reached"),
            param: None,
            remote_compaction: false,
        }]
    );
}

#[tokio::test]
async fn completion_distinguishes_unclassified_error_bodies() {
    for (body, state, summary) in [
        ("", HttpErrorBody::Empty, "empty response body"),
        (
            "private body",
            HttpErrorBody::InvalidJson,
            "response body is not valid JSON",
        ),
        (
            r#"{"error":{"type":"fixture","details":{"error_code":"private_code"}}}"#,
            HttpErrorBody::UnclassifiedJson,
            "no recognized error details in JSON",
        ),
    ] {
        let server = http::spawn(move |_| response(400, body)).await;
        let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
        let reports = Reports::default();
        let result = client
            .complete_observed(&request(), &mut |_| {}, &CancellationToken::new(), &reports)
            .await;
        assert_eq!(
            result.result.unwrap_err().to_string(),
            format!("Claude HTTP 400; model=fixture-claude; request=completion; {summary}")
        );
        let reports = reports.0.lock().unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].body, state);
        assert_eq!(reports[0].error_type, None);
        assert_eq!(reports[0].code, None);
    }
}

#[tokio::test]
async fn completion_handles_oversize_or_incomplete_error_bodies() {
    let head = Step::Head {
        status: 400,
        headers: Vec::new(),
    };
    for (steps, state, suffix) in [
        (
            vec![
                head.clone(),
                Step::DeclareLength((MAX_ERROR_BODY + 1) as u64),
                Step::Close,
            ],
            HttpErrorBody::TooLarge,
            "response body exceeds 32 KiB",
        ),
        (
            vec![
                head.clone(),
                Step::Chunk(vec![b'x'; MAX_ERROR_BODY]),
                Step::Chunk(vec![b'x']),
                Step::Close,
            ],
            HttpErrorBody::TooLarge,
            "response body exceeds 32 KiB",
        ),
        (
            vec![
                head,
                Step::DeclareLength(50),
                Step::Body(b"{}".to_vec()),
                Step::Close,
            ],
            HttpErrorBody::Unreadable,
            "could not read response body",
        ),
    ] {
        let server = http::spawn_scripted(vec![Script::new(steps)]).await;
        let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
        let reports = Reports::default();
        let result = client
            .complete_observed(&request(), &mut |_| {}, &CancellationToken::new(), &reports)
            .await;
        assert_eq!(
            result.result.unwrap_err().to_string(),
            format!("Claude HTTP 400; model=fixture-claude; request=completion; {suffix}")
        );
        assert_eq!(reports.0.lock().unwrap()[0].body, state);
    }
}

#[tokio::test]
async fn model_list_uses_the_same_safe_error_summary() {
    let server = http::spawn(|_| {
        response(
            401,
            r#"{"error":{"type":"authentication_error","message":"private body"}}"#,
        )
    })
    .await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    let error = client
        .list_models(&CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude HTTP 401; request=model list; type=authentication_error"
    );
}
