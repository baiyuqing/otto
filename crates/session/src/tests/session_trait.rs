//! `Store` through the `otto_transcript::Session` trait: every trait method
//! reports or changes the same state as the store operation it forwards to,
//! and every append reaches the session file.

use super::compaction_list::{checkpoint, message_entry_id};
use super::*;
use otto_core::remote_compaction::RemoteCompaction;
use otto_transcript::operation::OperationFact;
use otto_transcript::{AppendOutcome, REMOTE_COMPACTION_CUSTOM_TYPE, Session};

fn session(store: &Store) -> &dyn Session {
    store
}

fn remote_checkpoint() -> RemoteCompaction {
    RemoteCompaction {
        provider: "openai-compatible".into(),
        id: "item_1".into(),
        encrypted_content: "opaque".into(),
    }
}

#[tokio::test]
async fn the_session_reports_the_header_id_messages_and_inputs() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let session = session(&store);
    assert_eq!(
        session.session_id().as_deref(),
        Some("550e8400-e29b-41d4-a716-446655440000")
    );
    assert!(session.messages().is_empty());
    assert!(session.memory_references().is_empty());
    assert!(!session.has_input("input-1"));

    let outcome = session
        .append_input_if_absent("input-1", user("typed"))
        .await
        .expect("append input");
    assert_eq!(outcome, AppendOutcome::Appended);
    session.append(assistant("reply")).await.expect("append");
    assert!(session.has_input("input-1"));
    assert!(!session.has_input("input-2"));
    let texts: Vec<String> = session.messages().iter().map(Message::text).collect();
    assert_eq!(texts, ["typed", "reply"]);
    assert_eq!(session.messages(), store.messages());
    assert!(session.memory_references().is_empty());
    store.close().expect("close");
}

#[tokio::test]
async fn compactions_appended_through_the_session_are_in_force_and_on_disk() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let session = session(&store);
    session.append(user("one")).await.expect("append");
    assert_eq!(session.latest_compaction(), None);
    let anchor = message_entry_id(&store.path(), 1);

    let metadata = session
        .append_compaction(checkpoint(&anchor))
        .await
        .expect("append compaction");
    assert_eq!(metadata.first_kept_entry_id, anchor);
    assert_eq!(metadata.summary, "summary");
    assert_eq!(session.latest_compaction(), Some(metadata.clone()));

    session.append(user("two")).await.expect("append");
    let revision = session.local_compaction_revision();
    let second = message_entry_id(&store.path(), 2);
    let local = session
        .append_local_compaction(checkpoint(&second), revision.as_deref())
        .await
        .expect("append local compaction");
    assert_eq!(local.first_kept_entry_id, second);
    assert_ne!(local.id, metadata.id);
    assert_eq!(session.latest_compaction(), Some(local.clone()));

    let compactions: Vec<String> = json_lines(Path::new(&store.path()))
        .iter()
        .filter(|line| line["type"] == "compaction")
        .map(|line| line["id"].as_str().expect("id").to_owned())
        .collect();
    assert_eq!(compactions, [metadata.id, local.id]);
    store.close().expect("close");
}

#[tokio::test]
async fn a_remote_compaction_limits_the_messages_sent_after_it() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let session = session(&store);
    session.append(user("before")).await.expect("append");
    let before: Vec<String> = session
        .post_remote_compaction_messages()
        .iter()
        .map(Message::text)
        .collect();
    assert_eq!(before, ["before"]);

    session
        .append_remote_compaction(remote_checkpoint())
        .await
        .expect("append remote compaction");
    assert_eq!(session.remote_compaction(), Some(remote_checkpoint()));
    assert!(session.post_remote_compaction_messages().is_empty());
    session.append(user("after")).await.expect("append");
    let after: Vec<String> = session
        .post_remote_compaction_messages()
        .iter()
        .map(Message::text)
        .collect();
    assert_eq!(after, ["after"]);
    assert!(
        json_lines(Path::new(&store.path()))
            .iter()
            .any(|line| line["customType"] == REMOTE_COMPACTION_CUSTOM_TYPE)
    );
    store.close().expect("close");
}

#[tokio::test]
async fn operation_facts_and_custom_entries_appended_through_the_session_are_recorded() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let session = session(&store);
    session
        .append(tool_call("call-1", "bash"))
        .await
        .expect("append call");
    assert!(
        session
            .operation_ledger()
            .operation_for_tool_call("call-1")
            .is_none()
    );
    session
        .append_operation_fact(OperationFact::attempt(
            operation_id("op-1"),
            1,
            "call-1",
            "bash",
        ))
        .await
        .expect("append attempt");
    let ledger = session.operation_ledger();
    let record = ledger
        .operation_for_tool_call("call-1")
        .expect("operation for the call");
    assert_eq!(record.operation_id, operation_id("op-1"));
    assert_eq!(ledger, store.operation_ledger());

    session
        .append_custom("test.custom", r#"{"v":1}"#)
        .await
        .expect("append custom");
    let lines = json_lines(Path::new(&store.path()));
    let last = lines.last().expect("last line");
    assert_eq!(last["customType"], "test.custom");
    assert_eq!(last["data"], serde_json::json!({"v": 1}));
    store.close().expect("close");
}
