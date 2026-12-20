//! Tests for the model-list size bound, key redaction length rule, the idle
//! deadline of the first body read, and settlement classification of
//! terminal errors.

use super::*;
use crate::origin_tests::TimedControl;
use otto_core::model::OperationDisposition;
use otto_faults::http::{Script, Step};

#[tokio::test]
async fn list_models_accepts_a_body_of_exactly_the_size_limit() {
    // Valid JSON padded with whitespace before the closing brace.
    let mut body = String::from(r#"{"data":[{"id":"b"},{"id":"a"},{"id":"b"}]"#);
    body.push_str(&" ".repeat(MAX_MODELS_BODY - body.len() - 1));
    body.push('}');
    assert_eq!(body.len(), MAX_MODELS_BODY);
    let server = spawn_server(move |_head, _body| http_response(200, &[], &body)).await;
    let client = trusted_test_client(&server.url, "key");
    let ids = client.list_models(&CancellationToken::new()).await.unwrap();
    assert_eq!(ids, ["a", "b"]);
}

#[test]
fn a_key_as_long_as_the_marker_is_replaced_by_the_marker() {
    // `[REDACTED]` is 10 bytes. Only a shorter key is replaced by stars.
    for (key, want) in [
        ("0123456789", "key [REDACTED] end"),
        ("0123456789a", "key [REDACTED] end"),
        ("012345678", "key ********* end"),
    ] {
        let client = Client::new("http://127.0.0.1:1", key);
        let error = client.safe_error(ProviderError::Other(format!("key {key} end")));
        assert_eq!(error.to_string(), want, "key {key:?}");
    }
}

#[tokio::test]
async fn a_first_body_chunk_within_the_idle_timeout_is_accepted() {
    // The head arrives at once and the first body bytes 200 ms later, well
    // inside the 10 s model-output idle bound.
    let script = Script::new(vec![
        Step::Head {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
        },
        Step::Flush,
        Step::Stall(Some(Duration::from_millis(200))),
        Step::Sse(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.into()),
        Step::Sse("[DONE]".into()),
        Step::Close,
    ]);
    let server = http::spawn_scripted(vec![script]).await;
    let client =
        trusted_test_client(&server.url, "key").with_model_idle_timeout(Duration::from_secs(10));
    let mut events = Vec::new();
    let mut emit = |event| events.push(event);
    let settlement = client
        .complete(&model_request(), &mut emit, &CancellationToken::new())
        .await;
    assert!(settlement.result.is_ok(), "{:?}", settlement.result.err());
    assert_eq!(settlement.attempts, 1);
    assert_eq!(server.count(), 1);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, StreamEvent::Retry { .. }))
    );
}

#[tokio::test]
async fn an_http_500_settles_as_a_completed_error() {
    let server = spawn_server(|_head, _body| http_response(500, &[], "server fault")).await;
    let settlement = trusted_test_client(&server.url, "key")
        .complete(&model_request(), &mut |_| {}, &CancellationToken::new())
        .await;
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.result.unwrap_err().to_string(),
        "OpenAI-compatible HTTP 500: server fault"
    );
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::Completed
    );
    assert_eq!(settlement.outcome.disposition, OperationDisposition::Error);
    assert_eq!(settlement.outcome.stop_reason, None);
}

#[tokio::test]
async fn a_refused_redirect_after_dispatch_settles_as_a_lost_transport() {
    // The send error carries the `send chat completion request:` prefix: the
    // request reached the endpoint, so its effect is unknown.
    let server = spawn_server(|_head, _body| {
        http_response(302, &[("Location", "/elsewhere/chat/completions")], "")
    })
    .await;
    let settlement = trusted_test_client(&server.url, "key")
        .complete(&model_request(), &mut |_| {}, &CancellationToken::new())
        .await;
    assert_eq!(settlement.attempts, 1);
    assert_eq!(server.count(), 1);
    let message = settlement.result.unwrap_err().to_string();
    assert!(
        message.starts_with("send chat completion request:"),
        "{message}"
    );
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::Unknown
    );
    assert_eq!(
        settlement.outcome.stop_reason,
        Some(OperationStopReason::TransportLost)
    );
    assert_eq!(
        settlement.outcome.disposition,
        OperationDisposition::Interrupted
    );
}

#[tokio::test]
async fn a_deadline_during_an_unanswered_request_reports_deadline_exceeded() {
    let base_url = http::spawn_hanging().await;
    let control = Arc::new(TimedControl::new(None));
    let stopper = Arc::clone(&control);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        stopper.stop(OperationStopReason::Deadline);
    });
    let settlement = tokio::time::timeout(
        Duration::from_secs(10),
        trusted_test_client(&base_url, "key").complete(&model_request(), &mut |_| {}, &*control),
    )
    .await
    .expect("the deadline stop ends the call");
    assert_eq!(settlement.attempts, 1);
    let error = settlement.result.unwrap_err();
    assert!(
        matches!(error, ProviderError::DeadlineExceeded),
        "{error:?}"
    );
    assert_eq!(
        settlement.outcome.stop_reason,
        Some(OperationStopReason::Deadline)
    );
    assert_eq!(
        settlement.outcome.disposition,
        OperationDisposition::DeadlineExceeded
    );
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::Unknown
    );
}
