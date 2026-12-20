//! Retry backoff, transport-failure classification, settlement mapping and
//! API-key redaction of the Claude transport.
use super::{Backoff, Client, RETRY_POLICY, TRANSPORT_RETRY_REASON, error_chain, provider_failure};
use super::{http, request, response, trusted_test_client};
use otto_core::model::{
    EffectCertainty, OperationDisposition, OperationOutcome, OperationStopReason,
};
use otto_core::operation::OperationControl;
use otto_core::provider::{Provider, ProviderError, ProviderSettlement, StreamEvent};
use otto_faults::http::{Script, Step};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn outcome(
    disposition: OperationDisposition,
    effect_certainty: EffectCertainty,
    stop_reason: Option<OperationStopReason>,
) -> OperationOutcome {
    OperationOutcome {
        disposition,
        effect_certainty,
        stop_reason,
    }
}

#[test]
fn retry_backoff_is_one_two_four_seconds_without_jitter() {
    let delays: Vec<_> = (1..=4)
        .map(|failures| {
            crate::retry::next_delay(
                RETRY_POLICY,
                failures,
                None,
                Duration::MAX,
                Duration::from_secs(1),
                &mut Backoff,
            )
        })
        .collect();
    assert_eq!(
        delays,
        [
            Some(Duration::from_secs(1)),
            Some(Duration::from_secs(2)),
            Some(Duration::from_secs(4)),
            None,
        ]
    );
}

#[derive(Debug)]
struct Layer(&'static str, Option<Box<Layer>>);
impl std::fmt::Display for Layer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}
impl std::error::Error for Layer {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.1
            .as_deref()
            .map(|cause| cause as &(dyn std::error::Error + 'static))
    }
}

#[test]
fn error_chain_joins_every_cause_with_colons() {
    assert_eq!(error_chain(&Layer("root", None)), "root");
    let chain = Layer(
        "outer",
        Some(Box::new(Layer(
            "middle",
            Some(Box::new(Layer("root", None))),
        ))),
    );
    assert_eq!(error_chain(&chain), "outer: middle: root");
}

/// A control whose stop reason is fixed for the whole test.
struct Fixed(CancellationToken, Option<OperationStopReason>);
impl OperationControl for Fixed {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.0
    }
    fn remaining(&self) -> Option<Duration> {
        None
    }
    fn stop_reason(&self) -> Option<OperationStopReason> {
        self.1
    }
}

#[test]
fn provider_failure_maps_stops_and_transport_loss_by_attempts_and_certainty() {
    use EffectCertainty::{Completed, NotStarted, Unknown};
    use OperationDisposition::{Cancelled, DeadlineExceeded, Error, Interrupted};
    use OperationStopReason::{Deadline, TransportLost, UserCancellation};
    let cases = [
        // A stop before any request is NotStarted whatever the caller passed.
        (
            Some(UserCancellation),
            0,
            Unknown,
            outcome(Cancelled, NotStarted, Some(UserCancellation)),
        ),
        // A stop after a request was sent leaves the effect unknown.
        (
            Some(Deadline),
            2,
            NotStarted,
            outcome(DeadlineExceeded, Unknown, Some(Deadline)),
        ),
        // No stop: an unknown effect after a sent request is a lost transport.
        (
            None,
            1,
            Unknown,
            outcome(Interrupted, Unknown, Some(TransportLost)),
        ),
        // No request was sent, so no transport can have been lost.
        (None, 0, Unknown, outcome(Error, Unknown, None)),
        (None, 0, NotStarted, outcome(Error, NotStarted, None)),
        (None, 3, Completed, outcome(Error, Completed, None)),
    ];
    for (stop, attempts, certainty, expected) in cases {
        let control = Fixed(CancellationToken::new(), stop);
        let settlement: ProviderSettlement = provider_failure(
            ProviderError::Other("fixture failure".into()),
            attempts,
            certainty,
            &control,
        );
        assert_eq!(
            settlement.outcome, expected,
            "{stop:?} {attempts} {certainty:?}"
        );
        assert_eq!(settlement.attempts, attempts);
        assert_eq!(
            settlement.result.unwrap_err().to_string(),
            "fixture failure"
        );
    }
}

#[tokio::test]
async fn message_redirect_is_not_followed_or_retried_and_leaves_the_effect_unknown() {
    let target = http::spawn(|_| response(200, super::STREAM)).await;
    let location = format!("{}/v1/messages", target.url);
    let source = http::spawn(move |_| {
        format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    })
    .await;
    let client = trusted_test_client(&source.url, "fixture-key", "2026-10-21", "");
    let cancel = CancellationToken::new();
    let mut retries = Vec::new();
    let settlement = tokio::time::timeout(
        Duration::from_secs(10),
        client.complete(
            &request(),
            &mut |event| {
                if let StreamEvent::Retry { reason, .. } = event {
                    retries.push(reason);
                    // Ends the operation instead of waiting for the backoff.
                    cancel.cancel();
                }
            },
            &cancel,
        ),
    )
    .await
    .expect("redirect settles");
    assert!(retries.is_empty(), "{retries:?}");
    assert_eq!(settlement.attempts, 1);
    assert_eq!(source.count(), 1);
    assert_eq!(target.count(), 0);
    assert_eq!(
        settlement.outcome,
        outcome(
            OperationDisposition::Interrupted,
            EffectCertainty::Unknown,
            Some(OperationStopReason::TransportLost),
        )
    );
    let message = settlement.result.unwrap_err().to_string();
    assert!(
        message.starts_with("send chat completion request: "),
        "{message}"
    );
    assert!(
        message.ends_with(": provider redirects are disabled"),
        "{message}"
    );
}

#[tokio::test]
async fn reset_stream_body_is_a_retryable_interruption() {
    let start = super::STREAM.split_inclusive("\n\n").next().unwrap();
    let server = http::spawn_scripted(vec![Script::new(vec![
        Step::Head {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
        },
        Step::Chunk(start.as_bytes().to_vec()),
        Step::Flush,
        Step::Stall(Some(Duration::from_millis(100))),
        Step::Reset,
    ])])
    .await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    let cancel = CancellationToken::new();
    let mut retries = Vec::new();
    let settlement = tokio::time::timeout(
        Duration::from_secs(10),
        client.complete(
            &request(),
            &mut |event| {
                if let StreamEvent::Retry {
                    attempt,
                    delay,
                    reason,
                    interrupted_output,
                    ..
                } = event
                {
                    retries.push((attempt, delay, reason, interrupted_output));
                    // Ends the operation instead of waiting for the backoff.
                    cancel.cancel();
                }
            },
            &cancel,
        ),
    )
    .await
    .expect("interrupted stream settles");
    assert_eq!(
        retries,
        [(
            2,
            Duration::from_secs(1),
            TRANSPORT_RETRY_REASON.to_owned(),
            false
        )]
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(server.count(), 1);
    assert!(matches!(settlement.result, Err(ProviderError::Cancelled)));
    assert_eq!(
        settlement.outcome,
        outcome(
            OperationDisposition::Cancelled,
            EffectCertainty::Unknown,
            Some(OperationStopReason::UserCancellation),
        )
    );
}

/// Reports a deadline once its token is cancelled, and no stop before.
struct LateDeadline(CancellationToken);
impl OperationControl for LateDeadline {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.0
    }
    fn remaining(&self) -> Option<Duration> {
        None
    }
    fn stop_reason(&self) -> Option<OperationStopReason> {
        self.0
            .is_cancelled()
            .then_some(OperationStopReason::Deadline)
    }
}

#[tokio::test]
async fn deadline_during_dispatch_is_deadline_exceeded_not_cancellation() {
    let url = http::spawn_hanging().await;
    let client = trusted_test_client(&url, "fixture-key", "2026-10-21", "");
    let control = LateDeadline(CancellationToken::new());
    let token = control.0.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        token.cancel();
    });
    let settlement = tokio::time::timeout(
        Duration::from_secs(10),
        client.complete(&request(), &mut |_| {}, &control),
    )
    .await
    .expect("deadline settles");
    assert!(
        matches!(settlement.result, Err(ProviderError::DeadlineExceeded)),
        "{:?}",
        settlement.result.as_ref().err()
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.outcome,
        outcome(
            OperationDisposition::DeadlineExceeded,
            EffectCertainty::Unknown,
            Some(OperationStopReason::Deadline),
        )
    );
}

#[test]
fn redaction_uses_stars_only_for_secrets_shorter_than_the_marker() {
    // "[REDACTED]" is 10 bytes.
    for (key, workspace, expected) in [
        ("short", "ws-1", "key ***** workspace **** key *****"),
        ("fixture-10", "", "key [REDACTED] workspace  key [REDACTED]"),
        (
            "fixture-secret",
            "fixture-workspace",
            "key [REDACTED] workspace [REDACTED] key [REDACTED]",
        ),
    ] {
        assert_eq!(key.len() < 10, key == "short");
        let client: Client =
            trusted_test_client("https://api.anthropic.com", key, "2026-10-21", workspace);
        let error = client.safe_error(ProviderError::Other(format!(
            "key {key} workspace {workspace} key {key}"
        )));
        assert_eq!(error.to_string(), expected);
    }
}
