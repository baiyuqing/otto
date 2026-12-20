//! Which recovery records push a notice, the notice's id and kind, how a
//! migration picks its kept tasks, and byte truncation on a character
//! boundary.

use super::*;
use otto_core::inbox::Inbox;
use otto_core::model::{Block, FinishReason};

fn takeover() -> Recovery {
    Recovery {
        cause: RecoveryCause::TakenOver(lease::Holder {
            epoch: 3,
            host: "old-host".to_string(),
            pid: 4242,
        }),
        repaired: Vec::new(),
        replayable: Vec::new(),
        interrupted_turn: None,
    }
}

fn call(name: &str) -> UnansweredCall {
    UnansweredCall {
        name: name.to_string(),
        arguments: "{}".to_string(),
        may_have_run: false,
    }
}

fn finished_turn() -> Vec<Message> {
    vec![Message {
        role: Role::Assistant,
        blocks: vec![Block::text("done")],
        finish_reason: Some(FinishReason::Stop),
        ..Message::default()
    }]
}

#[test]
fn a_repaired_parent_call_alone_pushes_a_message_notice_keyed_by_the_takeover_epoch() {
    let dir = tempfile::tempdir().expect("dir");
    let inbox = Inbox::new(None);
    let mut recovery = takeover();
    recovery.repaired = vec![call("write")];
    let warnings = notify(
        &inbox,
        Some(recovery),
        &dir.path().join("children"),
        1000,
        &finished_turn(),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let queued = inbox.snapshot();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id, "takeover:3");
    assert_eq!(queued[0].kind, Some(NotificationKind::Message));
    assert_eq!(queued[0].task_id, "");
    assert_eq!(queued[0].usage, None);
    assert!(
        queued[0]
            .text
            .contains("Calls left unanswered in this session when it was interrupted:\n- write {} (not executed)\n"),
        "{}",
        queued[0].text
    );
}

#[test]
fn a_replayed_parent_call_alone_pushes_a_notice() {
    let dir = tempfile::tempdir().expect("dir");
    let inbox = Inbox::new(None);
    let mut recovery = takeover();
    recovery.replayable = vec![call("read")];
    notify(
        &inbox,
        Some(recovery),
        &dir.path().join("children"),
        1000,
        &finished_turn(),
    );
    assert_eq!(inbox.len(), 1);
}

#[test]
fn an_interrupted_turn_keys_the_notice_by_its_turn_id() {
    let dir = tempfile::tempdir().expect("dir");
    let inbox = Inbox::new(None);
    let recovery = Recovery {
        cause: RecoveryCause::ProcessLost,
        repaired: Vec::new(),
        replayable: Vec::new(),
        interrupted_turn: Some(otto_transcript::InterruptedTurn {
            turn_id: "op_turn".to_string(),
            attempt: 1,
        }),
    };
    let user = Message {
        role: Role::User,
        blocks: vec![Block::text("do it")],
        ..Message::default()
    };
    notify(
        &inbox,
        Some(recovery),
        &dir.path().join("children"),
        1000,
        &[user],
    );
    let queued = inbox.snapshot();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id, "recovery:op_turn");
}

fn child_with_status(parent: &Path, task_id: &str, status: &str) {
    let child = otto_session::Store::create_child_lazy(
        parent,
        &format!("{task_id}-child"),
        crate::doubles::header("child", parent.parent().expect("dir")),
    )
    .expect("create child");
    child
        .append_custom_entry(
            crate::runner::TASK_SPEC_CUSTOM_TYPE,
            &serde_json::json!({
                "id": task_id, "name": "worker", "description": "", "model": "test-model",
                "context": "fresh", "prompt": "do it", "definition": null,
            })
            .to_string(),
        )
        .expect("append task_spec");
    child
        .append_custom_entry(
            crate::runner::TASK_RESULT_CUSTOM_TYPE,
            &serde_json::json!({"status": status, "error": ""}).to_string(),
        )
        .expect("append task_result");
    child.close().expect("close child");
}

#[test]
fn notify_moved_keeps_only_a_task_with_the_named_id_that_is_interrupted() {
    let root = tempfile::tempdir().expect("root");
    let parent_path = root.path().join("parent.jsonl");
    child_with_status(&parent_path, "t1", interrupted::INTERRUPTED_STATUS);
    child_with_status(&parent_path, "t2", "succeeded");
    let children_dir = parent_path.with_extension("");

    let inbox = Inbox::new(None);
    let warnings = notify_moved(
        &inbox,
        &children_dir,
        None,
        &["t2".to_string(), "t3".to_string()],
        1000,
        &finished_turn(),
    );
    assert_eq!(
        warnings,
        [
            "migration: task t2: not recorded as interrupted",
            "migration: task t3: not recorded as interrupted",
        ]
    );
    assert!(inbox.is_empty());

    let warnings = notify_moved(
        &inbox,
        &children_dir,
        None,
        &["t1".to_string()],
        1000,
        &finished_turn(),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let queued = inbox.snapshot();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].kind, Some(NotificationKind::Message));
    assert!(
        queued[0].text.contains("\nInterrupted task t1 \"worker\""),
        "{}",
        queued[0].text
    );
    assert!(!queued[0].text.contains("t2"), "{}", queued[0].text);
}

#[test]
fn a_child_without_unread_parent_messages_has_no_unread_count_line() {
    let dir = tempfile::tempdir().expect("dir");
    let child = ChildRecord {
        evidence: None,
        attempt_id: String::new(),
        path: dir.path().join("t1-child.jsonl"),
        task_id: "t1".to_string(),
        name: "worker".to_string(),
        agent: String::new(),
        description: "review".to_string(),
        prompt: "do it".to_string(),
        model: "test-model".to_string(),
        model_source: crate::tasks::ModelSource::Unknown,
        context: "fresh".to_string(),
        definition: None,
        started: false,
        unanswered: Vec::new(),
        last_assistant_text: String::new(),
        final_status: None,
    };
    let text = render_body("header\n", &[], &[], std::slice::from_ref(&child), 100);
    assert_eq!(
        text,
        "header\n\nInterrupted task t1 \"worker\" (agent: default): review\n\
         prompt: do it\nstarted: false\nlast assistant text: \n\
         \nTo continue an interrupted task, call agent with resume set to its task id and a \
         prompt. A task not continued this way stays interrupted.\n"
    );
}

#[test]
fn truncate_bytes_cuts_back_to_the_previous_character_boundary() {
    // "é" is two bytes, so a limit inside it drops the whole character.
    assert_eq!(truncate_bytes("aé", 2), "a");
    assert_eq!(truncate_bytes("é", 1), "");
    assert_eq!(truncate_bytes("aéb", 3), "aé");
    assert_eq!(truncate_bytes("aé", 3), "aé");
}
