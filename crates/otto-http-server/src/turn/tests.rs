use super::*;
use otto_core::agent::events::ApiStatus;
use otto_core::tool::ToolResult;
use std::sync::Arc;

fn turn() -> Arc<Turn> {
    let turn = Arc::new(Turn::new(
        "t1".to_string(),
        TRIGGER_USER,
        CancellationToken::new(),
    ));
    turn.start_running(0);
    turn
}

/// The event a frame carries.
fn wire(frame: &EventFrame) -> WireEvent {
    serde_json::from_str(&frame.json).expect("frame json")
}

fn usage(input: i64, output: i64, cached: i64) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        cached_input_tokens: cached,
        ..Default::default()
    }
}

#[tokio::test]
async fn provider_recovery_summary_keeps_completed_steps_and_only_the_replacement() {
    let turn = turn();
    let mut emit = turn.emitter();
    emit(Event::TextDelta {
        text: "earlier ✓".into(),
    });
    emit(Event::ProviderUsage {
        usage: Default::default(),
        present: false,
        cached_input_tokens_present: false,
    });
    emit(Event::TextDelta {
        text: "partial 一".into(),
    });
    emit(Event::ProviderRetry {
        operation_id: otto_core::model::OperationId::new("retry-test").unwrap(),
        attempt: 2,
        max_attempts: 7,
        delay: Duration::ZERO,
        reason: "connection interrupted".into(),
        interrupted_output: true,
    });
    emit(Event::TextDelta {
        text: "final".into(),
    });
    assert_eq!(turn.summary().text, "earlier ✓final");
    let page = turn.read_events(0).await;
    assert!(page.frames.iter().any(|frame| {
        wire(frame)
            .retry
            .as_ref()
            .is_some_and(|r| r.interrupted_output)
    }));
}

#[tokio::test]
async fn emit_accumulates_text_and_usage() {
    let turn = turn();
    let mut emit = turn.emitter();
    emit(Event::AgentStarted);
    emit(Event::TextDelta {
        text: "hel".to_string(),
    });
    emit(Event::TextDelta {
        text: "lo".to_string(),
    });
    emit(Event::ProviderUsage {
        usage: usage(1, 2, 3),
        present: true,
        cached_input_tokens_present: false,
    });
    emit(Event::ProviderUsage {
        usage: usage(10, 20, 0),
        present: true,
        cached_input_tokens_present: false,
    });
    drop(emit);

    let page = turn.read_events(0).await;
    assert_eq!(page.state, StreamState::Open);
    assert_eq!(page.frames.len(), 5);
    assert_eq!(wire(&page.frames[0]).turn_id, "t1");
    assert_eq!(wire(&page.frames[1]).turn_id, "");
    let sequences: Vec<u64> = page.frames.iter().map(|frame| frame.sequence).collect();
    assert_eq!(sequences, vec![0, 1, 2, 3, 4]);

    let summary = turn.summary();
    assert_eq!(summary.text, "hello");
    assert_eq!(summary.usage, usage(11, 22, 3));
    assert!(summary.usage_present);
    assert_eq!(summary.status, TURN_RUNNING);
    assert!(summary.finished_at.is_none());
    assert!(!turn.is_done());
}

#[tokio::test]
async fn delivered_guidance_remains_a_user_message_in_live_and_replayed_frames() {
    let turn = turn();
    let text = "我发的 queued input 又看不到了";
    let mut emit = turn.emitter();
    emit(Event::Notification {
        input_id: String::new(),
        input_provenance: None,
        kind: Some(otto_core::agent::inbox::NotificationKind::UserMessage),
        task_id: String::new(),
        text: text.into(),
        usage: Usage::default(),
        present: false,
        cached_input_tokens_present: false,
    });
    drop(emit);
    let live = turn.read_events(0).await;
    assert_eq!(live.state, StreamState::Open);
    assert_eq!(
        live.frames.iter().map(wire).collect::<Vec<_>>(),
        vec![WireEvent::user_message(text, false)]
    );
    turn.finish(TurnOutcome::Ok);
    let replayed = turn.read_events(0).await;
    assert_eq!(replayed.state, StreamState::Finished);
    assert_eq!(
        wire(&replayed.frames[0]),
        WireEvent::user_message(text, false)
    );
    assert_eq!(
        replayed
            .frames
            .iter()
            .filter(|frame| frame.event_type == "user_message")
            .count(),
        1
    );
    assert!(
        turn.read_events(1)
            .await
            .frames
            .iter()
            .all(|frame| frame.event_type != "user_message")
    );
}

#[test]
fn emit_accumulates_notification_usage() {
    let turn = turn();
    let mut emit = turn.emitter();
    emit(Event::ProviderUsage {
        usage: usage(1, 2, 3),
        present: true,
        cached_input_tokens_present: false,
    });
    emit(Event::Notification {
        input_id: String::new(),
        input_provenance: None,
        kind: None,
        task_id: "t1".to_string(),
        text: "[task-notification] task t1 succeeded".to_string(),
        usage: usage(10, 20, 1),
        present: true,
        cached_input_tokens_present: true,
    });
    drop(emit);
    assert_eq!(turn.summary().usage, usage(11, 22, 4));
}

#[test]
fn usage_presence_distinguishes_missing_from_explicit_zero() {
    let turn = turn();
    let mut emit = turn.emitter();
    emit(Event::ProviderUsage {
        usage: Usage::default(),
        present: false,
        cached_input_tokens_present: false,
    });
    assert!(!turn.summary().usage_present);
    emit(Event::ProviderUsage {
        usage: Usage::default(),
        present: true,
        cached_input_tokens_present: false,
    });
    drop(emit);
    let summary = turn.summary();
    assert!(summary.usage_present);
    assert_eq!(summary.usage, Usage::default());
}

#[tokio::test]
async fn a_provider_api_call_is_never_buffered() {
    let turn = turn();
    let mut emit = turn.emitter();
    emit(Event::ProviderApiCall {
        operation_id: otto_core::model::OperationId::new("provider_op").expect("operation id"),
        kind: otto_core::agent::ProviderOperationKind::Ordinary,
        provider: "chatgpt".to_string(),
        model: "gpt-5".to_string(),
        duration: std::time::Duration::from_millis(1500),
        attempts: 1,
        status: ApiStatus::Ok,
        outcome: otto_core::model::OperationOutcome {
            disposition: otto_core::model::OperationDisposition::Succeeded,
            effect_certainty: otto_core::model::EffectCertainty::Completed,
            stop_reason: None,
        },
    });
    drop(emit);
    assert!(turn.read_events(0).await.frames.is_empty());
}

#[tokio::test]
async fn a_finished_tool_call_is_buffered() {
    let turn = turn();
    let mut emit = turn.emitter();
    let operation_id = otto_core::model::OperationId::new("op_test").unwrap();
    emit(Event::ToolCallStarted {
        operation_id: operation_id.clone(),
        attempt: 1,
        tool_name: "bash".to_string(),
        tool_call_id: "c1".to_string(),
        arguments: String::new(),
    });
    emit(Event::ToolCallFinished {
        operation_id,
        attempt: 1,
        tool_name: "bash".to_string(),
        tool_call_id: "c1".to_string(),
        result: ToolResult {
            content: "ok".to_string(),
            ..ToolResult::default()
        },
        outcome: otto_core::model::OperationOutcome {
            disposition: otto_core::model::OperationDisposition::Succeeded,
            effect_certainty: otto_core::model::EffectCertainty::Completed,
            stop_reason: None,
        },
    });
    drop(emit);
    assert_eq!(turn.read_events(0).await.frames.len(), 2);
}

#[tokio::test]
async fn a_read_starts_at_an_arbitrary_sequence() {
    let turn = turn();
    let mut emit = turn.emitter();
    for index in 0..5 {
        emit(Event::TextDelta {
            text: index.to_string(),
        });
    }
    drop(emit);
    let page = turn.read_events(3).await;
    assert_eq!(page.state, StreamState::Open);
    assert_eq!(page.frames.len(), 2);
    assert_eq!(page.frames[0].sequence, 3);
    assert_eq!(wire(&page.frames[0]).text, "3");
    assert_eq!(page.frames[1].sequence, 4);
    assert_eq!(wire(&page.frames[1]).text, "4");
    assert!(turn.read_events(5).await.frames.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_readers_observe_every_event() {
    const COUNT: usize = 50;
    let turn = turn();

    let readers: Vec<_> = (0..4)
        .map(|_| {
            let turn = Arc::clone(&turn);
            tokio::spawn(async move {
                let mut changed = turn.subscribe();
                let mut seen = 0u64;
                loop {
                    let page = turn.read_events(seen).await;
                    seen += page.frames.len() as u64;
                    if page.state.ends() {
                        return seen as usize;
                    }
                    if changed.changed().await.is_err() {
                        return seen as usize;
                    }
                }
            })
        })
        .collect();

    // Let every reader subscribe before the first event lands.
    tokio::task::yield_now().await;
    let mut emit = turn.emitter();
    for index in 0..COUNT {
        emit(Event::TextDelta {
            text: index.to_string(),
        });
    }
    drop(emit);
    turn.finish(TurnOutcome::Ok);

    for reader in readers {
        // The deltas plus the closing `turn_end` frame.
        assert_eq!(reader.await.expect("reader"), COUNT + 1);
    }
}

mod cache_usage_tests;
mod event_store_tests;
mod lifecycle_tests;
