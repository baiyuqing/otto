//! Tests for HTTP error-body classification, the error-body size bound,
//! failure settlement classification and the hardened HTTP client.

use super::retry::FAST_RETRY_POLICY;
use super::*;
use otto_core::model::{OperationDisposition, OperationOutcome};
use testserver::{Script, Step};

/// The error body is read only up to 64 KiB (`MAX_ERROR_BODY_BYTES`).
const ERROR_BODY_LIMIT: usize = 64 * 1024;

#[test]
fn the_backend_advertises_responses_v2_remote_compaction() {
    let client = Client::new(static_tokens("token"), "acct-1");
    assert_eq!(
        Provider::capabilities(&client),
        ProviderCapabilities {
            remote_compaction: RemoteCompactionSupport::ResponsesV2,
        }
    );
}

#[test]
fn every_allowlisted_compaction_code_and_param_is_reported() {
    for code in [
        "unsupported_value",
        "unsupported_parameter",
        "invalid_value",
        "invalid_type",
        "missing_required_parameter",
        "context_length_exceeded",
        "model_not_found",
    ] {
        let body = format!(r#"{{"error":{{"code":"{code}"}}}}"#);
        assert_eq!(
            HttpErrorDetails::parse(body.as_bytes()).compaction_bad_request(),
            format!("chatgpt responses HTTP 400; code={code}"),
            "{code}"
        );
    }
    for param in ["input", "model", "compaction_trigger", "context_management"] {
        let body = format!(r#"{{"error":{{"param":"{param}"}}}}"#);
        assert_eq!(
            HttpErrorDetails::parse(body.as_bytes()).compaction_bad_request(),
            format!("chatgpt responses HTTP 400; param={param}"),
            "{param}"
        );
    }
}

/// A 400 body whose only classified content is the policy-capacity code,
/// padded with a JSON string to exactly `length` bytes.
fn policy_capacity_body(length: usize) -> String {
    let prefix = r#"{"error":{"code":"policy_capacity_unavailable"},"pad":""#;
    let suffix = r#""}"#;
    let pad = length - prefix.len() - suffix.len();
    format!("{prefix}{}{suffix}", "x".repeat(pad))
}

async fn complete_against(server: &testserver::Server) -> ProviderSettlement {
    let client = trusted_test_client(&server.url, static_tokens("token"), "acct-1");
    complete(&client, &Request::default()).await.0
}

/// A body at the 64 KiB bound is classified; one byte more is not read, so
/// the status-only error is returned. The bound applies to the declared
/// `Content-Length` and to the bytes of a chunked body.
#[tokio::test]
async fn the_error_body_is_classified_up_to_exactly_64_kib() {
    for (length, chunked, policy_capacity) in [
        (ERROR_BODY_LIMIT, false, true),
        (ERROR_BODY_LIMIT + 1, false, false),
        (ERROR_BODY_LIMIT, true, true),
        (ERROR_BODY_LIMIT + 1, true, false),
    ] {
        let body = policy_capacity_body(length);
        assert_eq!(body.len(), length);
        let server = if chunked {
            let (first, second) = body.as_bytes().split_at(length / 2);
            testserver::spawn_scripted(vec![Script::new(vec![
                Step::Head {
                    status: 400,
                    headers: vec![("Content-Type".into(), "application/json".into())],
                },
                Step::Chunk(first.to_vec()),
                Step::Chunk(second.to_vec()),
                Step::Close,
            ])])
            .await
        } else {
            testserver::spawn(move |_| testserver::status_response(400, &body)).await
        };
        let settlement = complete_against(&server).await;
        let case = format!("length {length}, chunked {chunked}");
        if policy_capacity {
            assert!(
                matches!(
                    settlement.result,
                    Err(ProviderError::PolicyCapacityUnavailable)
                ),
                "{case}: {:?}",
                settlement.result
            );
        } else {
            assert_eq!(
                settlement.result.unwrap_err().to_string(),
                "chatgpt responses HTTP 400",
                "{case}"
            );
        }
        assert_eq!(settlement.attempts, 1, "{case}");
        assert_eq!(
            settlement.outcome.effect_certainty,
            EffectCertainty::Completed,
            "{case}"
        );
        assert_eq!(server.count(), 1, "{case}");
    }
}

/// After a retried attempt the request may have run, so a later definitive
/// failure still reports an unknown effect.
#[tokio::test]
async fn a_failure_after_a_retry_reports_an_unknown_effect() {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let server = testserver::spawn(move |_| {
        if count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            testserver::status_response(503, "")
        } else {
            testserver::status_response(400, "")
        }
    })
    .await;
    let client = trusted_test_client(&server.url, static_tokens("token"), "acct-1")
        .with_retry_policy(FAST_RETRY_POLICY);
    let (settlement, events) = complete(&client, &Request::default()).await;
    assert_eq!(
        settlement.result.unwrap_err().to_string(),
        "chatgpt responses HTTP 400"
    );
    assert_eq!(settlement.attempts, 2);
    assert_eq!(
        settlement.outcome,
        OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: None,
        }
    );
    assert_eq!(
        events,
        vec![StreamEvent::Retry {
            attempt: 2,
            max_attempts: 7,
            delay: Duration::from_millis(1),
            reason: "HTTP 503".into(),
            interrupted_output: false,
        }]
    );
    assert_eq!(server.count(), 2);
}

/// A header value that cannot be encoded is a request-construction error,
/// not a transport failure, so it is returned on the first attempt.
#[tokio::test]
async fn a_request_construction_error_is_not_retried() {
    let server = testserver::spawn(|_| sse_response(CANNED_STREAM)).await;
    let client = trusted_test_client(&server.url, static_tokens("fixture\ntoken"), "acct-1")
        .with_retry_policy(FAST_RETRY_POLICY);
    let (settlement, events) = complete(&client, &Request::default()).await;
    assert_eq!(
        settlement.result.unwrap_err().to_string(),
        "chatgpt request failed"
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::Unknown
    );
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(server.count(), 0);
}

/// The production client refuses redirects; the test read-timeout client is
/// not used here, so this covers the client built for every real request.
#[tokio::test]
async fn the_default_client_does_not_follow_a_redirect() {
    let target = testserver::spawn(|_| testserver::status_response(400, "unreachable")).await;
    let location = format!("{}/responses", target.url);
    let source = testserver::spawn(move |_| testserver::redirect_response(307, &location)).await;
    let client = trusted_test_client(&source.url, static_tokens("token"), "acct-1")
        .with_retry_policy(FAST_RETRY_POLICY);
    let (settlement, _) = complete(&client, &model_request()).await;
    assert_eq!(
        settlement.result.unwrap_err().to_string(),
        "chatgpt responses HTTP 307"
    );
    assert_eq!(source.count(), 1);
    assert_eq!(target.count(), 0);
}

#[test]
fn a_failure_without_a_stop_is_transport_lost_only_after_a_dispatched_attempt() {
    let running = CancellationToken::new();
    let cases = [
        (
            1,
            EffectCertainty::Unknown,
            OperationOutcome {
                disposition: OperationDisposition::Interrupted,
                effect_certainty: EffectCertainty::Unknown,
                stop_reason: Some(OperationStopReason::TransportLost),
            },
        ),
        (
            0,
            EffectCertainty::Unknown,
            OperationOutcome {
                disposition: OperationDisposition::Error,
                effect_certainty: EffectCertainty::Unknown,
                stop_reason: None,
            },
        ),
        (
            1,
            EffectCertainty::Completed,
            OperationOutcome {
                disposition: OperationDisposition::Error,
                effect_certainty: EffectCertainty::Completed,
                stop_reason: None,
            },
        ),
        (
            0,
            EffectCertainty::NotStarted,
            OperationOutcome {
                disposition: OperationDisposition::Error,
                effect_certainty: EffectCertainty::NotStarted,
                stop_reason: None,
            },
        ),
    ];
    for (attempts, certainty, want) in cases {
        let settlement = chatgpt_failure(
            ProviderError::Other("fixture failure".into()),
            attempts,
            certainty,
            &running,
        );
        let case = format!("{attempts} attempts, {certainty:?}");
        assert_eq!(settlement.outcome, want, "{case}");
        assert_eq!(settlement.attempts, attempts, "{case}");
        assert_eq!(
            settlement.result.unwrap_err().to_string(),
            "fixture failure",
            "{case}"
        );
    }
}

#[test]
fn a_failure_after_a_stop_reports_the_stop_reason() {
    let settlement = chatgpt_failure(
        ProviderError::DeadlineExceeded,
        2,
        EffectCertainty::Completed,
        &StoppedControl::deadline(),
    );
    assert_eq!(
        settlement.outcome,
        OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: Some(OperationStopReason::Deadline),
        }
    );
    assert_eq!(settlement.attempts, 2);
}

#[test]
fn a_stop_maps_to_its_provider_error() {
    assert!(matches!(
        stop_error(&StoppedControl::deadline()),
        Some(ProviderError::DeadlineExceeded)
    ));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        stop_error(&cancelled),
        Some(ProviderError::Cancelled)
    ));
    assert!(stop_error(&CancellationToken::new()).is_none());
}
