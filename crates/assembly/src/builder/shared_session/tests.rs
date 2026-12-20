//! Tests that [`SharedSession`] forwards each transcript operation to the
//! session it wraps: an in-memory `MemoryHandle` or a file session of the
//! POSIX session repository.

use super::*;
use otto_core::goal::Goal;
use otto_core::model::{OperationId, Role};
use otto_transcript::OperationFact;
use otto_transcript::recall::SourceRef;

const INVALID_THINKING: &str = "invalid thinking: must be one of low, medium, high, xhigh, max";

fn fixture_builder(root: &Path) -> Builder {
    crate::fixtures::builder(root, &root.join("sessions"))
}

/// A lazy file session of `builder`; the first appended message creates its
/// file.
fn file_session(builder: &Builder) -> SharedSession {
    let runtime = crate::fixtures::initial_runtime(builder);
    builder.create_session(&runtime).expect("file session")
}

/// The ids of the `message` entries of the session file at `path`, in file
/// order.
fn message_entry_ids(path: &str) -> Vec<String> {
    std::fs::read_to_string(path)
        .expect("session file")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSON line"))
        .filter(|entry| entry["type"] == "message")
        .map(|entry| entry["id"].as_str().expect("entry id").to_owned())
        .collect()
}

#[test]
fn thinking_level_updates_and_records_reach_the_transcript() {
    let session = SharedSession::memory(Header::default());
    assert_eq!(session.update_thinking_level("high"), Ok(()));
    assert_eq!(session.record_thinking_level(""), Ok(()));
    assert_eq!(
        session.update_thinking_level("extreme"),
        Err(INVALID_THINKING.to_string())
    );
    assert_eq!(
        session.record_thinking_level("extreme"),
        Err(INVALID_THINKING.to_string())
    );
}

#[tokio::test]
async fn append_custom_when_created_writes_through_the_transcript() {
    let session = SharedSession::memory(Header::default());
    session
        .append_custom_when_created("otto.example", "{\"step\":1}")
        .await
        .expect("append");
    assert_eq!(
        session.handle().custom_data("otto.example"),
        Some("{\"step\":1}".to_string())
    );
}

#[tokio::test]
async fn permanent_delete_fails_closed_in_memory_and_removes_a_file_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert_eq!(
        SharedSession::memory(Header::default()).permanent_delete(dir.path(), "<workspace>"),
        Err("permanent session deletion is unavailable".to_string())
    );

    let builder = fixture_builder(dir.path());
    let session = file_session(&builder);
    session
        .append(crate::fixtures::user("to be deleted"))
        .await
        .expect("append");
    let path = session.path();
    assert!(Path::new(&path).exists());
    session
        .permanent_delete(&builder.session_root, &builder.workspace_path)
        .expect("delete");
    assert!(!Path::new(&path).exists(), "{path} must be gone");
}

#[tokio::test]
async fn snapshot_reports_the_token_accounting_of_a_file_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let session = file_session(&builder);
    session
        .append(crate::fixtures::user("count the tokens"))
        .await
        .expect("append user");
    session
        .append(Message {
            role: Role::Assistant,
            blocks: vec![Block::text("counted")],
            finish_reason: Some(otto_core::model::FinishReason::Stop),
            usage: Some(Usage {
                input_tokens: 120,
                output_tokens: 7,
                ..Usage::default()
            }),
            created_at: Utc::now(),
            ..Message::default()
        })
        .await
        .expect("append assistant");

    let snapshot = session.snapshot();
    assert_eq!(snapshot.aggregate_usage.input_tokens, 120);
    assert_eq!(snapshot.aggregate_usage.output_tokens, 7);
    assert!(snapshot.aggregate_usage_present);
    assert_eq!(snapshot.context_input_tokens, 120);
    assert!(snapshot.context_input_tokens_present);
    assert!(!snapshot.context_input_tokens_pending);
    session.close().expect("close");
}

#[tokio::test]
async fn citation_sources_resolve_a_selected_entry_of_a_file_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let session = file_session(&builder);
    for text in ["cited source", "unselected source"] {
        session
            .append(crate::fixtures::user(text))
            .await
            .expect("append");
    }
    let ids = message_entry_ids(&session.path());
    assert_eq!(ids.len(), 2);
    let redactor = Redactor::new(&[]);

    let citations = session
        .citation_sources(std::slice::from_ref(&ids[0]), &[], &redactor)
        .expect("a file session has citation sources");
    assert_eq!(citations.fresh.len(), 1);
    assert_eq!(
        citations.fresh.get(&ids[0]),
        Some(&SourceRef::for_entry(&session.header().id, &ids[0]))
    );
    assert!(citations.inherited.is_empty());
    assert_eq!(
        Some(citations.revision),
        session.local_compaction_revision()
    );

    // A memory transcript has no journal to cite.
    assert!(
        SharedSession::memory(Header::default())
            .citation_sources(std::slice::from_ref(&ids[0]), &[], &redactor)
            .is_none()
    );
    session.close().expect("close");
}

#[tokio::test]
async fn post_remote_compaction_messages_are_the_transcript_without_a_remote_checkpoint() {
    let session = SharedSession::memory(Header::default());
    session
        .append(crate::fixtures::user("hello"))
        .await
        .expect("append");
    assert_eq!(
        session
            .post_remote_compaction_messages()
            .iter()
            .map(Message::text)
            .collect::<Vec<_>>(),
        ["hello"]
    );
}

#[tokio::test]
async fn operation_history_lists_the_appended_facts() {
    let session = SharedSession::memory(Header::default());
    let fact = OperationFact::attempt(
        OperationId::new("op_1".to_string()).expect("operation id"),
        1,
        "call-1",
        "read",
    );
    session
        .append_operation_fact(fact.clone())
        .await
        .expect("append fact");
    assert_eq!(session.operation_history(), vec![fact]);
}

#[tokio::test]
async fn compare_and_set_goal_replaces_only_the_expected_goal() {
    let session = SharedSession::memory(Header::default());
    let first = Goal::draft("ship the parser".into());
    let second = Goal::draft("ship the formatter".into());
    assert_eq!(session.goal(), None);

    assert_eq!(session.compare_and_set_goal(None, &first).await, Ok(true));
    assert_eq!(session.goal(), Some(first.clone()));
    assert_eq!(
        session.compare_and_set_goal(None, &second).await,
        Ok(false),
        "the expected goal no longer matches"
    );
    assert_eq!(session.goal(), Some(first.clone()));
    assert_eq!(
        session.compare_and_set_goal(Some(&first), &second).await,
        Ok(true)
    );
    assert_eq!(session.goal(), Some(second));
}
