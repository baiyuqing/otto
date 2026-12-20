//! Tests of [`MemoryHandle`], the `--no-session` transcript: the identity,
//! transcript projections, goal and operation records it forwards to
//! `MemorySession`, and the handle state it keeps itself.

use super::*;
use otto_core::goal::Goal;
use otto_core::model::OperationId;
use otto_transcript::OperationFact;
use otto_transcript::local_command::{
    LOCAL_COMMAND_CUSTOM_TYPE, LocalCommandReceipt, LocalCommandStatus,
};

const INVALID_THINKING: &str = "invalid thinking: must be one of low, medium, high, xhigh, max";

fn handle(id: &str) -> MemoryHandle {
    MemoryHandle::new(Header {
        id: id.into(),
        profile: "alpha/gpt-alpha".into(),
        provider: "openai-compatible".into(),
        model: "gpt-alpha".into(),
        ..Header::default()
    })
}

fn receipt(id: &str, status: LocalCommandStatus, summary: &str) -> LocalCommandReceipt {
    LocalCommandReceipt {
        id: id.into(),
        command: "status".into(),
        parameters: String::new(),
        status,
        summary: summary.into(),
        output: String::new(),
        created_at: "2026-01-02T03:04:05Z".into(),
        after_messages: 1,
    }
}

fn encoded(receipt: &LocalCommandReceipt) -> String {
    serde_json::to_string(receipt).expect("encode receipt")
}

#[test]
fn session_id_is_the_header_id() {
    assert_eq!(
        Session::session_id(&handle("memory-1")),
        Some("memory-1".to_string())
    );
}

#[tokio::test]
async fn post_remote_compaction_messages_are_the_transcript_without_a_remote_checkpoint() {
    let handle = handle("memory-1");
    handle
        .append(crate::fixtures::user("hello"))
        .await
        .expect("append");
    let messages = handle.post_remote_compaction_messages();
    assert_eq!(
        messages.iter().map(Message::text).collect::<Vec<_>>(),
        ["hello"]
    );
    assert_eq!(messages, handle.messages());
}

#[tokio::test]
async fn operation_history_lists_the_appended_facts_in_order() {
    let handle = handle("memory-1");
    assert!(handle.operation_history().is_empty());
    let fact = OperationFact::attempt(
        OperationId::new("op_1".to_string()).expect("operation id"),
        1,
        "call-1",
        "read",
    );
    handle
        .append_operation_fact(fact.clone())
        .await
        .expect("append fact");
    assert_eq!(handle.operation_history(), vec![fact]);
}

#[tokio::test]
async fn compare_and_set_goal_replaces_only_the_expected_goal() {
    let handle = handle("memory-1");
    let first = Goal::draft("ship the parser".into());
    let second = Goal::draft("ship the formatter".into());
    assert_eq!(handle.goal(), None);

    assert_eq!(handle.compare_and_set_goal(None, &first).await, Ok(true));
    assert_eq!(handle.goal(), Some(first.clone()));

    assert_eq!(
        handle.compare_and_set_goal(None, &second).await,
        Ok(false),
        "the expected goal no longer matches"
    );
    assert_eq!(handle.goal(), Some(first.clone()));

    assert_eq!(
        handle.compare_and_set_goal(Some(&first), &second).await,
        Ok(true)
    );
    assert_eq!(handle.goal(), Some(second));
}

#[test]
fn input_submission_events_return_the_appended_events_in_order() {
    let handle = handle("memory-1");
    assert_eq!(handle.input_submission_events(), Ok(Vec::new()));
    handle
        .append_input_submissions("{\"seq\":1}")
        .expect("append");
    handle
        .append_input_submissions("{\"seq\":2}")
        .expect("append");
    assert_eq!(
        handle.input_submission_events(),
        Ok(vec!["{\"seq\":1}".to_string(), "{\"seq\":2}".to_string()])
    );
}

#[tokio::test]
async fn local_commands_fold_the_recorded_receipts_by_invocation_id() {
    let handle = handle("memory-1");
    assert!(handle.local_commands().is_empty());
    let done = receipt("cmd-1", LocalCommandStatus::Success, "clean");
    handle
        .append_local_command(&encoded(&receipt("cmd-1", LocalCommandStatus::Pending, "")))
        .expect("append pending");
    handle
        .append_local_command(&encoded(&done))
        .expect("append done");
    assert_eq!(handle.local_commands(), vec![done.clone()]);

    // A receipt appended as a custom entry is a local command too.
    let other = receipt("cmd-2", LocalCommandStatus::Error, "failed");
    handle
        .append_custom(LOCAL_COMMAND_CUSTOM_TYPE, &encoded(&other))
        .await
        .expect("append custom");
    assert_eq!(handle.local_commands(), vec![done, other]);

    assert!(handle.append_local_command("not json").is_err());
    assert_eq!(handle.local_commands().len(), 2);
}

#[tokio::test]
async fn custom_data_returns_the_latest_entry_of_a_custom_type() {
    let handle = handle("memory-1");
    assert_eq!(handle.custom_data("otto.example"), None);
    handle
        .append_custom("otto.example", "{\"step\":1}")
        .await
        .expect("append");
    handle
        .append_custom("otto.example", "{\"step\":2}")
        .await
        .expect("append");
    assert_eq!(
        handle.custom_data("otto.example"),
        Some("{\"step\":2}".to_string())
    );
    assert_eq!(handle.custom_data("otto.other"), None);
}

#[test]
fn update_thinking_level_accepts_only_the_documented_levels() {
    let handle = handle("memory-1");
    for level in ["", "low", "medium", "high", "xhigh", "max"] {
        assert_eq!(handle.update_thinking_level(level), Ok(()), "{level}");
    }
    for level in ["extreme", "High", " low"] {
        assert_eq!(
            handle.update_thinking_level(level),
            Err(INVALID_THINKING.to_string()),
            "{level}"
        );
    }
}

#[test]
fn update_runtime_requires_a_provider_and_a_model() {
    let handle = handle("memory-1");
    for (provider, model) in [("", "gpt-beta"), ("openai-compatible", ""), ("", "")] {
        assert_eq!(
            handle.update_runtime(&RuntimeMetadata {
                profile: "beta/gpt-beta".into(),
                provider: provider.into(),
                model: model.into(),
            }),
            Err("session is invalid".to_string()),
            "provider {provider:?}, model {model:?}"
        );
    }
    let header = handle.header();
    assert_eq!(
        (header.profile.as_str(), header.model.as_str()),
        ("alpha/gpt-alpha", "gpt-alpha"),
        "a rejected update changes nothing"
    );

    handle
        .update_runtime(&RuntimeMetadata {
            profile: "beta/gpt-beta".into(),
            provider: "openai-compatible".into(),
            model: "gpt-beta".into(),
        })
        .expect("update");
    let header = handle.header();
    assert_eq!(
        (
            header.profile.as_str(),
            header.provider.as_str(),
            header.model.as_str()
        ),
        ("beta/gpt-beta", "openai-compatible", "gpt-beta")
    );
}
