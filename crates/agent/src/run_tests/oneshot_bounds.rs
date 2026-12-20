//! One-shot completion: request fields, byte bounds, reasoning blocks, usage
//! flags and the child operation control the provider receives.

use super::*;
use otto_core::model::{EffectCertainty, OperationStopReason};
use otto_redact::redactor::REDACTION_MARKER;
use std::time::Duration;

#[tokio::test]
async fn complete_text_sends_the_agents_model_and_thinking_without_tools() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            thinking: "high".into(),
            ..options()
        },
    );
    agent
        .complete_text(
            &text_request("hi", 1024),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let requests = agent.provider().requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "test-model");
    assert_eq!(requests[0].thinking, "high");
    assert_eq!(requests[0].system_prompt, "answer briefly");
    assert_eq!(requests[0].cache_key, "");
    assert!(requests[0].tools.is_empty());
}

#[tokio::test]
async fn complete_text_accepts_a_response_of_exactly_the_byte_bound() {
    let turn = Turn::summary("abcde").with_events(vec![
        StreamEvent::TextDelta { text: "abc".into() },
        StreamEvent::TextDelta { text: "de".into() },
    ]);
    let agent = Agent::new(
        FakeProvider::new(vec![turn]),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let response = agent
        .complete_text(
            &text_request("hi", 5),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .expect("five bytes fit a five-byte bound");
    assert_eq!(response.text, "abcde");
}

#[tokio::test]
async fn complete_text_skips_reasoning_blocks() {
    let mut turn = Turn::summary("answer");
    if let Ok(response) = &mut turn.outcome {
        response.message.blocks.insert(
            0,
            Block {
                block_type: BlockType::Reasoning,
                text: "private reasoning".into(),
                ..Block::default()
            },
        );
    }
    let agent = Agent::new(
        FakeProvider::new(vec![turn]),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let response = agent
        .complete_text(
            &text_request("hi", 1024),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(response.text, "answer");
}

#[tokio::test]
async fn cached_input_tokens_are_reported_present_only_with_usage() {
    for (usage, cached, expected) in [
        (false, true, false),
        (true, true, true),
        (true, false, false),
    ] {
        let mut turn = Turn::summary("ok");
        if let Ok(response) = &mut turn.outcome {
            response.cached_input_tokens_present = cached;
            if !usage {
                response.message.usage = None;
            }
        }
        let agent = Agent::new(
            FakeProvider::new(vec![turn]),
            EchoExecutor::default(),
            MemorySession::new(),
            options(),
        );
        let response = agent
            .complete_text(
                &text_request("hi", 1024),
                &mut |_| {},
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(response.usage_present, usage);
        assert_eq!(
            response.cached_input_tokens_present, expected,
            "usage {usage} cached {cached}"
        );
    }
}

#[tokio::test]
async fn redact_text_matches_what_the_provider_receives() {
    const SECRET: &str = "sk-live-abcdef";
    let agent = Agent::with_redactor(
        FakeProvider::new(vec![Turn::summary("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
        Redactor::new(&[SECRET.to_owned()]),
    );
    assert!(agent.allows_dynamic_content());
    let input = format!("the key is {SECRET}");
    let redacted = agent.redact_text(&input);
    assert_eq!(redacted, format!("the key is {REDACTION_MARKER}"));
    agent
        .complete_text(
            &text_request(&input, 1024),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(agent.provider().requests()[0].messages[0].text(), redacted);
}

/// The caller's control: a fixed remaining time and a stop reason the
/// provider sets while the request runs.
struct ParentControl {
    token: CancellationToken,
    stop: Mutex<Option<OperationStopReason>>,
}

impl OperationControl for ParentControl {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<Duration> {
        Some(Duration::from_secs(7))
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        *self.stop.lock().unwrap()
    }
}

/// What the provider read from the control it was given.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    cancelled_after_overrun: bool,
    remaining: Option<Duration>,
    stop_reason: Option<OperationStopReason>,
}

/// Streams `deltas`, optionally stops the parent, then records what its
/// control reports.
struct ControlProbe {
    parent: Arc<ParentControl>,
    deltas: Vec<&'static str>,
    stop_parent: Option<OperationStopReason>,
    seen: Mutex<Seen>,
}

#[async_trait::async_trait]
impl Provider for ControlProbe {
    async fn complete(
        &self,
        _request: &Request,
        emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        for text in &self.deltas {
            emit(StreamEvent::TextDelta {
                text: (*text).into(),
            });
        }
        if let Some(reason) = self.stop_parent {
            *self.parent.stop.lock().unwrap() = Some(reason);
        }
        *self.seen.lock().unwrap() = Seen {
            cancelled_after_overrun: control.cancellation_token().is_cancelled(),
            remaining: control.remaining(),
            stop_reason: control.stop_reason(),
        };
        ProviderSettlement::failed(ProviderError::Cancelled, 1, EffectCertainty::Unknown)
    }
}

fn probe(
    deltas: Vec<&'static str>,
    stop_parent: Option<OperationStopReason>,
) -> (Arc<ParentControl>, ControlProbe) {
    let parent = Arc::new(ParentControl {
        token: CancellationToken::new(),
        stop: Mutex::new(None),
    });
    let provider = ControlProbe {
        parent: Arc::clone(&parent),
        deltas,
        stop_parent,
        seen: Mutex::new(Seen::default()),
    };
    (parent, provider)
}

#[tokio::test]
async fn an_overrun_cancels_the_providers_token_but_not_the_callers() {
    let (parent, provider) = probe(vec!["0123456789"], None);
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let error = agent
        .complete_text(&text_request("hi", 4), &mut |_| {}, parent.as_ref())
        .await
        .expect_err("overrun");
    assert!(
        matches!(&error, AgentError::InvalidResponse(text) if text.contains("exceeded")),
        "{error}"
    );
    assert!(!parent.token.is_cancelled());
    assert_eq!(
        *agent.provider().seen.lock().unwrap(),
        Seen {
            cancelled_after_overrun: true,
            remaining: Some(Duration::from_secs(7)),
            stop_reason: None,
        }
    );
}

#[tokio::test]
async fn the_provider_control_reports_the_callers_remaining_time_and_stop_reason() {
    let (parent, provider) = probe(Vec::new(), Some(OperationStopReason::Shutdown));
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let error = agent
        .complete_text(&text_request("hi", 4), &mut |_| {}, parent.as_ref())
        .await
        .expect_err("stopped");
    assert!(error.is_cancelled(), "{error}");
    assert_eq!(
        *agent.provider().seen.lock().unwrap(),
        Seen {
            cancelled_after_overrun: false,
            remaining: Some(Duration::from_secs(7)),
            stop_reason: Some(OperationStopReason::Shutdown),
        }
    );
}
