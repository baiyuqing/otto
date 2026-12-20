//! The scripted provider's own contract: route steps, stop reasons, streamed
//! text and the role of the canned responses.

use super::*;
use otto_core::model::EffectCertainty;
use std::time::Duration;

/// A control that has already stopped for a fixed reason.
struct StoppedControl {
    token: CancellationToken,
    reason: OperationStopReason,
}

impl OperationControl for StoppedControl {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<Duration> {
        Some(Duration::ZERO)
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        Some(self.reason)
    }
}

/// Calls `provider` once with `request` and returns the settlement and the
/// streamed events.
async fn complete(
    provider: &FakeProvider,
    request: &Request,
    control: &dyn OperationControl,
) -> (ProviderSettlement, Vec<StreamEvent>) {
    let mut events = Vec::new();
    let mut sink = |event: StreamEvent| events.push(event);
    let settlement = provider.complete(request, &mut sink, control).await;
    (settlement, events)
}

#[tokio::test]
async fn a_deadline_stop_settles_as_deadline_exceeded() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("unused", Usage::default())]);
    let control = StoppedControl {
        token: CancellationToken::new(),
        reason: OperationStopReason::Deadline,
    };

    let (settlement, events) = complete(&provider, &Request::default(), &control).await;

    assert!(
        matches!(settlement.result, Err(ProviderError::DeadlineExceeded)),
        "{:?}",
        settlement.result
    );
    assert_eq!(
        settlement.outcome.stop_reason,
        Some(OperationStopReason::Deadline)
    );
    assert_eq!(
        settlement.outcome.effect_certainty,
        EffectCertainty::NotStarted
    );
    assert!(events.is_empty(), "{events:?}");
}

#[tokio::test]
async fn a_user_cancellation_settles_as_cancelled() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("unused", Usage::default())]);
    let token = CancellationToken::new();
    token.cancel();

    let (settlement, _) = complete(&provider, &Request::default(), &token).await;

    assert!(
        matches!(settlement.result, Err(ProviderError::Cancelled)),
        "{:?}",
        settlement.result
    );
    assert_eq!(
        settlement.outcome.stop_reason,
        Some(OperationStopReason::UserCancellation)
    );
}

/// The module contract: a route's last step repeats once its earlier steps
/// are used up, including a route that has only one step.
#[tokio::test]
async fn a_single_step_route_repeats_its_step() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("again", Usage::default())]);
    let token = CancellationToken::new();

    for _ in 0..3 {
        let (settlement, events) = complete(&provider, &Request::default(), &token).await;
        let response = settlement.result.expect("the step replies");
        assert_eq!(response.message.text(), "again");
        assert_eq!(
            events,
            [StreamEvent::TextDelta {
                text: "again".into()
            }]
        );
    }
    assert_eq!(provider.requests().len(), 3);
}

#[tokio::test]
async fn a_multi_step_route_serves_steps_in_order_then_repeats_the_last() {
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_text("first", Usage::default()),
            assistant_text("second", Usage::default()),
        ],
    );
    let token = CancellationToken::new();
    let mut texts = Vec::new();

    for _ in 0..3 {
        let (settlement, _) = complete(&provider, &Request::default(), &token).await;
        texts.push(settlement.result.expect("the step replies").message.text());
    }

    assert_eq!(texts, ["first", "second", "second"]);
}

#[tokio::test]
async fn a_route_without_steps_yields_an_empty_response() {
    let provider = FakeProvider::new();
    provider.add_route(match_any, Vec::new());
    let token = CancellationToken::new();

    let (settlement, events) = complete(&provider, &Request::default(), &token).await;

    assert_eq!(settlement.result.expect("no error"), Response::default());
    assert!(events.is_empty(), "{events:?}");
}

/// Only a non-empty text block streams; a tool-call block and an empty text
/// block emit nothing.
#[tokio::test]
async fn only_non_empty_text_blocks_stream() {
    let provider = FakeProvider::new();
    let mut response = Response::default();
    response.message.role = Role::Assistant;
    response.message.blocks = vec![
        Block::text(""),
        Block {
            block_type: BlockType::ToolCall,
            tool_call_id: "call-1".into(),
            tool_name: "read".into(),
            arguments: Some(raw("{}")),
            ..Block::default()
        },
        Block::text("visible"),
    ];
    provider.add_route(match_any, vec![RouteStep::Reply(Box::new(response))]);
    let token = CancellationToken::new();

    let (_, events) = complete(&provider, &Request::default(), &token).await;

    assert_eq!(
        events,
        [StreamEvent::TextDelta {
            text: "visible".into()
        }]
    );
}

#[tokio::test]
async fn a_tool_call_response_streams_no_text() {
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![assistant_tool_call(
            "call-1",
            "read",
            "{}",
            Usage::default(),
        )],
    );
    let token = CancellationToken::new();

    let (settlement, events) = complete(&provider, &Request::default(), &token).await;

    assert!(settlement.result.is_ok());
    assert!(events.is_empty(), "{events:?}");
}

#[test]
fn canned_responses_carry_the_assistant_role() {
    let usage = Usage::default();
    for step in [
        assistant_text("text", usage),
        assistant_tool_call("call-1", "read", "{}", usage),
    ] {
        let RouteStep::Reply(response) = step else {
            panic!("a canned response is a reply");
        };
        assert_eq!(response.message.role, Role::Assistant);
    }
}
