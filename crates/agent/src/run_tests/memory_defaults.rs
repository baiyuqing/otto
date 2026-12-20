//! Run tests: the `MemoryRecall` default methods and which persisted recall
//! references count as referenced before a provider step.

use super::*;
use otto_transcript::{
    CompactionCheckpoint, CompactionDetails, MEMORY_RECALL_CUSTOM_TYPE, MemoryRecordRef,
    encode_memory_recall,
};

const NOTICE_TAG: &str = "<memory_retraction";

/// A binding that implements only `recall`.
struct RecallOnly;

#[async_trait::async_trait]
impl MemoryRecall for RecallOnly {
    async fn recall(
        &self,
        _request: &RecallRequest,
        _cancel: &CancellationToken,
    ) -> Result<RecallResult, MemoryError> {
        Ok(RecallResult {
            records: Vec::new(),
            used_tokens: 0,
        })
    }
}

#[tokio::test]
async fn default_lifecycle_answers_unknown_for_every_id_and_turns_are_not_observed() {
    let binding = RecallOnly;
    let lifecycle = binding
        .lifecycle(&["rec-a".into(), "rec-b".into()], &CancellationToken::new())
        .await
        .expect("lifecycle");
    assert_eq!(
        lifecycle,
        vec![
            RecordLifecycle {
                id: "rec-a".into(),
                revision: None,
                status: RecordStatus::Unknown,
            },
            RecordLifecycle {
                id: "rec-b".into(),
                revision: None,
                status: RecordStatus::Unknown,
            },
        ]
    );
    assert!(!binding.observes_turns());
}

fn record(id: &str, text: &str) -> Record {
    Record {
        id: id.into(),
        revision: Some("1".into()),
        scope: Scope {
            namespace: "user".into(),
            id: "u1".into(),
        },
        kind: "fact".into(),
        key: id.into(),
        text: text.into(),
    }
}

fn first_request_text(agent: &Agent<FakeProvider, EchoExecutor, MemorySession>) -> String {
    agent.provider().normal_requests()[0]
        .messages
        .iter()
        .map(Message::text)
        .collect::<Vec<_>>()
        .join("\n---\n")
}

// The current turn's persisted reference is not a reference before its first
// step: the record was never shown, so it gets no notice and no text.
#[tokio::test]
async fn a_record_retired_before_its_first_step_gets_no_notice() {
    let memory = Arc::new(FakeMemory::with_records(vec![record("rec-a", "MARKER-A")]));
    memory.set_status("rec-a", RecordStatus::Retracted);
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(memory.clone()),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    assert_eq!(
        agent.session().memory_references()[0].records,
        [MemoryRecordRef {
            id: "rec-a".into(),
            revision: Some("1".into()),
        }]
    );
    let text = first_request_text(&agent);
    assert!(!text.contains(NOTICE_TAG), "{text}");
    assert!(!text.contains("MARKER-A"), "{text}");
}

// A turn the checkpoint summarized is not in the model view; its references
// count only through the checkpoint's own `memory_records`, which is empty.
#[tokio::test]
async fn references_of_a_summarized_turn_get_no_notice() {
    let session = MemorySession::new();
    for (index, text) in ["question 0", "question 1"].into_iter().enumerate() {
        session
            .append(Message {
                id: format!("u{index}"),
                role: Role::User,
                blocks: vec![Block::text(text)],
                ..Message::default()
            })
            .await
            .expect("append user");
        if index == 0 {
            session
                .append_custom(
                    MEMORY_RECALL_CUSTOM_TYPE,
                    &encode_memory_recall(&[MemoryRecordRef {
                        id: "rec-a".into(),
                        revision: Some("1".into()),
                    }]),
                )
                .await
                .expect("append recall record");
        }
        session
            .append(Message {
                id: format!("a{index}"),
                role: Role::Assistant,
                blocks: vec![Block::text("ok")],
                ..Message::default()
            })
            .await
            .expect("append assistant");
    }
    session
        .append_compaction(CompactionCheckpoint {
            summary: "summary of question 0".into(),
            first_kept_entry_id: "u1".into(),
            tokens_before: 10,
            usage: None,
            details: CompactionDetails::default(),
            created_at: clock(),
        })
        .await
        .expect("compaction");
    for (role, id) in [(Role::User, "u2"), (Role::Assistant, "a2")] {
        session
            .append(Message {
                id: id.into(),
                role,
                blocks: vec![Block::text("after the checkpoint")],
                ..Message::default()
            })
            .await
            .expect("append after the checkpoint");
    }
    assert_eq!(session.memory_references()[0].user_message_id, "u0");

    let memory = Arc::new(FakeMemory::with_records(Vec::new()));
    memory.set_status("rec-a", RecordStatus::Retracted);
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        session,
        Options {
            memory: Some(memory.clone()),
            ..options()
        },
    );
    agent
        .run("next", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let text = first_request_text(&agent);
    assert!(!text.contains(NOTICE_TAG), "{text}");
}
