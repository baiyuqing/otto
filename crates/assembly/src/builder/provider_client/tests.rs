//! Provider client dispatch: forwarded capabilities, the stop settlements of
//! a stopped or overdue call, and the request sizer of a real client.

use super::*;
use otto_core::model::{EffectCertainty, OperationDisposition, OperationOutcome, Role};
use otto_core::provider::{ProviderCapabilities, RemoteCompactionSupport};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A provider that declares remote compaction, so a forwarded capability set
/// differs from the default one.
struct RemoteCompacting;

#[async_trait::async_trait]
impl Provider for RemoteCompacting {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            remote_compaction: RemoteCompactionSupport::ResponsesV2,
        }
    }

    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        _control: &dyn OperationControl,
    ) -> ProviderSettlement {
        unreachable!("the capability tests send no request")
    }
}

/// Starts once, then waits past its cancellation without returning, so only
/// the cancellation grace of `complete_with_timeout` ends the call.
struct Uncooperative {
    polls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Provider for Uncooperative {
    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        self.polls.fetch_add(1, Ordering::SeqCst);
        control.cancellation_token().cancelled().await;
        std::future::pending().await
    }
}

fn remote_compaction() -> ProviderCapabilities {
    ProviderCapabilities {
        remote_compaction: RemoteCompactionSupport::ResponsesV2,
    }
}

#[test]
fn a_scripted_client_reports_the_capabilities_of_its_provider() {
    let client = ProviderClient::Scripted(Arc::new(RemoteCompacting));
    assert_eq!(client.capabilities(), remote_compaction());
    assert_eq!(
        ProviderClient::Unavailable.capabilities(),
        ProviderCapabilities::default()
    );
}

#[test]
fn an_observed_provider_reports_the_capabilities_of_the_provider_it_wraps() {
    let inner = RemoteCompacting;
    let observed = ObservedProvider {
        inner: &inner,
        observer: &otto_core::diagnostics::Noop,
    };
    assert_eq!(observed.capabilities(), remote_compaction());
}

#[test]
fn a_deadline_stop_settles_as_deadline_exceeded_and_other_stops_as_cancelled() {
    let deadline = provider_stop_settlement(OperationStopReason::Deadline);
    assert!(
        matches!(deadline.result, Err(ProviderError::DeadlineExceeded)),
        "{:?}",
        deadline.result
    );
    assert_eq!(deadline.attempts, 0);
    assert_eq!(
        deadline.outcome,
        OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::NotStarted,
            stop_reason: Some(OperationStopReason::Deadline),
        }
    );
    for reason in [
        OperationStopReason::UserCancellation,
        OperationStopReason::Shutdown,
        OperationStopReason::Migration,
    ] {
        let stopped = provider_stop_settlement(reason);
        assert!(
            matches!(stopped.result, Err(ProviderError::Cancelled)),
            "{reason:?}: {:?}",
            stopped.result
        );
        assert_eq!(stopped.attempts, 0);
        assert_eq!(stopped.outcome.stop_reason, Some(reason));
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_still_running_after_its_deadline_and_grace_settles_as_deadline_exceeded() {
    let polls = Arc::new(AtomicUsize::new(0));
    let provider = Uncooperative {
        polls: Arc::clone(&polls),
    };
    let parent = Control::new(Deadline::unlimited());
    let mut emit = |_| {};
    let request = Request::default();
    let complete = complete_with_timeout(
        &provider,
        &request,
        &mut emit,
        &parent,
        Some(Duration::from_secs(2)),
        Duration::from_secs(3),
    );
    tokio::pin!(complete);
    assert!(
        tokio::time::timeout(Duration::ZERO, &mut complete)
            .await
            .is_err()
    );
    tokio::time::advance(Duration::from_secs(5)).await;
    let settlement = complete.await;

    assert_eq!(polls.load(Ordering::SeqCst), 1);
    assert!(
        matches!(settlement.result, Err(ProviderError::DeadlineExceeded)),
        "{:?}",
        settlement.result
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.outcome,
        OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: Some(OperationStopReason::Deadline),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_call_still_running_after_its_grace_settles_as_cancelled() {
    let polls = Arc::new(AtomicUsize::new(0));
    let provider = Uncooperative {
        polls: Arc::clone(&polls),
    };
    let parent = Control::new(Deadline::unlimited());
    let mut emit = |_| {};
    let request = Request::default();
    let complete = complete_with_timeout(
        &provider,
        &request,
        &mut emit,
        &parent,
        None,
        Duration::from_secs(3),
    );
    tokio::pin!(complete);
    assert!(
        tokio::time::timeout(Duration::ZERO, &mut complete)
            .await
            .is_err()
    );
    parent.stop(OperationStopReason::UserCancellation);
    tokio::time::advance(Duration::from_secs(3)).await;
    let settlement = complete.await;

    assert_eq!(polls.load(Ordering::SeqCst), 1);
    assert!(
        matches!(settlement.result, Err(ProviderError::Cancelled)),
        "{:?}",
        settlement.result
    );
    assert_eq!(settlement.attempts, 1);
    assert_eq!(
        settlement.outcome,
        OperationOutcome {
            disposition: OperationDisposition::Cancelled,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: Some(OperationStopReason::UserCancellation),
        }
    );
}

#[tokio::test]
async fn a_compat_client_sizes_requests_with_its_own_wire_encoder() {
    let endpoint = otto_config::endpoint::TrustedEndpoint::authorize(
        "https://gw.example.com/v1",
        "openai-compatible",
        &["https://gw.example.com".into()],
        &[],
    )
    .expect("trusted endpoint");
    let compat = Arc::new(Client::new_trusted(&endpoint, "sk-fixture"));
    let client = ProviderClient::Compat {
        client: Arc::clone(&compat),
        timeout: None,
        cancellation_grace: Duration::from_secs(1),
    };
    let request = Request {
        model: "gpt-test".into(),
        system_prompt: "Answer briefly.".into(),
        messages: vec![Message {
            role: Role::User,
            blocks: vec![Block::text("hello")],
            ..Message::default()
        }],
        ..Request::default()
    };

    let sizer = client.request_sizer().expect("a real client has a sizer");
    let expected = compat
        .serialized_request_size(&request)
        .expect("the compat encoder sizes the request");
    assert!(expected > 0);
    assert_eq!(
        sizer
            .serialized_request_size(&request)
            .expect("the forwarded sizer sizes the request"),
        expected
    );
    assert!(ProviderClient::Unavailable.request_sizer().is_none());
    assert!(
        ProviderClient::Scripted(Arc::new(RemoteCompacting))
            .request_sizer()
            .is_none()
    );
}
