//! Run-loop tests: the `otto.provider_recovery` record and the memory part of
//! the `otto.provider_call` request estimate.

use super::*;
use serde_json::json;

fn recovery_records(session: &TurnRecordingSession) -> Vec<serde_json::Value> {
    session
        .customs
        .lock()
        .expect("customs")
        .iter()
        .filter(|(custom_type, _)| custom_type == "otto.provider_recovery")
        .map(|(_, data)| serde_json::from_str(data).expect("record JSON"))
        .collect()
}

#[tokio::test]
async fn a_successful_call_after_a_retry_records_its_recovery() {
    let turn = Turn::text("done").with_events(vec![
        StreamEvent::Retry {
            attempt: 2,
            max_attempts: 5,
            delay: std::time::Duration::from_millis(1_500),
            reason: "connection reset".into(),
            interrupted_output: false,
        },
        StreamEvent::TextDelta {
            text: "done".into(),
        },
    ]);
    let agent = Agent::new(
        FakeProvider::new(vec![turn]),
        EchoExecutor::default(),
        TurnRecordingSession::default(),
        options(),
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");

    let calls = agent.session().calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        recovery_records(agent.session()),
        [json!({
            "schemaVersion": 1,
            "operationId": calls[0].operation_id,
            "attempts": 2,
            "retries": [{
                "attempt": 2,
                "maxAttempts": 5,
                "delayMs": 1_500,
                "reason": "connection reset",
                "interruptedOutput": false,
                // The test clock does not advance.
                "atMs": 0,
            }],
            "outcome": serde_json::to_value(&calls[0].outcome).expect("outcome JSON"),
            "outputStarted": true,
        })]
    );
}

#[tokio::test]
async fn a_successful_call_without_retries_records_no_recovery() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("done")]),
        EchoExecutor::default(),
        TurnRecordingSession::default(),
        options(),
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    assert_eq!(agent.session().calls().len(), 1);
    assert_eq!(
        recovery_records(agent.session()),
        Vec::<serde_json::Value>::new()
    );
}

#[tokio::test]
async fn the_memory_estimate_counts_the_memory_message_not_an_earlier_user_message() {
    let session = TurnRecordingSession::default();
    for (id, role, text) in [
        ("u0", Role::User, "an earlier question ".repeat(40)),
        ("a0", Role::Assistant, "an earlier answer".to_owned()),
    ] {
        session
            .append(Message {
                id: id.into(),
                role,
                blocks: vec![Block::text(text)],
                ..Message::default()
            })
            .await
            .expect("append");
    }
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        session,
        Options {
            memory: Some(Arc::new(FakeMemory::with_records(one_record()))),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");

    let request = &agent.provider().requests()[0];
    let memory_index = request
        .messages
        .iter()
        .position(|message| message.text().contains("prefers vim"))
        .expect("memory message");
    assert_eq!(request.messages[0].id, "u0");
    let earlier = otto_context_estimate::estimate_message(&request.messages[0]);
    let memory = otto_context_estimate::estimate_message(&request.messages[memory_index]);
    assert_ne!(earlier, memory);

    let calls = agent.session().calls();
    let estimate = calls[0].request.as_ref().expect("request estimate");
    assert_eq!(estimate.memory_tokens, memory);
    let others: i64 = request
        .messages
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != memory_index)
        .map(|(_, message)| otto_context_estimate::estimate_message(message))
        .sum();
    assert_eq!(estimate.message_tokens, others);
}
